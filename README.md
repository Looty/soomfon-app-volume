# soomfon-app-volume

A StreamDock plugin that controls a specific application's Windows volume from
the knob (or a regular key) of a
[Soomfon Stream Controller](https://soomfon.com/products/soomfon-stream-controller-se-with-6-macro-keys-dashboard-customizable-lcd-buttons-white)
(or any device running Soomfon/HotSpot/Mirabox "Stream Controller" software —
they're the same plugin ecosystem under the hood).

Rotate the knob to change volume, click it to mute/unmute — for either the
**foreground (active) app**, or a specific app **by process name** (e.g.
"YouTube Music.exe"), picked from a live dropdown of currently-running apps.

It uses Windows Core Audio (WASAPI per-app session volume) directly, the same
mechanism the Windows volume mixer and tools like Sound Deck use — **not**
simulated keystrokes/media-key hotkeys. That matters if you also use the knob
for game/app audio: keystroke-based global hotkeys can get eaten by
fullscreen-exclusive games or anti-cheat before the target app ever sees them;
a Core Audio call doesn't touch the keyboard at all, so it keeps working
regardless of what has input focus.

## How it works

Stream Controller / StreamDock plugins are `.sdPlugin` folders dropped into
the app's `plugins` directory, using a protocol very close to Elgato's Stream
Deck SDK (down to most of the exact event names — with a couple of
StreamDock-specific differences confirmed against real installed plugins,
notably `"Controllers": ["Knob"]` where Elgato's SDK uses `"Encoder"`).

- `plugin/index.js` — the plugin backend (Node.js, launched by the app's
  bundled runtime). Handles `dialRotate` (change volume by a configurable
  step), `dialDown`/`keyDown` (toggle mute), and `sendToPlugin` (serves the
  Property Inspector's live process-name dropdown).
- `plugin/volume-server.ps1` + `plugin/volumeServer.js` — a **persistent**
  PowerShell process (spawned once, kept warm for the plugin's lifetime, one
  shared instance across every action instance) that does the actual Core
  Audio work via inline C# COM interop (`IAudioSessionManager2` /
  `IAudioSessionEnumerator` / `ISimpleAudioVolume`), talking to Node over a
  newline-delimited JSON protocol on stdin/stdout. This exists because
  spawning a fresh `powershell.exe` and recompiling that C# on every single
  knob tick costs ~480ms (mostly the one-time `Add-Type` compile) — a
  persistent process collapses steady-state calls to well under 100ms, which
  is what makes turning the knob feel live instead of laggy. If that process
  crashes, `volumeServer.js` detects it and respawns it automatically.
- `propertyInspector/` — the settings UI: **Process** (Foreground (Active) /
  By Name, the latter backed by a dropdown populated live from the backend,
  with an "Other..." fallback for an app that isn't running yet) and **Step**
  (how much volume changes per knob detent, 1-100).

Everything is per-action-instance (`context`), not shared global state, so
you can drop the same action onto multiple knob/key slots with different
settings — e.g. one configured for a specific app, another for whatever's in
the foreground — without them interfering with each other.

## Install

### 1. Get the plugin onto the device

1. Clone this repo (or download it).
2. Copy the `com.soomfonappvolume.sdPlugin` folder into your Stream
   Controller plugins directory:
   `%APPDATA%\HotSpot\StreamDock\plugins\`
3. Install its one dependency:
   ```
   cd com.soomfonappvolume.sdPlugin\plugin
   npm install
   ```
4. Restart Stream Controller.
5. Find **"App Volume"** in the action list under the **App Volume**
   category, and drag it onto a knob slot (or a regular key).

### 2. Configure it

- **Process**: "Foreground (Active)" to always target whatever window has
  focus, or "By Name" to pin it to one app — pick it from the dropdown (only
  shows apps with a visible window that are running right now), or choose
  "Other..." to type an exact `.exe` name for an app that isn't open yet
  (it'll start matching automatically once it's running — the dropdown is
  just a convenience for picking a name at configuration time; what's
  actually stored and matched is always just that name string, never a
  process ID).
- **Step**: how much volume changes per knob detent (1-100).
- Click/press toggles mute for the configured target.

## Requirements

- Windows (uses PowerShell + Core Audio COM interop)
- Stream Controller / StreamDock software with Node.js plugin support
  (bundles its own Node 20 runtime — no separate Node install needed for the
  app itself, but `npm install` at setup time needs Node/npm on your PATH)
- A target app has to have an active/recent Core Audio session for volume
  control to find it — like the Windows volume mixer, an app that has never
  played any sound since launch won't show up yet.

## Known trade-offs

- The persistent PowerShell process (`volume-server.ps1`) stays resident for
  as long as the plugin runs (a `powershell.exe` host, roughly 30-60MB) —
  in exchange for the knob feeling responsive instead of laggy.
- If that process crashes repeatedly (more than 5 times in 10 seconds), the
  plugin gives up auto-respawning it and logs why, rather than crash-looping
  silently forever. Restarting Stream Controller resets that counter.
- If something looks wrong, check
  `com.soomfonappvolume.sdPlugin\plugin\log.txt` (created next to the plugin
  on first use) — it logs every event received, every Core Audio call made,
  and how long each one took.

## License

MIT — see [LICENSE](LICENSE).
