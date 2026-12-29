use super::*;
use deck_plugin_sdk::{ActionPayload, RotatePayload};
use std::cell::RefCell;

#[derive(Default)]
struct FakeAudio {
    snap: Snapshot,
    calls: usize,
    /// Sessions that vanished after the snapshot.
    dead: Vec<usize>,
    no_device: bool,
}

impl FakeAudio {
    fn alive(&self, i: usize) -> Result<(), String> {
        if self.dead.contains(&i) { Err("session gone".into()) } else { Ok(()) }
    }
}

impl Audio for FakeAudio {
    fn snapshot(&mut self) -> Result<Snapshot, String> {
        self.calls += 1;
        if self.no_device {
            return Err("no output device".into());
        }
        Ok(self.snap.clone())
    }
    fn set_volume(&mut self, i: usize, level: f32) -> Result<(), String> {
        self.alive(i)?;
        self.snap.sessions[i].volume = level;
        Ok(())
    }
    fn set_mute(&mut self, i: usize, muted: bool) -> Result<(), String> {
        self.alive(i)?;
        self.snap.sessions[i].muted = muted;
        Ok(())
    }
    fn window_processes(&mut self) -> Vec<String> {
        vec!["Discord".into()]
    }
    fn paused(&mut self, app: &str) -> bool {
        app == "paused-player"
    }
}

#[derive(Default)]
struct FakeDeck(RefCell<Vec<String>>);

impl Deck for FakeDeck {
    fn set_image(&self, c: &str, url: &str) {
        self.0.borrow_mut().push(format!("{c} image {url}"));
    }
    fn set_title(&self, c: &str, t: &str) {
        self.0.borrow_mut().push(format!("{c} title {t}"));
    }
    fn set_state(&self, c: &str, s: u32) {
        self.0.borrow_mut().push(format!("{c} state {s}"));
    }
    fn to_inspector(&self, c: &str, _: &str, p: Value) {
        self.0.borrow_mut().push(format!("{c} pi {p}"));
    }
    fn log(&self, m: &str) {
        self.0.borrow_mut().push(format!("log {m}"));
    }
}

fn session(pid: u32, name: &str, volume: f32) -> Session {
    Session { pid, name: name.into(), volume, ..Default::default() }
}

fn settings(v: Value) -> Settings {
    v.as_object().cloned().unwrap_or_default()
}

fn byname(name: &str) -> Target {
    Target { name: Some(name.into()), step: 1 }
}

const FOREGROUND: Target = Target { name: None, step: 1 };

#[test]
fn reads_settings() {
    let t = target(&settings(json!({"processMode": "byname", "processName": "ytm-rs.EXE", "step": 2})));
    assert_eq!(t, Target { name: Some("ytm-rs".into()), step: 2 });
    assert_eq!(target(&settings(json!({"step": "7", "processName": "x"}))), Target { name: None, step: 7 });
    assert_eq!(target(&Settings::new()).step, 5);
    assert_eq!(target(&settings(json!({"step": 0}))).step, 5);
}

#[test]
fn matches_by_name_and_helpers() {
    let mut web = session(3, "msedgewebview2", 0.5);
    web.ancestors = vec![(2, "msedgewebview2".into()), (1, "ytm-rs".into()), (9, "explorer".into())];
    let mut snap = Snapshot { sessions: vec![session(7, "Discord", 1.0), web, session(8, "discord", 1.0)], foreground: None };
    assert_eq!(select(&snap, &byname("DISCORD")), [0, 2]);
    assert_eq!(select(&snap, &byname("ytm-rs")), [1]);
    assert!(select(&snap, &byname("explorer")).is_empty());
    assert!(select(&snap, &byname("")).is_empty());
    assert!(select(&snap, &byname("spotify")).is_empty());
    // Its own session wins over a helper's.
    snap.sessions.push(session(1, "ytm-rs", 0.2));
    assert_eq!(select(&snap, &byname("ytm-rs")), [3]);
}

#[test]
fn matches_foreground() {
    let mut child = session(5, "game-bin", 0.5);
    child.ancestors = vec![(4, "game".into()), (9, "explorer".into())];
    let mut snap = Snapshot { sessions: vec![child, session(6, "chrome", 0.5)], foreground: Some((4, "game".into())) };
    assert_eq!(select(&snap, &FOREGROUND), [0]);
    snap.foreground = Some((60, "Chrome".into()));
    assert_eq!(select(&snap, &FOREGROUND), [1]);
    // The desktop in front controls nothing.
    snap.foreground = Some((9, "explorer".into()));
    assert!(select(&snap, &FOREGROUND).is_empty());
    snap.foreground = None;
    assert!(select(&snap, &FOREGROUND).is_empty());
}

#[test]
fn several_sessions_move_together() {
    let mut audio = FakeAudio::default();
    audio.snap.sessions = vec![session(1, "a", 0.2), Session { active: true, muted: true, ..session(2, "a", 0.99) }];
    let r = apply(&mut audio, &byname("a"), Op::Change(5)).unwrap().unwrap();
    assert_eq!(r, Reading { volume: 100, muted: false });
    assert!(audio.snap.sessions.iter().all(|s| s.volume == 1.0));
    assert!(apply(&mut audio, &byname("a"), Op::ToggleMute).unwrap().unwrap().muted);
    assert!(audio.snap.sessions.iter().all(|s| s.muted));
    assert!(!apply(&mut audio, &byname("a"), Op::ToggleMute).unwrap().unwrap().muted);
    assert_eq!(apply(&mut audio, &byname("a"), Op::Change(-200)).unwrap().unwrap().volume, 0);
}

fn rotate(context: &str, ticks: i32) -> ToPlugin {
    ToPlugin::DialRotate {
        action: "a".into(),
        context: context.into(),
        device: String::new(),
        payload: RotatePayload { ticks, ..Default::default() },
    }
}

#[test]
fn coalesces_without_losing_ticks() {
    let merged = coalesce(vec![rotate("a", 1), rotate("a", 1), rotate("a", 1), rotate("a", -1), rotate("b", -1)]);
    assert_eq!(merged, [rotate("a", 3), rotate("a", -1), rotate("b", -1)]);
}

#[test]
fn drives_the_key() {
    let (deck, mut audio, mut plugin) = (FakeDeck::default(), FakeAudio::default(), Plugin::default());
    let appear = ToPlugin::WillAppear {
        action: "a".into(),
        context: "c".into(),
        device: String::new(),
        payload: ActionPayload {
            settings: settings(json!({"processMode": "byname", "processName": "a.exe", "step": 2})),
            ..Default::default()
        },
    };
    plugin.handle(appear, &deck, &mut audio);
    assert_eq!(*deck.0.borrow(), ["c title --"]);
    // The app starts later.
    audio.snap.sessions = vec![session(1, "a", 0.5)];
    deck.0.borrow_mut().clear();
    plugin.handle(rotate("c", -3), &deck, &mut audio);
    assert_eq!(*deck.0.borrow(), ["c title 44", "c state 0"]);
    deck.0.borrow_mut().clear();
    let down = ToPlugin::DialDown { action: "a".into(), context: "c".into(), device: String::new(), payload: Default::default() };
    plugin.handle(down, &deck, &mut audio);
    assert_eq!(*deck.0.borrow(), ["c title 44", "c state 1"]);
    deck.0.borrow_mut().clear();
    let ask = ToPlugin::SendToPlugin { action: "a".into(), context: "c".into(), payload: json!({"event": "requestProcessList"}) };
    plugin.handle(ask, &deck, &mut audio);
    assert_eq!(*deck.0.borrow(), [r#"c pi {"event":"processList","processes":["Discord"]}"#]);
}

#[test]
fn a_session_that_dies_mid_call_does_not_stop_the_others() {
    let mut audio = FakeAudio { dead: vec![0], ..Default::default() };
    audio.snap.sessions = vec![session(1, "a", 0.5), session(2, "a", 0.5)];
    let r = apply(&mut audio, &byname("a"), Op::Change(10)).unwrap().unwrap();
    assert_eq!((r.volume, audio.snap.sessions[1].volume), (60, 0.6));
    assert!(apply(&mut audio, &byname("a"), Op::ToggleMute).unwrap().unwrap().muted);
    assert!(audio.snap.sessions[1].muted);
    // Nothing left that answers: that is a failure.
    audio.dead = vec![0, 1];
    assert!(apply(&mut audio, &byname("a"), Op::Change(1)).is_err());
    assert!(apply(&mut audio, &byname("a"), Op::ToggleMute).is_err());
}

fn appear(action: &str, context: &str, values: Value) -> ToPlugin {
    ToPlugin::WillAppear {
        action: action.into(),
        context: context.into(),
        device: String::new(),
        payload: ActionPayload { settings: settings(values), ..Default::default() },
    }
}

#[test]
fn knob_colours() {
    assert_eq!(app_color("ytm-rs"), RED);
    assert_eq!(app_color("YouTube Music"), RED);
    assert_eq!(app_color("Discord"), BLUE);
    assert_eq!(picked_color(&settings(json!({"color": "#00Ff80"}))), Some([0, 255, 128]));
    assert_eq!(picked_color(&settings(json!({"color": "#+1+1+1"}))), None);
    assert_eq!(picked_color(&Settings::new()), None);
}

#[test]
fn the_display_shows_only_the_knob_in_use() {
    let (deck, mut audio, mut plugin) = (FakeDeck::default(), FakeAudio::default(), Plugin::default());
    audio.snap.sessions = vec![session(1, "game", 0.8), session(2, "ytm-rs", 0.4)];
    audio.snap.foreground = Some((1, "game".into()));
    let render = |view: &View, _: Design| Ok(format!("{view:?}"));
    plugin.handle(appear(DISPLAY, "d", json!({})), &deck, &mut audio);
    plugin.handle(appear("v", "yt", json!({"processMode": "byname", "processName": "ytm-rs", "step": 2})), &deck, &mut audio);
    plugin.handle(appear("v", "front", json!({"step": 2})), &deck, &mut audio);
    let turned = |name: &str, color, volume| Bar { name: name.into(), color, reading: Some(Reading { volume, muted: false }), paused: false };
    let now = Instant::now();
    deck.0.borrow_mut().clear();
    assert!(plugin.show(&deck, &mut audio, now, render));
    assert_eq!(*deck.0.borrow(), [format!("d image {:?}", View::Idle)]);
    // Still dark: nothing is sent and there is nothing to wake up for.
    assert!(!plugin.show(&deck, &mut audio, now, render));
    assert_eq!(plugin.wait(now), None);

    for (knob, name, color, volume) in [("yt", "ytm-rs", RED, 42), ("front", "game", BLUE, 82)] {
        plugin.handle(rotate(knob, 1), &deck, &mut audio);
        let now = Instant::now();
        plugin.show(&deck, &mut audio, now, render);
        let lit = format!("d image Turned({:?}, ", turned(name, color, volume));
        assert!(deck.0.borrow().last().unwrap().starts_with(&lit));
        assert_eq!(plugin.wait(now), Some(FRAME));
        // It keeps moving.
        assert!(plugin.show(&deck, &mut audio, now + FRAME, render));
        plugin.show(&deck, &mut audio, now + TURNED_FOR, render);
        assert_eq!(deck.0.borrow().last().unwrap(), &format!("d image {:?}", View::Idle));
        assert_eq!(plugin.wait(now), None);
    }

    // The frame design has no waves: once the level has arrived, nothing is redrawn.
    let framed = ToPlugin::DidReceiveSettings {
        action: DISPLAY.into(),
        context: "d".into(),
        device: String::new(),
        payload: ActionPayload { settings: settings(json!({"design": "frame"})), ..Default::default() },
    };
    plugin.handle(framed, &deck, &mut audio);
    plugin.handle(rotate("yt", -1), &deck, &mut audio);
    let now = Instant::now();
    for frame in 0..15 {
        plugin.show(&deck, &mut audio, now + FRAME * frame, render);
    }
    assert!(!plugin.show(&deck, &mut audio, now + FRAME * 15, render));

    // Pressing the display mutes nothing.
    let press = ToPlugin::KeyDown { action: DISPLAY.into(), context: "d".into(), device: String::new(), payload: Default::default() };
    plugin.handle(press, &deck, &mut audio);
    assert!(audio.snap.sessions.iter().all(|s| !s.muted));
    plugin.handle(ToPlugin::WillDisappear { action: DISPLAY.into(), context: "d".into(), device: String::new(), payload: Default::default() }, &deck, &mut audio);
    assert_eq!(plugin.wait(now), None);
}

/// `cargo test sheet -- --ignored` writes the looks to `target/preview` to judge by eye.
#[test]
#[ignore = "writes pictures"]
fn sheet() {
    let bar = |name: &str, color, volume, muted| Bar { name: name.into(), color, reading: Some(Reading { volume, muted }), paused: false };
    let paused = Bar { paused: true, ..bar("ytm-rs", RED, 42, false) };
    let youtube = bar("ytm-rs", RED, 42, false);
    let game = bar("Battlefield6Launcher", BLUE, 100, false);
    let dir = std::path::Path::new("target/preview");
    std::fs::create_dir_all(dir).unwrap();
    for (file, view) in [
        ("muted", View::Turned(bar("ytm-rs", RED, 70, true), Wave { level: 70.0, time: 0.2, height: 0.0 })),
        ("paused", View::Turned(paused, Wave { level: 42.0, time: 0.0, height: 0.0 })),
        ("turned", View::Turned(youtube,Wave { level: 42.0, time: 0.2, height: 8.0 })),
        ("turned-blue", View::Turned(game, Wave { level: 100.0, time: 0.5, height: 4.0 })),
    ] {
        for (suffix, design) in [("", Design::Liquid), ("-frame", Design::Frame)] {
            let url = draw::data_url(&view, design).unwrap();
            std::fs::write(dir.join(format!("{file}{suffix}.txt")), url).unwrap();
        }
    }
}

/// The Node plugin shows `--` for an error answer, not only for a missing session.
#[test]
fn an_error_shows_dashes() {
    let (deck, mut audio, mut plugin) = (FakeDeck::default(), FakeAudio { no_device: true, ..Default::default() }, Plugin::default());
    plugin.handle(rotate("c", 1), &deck, &mut audio);
    assert_eq!(deck.0.borrow()[0], "c title --");
    assert!(deck.0.borrow()[1].starts_with("log "));
}
