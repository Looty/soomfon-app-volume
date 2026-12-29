//! Per-application volume. Behaviour follows the Node plugin next to this folder.
//! Everything here is pure; the Windows calls are in `win`.

pub mod draw;
pub mod win;

use deck_plugin_sdk::serde_json::{Value, json};
use deck_plugin_sdk::{Host, Settings, ToPlugin};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// The action that shows on a key what the knob in use is changing.
pub const DISPLAY: &str = "com.soomfonappvolume.display";
/// How long the turned knob has the display to itself.
pub const TURNED_FOR: Duration = Duration::from_millis(1500);
/// Time between animation frames while the key is lit.
const FRAME: Duration = Duration::from_millis(60);
const RED: [u8; 3] = [0xff, 0x3b, 0x30];
const BLUE: [u8; 3] = [0x2f, 0x80, 0xff];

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
    /// The app's media player says it is paused.
    fn paused(&mut self, app: &str) -> bool;
}

pub trait Deck {
    fn set_image(&self, context: &str, data_url: &str);
    fn set_title(&self, context: &str, title: &str);
    fn set_state(&self, context: &str, state: u32);
    fn to_inspector(&self, context: &str, action: &str, payload: Value);
    fn log(&self, message: &str);
}

impl Deck for Host {
    fn set_image(&self, context: &str, data_url: &str) {
        Host::set_image(self, context, data_url)
    }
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

/// The target's sessions and what they are at, from the one that is playing.
fn current(snapshot: &Snapshot, target: &Target) -> Option<(Vec<usize>, Reading)> {
    let found = select(snapshot, target);
    let &lead = found.iter().find(|&&i| snapshot.sessions[i].active).or(found.first())?;
    let reading = Reading {
        volume: (snapshot.sessions[lead].volume * 100.0).round() as i32,
        muted: found.iter().all(|&i| snapshot.sessions[i].muted),
    };
    Some((found, reading))
}

/// The colour picked in the knob's settings (`#rrggbb`).
pub fn picked_color(settings: &Settings) -> Option<[u8; 3]> {
    let hex = settings.get("color").and_then(Value::as_str)?.strip_prefix('#')?;
    let valid = hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit());
    let [_, r, g, b] = u32::from_str_radix(hex, 16).ok().filter(|_| valid)?.to_be_bytes();
    Some([r, g, b])
}

/// Without a picked one: red for YouTube players, blue for every other app.
pub fn app_color(name: &str) -> [u8; 3] {
    let name = name.to_lowercase();
    if name.contains("ytm") || name.contains("youtube") { RED } else { BLUE }
}

/// One knob on the display.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub name: String,
    pub color: [u8; 3],
    /// `None`: no audio session.
    pub reading: Option<Reading>,
    pub paused: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum View {
    /// Nothing in use: a black key.
    Idle,
    /// The one just used.
    Turned(Bar, Wave),
}

/// The liquid at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wave {
    /// Surface height in percent, catching up with the volume.
    pub level: f32,
    /// Seconds since the key lit up.
    pub time: f32,
    /// Wave height in pixels: it sloshes after a turn and calms down.
    pub height: f32,
}

/// `Ok(None)`: the target has no audio session. Several sessions move together.
pub fn apply(audio: &mut impl Audio, target: &Target, op: Op) -> Result<Option<Reading>, String> {
    let snapshot = audio.snapshot()?;
    let Some((found, mut reading)) = current(&snapshot, target) else {
        return Ok(None);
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

/// How a display key draws.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Design {
    /// The key fills with waves up to the volume.
    #[default]
    Liquid,
    /// A big number in a frame that runs round as far as the volume.
    Frame,
}

impl Design {
    pub fn from_settings(settings: &Settings) -> Self {
        match settings.get("design").and_then(Value::as_str) {
            Some("frame") => Self::Frame,
            _ => Self::Liquid,
        }
    }
}

impl View {
    /// What `design` can tell apart, so that nothing is redrawn for nothing.
    fn for_design(&self, design: Design) -> Self {
        match (self, design) {
            (View::Turned(bar, wave), Design::Frame) => {
                let level = (wave.level * 2.0).round() / 2.0;
                View::Turned(bar.clone(), Wave { level, time: 0.0, height: 0.0 })
            }
            _ => self.clone(),
        }
    }
}

#[derive(Default)]
struct Display {
    design: Design,
    shown: Option<View>,
}

struct Knob {
    target: Target,
    color: Option<[u8; 3]>,
}

#[derive(Default)]
pub struct Plugin {
    knobs: HashMap<String, Knob>,
    /// Display keys.
    displays: HashMap<String, Display>,
    turned: Option<(String, Instant)>,
    /// While lit: when it lit up, and the knob and height of the liquid drawn last.
    liquid: Option<(Instant, String, f32)>,
}

impl Plugin {
    pub fn handle(&mut self, event: ToPlugin, deck: &impl Deck, audio: &mut impl Audio) {
        match event {
            ToPlugin::WillAppear { action, context, payload, .. }
            | ToPlugin::DidReceiveSettings { action, context, payload, .. }
                if action == DISPLAY =>
            {
                let design = Design::from_settings(&payload.settings);
                self.displays.insert(context, Display { design, shown: None });
            }
            // Pressing a display does nothing.
            ToPlugin::DialDown { context, .. } | ToPlugin::KeyDown { context, .. }
                if self.displays.contains_key(&context) => {}
            ToPlugin::DialRotate { context, .. } if self.displays.contains_key(&context) => {}
            ToPlugin::WillAppear { context, payload, .. } | ToPlugin::DidReceiveSettings { context, payload, .. } => {
                let knob = Knob {
                    target: target(&payload.settings),
                    color: picked_color(&payload.settings),
                };
                self.knobs.insert(context.clone(), knob);
                self.run(&context, Op::Get, deck, audio);
            }
            ToPlugin::WillDisappear { context, .. } => {
                self.knobs.remove(&context);
                self.displays.remove(&context);
            }
            ToPlugin::DialRotate { context, payload, .. } => {
                let step = self.target(&context).step;
                if payload.ticks != 0 {
                    self.turned = Some((context.clone(), Instant::now()));
                    self.run(&context, Op::Change(step.saturating_mul(payload.ticks)), deck, audio);
                }
            }
            ToPlugin::DialDown { context, .. } | ToPlugin::KeyDown { context, .. } => {
                self.turned = Some((context.clone(), Instant::now()));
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
        self.knobs.get(context).map(|k| k.target.clone()).unwrap_or_else(|| target(&Settings::new()))
    }

    /// How long until the next frame; `None` while the display is dark.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        let (_, at) = self.turned.as_ref().filter(|_| !self.displays.is_empty())?;
        Some(TURNED_FOR.saturating_sub(now.duration_since(*at)).min(FRAME))
    }

    fn view(&mut self, audio: &mut impl Audio, now: Instant) -> View {
        self.turned = self.turned.take().filter(|(_, at)| now.duration_since(*at) < TURNED_FOR);
        let used = self.turned.as_ref().and_then(|(context, at)| Some((context, *at, self.knobs.get(context)?)));
        let Some((context, at, knob)) = used else {
            self.liquid = None;
            return View::Idle;
        };
        // Without an output device the knob reads as having no session.
        let snapshot = audio.snapshot().unwrap_or_default();
        let name = match (&knob.target.name, &snapshot.foreground) {
            (Some(name), _) => name.clone(),
            (None, Some((_, name))) => name.clone(),
            (None, None) => String::new(),
        };
        let reading = current(&snapshot, &knob.target).map(|(_, r)| r);
        let volume = reading.map_or(0.0, |r| r.volume as f32);
        // The same knob carries on from where it was; anything else starts at its volume.
        let (lit, level) = match &self.liquid {
            Some((lit, same, level)) if same == context => (*lit, level + (volume - level) * 0.35),
            Some((lit, ..)) => (*lit, volume),
            None => (now, volume * 0.6),
        };
        self.liquid = Some((lit, context.clone(), level));
        let paused = audio.paused(&name);
        // Muted or paused, the surface lies still.
        let still = paused || reading.is_some_and(|r| r.muted);
        let slosh = 1.0 - (now.saturating_duration_since(at).as_secs_f32() / 0.8).min(1.0);
        let wave = Wave {
            level,
            time: now.saturating_duration_since(lit).as_secs_f32(),
            height: if still { 0.0 } else { 3.0 + 6.0 * slosh },
        };
        let color = knob.color.unwrap_or_else(|| app_color(&name));
        View::Turned(Bar { color, reading, name, paused }, wave)
    }

    /// Redraws the displays that are out of date. True if anything was drawn.
    pub fn show(
        &mut self,
        deck: &impl Deck,
        audio: &mut impl Audio,
        now: Instant,
        render: impl Fn(&View, Design) -> Result<String, String>,
    ) -> bool {
        if self.displays.is_empty() {
            return false;
        }
        let view = self.view(audio, now);
        let mut drawn = false;
        for (context, display) in &mut self.displays {
            let own = view.for_design(display.design);
            if display.shown.as_ref() == Some(&own) {
                continue;
            }
            match render(&own, display.design) {
                Ok(image) => {
                    deck.set_image(context, &image);
                    display.shown = Some(own);
                    drawn = true;
                }
                Err(e) => deck.log(&format!("render: {e}")),
            }
        }
        drawn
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
    loop {
        let first = match plugin.wait(Instant::now()) {
            Some(wait) => match events.recv_timeout(wait) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match events.recv() {
                Ok(event) => Some(event),
                Err(_) => return,
            },
        };
        let queued: Vec<ToPlugin> = first.into_iter().chain(events.try_iter()).collect();
        for event in coalesce(queued) {
            plugin.handle(event, &deck, &mut audio);
        }
        let now = Instant::now();
        // Nothing to draw until the next turn: give the drawing memory back.
        if plugin.show(&deck, &mut audio, now, draw::data_url) && plugin.turned.is_none() {
            deck_plugin_sdk::render::release();
        }
    }
}

#[cfg(test)]
mod tests;
