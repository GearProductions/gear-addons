//! The add-on's job, run the way an application runs it.

use gear_addon_live::host::{AppInfo, Session};
use gear_addon_live::job::{key, Kind, Media, Record, Request};
use gear_addon_live::npy::{self, Picture};
use gear_addon_live::runs::{Jobs, Options, State};
use gear_addon_live::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn flat(value: f32) -> Picture {
    Picture {
        width: 8,
        height: 4,
        channels: 3,
        values: vec![value; 8 * 4 * 3],
    }
}

fn run(jobs: &Jobs, folder: &Path, clip: Media, settings: Value) -> State {
    let request = Request {
        task: "average".into(),
        inputs: [("clip".to_string(), clip)].into(),
        settings: map(settings),
        ..Default::default()
    };
    jobs.start(request, folder, Options::default()).wait(|_| ())
}

fn map(v: Value) -> BTreeMap<String, Value> {
    v.as_object().unwrap().clone().into_iter().collect()
}

fn value(folder: &Path, record: &Record, frame: i32) -> f32 {
    npy::read(&record.file(folder, "result", frame).unwrap()).unwrap().values[5]
}

#[test]
fn a_clip_is_averaged_over_time() {
    let folder = std::env::temp_dir().join(format!("gear-addon-frame-average-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    for (frame, v) in [(1001, 0.0), (1002, 3.0), (1003, 6.0), (1004, 0.0)] {
        npy::write(&folder.join(format!("plate.{frame}.npy")), &flat(v)).unwrap();
    }
    let session = Session::new(
        Path::new(env!("CARGO_BIN_EXE_gear-addon-frame-average")),
        AppInfo {
            id: "gear-view".into(),
            version: "1".into(),
            language: "en".into(),
        },
    );
    let jobs = Jobs::new(&session, "example.frame-average", "0.1.0");
    let listing = jobs.wait_listing().unwrap();
    let tasks = &listing.tasks;
    assert!(tasks.len() == 1 && tasks[0].takes(Kind::Clip) && tasks[0].gives(Kind::Clip));

    let pattern: PathBuf = folder.join("plate.####.npy");
    let clip = Media::frames(pattern.to_str().unwrap(), 1001, 1004).space("acescg").rate(24.0);
    let out = folder.join("average");
    let State::Done(even) = run(&jobs, &out, clip.clone(), json!({ "radius": 1 })) else {
        panic!()
    };
    let values: Vec<f32> = (1001..=1004).map(|f| value(&out, &even, f)).collect();
    assert_eq!(values, [1.5, 3.0, 3.0, 3.0]);
    let result = &even.outcome.outputs["result"];
    assert_eq!(
        (result.width, result.space.as_str(), result.rate, result.count()),
        (Some(8), "acescg", Some(24.0), 4)
    );
    assert!(even.outcome.used.is_empty(), "no seed is drawn when none is used");

    let mut mask = flat(1.0);
    mask.values[..9].copy_from_slice(&[0., 1., 1., 0.5, 0., 0., 1., 0., 0.]);
    for frame in 1001..=1004 {
        npy::write(&folder.join(format!("mask.{frame}.npy")), &mask).unwrap();
    }
    let mask = Media::frames(folder.join("mask.####.npy").to_str().unwrap(), 1001, 1004).space("raw");
    let request = Request {
        task: "average".into(),
        inputs: [("clip".into(), clip.clone()), ("mask".into(), mask)].into(),
        settings: map(json!({ "radius": 1 })),
        ..Default::default()
    };
    let State::Done(masked) = jobs.start(request, &out, Options::default()).wait(|_| ()) else {
        panic!()
    };
    let p = npy::read(&masked.file(&out, "result", 1003).unwrap()).unwrap();
    assert_eq!(&p.values[..9], &[6., 6., 6., 4.5, 4.5, 4.5, 3., 3., 3.]);

    let State::Done(triangle) = run(&jobs, &out, clip.clone(), json!({ "radius": 1, "weights": "Triangle" })) else {
        panic!()
    };
    assert_eq!(value(&out, &triangle, 1002), 3.0);
    assert_eq!(value(&out, &triangle, 1003), 3.75);

    // kept as EXR, the same numbers
    let request = Request {
        task: "average".into(),
        inputs: [("clip".to_string(), clip.clone())].into(),
        settings: map(json!({ "radius": 1 })),
        formats: [("result".to_string(), "exr".to_string())].into(),
        ..Default::default()
    };
    let State::Done(kept) = jobs.start(request, &folder.join("kept"), Options::default()).wait(|_| ()) else {
        panic!()
    };
    let file = kept.file(&folder.join("kept"), "result", 1001).unwrap();
    assert!(file.to_string_lossy().ends_with("result.1001.exr"), "{}", file.display());
    assert_eq!(gear_addon_live::exr::read(&file).unwrap().values[5], 1.5);

    // the other target is refused, and its result would be another one
    let mut request = Request {
        task: "average".into(),
        inputs: [("clip".to_string(), clip.clone())].into(),
        settings: map(json!({ "radius": 1, "weights": "Triangle" })),
        fingerprints: triangle.fingerprints.clone(),
        ..Default::default()
    };
    assert_eq!(key("example.frame-average", &listing, &request).unwrap(), triangle.key);
    request.target = "render-service".into();
    assert_ne!(key("example.frame-average", &listing, &request).unwrap(), triangle.key);
    let State::Failed(fault) = jobs.start(request, &out, Options::default()).wait(|_| ()) else {
        panic!()
    };
    assert!(fault.to_string().contains("nobody has allowed it here"), "{fault}");
    assert_eq!(Record::open(&out).unwrap(), *triangle, "the result before is still there");

    // a seed is drawn, told, and gives the same grain when it is asked for
    let grain = |seed: i64| json!({ "radius": 0, "grain": 0.5, "seed": seed });
    let State::Done(drawn) = run(&jobs, &out, clip.clone(), grain(-1)) else {
        panic!()
    };
    let first = value(&out, &drawn, 1003);
    let seed = drawn.outcome.used["seed"].as_i64().unwrap();
    assert!(first != 6.0 && (first - 6.0).abs() <= 3.0 && drawn.settings["seed"] == -1);
    let State::Done(again) = run(&jobs, &out, clip.clone(), grain(seed)) else {
        panic!()
    };
    assert!(again.key != drawn.key && value(&out, &again, 1003) == first);

    npy::write(
        &folder.join("plate.1003.npy"),
        &Picture {
            width: 4,
            height: 8,
            ..flat(1.0)
        },
    )
    .unwrap();
    let State::Failed(fault) = run(&jobs, &out, clip, json!({})) else {
        panic!()
    };
    assert_eq!(fault.to_string(), "frame 1003 is not of the size of the others (give a clip of one size)");
    assert_eq!(Record::open(&out).unwrap(), *again, "the result before is still there");
    drop((jobs, session));
    std::fs::remove_dir_all(&folder).unwrap();
}
