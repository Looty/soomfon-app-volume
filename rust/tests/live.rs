//! Real Core Audio. Lists sessions read-only, and writes only to this process's own
//! silent session: `cargo test --test live -- --ignored --nocapture`.

use soomfon_app_volume::win::CoreAudio;
use soomfon_app_volume::{Audio, Op, Reading, Target, apply, select};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};

#[test]
#[ignore = "needs an audio device"]
fn own_silent_session() {
    let mut audio = CoreAudio::new().unwrap();
    for s in audio.snapshot().unwrap().sessions {
        println!("{:>6} {:<24} {:>3}% muted={} active={} parents={:?}", s.pid, s.name, (s.volume * 100.0).round(), s.muted, s.active, s.ancestors);
    }
    println!("windows: {:?}", audio.window_processes());
    println!("ytm-rs paused: {}", audio.paused("ytm-rs"));

    let exe = std::env::current_exe().unwrap();
    let me = Target { name: Some(exe.file_stem().unwrap().to_string_lossy().into_owned()), step: 1 };
    assert_eq!(apply(&mut audio, &me, Op::Get).unwrap(), None, "no session before playing");

    // SAFETY: plain WASAPI shared-mode stream, buffer flagged silent.
    let client: IAudioClient = unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
        let client: IAudioClient = devices.GetDefaultAudioEndpoint(eRender, eMultimedia).unwrap().Activate(CLSCTX_ALL, None).unwrap();
        let format = client.GetMixFormat().unwrap();
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 10_000_000, 0, format, None).unwrap();
        CoTaskMemFree(Some(format as *const _));
        let render: IAudioRenderClient = client.GetService().unwrap();
        let frames = client.GetBufferSize().unwrap();
        render.GetBuffer(frames).unwrap();
        render.ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32).unwrap();
        client.Start().unwrap();
        client
    };

    // Picked up without restarting anything.
    let before = apply(&mut audio, &me, Op::Get).unwrap().expect("own session");
    let others = others(&mut audio, &me);
    let lower = apply(&mut audio, &me, Op::Change(-30)).unwrap().unwrap();
    assert_eq!(lower.volume, (before.volume - 30).max(0));
    assert_eq!(apply(&mut audio, &me, Op::Get).unwrap(), Some(lower));
    let muted = apply(&mut audio, &me, Op::ToggleMute).unwrap().unwrap();
    assert_eq!(muted, Reading { muted: !before.muted, ..lower });
    assert_eq!(apply(&mut audio, &me, Op::Get).unwrap(), Some(muted));

    let started = std::time::Instant::now();
    for _ in 0..20 {
        apply(&mut audio, &me, Op::Change(1)).unwrap();
    }
    println!("one change: {:?}", started.elapsed() / 20);

    // Windows remembers per-app volume, so put it back.
    apply(&mut audio, &me, Op::Change(-100)).unwrap();
    apply(&mut audio, &me, Op::Change(before.volume)).unwrap();
    apply(&mut audio, &me, Op::ToggleMute).unwrap();
    assert_eq!(apply(&mut audio, &me, Op::Get).unwrap(), Some(before));
    assert_eq!(self::others(&mut audio, &me), others, "nobody else was touched");
    unsafe { client.Stop().unwrap() };
}

fn others(audio: &mut CoreAudio, me: &Target) -> Vec<(u32, u32, bool)> {
    let snapshot = audio.snapshot().unwrap();
    let mine = select(&snapshot, me);
    snapshot.sessions.iter().enumerate().filter(|(i, _)| !mine.contains(i)).map(|(_, s)| (s.pid, s.volume.to_bits(), s.muted)).collect()
}
