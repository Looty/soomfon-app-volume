# soomfon-app-volume in Rust

The app volume plugin as one small program that talks to Windows Core Audio directly: no Node and no PowerShell. It behaves like the original in the folder above, and uses the same settings and the same plugin id, so install only one of the two in the same app.

## Volume Display
An extra action the original doesn't have. Put it on an LCD key: it stays black, and for a moment after you turn or press an App Volume knob it shows the app that knob controls and its volume. The key's settings offer two designs: liquid waves, or a giant number in a frame. The colour is red for YouTube players and blue for other apps, unless you pick one in the knob's settings.

## Build and install
Needs Rust on Windows and the `soomfon-rust` repository in a folder next to this one.

```powershell
.\build.ps1
deckd.exe --install-plugins (Resolve-Path .\com.soomfonappvolume.sdPlugin)
```

`deckd.exe` is the `soomfon-rust` app. The folder uses the vendor's plugin format, but it has not been tried in the vendor app yet.

## Test
`cargo test`. The tests in `tests/live.rs` use the real audio system.
