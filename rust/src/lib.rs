//! Per-application volume. Behaviour follows the Node plugin next to this folder.
//! Everything here is pure; the Windows calls are in `win`.

pub mod win;

use deck_plugin_sdk::serde_json::{Value, json};
use deck_plugin_sdk::{Host, Settings, ToPlugin};
use std::collections::HashMap;
use std::sync::mpsc::Receiver;

/// One audio session on the default output device.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub pid: u32,
    /// Executable name without `.exe`.
    pub name: String,
    /// Parent, grandparent... of the owning process.
    pub ancestors: Vec<(u32, String)>,
    /// 0.0 to 1.0.
    pub volume: f32,
    pub muted: bool,
    /// Playing right now.
    pub active: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub sessions: Vec<Session>,
    /// Pid and name of the focused window's process.
    pub foreground: Option<(u32, String)>,
}

pub trait Audio {
    fn snapshot(&mut self) -> Result<Snapshot, String>;
    /// `index` refers to the sessions of the last snapshot.
    fn set_volume(&mut self, index: usize, level: f32) -> Result<(), String>;
    fn set_mute(&mut self, index: usize, muted: bool) -> Result<(), String>;
    /// Names of the processes that have a window, for the inspector.
    fn window_processes(&mut self) -> Vec<String>;
}

pub trait Deck {
    fn set_title(&self, context: &str, title: &str);
    fn set_state(&self, context: &str, state: u32);
    fn to_inspector(&self, context: &str, action: &str, payload: Value);
    fn log(&self, message: &str);
}

impl Deck for Host {
    fn set_title(&self, context: &str, title: &str) {
        Host::set_title(self, context, title)
    }
    fn set_state(&self, context: &str, state: u32) {
        Host::set_state(self, context, state)
    }
    fn to_inspector(&self, context: &str, action: &str, payload: Value) {
        self.send_to_property_inspector(context, action, payload)
    }
    fn log(&self, message: &str) {
        deck_plugin_sdk::log(message)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// `None`: the foreground app.
    pub name: Option<String>,
    pub step: i32,
}

pub fn target(settings: &Settings) -> Target {
    let text = |key: &str| settings.get(key).and_then(Value::as_str).unwrap_or("");
    let step = settings
        .get("step")
        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())))
        .filter(|s| *s != 0.0)
        .map_or(5, |s| (s.round() as i32).clamp(1, 100));
    let name = (text("processMode") == "byname").then(|| strip_exe(text("processName")).to_string());
    Target { name, step }
}

pub fn strip_exe(name: &str) -> &str {
    match name.len().checked_sub(4) {
        Some(i) if name.is_char_boundary(i) && name[i..].eq_ignore_ascii_case(".exe") => &name[..i],
        _ => name,
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Everything launched from the desktop descends from explorer, so the walk stops there.
fn helpers_of(session: &Session) -> impl Iterator<Item = &(u32, String)> {
    session.ancestors.iter().take_while(|(_, name)| !same(name, "explorer"))
}

/// The sessions that belong to the target: its own processes, or if it has none,
/// the ones of processes it started (WebView2, game launched by a wrapper...).
pub fn select(snapshot: &Snapshot, target: &Target) -> Vec<usize> {
    let pick = |f: &dyn Fn(&Session) -> bool| -> Vec<usize> {
        snapshot.sessions.iter().enumerate().filter(|(_, s)| f(s)).map(|(i, _)| i).collect()
    };
    let (direct, helpers) = match &target.name {
        Some(want) if want.is_empty() => return Vec::new(),
        Some(want) => (
            pick(&|s| same(&s.name, want)),
            pick(&|s| helpers_of(s).any(|(_, n)| same(n, want))),
        ),
        None => {
            let Some((pid, name)) = &snapshot.foreground else { return Vec::new() };
            (
                pick(&|s| s.pid == *pid || (!name.is_empty() && same(&s.name, name))),
                pick(&|s| helpers_of(s).any(|(p, _)| p == pid)),
            )
        }
    };
    if direct.is_empty() { helpers } else { direct }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Get,
    /// Volume points, signed.
    Change(i32),
    ToggleMute,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub volume: i32,
    pub muted: bool,
}

/// `Ok(None)`: the target has no audio session. Several sessions move together,
/// starting from the one that is playing.
pub fn apply(audio: &mut impl Audio, target: &Target, op: Op) -> Result<Option<Reading>, String> {
    let snapshot = audio.snapshot()?;
    let found = select(&snapshot, target);
    let Some(&lead) = found.iter().find(|&&i| snapshot.sessions[i].active).or(found.first()) else {
        return Ok(None);
    };
    let mut reading = Reading {
        volume: (snapshot.sessions[lead].volume * 100.0).round() as i32,
        muted: found.iter().all(|&i| snapshot.sessions[i].muted),
    };
    match op {
        Op::Get => {}
        Op::Change(delta) => {
            reading.volume = reading.volume.saturating_add(delta).clamp(0, 100);
            each(&found, |i| audio.set_volume(i, reading.volume as f32 / 100.0))?;
        }
        Op::ToggleMute => {
            reading.muted = !reading.muted;
            each(&found, |i| audio.set_mute(i, reading.muted))?;
        }
    }
    Ok(Some(reading))
}

/// A session can die between the snapshot and the write: the others still get it, and only
/// all of them failing is an error.
fn each(found: &[usize], mut write: impl FnMut(usize) -> Result<(), String>) -> Result<(), String> {
    let mut failure = None;
    let mut done = false;
    for &i in found {
        match write(i) {
            Ok(()) => done = true,
            Err(e) => failure = Some(e),
        }
    }
    match failure {
        Some(e) if !done => Err(e),
        _ => Ok(()),
    }
}

/// Merges turns that queued up in the same direction, so a fast spin costs one call.
pub fn coalesce(events: Vec<ToPlugin>) -> Vec<ToPlugin> {
    let mut out: Vec<ToPlugin> = Vec::with_capacity(events.len());
    for event in events {
        if let (
            Some(ToPlugin::DialRotate { context: a, payload: sum, .. }),
            ToPlugin::DialRotate { context: b, payload, .. },
        ) = (out.last_mut(), &event)
            && a == b
            && sum.ticks.signum() == payload.ticks.signum()
        {
            sum.ticks = sum.ticks.saturating_add(payload.ticks);
            continue;
        }
        out.push(event);
    }
    out
}

#[derive(Default)]
pub struct Plugin {
    targets: HashMap<String, Target>,
}

impl Plugin {
    pub fn handle(&mut self, event: ToPlugin, deck: &impl Deck, audio: &mut impl Audio) {
        match event {
            ToPlugin::WillAppear { context, payload, .. } | ToPlugin::DidReceiveSettings { context, payload, .. } => {
                self.targets.insert(context.clone(), target(&payload.settings));
                self.run(&context, Op::Get, deck, audio);
            }
            ToPlugin::WillDisappear { context, .. } => {
                self.targets.remove(&context);
            }
            ToPlugin::DialRotate { context, payload, .. } => {
                let step = self.target(&context).step;
                if payload.ticks != 0 {
                    self.run(&context, Op::Change(step.saturating_mul(payload.ticks)), deck, audio);
                }
            }
            ToPlugin::DialDown { context, .. } | ToPlugin::KeyDown { context, .. } => {
                self.run(&context, Op::ToggleMute, deck, audio);
            }
            ToPlugin::SendToPlugin { context, action, payload }
                if payload.get("event").and_then(Value::as_str) == Some("requestProcessList") =>
            {
                let processes = audio.window_processes();
                deck.to_inspector(&context, &action, json!({ "event": "processList", "processes": processes }));
            }
            _ => {}
        }
    }

    fn target(&self, context: &str) -> Target {
        self.targets.get(context).cloned().unwrap_or_else(|| target(&Settings::new()))
    }

    fn run(&self, context: &str, op: Op, deck: &impl Deck, audio: &mut impl Audio) {
        match apply(audio, &self.target(context), op) {
            Ok(Some(r)) => {
                deck.set_title(context, &r.volume.to_string());
                deck.set_state(context, r.muted.into());
            }
            Ok(None) => deck.set_title(context, "--"),
            Err(e) => {
                deck.set_title(context, "--");
                deck.log(&format!("{op:?} failed: {e}"));
            }
        }
    }
}

/// Runs until the host goes away.
pub fn run(events: Receiver<ToPlugin>, deck: impl Deck, mut audio: impl Audio) {
    let mut plugin = Plugin::default();
    while let Ok(first) = events.recv() {
        let mut queued = vec![first];
        queued.extend(events.try_iter());
        for event in coalesce(queued) {
            plugin.handle(event, &deck, &mut audio);
        }
    }
}

#[cfg(test)]
mod tests;
