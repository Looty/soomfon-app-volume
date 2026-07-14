# Persistent Core Audio worker. Replaces the old model of launching a fresh
# powershell.exe + Add-Type-compiling the COM interop on every single volume
# change (measured ~480ms/call: ~123ms bare powershell.exe startup + ~360ms
# Add-Type compiling the inline C#). That per-call cost, stacked with the
# rotate-tick coalescing window, is what produced the ~1s knob-to-volume lag
# users felt as a delayed "nuke" instead of live incremental steps.
#
# This script is spawned ONCE (by volumeServer.js) and stays alive for the
# plugin's lifetime, shared by every action instance/context. It compiles the
# COM interop a single time at startup, then services requests over a simple
# newline-delimited JSON protocol on stdin/stdout:
#   in:  {"id":1,"op":"get","mode":"byname","processName":"Discord.exe"}
#   out: {"id":1,"ok":true,"volume":59,"muted":false,"process":"Discord"}
# One JSON object per line, in, and out.

$ErrorActionPreference = 'Stop'

# No BOM, and UTF8 so a stray unicode process name can't corrupt the stream
# (a BOM on the very first stdout line would also break Node's JSON.parse).
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
[Console]::InputEncoding = New-Object System.Text.UTF8Encoding $false

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

namespace CoreAudio {
    [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
    internal class MMDeviceEnumeratorComObject { }

    internal enum EDataFlow { eRender, eCapture, eAll }
    internal enum ERole { eConsole, eMultimedia, eCommunications }

    [Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    internal interface IMMDeviceEnumerator {
        int NotImpl1();
        int GetDefaultAudioEndpoint(EDataFlow dataFlow, ERole role, out IMMDevice ppEndpoint);
        int GetDevice(string pwstrId, out IMMDevice ppDevice);
    }

    [Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    internal interface IMMDevice {
        int Activate(ref Guid iid, int dwClsCtx, IntPtr pActivationParams, [MarshalAs(UnmanagedType.IUnknown)] out object ppInterface);
    }

    [Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    internal interface IAudioSessionManager2 {
        int NotImpl1();
        int NotImpl2();
        int GetSessionEnumerator(out IAudioSessionEnumerator SessionEnum);
    }

    [Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    internal interface IAudioSessionEnumerator {
        int GetCount(out int SessionCount);
        int GetSession(int SessionCount, out IAudioSessionControl2 Session);
    }

    [Guid("bfb7ff88-7239-4fc9-8fa2-07c950be9c6d"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    internal interface IAudioSessionControl2 {
        int GetState(out int pRetVal);
        int GetDisplayName(out IntPtr pRetVal);
        int SetDisplayName(string Value, ref Guid EventContext);
        int GetIconPath(out IntPtr pRetVal);
        int SetIconPath(string Value, ref Guid EventContext);
        int GetGroupingParam(out Guid pRetVal);
        int SetGroupingParam(ref Guid Override, ref Guid EventContext);
        int NotImpl1();
        int NotImpl2();
        int GetSessionIdentifier(out IntPtr pRetVal);
        int GetSessionInstanceIdentifier(out IntPtr pRetVal);
        int GetProcessId(out int pRetVal);
        int IsSystemSoundsSession();
        int SetDuckingPreference(bool optOut);
    }

    [Guid("87CE5498-68D6-44E5-9215-6DA47EF883D8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    internal interface ISimpleAudioVolume {
        int SetMasterVolume(float fLevel, ref Guid EventContext);
        int GetMasterVolume(out float pfLevel);
        int SetMute(bool bMute, ref Guid EventContext);
        int GetMute(out bool pbMute);
    }

    public class Session {
        public int ProcessId;
        public string ProcessName = "";
        public ISimpleAudioVolumeHandle Volume;
    }

    public class ISimpleAudioVolumeHandle {
        private ISimpleAudioVolume _vol;
        internal ISimpleAudioVolumeHandle(ISimpleAudioVolume vol) { _vol = vol; }
        public float GetVolume() { float v; _vol.GetMasterVolume(out v); return v; }
        public void SetVolume(float level) { var ctx = Guid.Empty; _vol.SetMasterVolume(level, ref ctx); }
        public bool GetMute() { bool m; _vol.GetMute(out m); return m; }
        public void SetMute(bool mute) { var ctx = Guid.Empty; _vol.SetMute(mute, ref ctx); }
    }

    public static class AppAudio {
        public static System.Collections.Generic.List<Session> GetSessions() {
            var result = new System.Collections.Generic.List<Session>();
            var enumeratorObj = new MMDeviceEnumeratorComObject();
            var enumerator = (IMMDeviceEnumerator)enumeratorObj;
            IMMDevice device;
            enumerator.GetDefaultAudioEndpoint(EDataFlow.eRender, ERole.eMultimedia, out device);

            var iidSessionManager2 = typeof(IAudioSessionManager2).GUID;
            object managerObj;
            device.Activate(ref iidSessionManager2, 0, IntPtr.Zero, out managerObj);
            var manager = (IAudioSessionManager2)managerObj;

            IAudioSessionEnumerator sessionEnum;
            manager.GetSessionEnumerator(out sessionEnum);
            int count;
            sessionEnum.GetCount(out count);

            for (int i = 0; i < count; i++) {
                IAudioSessionControl2 ctl;
                sessionEnum.GetSession(i, out ctl);
                int pid;
                ctl.GetProcessId(out pid);
                string name = "";
                try {
                    var proc = System.Diagnostics.Process.GetProcessById(pid);
                    name = proc.ProcessName;
                } catch { }
                var simple = (ISimpleAudioVolume)ctl;
                result.Add(new Session { ProcessId = pid, ProcessName = name, Volume = new ISimpleAudioVolumeHandle(simple) });
            }
            return result;
        }
    }
}

public static class ForegroundWin {
    [DllImport("user32.dll")]
    public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")]
    public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
    public static int GetForegroundProcessId() {
        var hwnd = GetForegroundWindow();
        uint pid;
        GetWindowThreadProcessId(hwnd, out pid);
        return (int)pid;
    }
}
'@ -ErrorAction Stop

function Strip-Exe([string]$name) {
    if ($name -match '\.exe$') { return $name.Substring(0, $name.Length - 4) }
    return $name
}

function Find-Session([string]$mode, [string]$processName) {
    $sessions = [CoreAudio.AppAudio]::GetSessions()
    if ($mode -eq 'foreground') {
        $targetPid = [ForegroundWin]::GetForegroundProcessId()
    } else {
        $wantName = Strip-Exe($processName)
        $m = $sessions | Where-Object { $_.ProcessName -ieq $wantName } | Select-Object -First 1
        if ($null -eq $m) { return $null }
        return $m
    }
    return ($sessions | Where-Object { $_.ProcessId -eq $targetPid } | Select-Object -First 1)
}

function Handle-Command($cmd) {
    $id = $cmd.id
    try {
        switch ($cmd.op) {
            'list' {
                $names = @(Get-Process | Where-Object { $_.MainWindowTitle } | Select-Object -ExpandProperty ProcessName -Unique | Sort-Object)
                return @{ id = $id; ok = $true; processes = $names }
            }
            'get' {
                $s = Find-Session $cmd.mode $cmd.processName
                if ($null -eq $s) { return @{ id = $id; ok = $false; reason = 'no-session' } }
                return @{ id = $id; ok = $true; volume = [int][Math]::Round($s.Volume.GetVolume() * 100); muted = $s.Volume.GetMute(); process = $s.ProcessName }
            }
            'change' {
                $s = Find-Session $cmd.mode $cmd.processName
                if ($null -eq $s) { return @{ id = $id; ok = $false; reason = 'no-session' } }
                $cur = [int][Math]::Round($s.Volume.GetVolume() * 100)
                $new = [Math]::Max(0, [Math]::Min(100, $cur + [int]$cmd.delta))
                $s.Volume.SetVolume($new / 100.0)
                return @{ id = $id; ok = $true; volume = $new; muted = $s.Volume.GetMute(); process = $s.ProcessName }
            }
            'mute' {
                $s = Find-Session $cmd.mode $cmd.processName
                if ($null -eq $s) { return @{ id = $id; ok = $false; reason = 'no-session' } }
                $muted = $s.Volume.GetMute()
                $s.Volume.SetMute(-not $muted)
                return @{ id = $id; ok = $true; volume = [int][Math]::Round($s.Volume.GetVolume() * 100); muted = (-not $muted); process = $s.ProcessName }
            }
            default {
                return @{ id = $id; ok = $false; reason = 'unknown-op' }
            }
        }
    } catch {
        return @{ id = $id; ok = $false; reason = 'error'; message = $_.Exception.Message }
    }
}

# Signal readiness once the (slow, one-time) Add-Type compile above is done.
[Console]::Out.WriteLine('{"ready":true}')
[Console]::Out.Flush()

while ($true) {
    $line = [Console]::In.ReadLine()
    if ($null -eq $line) { break } # stdin closed -- host is shutting us down
    if ($line.Trim() -eq '') { continue }
    try {
        $cmd = $line | ConvertFrom-Json
    } catch {
        continue # malformed line, nothing sensible to reply with (no id)
    }
    $response = Handle-Command $cmd
    [Console]::Out.WriteLine(($response | ConvertTo-Json -Compress))
    [Console]::Out.Flush()
}
