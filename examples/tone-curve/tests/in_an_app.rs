//! The add-on's program, run the way an application runs it: no window, no graphics card.

use egui_036 as egui;
use gear_addon_live::host::{AppInfo, Phase, Render, Session};
use gear_addon_live::view036::PanelView;
use gear_addon_live::{json, CommandSpec, SettingSpec, Value};
use std::path::Path;
use std::time::{Duration, Instant};

fn session() -> Session {
    Session::new(
        Path::new(env!("CARGO_BIN_EXE_gear-addon-tone-curve")),
        AppInfo {
            id: "gear-comp".into(),
            version: "1".into(),
            language: "en".into(),
        },
    )
}

fn job(points: &str, w: u32, h: u32) -> Render {
    let values = json!({ "points": points, "mix": 1.0 }).as_object().unwrap().clone();
    Render {
        node: "curve".into(),
        width: w,
        height: h,
        full: [w, h],
        scale: 1.0,
        inputs: vec![true],
        values,
        ..Default::default()
    }
}

fn render(s: &Session, r: &Render, v: f32) -> Result<Vec<f32>, String> {
    let mut out = Vec::new();
    s.render(
        r,
        |_, px| px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| *p = [v, v, v, 1.0]),
        |px| out.extend_from_slice(px),
    )?;
    Ok(out)
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let t0 = Instant::now();
    while !done() {
        assert!(t0.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_preset_edits_the_selected_node_with_the_panel_closed() {
    let s = session();
    let preset = CommandSpec {
        id: "preset".into(),
        settings: vec![SettingSpec::choice("shape", "Shape", &["Negative"])],
        ..Default::default()
    };
    let run = |s: &Session| {
        s.command(
            std::slice::from_ref(&preset),
            "preset",
            &json!({"shape":"Negative"}),
            Duration::from_secs(10),
        )
    };
    assert_eq!(run(&s).unwrap()["points"], json!([[0.0, 1.0], [1.0, 0.0]]));
    assert!(s.take_calls().is_empty());
    s.set_state(&json!({"node": {"instance": 7, "node": "curve", "values": {"points": ""}}}));
    std::thread::scope(|scope| {
        let answer = scope.spawn(|| run(&s));
        let mut calls = Vec::new();
        until("the preset did not reach the node", || {
            calls = s.take_calls();
            !calls.is_empty()
        });
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, "set_values");
        assert_eq!(calls[0].params, json!({"instance":7,"values":{"points":"0.0000,1.0000 1.0000,0.0000"}}));
        s.answer(calls[0].id, Ok((json!({}), vec![])));
        assert_eq!(answer.join().unwrap().unwrap()["shape"], "Negative");
    });
}

#[test]
fn a_node_renders_and_its_errors_are_said() {
    let s = session();
    assert_eq!(s.phase(), Phase::Idle);
    let same = render(&s, &job("", 64, 32), 0.18).unwrap();
    assert!(
        same.len() == 64 * 32 * 4
            && same
                .iter()
                .enumerate()
                .all(|(i, v)| (v - if i % 4 == 3 { 1.0 } else { 0.18 }).abs() < 1e-3)
    );
    let dark = render(&s, &job("0,0 0.4,0.2 1,1", 64, 32), 0.18).unwrap();
    assert!(dark[0] < 0.05, "{}", dark[0]);
    assert!(render(&s, &job("rubbish", 8, 8), 0.5).unwrap_err().contains("not a point"));
    let nothing = Render {
        node: "nothing".into(),
        ..job("", 8, 8)
    };
    assert!(render(&s, &nothing, 0.5).unwrap_err().contains("no node"));
    // an error is the frame's, not the program's
    assert_eq!(s.phase(), Phase::Running);
    render(&s, &job("", 8, 8), 0.5).unwrap();
}

#[test]
fn several_frames_at_once_do_not_mix() {
    let s = session();
    std::thread::scope(|t| {
        for k in 1..=8 {
            let s = &s;
            t.spawn(move || {
                for _ in 0..10 {
                    let v = k as f32 / 10.0;
                    assert!((render(s, &job("", 100, 50), v).unwrap()[0] - v).abs() < 5e-3);
                }
            });
        }
    });
}

#[test]
fn a_program_that_dies_costs_a_message_and_starts_again() {
    let s = session();
    assert_eq!(s.starts(), 0);
    render(&s, &job("", 8, 8), 0.5).unwrap();
    render(&s, &job("", 8, 8), 0.5).unwrap();
    assert_eq!(s.starts(), 1);
    let id = s.process().unwrap();
    let kill = if cfg!(windows) {
        ("taskkill", vec!["/F".into(), "/PID".into(), id.to_string()])
    } else {
        ("kill", vec!["-9".into(), id.to_string()])
    };
    let output = std::process::Command::new(kill.0).args(kill.1).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    until("the end was not noticed", || matches!(s.phase(), Phase::Failed(_)));
    assert!(render(&s, &job("", 8, 8), 0.5).unwrap_err().contains("ended"));
    assert_eq!(s.starts(), 1);
    s.restart();
    render(&s, &job("", 8, 8), 0.5).unwrap();
    assert_eq!(s.starts(), 2);
}

#[test]
fn what_is_not_an_add_on_is_refused() {
    let s = Session::new(Path::new("no-such-program"), AppInfo::default());
    assert!(render(&s, &job("", 8, 8), 0.5).unwrap_err().contains("could not be started"));
    assert_eq!(s.starts(), 0);
    // a program that writes something else
    let other = if cfg!(windows) { "C:/Windows/System32/whoami.exe" } else { "/bin/ls" };
    let s = Session::new(Path::new(other), AppInfo::default());
    assert!(render(&s, &job("", 8, 8), 0.5).unwrap_err().contains("not a message"));
}

/// A window of egui 0.36 without a screen; the add-on draws with 0.37.
struct Window {
    ctx: egui::Context,
    view: PanelView,
    vertices: usize,
}

impl Window {
    fn frame(&mut self, events: Vec<egui::Event>) {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 640.0));
        let raw = egui::RawInput {
            screen_rect: Some(rect),
            events,
            max_texture_side: Some(8192),
            ..Default::default()
        };
        let view = &mut self.view;
        let mut out = self.ctx.run_ui(raw, |ui| view.show(ui, &|t| t.to_string()));
        self.vertices = self
            .ctx
            .tessellate(std::mem::take(&mut out.shapes), 1.0)
            .iter()
            .map(|c| match &c.primitive {
                egui::epaint::Primitive::Mesh(m) => m.vertices.len(),
                _ => 0,
            })
            .sum();
        out.textures_delta.clear();
    }

    fn settle(&mut self) {
        for _ in 0..40 {
            self.frame(vec![]);
            std::thread::sleep(Duration::from_millis(4));
        }
    }
}

#[test]
fn a_panel_is_drawn_and_a_drag_in_it_changes_the_node() {
    let s = session();
    s.set_state(
        &json!({ "node": { "instance": 42, "node": "curve", "name": "Tone Curve 1", "values": { "points": "", "mix": 1.0 } }, "picture": 1 }),
    );
    let mut w = Window {
        ctx: egui::Context::default(),
        view: PanelView::new(s.clone(), "curve"),
        vertices: 0,
    };
    // the program takes longer to start on a busy machine
    until("the panel is not drawn", || {
        w.frame(vec![]);
        w.vertices > 1000
    });
    w.settle();

    // it asks for the picture of the state, once
    let calls = s.take_calls();
    assert!(calls.len() == 1 && calls[0].method == "picture", "{calls:?}");
    let before = w.vertices;
    let light: Vec<u8> = (0..64 * 32 * 3).flat_map(|i| (i as f32 / 6144.0).to_le_bytes()).collect();
    s.answer(calls[0].id, Ok((json!({ "width": 64, "height": 32, "space": "acescg" }), light)));
    w.settle();
    assert!(w.vertices > before, "the picture and its histogram are not drawn");

    let at = |x: f32, y: f32| egui::pos2(x, y);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    w.frame(vec![egui::Event::PointerMoved(at(200.0, 250.0))]);
    w.settle();
    w.frame(vec![button(at(200.0, 250.0), true)]);
    for i in 0..30 {
        w.frame(vec![egui::Event::PointerMoved(at(200.0, 250.0 - i as f32 * 3.0))]);
        std::thread::sleep(Duration::from_millis(8));
    }
    w.frame(vec![button(at(200.0, 160.0), false)]);
    w.settle();
    let calls = s.take_calls();
    let last = calls.iter().rfind(|c| c.method == "set_values").expect("the drag changed nothing");
    assert_eq!(last.params["instance"], Value::from(42));
    assert_eq!(
        last.params["values"]["points"].as_str().unwrap().split(' ').count(),
        3,
        "{:?}",
        last.params
    );

    // nothing changes any more: the program stops drawing (it drew for ever, and the window with it)
    let news = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = news.clone();
    s.on_news(move || {
        n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    });
    for _ in 0..100 {
        w.frame(vec![]);
        std::thread::sleep(Duration::from_millis(10));
    }
    let n = news.load(std::sync::atomic::Ordering::Relaxed);
    assert!(n < 5, "{n} paints in a second at rest");

    w.view.delays.sort_by(f32::total_cmp);
    let d = &w.view.delays;
    println!(
        "input to paint: median {:.1} ms, worst {:.1} ms over {}",
        d[d.len() / 2],
        d[d.len() - 1],
        d.len()
    );

    // closing and dropping everything ends the program
    let id = s.process().unwrap();
    drop(w);
    drop(s);
    #[cfg(windows)]
    until("the program is still there", || {
        let list = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {id}")])
            .output()
            .unwrap();
        !String::from_utf8_lossy(&list.stdout).contains("tone-curve")
    });
    #[cfg(not(windows))]
    until("the program is still there", || !Path::new(&format!("/proc/{id}")).exists());
}

#[test]
#[ignore = "measures; cargo test --release -- --ignored --nocapture"]
fn how_long_a_frame_takes() {
    let s = session();
    for (w, h) in [(960, 540), (1920, 1080), (3840, 2160)] {
        let r = job("0,0 0.3,0.2 0.6,0.7 1,1", w, h);
        let px = vec![0.3f32; (w * h * 4) as usize];
        let mut best = (f64::MAX, 0.0);
        for _ in 0..8 {
            let mut out = vec![0f32; px.len()];
            let t0 = Instant::now();
            let inside = s.render(&r, |_, p| p.copy_from_slice(&px), |p| out.copy_from_slice(p)).unwrap();
            let all = t0.elapsed().as_secs_f64();
            if all < best.0 {
                best = (all, inside);
            }
        }
        println!("{w}x{h}: {:.1} ms in all, {:.1} ms of it the node's own work", best.0 * 1e3, best.1 * 1e3);
    }
}
