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
}

#[derive(Default)]
struct FakeDeck(RefCell<Vec<String>>);

impl Deck for FakeDeck {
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

/// The Node plugin shows `--` for an error answer, not only for a missing session.
#[test]
fn an_error_shows_dashes() {
    let (deck, mut audio, mut plugin) = (FakeDeck::default(), FakeAudio { no_device: true, ..Default::default() }, Plugin::default());
    plugin.handle(rotate("c", 1), &deck, &mut audio);
    assert_eq!(deck.0.borrow()[0], "c title --");
    assert!(deck.0.borrow()[1].starts_with("log "));
}
