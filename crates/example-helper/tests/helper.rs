//! The application's side of helper programs, against the example helper.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use gear_addon::helper::{bytes_to_f32, f32_to_bytes, Buffer, Helper, Options};
use gear_addon::{pack, App, Error, Kind, Roots, Store};
use serde_json::{json, Value};

fn program() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_gear-addon-helper"))
}

/// A folder of the system's temporary folder that does not exist yet.
fn fresh(label: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "gear-addon-helper-test-{}-{}-{label}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&path);
    path
}

const SECOND: Duration = Duration::from_secs(1);

#[test]
fn a_call_goes_out_and_its_answer_comes_back() {
    let session = fresh("roundtrip");
    let mut helper = Helper::start(&program(), &session).unwrap();
    assert_eq!(helper.info().name, "example");
    assert_eq!(helper.info().slots, vec!["example.echo"]);
    assert!(helper.is_running());
    assert!(session.is_dir());

    let params = json!({ "text": "héllo\nworld", "numbers": [1, 2.5, -3], "nested": { "ok": true } });
    assert_eq!(helper.call("echo", params.clone(), 10 * SECOND).unwrap(), params);
    assert_eq!(helper.call("echo", Value::Null, 10 * SECOND).unwrap(), Value::Null);

    // an error of the helper's own leaves it running
    let e = helper.call("no-such-method", json!({}), 10 * SECOND).unwrap_err();
    assert!(matches!(&e, Error::HelperAnswered(why) if why == "unknown method no-such-method"), "{e}");
    assert!(helper.is_running());
    assert_eq!(helper.call("echo", json!(1), 10 * SECOND).unwrap(), json!(1));

    drop(helper);
    assert!(!session.exists(), "the session folder goes with the helper");
}

#[test]
fn a_buffer_goes_through_a_file_of_the_session_folder() {
    let mut helper = Helper::start(&program(), &fresh("buffer")).unwrap();
    let values: Vec<f32> = (0..2 * 3 * 4).map(|i| i as f32 * 0.5 - 2.0).collect();
    let input = helper.write_buffer("input.f32", "f32", &[2, 3, 4], &f32_to_bytes(&values)).unwrap();
    assert_eq!(
        input,
        Buffer {
            file: "input.f32".into(),
            dtype: "f32".into(),
            shape: vec![2, 3, 4]
        }
    );

    let mut events = Vec::new();
    let answer = helper
        .call_with("scale", json!({ "input": input, "factor": 3.0 }), 10 * SECOND, &mut |name, params| {
            events.push((name.to_string(), params.clone()))
        })
        .unwrap();
    assert_eq!(events, vec![("progress".to_string(), json!({ "done": 24, "of": 24 }))]);
    let output: Buffer = serde_json::from_value(answer["output"].clone()).unwrap();
    assert_eq!(output.shape, vec![2, 3, 4]);
    let scaled = bytes_to_f32(&helper.read_buffer(&output).unwrap());
    assert_eq!(scaled, values.iter().map(|v| v * 3.0).collect::<Vec<_>>());

    // what does not fit its description is refused on both sides
    assert!(matches!(
        helper.write_buffer("short.f32", "f32", &[5], &[0u8; 8]).unwrap_err(),
        Error::Mismatch { .. }
    ));
    assert!(matches!(
        helper.write_buffer("x.q7", "q7", &[1], &[0u8; 1]).unwrap_err(),
        Error::Invalid(_)
    ));
    assert!(matches!(
        helper.write_buffer("../escape.f32", "u8", &[1], &[0u8; 1]).unwrap_err(),
        Error::Invalid(_)
    ));
    assert!(matches!(
        helper.write_buffer("sub/inside.f32", "u8", &[1], &[0u8; 1]).unwrap_err(),
        Error::Invalid(_)
    ));
    let lying = Buffer {
        file: "input.f32".into(),
        dtype: "f32".into(),
        shape: vec![1000],
    };
    assert!(matches!(helper.read_buffer(&lying).unwrap_err(), Error::Mismatch { .. }));
    let e = helper.call("scale", json!({ "input": lying, "factor": 1.0 }), 10 * SECOND).unwrap_err();
    assert!(matches!(&e, Error::HelperAnswered(why) if why.contains("size in bytes")), "{e}");
    let huge = Buffer {
        file: "input.f32".into(),
        dtype: "f64".into(),
        shape: vec![usize::MAX, 2],
    };
    assert_eq!(huge.byte_len(), None);
}

#[test]
fn a_crash_is_an_error_with_the_helpers_last_words_and_it_can_start_again() {
    let session = fresh("crash");
    let mut helper = Helper::start(&program(), &session).unwrap();
    std::fs::write(session.join("kept.bin"), b"x").unwrap();
    let e = helper.call("crash", json!({}), 10 * SECOND).unwrap_err();
    match &e {
        Error::HelperCrashed { status, stderr } => {
            assert!(status.contains('3'), "the exit code is in {status:?}");
            assert!(stderr.contains("about to fail on purpose"), "{stderr:?}");
        }
        other => panic!("expected a crash, got {other}"),
    }
    assert!(!helper.is_running());
    assert!(
        matches!(helper.call("echo", json!(1), SECOND).unwrap_err(), Error::HelperCrashed { .. }),
        "a stopped helper answers nothing"
    );

    helper.restart().unwrap();
    assert!(helper.is_running());
    assert_eq!(helper.call("echo", json!("back"), 10 * SECOND).unwrap(), json!("back"));
    assert!(session.join("kept.bin").is_file(), "the session folder is the same");
    assert!(!helper.stderr().contains("about to fail"), "the messages are the new process's");
}

#[test]
fn a_helper_that_does_not_answer_in_time_is_stopped() {
    let mut helper = Helper::start(&program(), &fresh("timeout")).unwrap();
    let started = Instant::now();
    let e = helper.call("sleep", json!({ "ms": 60_000 }), Duration::from_millis(300)).unwrap_err();
    assert!(matches!(&e, Error::HelperTimeout { method, .. } if method == "sleep"), "{e}");
    assert!(
        started.elapsed() < 10 * SECOND,
        "the call came back after the timeout, not after the sleep"
    );
    assert!(!helper.is_running(), "the process was ended");

    helper.restart().unwrap();
    // events start the timeout again: 4 steps of 150 ms pass under a 400 ms timeout
    let mut steps = 0;
    let answer = helper
        .call_with("slow-with-events", json!({}), Duration::from_millis(400), &mut |_, _| steps += 1)
        .unwrap();
    assert_eq!((answer, steps), (json!("done"), 4));
}

#[test]
fn a_helper_that_writes_something_else_on_its_output_is_stopped() {
    let mut helper = Helper::start(&program(), &fresh("garbage")).unwrap();
    let e = helper.call("garbage", json!({}), 10 * SECOND).unwrap_err();
    assert!(matches!(&e, Error::HelperProtocol(why) if why.contains("WARNING: some library")), "{e}");
    assert!(!helper.is_running());

    helper.restart().unwrap();
    let e = helper.call("wrong-id", json!({}), 10 * SECOND).unwrap_err();
    assert!(
        matches!(&e, Error::HelperProtocol(why) if why.contains("a call that was not made")),
        "{e}"
    );
    assert!(!helper.is_running());
}

#[test]
fn what_is_not_a_helper_does_not_start() {
    let session = fresh("nostart");
    let e = Helper::start(Path::new("no-such-program-anywhere"), &session).err().unwrap();
    assert!(matches!(e, Error::HelperStart { .. }), "{e}");

    // a program that talks before it is spoken to
    let options = Options {
        args: vec!["--noisy-start".into()],
        ..Options::default()
    };
    let e = Helper::start_with(&program(), &session, options).err().unwrap();
    assert!(matches!(&e, Error::HelperProtocol(why) if why.contains("Loading, please wait")), "{e}");

    // a program that never answers hello
    let started = Instant::now();
    let options = Options {
        args: vec!["--slow-start".into()],
        hello_timeout: Duration::from_millis(500),
        ..Options::default()
    };
    let e = Helper::start_with(&program(), &session, options).err().unwrap();
    assert!(matches!(&e, Error::HelperTimeout { method, .. } if method == "hello"), "{e}");
    assert!(started.elapsed() < 10 * SECOND, "it was ended at the timeout");
}

#[test]
fn the_helper_of_an_installed_add_on_is_found_and_called() {
    let temp = fresh("addon");
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("examples");
    // the example add-on's folder, with the program just built in its bin folder
    let folder = temp.join("helper-addon");
    std::fs::create_dir_all(folder.join("bin")).unwrap();
    std::fs::copy(examples.join("helper-addon").join("addon.toml"), folder.join("addon.toml")).unwrap();
    std::fs::copy(program(), folder.join("bin").join(program().file_name().unwrap())).unwrap();
    let packed = pack(&folder, Some(&temp)).unwrap();
    #[cfg(windows)]
    assert_eq!(
        packed.platform,
        Some(gear_addon::Platform::WindowsX86_64),
        "one platform's program: the package's name says which"
    );

    let app = App::new("gear-comp", "0.3.0", temp.join("program")).unwrap();
    let store = Store::with_roots(
        app.clone(),
        Roots {
            dev: Vec::new(),
            bundled: None,
            user: Some(temp.join("user")),
        },
    );
    let installed = store.install_file(&packed.file).unwrap();
    assert!(installed.problems.is_empty(), "{:?}", installed.problems);

    let scan = store.scan();
    let helpers = scan.provided(&app, &Kind::Helper);
    assert_eq!(helpers.len(), 1);
    let (addon, provided) = &helpers[0];
    assert_eq!((addon.id(), provided.slot.as_str()), ("example.helper", "example.echo"));

    let options = Options {
        app: app.id.clone(),
        ..Options::default()
    };
    let mut helper = Helper::start_with(&provided.path, &temp.join("session"), options).unwrap();
    assert!(helper.info().slots.contains(&provided.slot));
    assert_eq!(
        helper.call("echo", json!({ "from": "an installed add-on" }), 10 * SECOND).unwrap(),
        json!({ "from": "an installed add-on" })
    );
    drop(helper);

    // on Windows the program's file is free again once the helper has stopped
    store.remove("example.helper").unwrap();
    assert!(store.scan().addons.is_empty());
    let _ = std::fs::remove_dir_all(&temp);
}
