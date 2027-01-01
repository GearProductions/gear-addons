//! Tone Curve: an add-on that brings a node to Gear Comp, and one panel to Gear Comp and Gear
//! View alike.
//!
//! The curve works on ACEScct values (a log of the light), so that its 0 to 1 holds everything
//! from black to the brightest highlights. In Gear Comp the panel edits the selected Tone Curve
//! node. Where there is no node (Gear View, or nothing selected) it shows what the curve would
//! do to the picture on screen. In Gear View the curve can also go on the picture itself: the
//! node is pointwise, so Gear View samples it once into a 3D LUT and applies that as it plays.

mod curve;

use curve::{Curve, Table};
use gear_addon_live::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use gear_addon_live::program::{Answer, App, Frame, Program};
use gear_addon_live::{json, Value};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

const PRESETS: [(&str, &[[f32; 2]]); 4] = [
    ("Straight", &[[0.0, 0.0], [1.0, 1.0]]),
    ("Contrast", &[[0.0, 0.0], [0.28, 0.22], [0.55, 0.6], [1.0, 1.0]]),
    ("Faded", &[[0.0, 0.16], [0.3, 0.33], [0.6, 0.58], [1.0, 0.9]]),
    ("Negative", &[[0.0, 1.0], [1.0, 0.0]]),
];
/// The preview's longest side, in pixels.
const PREVIEW: u32 = 480;

fn main() {
    let panel = Arc::new(Mutex::new(Panel::default()));
    let shared = panel.clone();
    Program::new("Tone Curve", env!("CARGO_PKG_VERSION"))
        .node("curve", render)
        .panel("curve", move |ui, app| panel.lock().unwrap().ui(ui, app))
        .command("preset", move |args, app| {
            let (name, points) = PRESETS.into_iter().find(|(name, _)| args["shape"] == *name).ok_or("unknown shape")?;
            let answer = shared.lock().unwrap().preset(app, points);
            if let Some(answer) = answer {
                answer.recv().map_err(|e| e.to_string())??;
            }
            Ok(json!({"shape": name, "points": points}))
        })
        .run();
}

/// The node: the curve on each colour, mixed with the picture as it came.
fn render(frame: &mut Frame) -> Result<(), String> {
    let table = Table::new(&Curve::parse(frame.text("points"))?);
    let mix = frame.number("mix").clamp(0.0, 1.0) as f32;
    let input = frame.inputs[0];
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(16));
    let rows = frame.height.div_ceil(threads) * frame.width * 4;
    std::thread::scope(|s| {
        for (o, i) in frame.output.chunks_mut(rows).zip(input.chunks(rows)) {
            s.spawn(|| {
                for (o, i) in o.as_chunks_mut::<4>().0.iter_mut().zip(i.as_chunks::<4>().0) {
                    let a = i[3];
                    for c in 0..3 {
                        // the curve is for the light itself, not for light times coverage
                        let v = if a > 0.0 { i[c] / a } else { i[c] };
                        let w = v + (table.light(v) - v) * mix;
                        o[c] = if a > 0.0 { w * a } else { w };
                    }
                    o[3] = a;
                }
            });
        }
    });
    Ok(())
}

/// A picture the application gave: scene-linear, in the colours of a screen (Rec.709).
struct Picture {
    width: usize,
    height: usize,
    light: Vec<[f32; 3]>,
    /// How many of its values fall in each of 128 parts of the curve's width, the most being 1.
    histogram: Vec<f32>,
}

#[derive(Default)]
struct Panel {
    curve: Curve,
    /// The node the panel edits, and what its curve was when it was last read.
    node: Option<(u64, String)>,
    dragged: Option<usize>,
    picture: Option<Picture>,
    /// Which picture was asked for last, and its answer to come.
    asked: Value,
    coming: Option<Receiver<Answer>>,
    texture: Option<egui::TextureHandle>,
    stale: bool,
    error: String,
}

impl Panel {
    fn ui(&mut self, ui: &mut egui::Ui, app: &App) {
        let state = app.state();
        self.follow_node(&state);
        self.follow_picture(app, &state);

        ui.horizontal(|ui| {
            for (name, points) in PRESETS {
                if ui.button(name).clicked() {
                    self.preset(app, points);
                }
            }
        });
        ui.add_space(4.0);
        if app.id() == "gear-view" {
            // the curve on the picture: Gear View says in its state whether it is on
            let mut on = state["effect"]["node"] == "curve";
            if ui
                .checkbox(&mut on, "On the picture")
                .on_hover_text("Gear View shows the picture through this curve")
                .changed()
            {
                app.call(
                    "effect",
                    json!({ "node": "curve", "on": on, "values": { "points": self.curve.to_string() } }),
                );
            }
        }
        ui.label(match &state["node"]["name"] {
            Value::String(name) => format!("Editing {name}"),
            _ if app.id() == "gear-comp" => "No Tone Curve node is selected: this only shows what the curve would do.".into(),
            _ => "This shows what the curve does to the picture on screen.".into(),
        });
        ui.add_space(4.0);

        let room = ui.available_size();
        let side = room.x.min((room.y * 0.6).max(120.0));
        self.graph(ui, app, Vec2::new(room.x, side));
        ui.add_space(6.0);
        self.preview(ui);
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, &self.error);
        }
    }

    /// Takes the selected node's curve when it is another node, or was changed elsewhere (undo).
    fn follow_node(&mut self, state: &Value) {
        let node = &state["node"];
        let Some(id) = node["instance"].as_u64().filter(|_| node["node"] == "curve") else {
            self.node = None;
            return;
        };
        let points = node["values"]["points"].as_str().unwrap_or("");
        if self.dragged.is_none() && self.node.as_ref().is_none_or(|(i, p)| *i != id || p != points) {
            match Curve::parse(points) {
                Ok(c) => self.curve = c,
                Err(e) => self.error = e,
            }
            self.node = Some((id, points.into()));
            self.stale = true;
        }
    }

    fn follow_picture(&mut self, app: &App, state: &Value) {
        if let Some(answer) = self.coming.as_ref().and_then(|r| r.try_recv().ok()) {
            self.coming = None;
            match answer
                .map_err(|e| e.to_string())
                .and_then(|(about, pixels)| Picture::read(&about, &pixels))
            {
                Ok(p) => {
                    self.picture = Some(p);
                    self.stale = true;
                    self.error.clear();
                }
                Err(e) => self.error = e,
            }
        }
        // `picture` changes with what the picture is made of
        if self.coming.is_none() && !state["picture"].is_null() && self.asked != state["picture"] {
            self.asked = state["picture"].clone();
            self.coming = Some(app.call("picture", json!({ "side": PREVIEW })));
        }
    }

    fn preset(&mut self, app: &App, points: &[[f32; 2]]) -> Option<Receiver<Answer>> {
        self.dragged = None;
        // The selection can change while the panel is closed.
        self.follow_node(&app.state());
        self.curve = Curve { points: points.to_vec() };
        self.changed(app)
    }

    fn changed(&mut self, app: &App) -> Option<Receiver<Answer>> {
        self.stale = true;
        let (id, known) = self.node.as_mut()?;
        *known = self.curve.to_string();
        Some(app.call("set_values", json!({ "instance": *id, "values": { "points": known } })))
    }

    fn graph(&mut self, ui: &mut egui::Ui, app: &App, size: Vec2) {
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let to_screen = |p: [f32; 2]| Pos2::new(rect.left() + p[0] * rect.width(), rect.bottom() - p[1] * rect.height());
        let from_screen = |p: Pos2| {
            [
                ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
                ((rect.bottom() - p.y) / rect.height()).clamp(0.0, 1.0),
            ]
        };
        let painter = ui.painter_at(rect.expand(6.0));
        let v = ui.visuals();
        painter.rect_filled(rect, 4.0, v.extreme_bg_color);
        let faint = v.weak_text_color().gamma_multiply(0.25);

        if let Some(p) = &self.picture {
            let wide = rect.width() / p.histogram.len() as f32;
            for (i, h) in p.histogram.iter().enumerate() {
                let x = rect.left() + i as f32 * wide;
                let bar = Rect::from_min_max(Pos2::new(x, rect.bottom() - h * rect.height() * 0.9), Pos2::new(x + wide, rect.bottom()));
                painter.rect_filled(bar, 0.0, v.weak_text_color().gamma_multiply(0.35));
            }
        }
        for i in 1..4 {
            let t = i as f32 / 4.0;
            painter.line_segment([to_screen([t, 0.0]), to_screen([t, 1.0])], Stroke::new(1.0, faint));
            painter.line_segment([to_screen([0.0, t]), to_screen([1.0, t])], Stroke::new(1.0, faint));
        }
        painter.line_segment([to_screen([0.0, 0.0]), to_screen([1.0, 1.0])], Stroke::new(1.0, faint));

        let near = |curve: &Curve, at: Pos2| {
            let far = |p: &[f32; 2]| to_screen(*p).distance(at);
            (0..curve.points.len())
                .min_by(|a, b| far(&curve.points[*a]).total_cmp(&far(&curve.points[*b])))
                .filter(|i| far(&curve.points[*i]) < 10.0)
        };
        let mut moved = false;
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(at) = ui.input(|i| i.pointer.press_origin()) {
                self.dragged = near(&self.curve, at).or_else(|| Some(self.curve.add(from_screen(at))));
            }
        }
        if let (Some(i), Some(at)) = (self.dragged, response.interact_pointer_pos()) {
            let before = self.curve.points[i];
            self.curve.move_point(i, from_screen(at));
            moved = self.curve.points[i] != before;
        }
        if response.drag_stopped() {
            self.dragged = None;
        }
        // a right click or a double click on a point takes it away
        if response.secondary_clicked() || response.double_clicked() {
            if let Some(i) = response.interact_pointer_pos().and_then(|at| near(&self.curve, at)) {
                moved |= self.curve.remove(i);
            }
        }
        if moved {
            self.changed(app);
        }

        let accent = ui.visuals().selection.bg_fill;
        let line: Vec<Pos2> = (0..=160)
            .map(|i| i as f32 / 160.0)
            .map(|x| to_screen([x, self.curve.at(x).clamp(-0.02, 1.02)]))
            .collect();
        painter.add(egui::Shape::line(line, Stroke::new(2.0, accent)));
        let hovered = response.hover_pos().and_then(|at| near(&self.curve, at));
        for (i, p) in self.curve.points.iter().enumerate() {
            let on = self.dragged == Some(i) || hovered == Some(i);
            painter.circle(
                to_screen(*p),
                if on { 6.0 } else { 4.5 },
                if on { Color32::WHITE } else { accent },
                Stroke::new(1.5, Color32::WHITE),
            );
        }
        if hovered.is_some() || self.dragged.is_some() {
            ui.ctx().set_cursor_icon(if self.dragged.is_some() {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
    }

    fn preview(&mut self, ui: &mut egui::Ui) {
        let Some(p) = &self.picture else {
            ui.weak("No picture yet.");
            return;
        };
        if self.stale || self.texture.is_none() {
            let table = Table::new(&self.curve);
            let pixels = p.light.iter().map(|c| {
                let [r, g, b] = c.map(|v| screen(table.light(v)));
                Color32::from_rgb(r, g, b)
            });
            let image = egui::ColorImage::new([p.width, p.height], pixels.collect());
            match &mut self.texture {
                Some(t) => t.set(image, egui::TextureOptions::LINEAR),
                None => self.texture = Some(ui.ctx().load_texture("preview", image, egui::TextureOptions::LINEAR)),
            }
            self.stale = false;
        }
        if let Some(t) = &self.texture {
            let room = ui.available_size();
            let size = Vec2::new(p.width as f32, p.height as f32);
            let by = (room.x / size.x).min(room.y.max(40.0) / size.y);
            ui.image((t.id(), size * by));
        }
    }
}

/// Light to a screen's value (sRGB).
fn screen(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let v = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (v * 255.0 + 0.5) as u8
}

impl Picture {
    /// The application's answer to `picture`: `width`, `height`, `space`, and three f32 a
    /// pixel, the top row first.
    fn read(about: &Value, bytes: &[u8]) -> Result<Picture, String> {
        let (width, height) = (
            about["width"].as_u64().unwrap_or(0) as usize,
            about["height"].as_u64().unwrap_or(0) as usize,
        );
        if width * height == 0 || bytes.len() != width * height * 12 {
            return Err("the application gave no picture".into());
        }
        let number = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let mut light: Vec<[f32; 3]> = bytes
            .as_chunks::<12>()
            .0
            .iter()
            .map(|b| [number(b), number(&b[4..]), number(&b[8..])])
            .collect();
        if about["space"] == "acescg" {
            for c in &mut light {
                let [r, g, b] = *c;
                *c = [
                    1.705_051 * r - 0.621_792 * g - 0.083_259 * b,
                    -0.130_257 * r + 1.140_805 * g - 0.010_548 * b,
                    -0.024_003 * r - 0.128_969 * g + 1.152_972 * b,
                ];
            }
        }
        let mut histogram = vec![0f32; 128];
        for v in light.iter().flatten() {
            histogram[(curve::to_log(*v).clamp(0.0, 1.0) * 127.0) as usize] += 1.0;
        }
        let most = histogram.iter().skip(1).copied().fold(1.0, f32::max);
        histogram.iter_mut().for_each(|h| *h = (*h / most).min(1.0).sqrt());
        Ok(Picture {
            width,
            height,
            light,
            histogram,
        })
    }
}
