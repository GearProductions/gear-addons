//! An example of an add-on with a job: each frame of the result is the average of the frames
//! around it. It reads and writes `.npy` files (32-bit floats) and OpenEXR, and needs nothing
//! else.

use gear_addon_live::exr;
use gear_addon_live::npy::{self, Picture};
use gear_addon_live::program::{Fault, Job, Kind, Media, Message, Port, Program, Stage, Target, Task};
use gear_addon_live::{json, SettingSpec};
use std::collections::BTreeMap;
use std::path::Path;

fn main() {
    let task = Task::new("average", "Average over time", "1")
        .about("Averages each frame with the ones around it: less noise, longer motion blur")
        .group("Time")
        .input(Port::new(Kind::Clip, "clip", "Clip", &["npy", "exr"]))
        .input(
            Port::new(Kind::Mask, "mask", "Mask", &["npy", "exr"])
                .over_range()
                .space("raw")
                .optional(),
        )
        .setting(SettingSpec::integer("radius", "Radius", 2, 0, 32).hint("Frames taken on each side"))
        .setting(SettingSpec::choice("weights", "Weights", &["Even", "Triangle"]))
        .setting(SettingSpec::number("grain", "Grain", 0.0, 0.0, 1.0).hint("Noise put back, as a part of the light"))
        .setting(SettingSpec::seed("seed", "Seed").hint("Of the grain"))
        .output(Port::new(Kind::Clip, "result", "Result", &["npy", "exr"]));
    Program::new("Frame Average", env!("CARGO_PKG_VERSION"))
        .task(task, average)
        .targets(targets)
        .run();
}

/// Where it can run. An add-on that works on servers reads them from its own configuration, with
/// their addresses, which it keeps to itself. The second one here does not exist: it shows a
/// target that would send the pictures out, which nobody has allowed.
fn targets() -> Vec<Target> {
    vec![
        Target::new("here", "This computer", "frame-average"),
        Target::new("render-service", "A render service (made up)", "made-up").sends_outside(false),
    ]
}

fn average(job: &Job) -> Result<(), Fault> {
    let clip = job.input("clip")?;
    let mask = job.request().inputs.get("mask");
    if mask.is_some_and(|m| (m.first, m.last) != (clip.first, clip.last)) {
        return Err("give the mask the same range as the clip".into());
    }
    let paths: BTreeMap<i32, String> = clip.paths().collect();
    let (radius, triangle, grain) = (
        job.integer("radius") as i32,
        job.text("weights") == "Triangle",
        job.number("grain") as f32,
    );
    let seed = if grain > 0.0 { job.seed("seed") } else { 0 };
    let ending = job.format("result").to_string();
    let result = Media::frames(format!("result.####.{ending}"), clip.first.unwrap_or(0), clip.last.unwrap_or(0));

    let mut held: BTreeMap<i32, Picture> = BTreeMap::new();
    let mut size = (0, 0);
    for (i, (frame, out)) in result.paths().enumerate() {
        let message = Message::new("frame", "Averaging frame {frame}", json!({ "frame": frame }));
        job.progress(Stage::Running, i, paths.len(), message)?;
        // at the ends of the clip there are fewer frames to take
        held.retain(|n, _| *n >= frame - radius);
        for (n, path) in paths.range(frame - radius..=frame + radius) {
            if !held.contains_key(n) {
                held.insert(*n, read(Path::new(path))?);
            }
        }
        let mut sum = Picture::default();
        let mut whole = 0.0;
        for (n, p) in &held {
            let weight = if triangle { (radius + 1 - (n - frame).abs()) as f32 } else { 1.0 };
            whole += weight;
            if sum.values.is_empty() {
                sum = Picture {
                    values: vec![0.0; p.values.len()],
                    ..*p
                };
            }
            if (sum.width, sum.height, sum.channels) != (p.width, p.height, p.channels) {
                return Err(Fault::from(format!("frame {n} is not of the size of the others")).fix("give a clip of one size"));
            }
            sum.values.iter_mut().zip(&p.values).for_each(|(s, v)| *s += v * weight);
        }
        for (k, v) in sum.values.iter_mut().enumerate() {
            *v /= whole;
            if grain > 0.0 {
                *v *= 1.0 + grain * noise(seed as u64, frame, k);
            }
        }
        if let Some(mask) = mask {
            let path = gear_addon_live::job::frame_path(&mask.path, frame);
            let mask = read(Path::new(&path))?;
            if (mask.width, mask.height) != (sum.width, sum.height) {
                return Err(format!("the mask at frame {frame} must be the size of the clip").into());
            }
            let original = &held[&frame];
            for (k, v) in sum.values.iter_mut().enumerate() {
                let coverage = mask.values[k / sum.channels * mask.channels].clamp(0.0, 1.0);
                *v = original.values[k] * (1.0 - coverage) + *v * coverage;
            }
        }
        size = (sum.width as u32, sum.height as u32);
        match ending.as_str() {
            "exr" => exr::write(&job.out(&out), &sum, false)?,
            _ => npy::write(&job.out(&out), &sum)?,
        }
    }

    let mut result = result.space(&clip.space).size(size.0, size.1);
    result.rate = clip.rate;
    result.pixel_aspect = clip.pixel_aspect;
    job.give("result", result);
    Ok(())
}

fn read(path: &Path) -> std::io::Result<Picture> {
    match path.extension().and_then(|e| e.to_str()) {
        Some(e) if e.eq_ignore_ascii_case("exr") => exr::read(path),
        _ => npy::read(path),
    }
}

/// A number from -1 to 1 for each value of each frame, the same for the same seed.
fn noise(seed: u64, frame: i32, value: usize) -> f32 {
    let mut x = seed ^ ((frame as u32 as u64) << 40) ^ value as u64;
    for m in [0xbf58_476d_1ce4_e5b9, 0x94d0_49bb_1331_11eb_u64] {
        x = (x ^ (x >> 30)).wrapping_add(0x9e37_79b9_7f4a_7c15).wrapping_mul(m);
    }
    (x >> 40) as f32 / (1u64 << 23) as f32 - 1.0
}
