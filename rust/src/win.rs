//! Core Audio and process lookups.

use crate::{Audio, Session, Snapshot, strip_exe};
use std::collections::HashMap;
use std::sync::mpsc::channel;
use std::time::Duration;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as MediaManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HWND, LPARAM};
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, AudioSessionStateExpired, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetForegroundWindow, GetWindow, GetWindowTextLengthW, GetWindowThreadProcessId,
    IsWindowVisible,
};
use windows::core::{BOOL, Interface, Result};

/// Some players never answer.
const MEDIA_TIMEOUT: Duration = Duration::from_secs(1);

fn media_manager() -> Option<MediaManager> {
    let (done, result) = channel();
    MediaManager::RequestAsync().ok()?.when(move |r| drop(done.send(r))).ok()?;
    result.recv_timeout(MEDIA_TIMEOUT).ok()?.ok()
}

fn is_paused(manager: &MediaManager, app: &str) -> Option<bool> {
    let session = manager.GetSessions().ok()?.into_iter().find(|s| {
        s.SourceAppUserModelId().is_ok_and(|id| crate::same(strip_exe(&id.to_string_lossy()), app))
    })?;
    Some(session.GetPlaybackInfo().ok()?.PlaybackStatus().ok()? == PlaybackStatus::Paused)
}

pub struct CoreAudio {
    /// The media sessions, asked for the first time they are needed.
    media: Option<MediaManager>,
    devices: IMMDeviceEnumerator,
    /// Volume controls of the last snapshot, same order.
    volumes: Vec<ISimpleAudioVolume>,
}

impl CoreAudio {
    /// Initialises COM on the calling thread; use the value on that thread only.
    pub fn new() -> Result<CoreAudio> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            Ok(CoreAudio { media: None, devices: CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?, volumes: Vec::new() })
        }
    }

    /// Asked fresh every time, so new apps and a new default device are picked up.
    fn sessions(&mut self, processes: &Processes) -> Result<Vec<Session>> {
        self.volumes.clear();
        let mut out = Vec::new();
        unsafe {
            let device = self.devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let list = manager.GetSessionEnumerator()?;
            for i in 0..list.GetCount()? {
                // A session can vanish while we walk the list: skip it.
                let Ok(control) = list.GetSession(i).and_then(|c| c.cast::<IAudioSessionControl2>()) else { continue };
                let (Ok(pid), Ok(state)) = (control.GetProcessId(), control.GetState()) else { continue };
                if pid == 0 || state == AudioSessionStateExpired {
                    continue;
                }
                let Ok(volume) = control.cast::<ISimpleAudioVolume>() else { continue };
                let (Ok(level), Ok(muted)) = (volume.GetMasterVolume(), volume.GetMute()) else { continue };
                out.push(Session {
                    pid,
                    name: processes.name(pid),
                    ancestors: processes.ancestors(pid),
                    volume: level,
                    muted: muted.as_bool(),
                    active: state == AudioSessionStateActive,
                });
                self.volumes.push(volume);
            }
        }
        Ok(out)
    }

    fn volume(&self, index: usize) -> std::result::Result<&ISimpleAudioVolume, String> {
        self.volumes.get(index).ok_or_else(|| "stale session".into())
    }
}

impl Audio for CoreAudio {
    fn snapshot(&mut self) -> std::result::Result<Snapshot, String> {
        let processes = Processes::read().map_err(|e| e.to_string())?;
        let sessions = self.sessions(&processes).map_err(|e| e.to_string())?;
        let pid = window_pid(unsafe { GetForegroundWindow() });
        let foreground = (pid != 0).then(|| (pid, processes.name(pid)));
        Ok(Snapshot { sessions, foreground })
    }

    fn set_volume(&mut self, index: usize, level: f32) -> std::result::Result<(), String> {
        unsafe { self.volume(index)?.SetMasterVolume(level, std::ptr::null()) }.map_err(|e| e.to_string())
    }

    fn set_mute(&mut self, index: usize, muted: bool) -> std::result::Result<(), String> {
        unsafe { self.volume(index)?.SetMute(muted, std::ptr::null()) }.map_err(|e| e.to_string())
    }

    fn paused(&mut self, app: &str) -> bool {
        if self.media.is_none() {
            self.media = media_manager();
        }
        let answer = self.media.as_ref().map(|m| is_paused(m, app));
        // No session for the app is an ordinary answer; keep the manager either way unless it broke.
        if self.media.as_ref().is_some_and(|m| m.GetSessions().is_err()) {
            self.media = None;
        }
        answer.flatten().unwrap_or(false)
    }

    fn window_processes(&mut self) -> Vec<String> {
        // As `Get-Process` sees it: a process's main window is its first visible unowned one,
        // and only that one's title counts (explorer's is the untitled taskbar).
        unsafe extern "system" fn collect(window: HWND, pids: LPARAM) -> BOOL {
            // SAFETY: `pids` is the map below, alive for the whole enumeration.
            let pids = unsafe { &mut *(pids.0 as *mut HashMap<u32, bool>) };
            unsafe {
                if IsWindowVisible(window).as_bool() && GetWindow(window, GW_OWNER).is_err() {
                    pids.entry(window_pid(window)).or_insert_with(|| GetWindowTextLengthW(window) > 0);
                }
            }
            true.into()
        }
        let mut pids: HashMap<u32, bool> = HashMap::new();
        let (Ok(()), Ok(processes)) =
            (unsafe { EnumWindows(Some(collect), LPARAM(&mut pids as *mut _ as isize)) }, Processes::read())
        else {
            return Vec::new();
        };
        let titled = pids.into_iter().filter(|&(_, titled)| titled);
        let mut names: Vec<String> = titled.map(|(p, _)| processes.name(p)).filter(|n| !n.is_empty()).collect();
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        names
    }
}

fn window_pid(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

/// Pid to (parent pid, name without `.exe`).
struct Processes(HashMap<u32, (u32, String)>);

impl Processes {
    fn read() -> Result<Processes> {
        let mut map = HashMap::new();
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
            let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut next = Process32FirstW(snapshot, &mut entry);
            while next.is_ok() {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let exe = String::from_utf16_lossy(&entry.szExeFile[..len]);
                map.insert(entry.th32ProcessID, (entry.th32ParentProcessID, strip_exe(&exe).to_string()));
                next = Process32NextW(snapshot, &mut entry);
            }
            let _ = CloseHandle(snapshot);
        }
        Ok(Processes(map))
    }

    fn name(&self, pid: u32) -> String {
        self.0.get(&pid).map(|p| p.1.clone()).unwrap_or_default()
    }

    fn ancestors(&self, pid: u32) -> Vec<(u32, String)> {
        let mut out = Vec::new();
        let mut child = pid;
        while let Some(&(parent, _)) = self.0.get(&child) {
            let Some((_, name)) = self.0.get(&parent) else { break };
            // Windows reuses pids: a "parent" younger than its child is a stranger.
            if parent == 0 || out.len() >= 16 || matches!((created(parent), created(child)), (Some(p), Some(c)) if p > c) {
                break;
            }
            out.push((parent, name.clone()));
            child = parent;
        }
        out
    }
}

fn created(pid: u32) -> Option<u64> {
    let (mut start, mut exit, mut kernel, mut user) = Default::default();
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let result = GetProcessTimes(process, &mut start, &mut exit, &mut kernel, &mut user);
        let _ = CloseHandle(process);
        result.ok()?;
    }
    let FILETIME { dwLowDateTime, dwHighDateTime } = start;
    Some(u64::from(dwHighDateTime) << 32 | u64::from(dwLowDateTime))
}
