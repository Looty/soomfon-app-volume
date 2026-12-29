//! The volume display key, in either design.

use crate::{Bar, Design, View, Wave};
use deck_plugin_sdk::render::{Canvas, Color, KEY_SIZE, Path, Rect, Seg, TextStyle};
use std::f32::consts::TAU;

const MUTED: [u8; 3] = [90, 90, 90];
const TRACK: Color = Color::rgb(48, 48, 48);
const SHADOW: Color = Color::rgba(0, 0, 0, 150);

/// One layer: a sine surface at `top`, filled to the bottom. `speed` in waves per second.
fn layer(canvas: &mut Canvas, top: f32, height: f32, length: f32, shift: f32, color: Color) {
    let size = KEY_SIZE as f32;
    let surface = |x: f32| (x, top + height * (TAU * (x / length + shift)).sin());
    let mut segs: Vec<Seg> = (1..=21).map(|i| Seg::Line(surface(size * i as f32 / 21.0))).collect();
    segs.extend([Seg::Line((size, size)), Seg::Line((0.0, size))]);
    canvas.fill_path(&Path { start: surface(0.0), segs, closed: true }, color);
}

fn liquid(canvas: &mut Canvas, bar: &Bar, wave: Wave) {
    if wave.level < 0.5 {
        return;
    }
    let muted = bar.reading.is_some_and(|r| r.muted);
    let [r, g, b] = if muted { MUTED } else { bar.color };
    // A little past both edges, so 0 is dry and 100 is full to the brim.
    let top = 130.0 - wave.level * 1.40;
    let light = |v: u8| v.saturating_add(70);
    layer(canvas, top - 3.0, wave.height, 90.0, -wave.time * 0.7, Color::rgba(light(r), light(g), light(b), 110));
    layer(canvas, top + 2.0, wave.height * 0.8, 120.0, wave.time * 1.1, Color::rgb(r, g, b));
}

/// White text that stays readable over the liquid.
fn text(canvas: &mut Canvas, shown: &str, rect: Rect, size: f32) {
    let style = TextStyle { size, color: SHADOW, ..Default::default() };
    canvas.text(shown, Rect { x: rect.x + 2.0, y: rect.y + 2.0, ..rect }, &style);
    canvas.text(shown, rect, &TextStyle { color: Color::WHITE, ..style });
}

/// The two bars, centred on `x`.
fn pause_sign(canvas: &mut Canvas, x: f32, y: f32) {
    for left in [x - 10.0, x + 3.0] {
        canvas.fill_round_rect(Rect::new(left + 2.0, y + 2.0, 7.0, 18.0), 2.0, SHADOW);
        canvas.fill_round_rect(Rect::new(left, y, 7.0, 18.0), 2.0, Color::WHITE);
    }
}

/// `shown`, cut short with an ellipsis if it is wider than `room`.
fn fit(canvas: &mut Canvas, shown: &str, style: &TextStyle, room: f32) -> String {
    let mut cut = shown.to_string();
    let mut rest = shown.chars();
    while canvas.measure(&cut, style).0 > room && rest.next_back().is_some() {
        cut = format!("{}…", rest.as_str());
    }
    cut
}

/// A rounded square clockwise from the end of its top left corner.
fn outline() -> Vec<(f32, f32)> {
    const EDGE: f32 = 6.0;
    const RADIUS: f32 = 16.0;
    let far = KEY_SIZE as f32 - EDGE - RADIUS;
    let near = EDGE + RADIUS;
    let mut points = vec![(near, EDGE)];
    // Each corner: its centre and the angle it starts at, in quarter turns.
    for (centre, from) in [((far, near), 3.0), ((far, far), 0.0), ((near, far), 1.0), ((near, near), 2.0)] {
        points.extend((0..=8).map(|i| {
            let angle = TAU / 4.0 * (from + i as f32 / 8.0);
            (centre.0 + RADIUS * angle.cos(), centre.1 + RADIUS * angle.sin())
        }));
    }
    points
}

/// The first `share` (0 to 1) of the outline, stroked.
fn run_round(canvas: &mut Canvas, share: f32, color: Color) {
    let points = outline();
    let length = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0).hypot(b.1 - a.1);
    let mut left = share * points.windows(2).map(|p| length(p[0], p[1])).sum::<f32>();
    let mut segs = Vec::new();
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let step = length(a, b);
        if left <= 0.0 {
            break;
        }
        let part = if step > left { left / step } else { 1.0 };
        segs.push(Seg::Line((a.0 + (b.0 - a.0) * part, a.1 + (b.1 - a.1) * part)));
        left -= step;
    }
    if !segs.is_empty() {
        canvas.stroke_path(&Path { start: points[0], segs, closed: false }, 10.0, color);
    }
}

fn framed(canvas: &mut Canvas, bar: &Bar, level: f32) {
    let [r, g, b] = if bar.reading.is_some_and(|r| r.muted) { MUTED } else { bar.color };
    run_round(canvas, 1.0, TRACK);
    run_round(canvas, level / 100.0, Color::rgb(r, g, b));
    let (number, size) = match bar.reading {
        Some(reading) if reading.muted => ("mute".to_string(), 40.0),
        Some(reading) => (reading.volume.to_string(), 58.0),
        None => ("--".to_string(), 58.0),
    };
    let mut top = 20.0;
    if bar.paused {
        pause_sign(canvas, KEY_SIZE as f32 / 2.0, 17.0);
        top = 27.0;
    }
    text(canvas, &number, Rect::new(12.0, top, 102.0, 63.0 + 27.0 - top), size);
    let name = TextStyle { size: 19.0, color: Color::rgb(r, g, b), ..Default::default() };
    let shown = fit(canvas, &bar.name, &name, 98.0);
    canvas.text(&shown, Rect::new(12.0, 82.0, 102.0, 28.0), &name);
}

/// `data:image/png;base64,...`
pub fn data_url(view: &View, design: Design) -> Result<String, String> {
    let mut canvas = Canvas::new(KEY_SIZE, KEY_SIZE).map_err(|e| e.to_string())?;
    let inner = KEY_SIZE as f32 - 12.0;
    canvas.clear(Color::BLACK);
    if let View::Turned(bar, wave) = view {
        if design == Design::Frame {
            framed(&mut canvas, bar, wave.level);
            return canvas.data_url().map_err(|e| e.to_string());
        }
        liquid(&mut canvas, bar, *wave);
        let name = TextStyle { size: 22.0, ..Default::default() };
        let shown = fit(&mut canvas, &bar.name, &name, inner);
        text(&mut canvas, &shown, Rect::new(6.0, 4.0, inner, 30.0), name.size);
        let (number, size) = match bar.reading {
            Some(r) if r.muted => ("mute".to_string(), 44.0),
            Some(r) => (r.volume.to_string(), 66.0),
            None => ("--".to_string(), 66.0),
        };
        if bar.paused {
            text(&mut canvas, &number, Rect::new(6.0, 32.0, inner, 70.0), f32::min(size, 58.0));
            pause_sign(&mut canvas, KEY_SIZE as f32 / 2.0, 102.0);
        } else {
            text(&mut canvas, &number, Rect::new(6.0, 40.0, inner, 76.0), size);
        }
    }
    canvas.data_url().map_err(|e| e.to_string())
}
