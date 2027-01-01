//! Jobs, run the way an application runs them, by a program that crashes, hangs and lies.

#[path = "../../gear-addon/tests/common/mod.rs"]
mod common;

use common::TempDir;
use gear_addon_live::host::{AppInfo, Call, Session};
use gear_addon_live::job::{self, Code, Fault, Media, Message, Record, Request, Stage};
use gear_addon_live::runs::{cancel, sweep, Jobs, Options, Preparing, Run, State};
use gear_addon_live::wire::{CommandInfo, Input};
use gear_addon_live::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn session() -> Session {
    let program = Path::new(env!("CARGO_BIN_EXE_gear-addon-test-program"));
    let app = AppInfo {
        id: "gear-comp".into(),
        version: "1".into(),
        language: "en".into(),
    };
    Session::new(program, app)
}

fn jobs() -> Jobs {
    Jobs::new(&session(), "test.jobs", "1.0.0")
}

fn request(task: &str, settings: Value) -> Request {
    serde_json::from_value(json!({ "task": task, "settings": settings })).unwrap()
}

fn end(run: &Run) -> State {
    run.wait(|_| ())
}

fn failure(run: &Run) -> (Code, String) {
    match end(run) {
        State::Failed(f) => (f.code, f.to_string()),
        other => panic!("{other:?}"),
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let t0 = Instant::now();
    while !done() {
        assert!(t0.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn running(run: &Run) {
    until("the job runs", || run.status().progress.stage == Stage::Running);
}

#[test]
fn a_panel_lists_commands_and_receives_an_answer_and_a_refusal() {
    let s = session();
    let view = s.new_view();
    s.set_state(&json!({ "document": "scene.comp" }));
    let input = Input {
        size: [320.0, 200.0],
        pixels_per_point: 1.0,
        ..Default::default()
    };
    assert!(s.send_input(view, "commands", input));
    let next = |method: &str| -> Call {
        let mut calls = Vec::new();
        until(method, || {
            for (paint, _) in s.take_paints(view) {
                s.shown(view, paint.seq);
            }
            calls = s.take_calls();
            !calls.is_empty()
        });
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, method);
        calls.pop().unwrap()
    };
    let list = next("commands");
    assert_eq!(list.params, json!({}));
    let info = CommandInfo {
        name: "find".into(),
        summary: "Find the scene".into(),
        schema: json!({ "type": "object", "properties": { "file": { "type": "string" } } }),
        ..Default::default()
    };
    s.answer(list.id, Ok((json!([info]), vec![])));
    let find = next("command");
    assert_eq!(find.command().unwrap(), ("find", &json!({ "file": "scene.comp" })));
    s.answer(find.id, Ok((json!({ "id": 42 }), vec![])));
    let remove = next("command");
    assert_eq!(remove.command().unwrap(), ("remove", &json!({ "id": 42 })));
    s.set_state(&json!({ "document": null }));
    s.answer(remove.id, Err("unknown command: remove".into()));
    assert_eq!(
        next("report").params,
        json!({ "error": {"code": "failed", "error": "unknown command: remove"}, "document": null })
    );
}

/// Nothing of the result, and nothing of its making but the lock.
fn assert_nothing_left(folder: &Path) {
    assert!(!folder.exists(), "{} is there", folder.display());
    let beside = folder.parent().unwrap().join(".gear-jobs");
    let left: Vec<_> = std::fs::read_dir(beside).into_iter().flatten().flatten().map(|e| e.file_name()).collect();
    assert!(left.iter().all(|n| n.to_string_lossy().ends_with(".lock")), "{left:?}");
}

#[test]
fn a_job_is_done_followed_and_found_again() {
    let (t, jobs) = (TempDir::new("jobs"), jobs());
    let folder = t.join("a/result");
    let note = json!({ "camera": "A" });
    let options = Options {
        note: note.clone(),
        ..Default::default()
    };
    let asked = request("slow", json!({ "steps": 10 }));
    let run = jobs.start(asked.clone(), &folder, options.clone());
    let mut seen = Vec::new();
    let State::Done(record) = run.wait(|s| seen.push(s.clone())) else {
        panic!("{:?}", run.status())
    };
    let step = seen.iter().rfind(|s| s.progress.stage == Stage::Running).unwrap();
    assert_eq!(step.progress.message.id, "step");
    assert!(step.progress.fraction.is_some_and(|f| f > 0.0 && f < 1.0) && step.progress.total == 10);
    assert_eq!(std::fs::read_to_string(folder.join("result.txt")).unwrap(), "x".repeat(10));
    assert_eq!(Record::open(&folder).unwrap(), *record);
    assert_eq!(
        (record.app.as_str(), &record.note, record.outcome.outputs["result"].bytes),
        ("gear-comp", &note, 10)
    );
    // the application finds the key by itself
    assert_eq!(jobs.key(&asked).unwrap(), record.key);

    // the same request finds the result; `again` and another request make a new one in its place
    let start = |asked: &Request, again: bool| {
        let run = jobs.start(asked.clone(), &folder, Options { again, ..options.clone() });
        let State::Done(record) = end(&run) else { panic!("{:?}", run.status()) };
        (run.status().reused, record)
    };
    assert_eq!(start(&asked, false), (true, record.clone()));
    assert!(!start(&asked, true).0);
    let (reused, other) = start(&request("slow", json!({ "steps": 2 })), false);
    assert!(!reused && other.key != record.key);
    assert_eq!(std::fs::read_to_string(folder.join("result.txt")).unwrap(), "xx");

    // a result that lost a part is no result
    std::fs::write(folder.join("result.txt"), "x").unwrap();
    assert!(Record::open(&folder).unwrap_err().contains("bytes"));
    assert!(!start(&request("slow", json!({ "steps": 2 })), false).0);
}

#[test]
fn a_cancel_stops_the_work_and_leaves_nothing() {
    let (t, jobs) = (TempDir::new("jobs"), jobs());
    let marker = t.join("marker");
    let long = |marker: &Path| request("slow", json!({ "steps": 5000, "marker": marker }));
    let run = jobs.start(long(&marker), &t.join("a/a"), Options::default());
    let other = jobs.start(request("slow", json!({ "steps": 40 })), &t.join("b"), Options::default());
    running(&run);
    run.cancel();
    let mut states = Vec::new();
    assert_eq!(run.wait(|s| states.push(s.state.clone())), State::Cancelled);
    assert!(states.contains(&State::Cancelling), "{states:?}");
    until("the remote work is taken off", || marker.exists());
    assert_nothing_left(&t.join("a/a"));
    // the other job of the same program goes on
    assert!(matches!(end(&other), State::Done(_)));

    // a result that was there stays when the job that would replace it is cancelled
    let run = jobs.start(long(Path::new("")), &t.join("b"), Options::default());
    running(&run);
    run.cancel();
    assert_eq!(end(&run), State::Cancelled);
    assert_eq!(Record::open(&t.join("b")).unwrap().settings["steps"], 40);

    // dropped, a job is cancelled
    let marker = t.join("marker2");
    let run = jobs.start(long(&marker), &t.join("c"), Options::default());
    running(&run);
    drop(run);
    until("the dropped job stops", || marker.exists());
}

#[test]
fn a_job_that_does_not_stop_is_stopped_with_its_program() {
    let (t, jobs) = (TempDir::new("jobs"), jobs());
    let options = Options {
        stop_limit: Duration::from_millis(300),
        ..Default::default()
    };
    let deaf = jobs.start(request("deaf", json!({})), &t.join("a"), options);
    let other = jobs.start(request("slow", json!({ "steps": 5000 })), &t.join("b"), Options::default());
    running(&deaf);
    running(&other);
    deaf.cancel();
    until("it says that it is stopping", || deaf.status().state == State::Cancelling);
    assert_eq!(end(&deaf), State::Cancelled, "never a failure");
    let (code, why) = failure(&other);
    assert!(code == Code::Crashed && why.contains("another of its jobs"), "{why}");
    assert_nothing_left(&t.join("a"));
    assert_nothing_left(&t.join("b"));
    // the program starts anew for the next one
    assert!(matches!(
        end(&jobs.start(request("slow", json!({})), &t.join("b"), Options::default())),
        State::Done(_)
    ));
}

#[test]
fn a_crash_is_a_failure_and_its_half_result_is_not_seen() {
    let (t, jobs) = (TempDir::new("jobs"), jobs());
    let (code, why) = failure(&jobs.start(request("crash", json!({})), &t.join("a"), Options::default()));
    assert!(code == Code::Crashed && why.contains("the cable was pulled"), "{why}");
    assert_nothing_left(&t.join("a"));
    let (code, why) = failure(&jobs.start(request("panic", json!({})), &t.join("a"), Options::default()));
    assert!(code == Code::Failed && why.contains("a bug"), "{why}");
    assert_nothing_left(&t.join("a"));
}

#[test]
fn what_is_not_what_the_task_gives_is_refused() {
    let (t, jobs) = (TempDir::new("jobs"), jobs());
    for (how, says) in [
        ("missing", "result.txt"),
        ("empty", "empty"),
        ("outside", "../temp/result.txt"),
        ("silent", "did not give the output \"result\""),
        ("extra", "not one of its outputs"),
    ] {
        let (code, why) = failure(&jobs.start(request("liar", json!({ "how": how })), &t.join("a"), Options::default()));
        assert!(code == Code::BadOutput && why.contains(says), "{how}: {why}");
        assert_nothing_left(&t.join("a"));
    }
}

#[test]
fn a_request_that_cannot_run_is_refused_with_the_fix() {
    let (t, jobs) = (TempDir::new("jobs"), jobs());
    std::fs::create_dir(t.join("mine")).unwrap();
    std::fs::write(t.join("mine/notes.txt"), "mine").unwrap();
    for (asked, folder, code, says) in [
        (request("nothing", json!({})), "a", Code::UnknownTask, "its tasks: slow, deaf"),
        (request("slow", json!({ "steps": 0 })), "a", Code::BadSetting, "from 1 to 10000"),
        (request("slow", json!({ "step": 1 })), "a", Code::BadSetting, "it has steps, marker"),
        (request("shut", json!({})), "a", Code::Unavailable, "Install it in the add-on's panel"),
        (
            serde_json::from_value(json!({ "task": "slow", "inputs": { "plate": { "path": "x" } } })).unwrap(),
            "a",
            Code::BadInput,
            "no input \"plate\"",
        ),
        (request("slow", json!({})), "mine", Code::BadFolder, "name a new folder"),
    ] {
        let (got, why) = failure(&jobs.start(asked, &t.join(folder), Options::default()));
        assert!(got == code && why.contains(says), "{why}");
    }
    assert!(!t.join("a").exists());
    assert_eq!(std::fs::read_to_string(t.join("mine/notes.txt")).unwrap(), "mine");
}

#[test]
fn a_job_runs_on_the_target_it_names_or_not_at_all() {
    let (t, jobs) = (TempDir::new("jobs"), jobs());
    let on = |target: &str| Request {
        target: target.into(),
        ..request("where", json!({}))
    };
    let run = |target: &str, folder: &str| {
        let run = jobs.start(on(target), &t.join(folder), Options::default());
        let State::Done(record) = end(&run) else { panic!("{:?}", run.status()) };
        (std::fs::read_to_string(t.join(folder).join("result.txt")).unwrap(), record)
    };
    let (place, default) = run("", "a");
    assert_eq!((place.as_str(), default.backend.as_str(), default.target.as_str()), ("here", "one", ""));
    let (place, cloud) = run("cloud", "b");
    assert_eq!((place.as_str(), cloud.backend.as_str(), cloud.target.as_str()), ("cloud", "one", "cloud"));
    assert_ne!(default.key, cloud.key);

    for (target, code, says) in [
        ("shut-cloud", Code::Unavailable, "a person allows it in the add-on's panel"),
        ("away", Code::Unavailable, "No answer from (address) (Start it)"),
        ("moon", Code::UnknownTarget, "name one of these: here, cloud, shut-cloud, away"),
    ] {
        let (got, why) = failure(&jobs.start(on(target), &t.join("c"), Options::default()));
        assert!(got == code && why.contains(says), "{why}");
        assert_nothing_left(&t.join("c"));
    }
    // made where the target answers, a result is used where it does not
    let key = jobs.key(&on("away")).unwrap();
    let mut made = (*cloud).clone();
    made.key = key;
    std::fs::write(t.join("b/job.json"), serde_json::to_vec(&made).unwrap()).unwrap();
    let there = jobs.start(on("away"), &t.join("b"), Options::default());
    assert!(matches!(end(&there), State::Done(_)) && there.status().reused);

    // the default has another engine since the list: the job does not run under the old key, and
    // the list is made again by itself
    let (_, why) = failure(&jobs.start(request("shift", json!({})), &t.join("c"), Options::default()));
    assert!(why.starts_with("The server (address) has"), "{why}");
    let (code, why) = failure(&jobs.start(request("where", json!({})), &t.join("c"), Options::default()));
    assert!(code == Code::TaskChanged, "{why}");
    let (place, record) = run("", "c");
    assert_eq!((place.as_str(), record.backend.as_str()), ("here", "two"));
    assert_ne!(record.key, default.key);
}

#[test]
fn a_record_names_no_place_and_no_address() {
    let (t, jobs) = (TempDir::new("jobs"), jobs());
    let look = t.join("warm.cube");
    std::fs::write(&look, "LUT").unwrap();
    let run = jobs.start(request("secret", json!({ "look": look })), &t.join("a"), Options::default());
    assert!(matches!(end(&run), State::Done(_)), "{:?}", run.status());
    let text = std::fs::read_to_string(t.join("a/job.json")).unwrap();
    for hidden in ["token", "127.0.0.1", "models.example", "gear-addon-test"] {
        assert!(!text.contains(hidden), "{hidden} in {text}");
    }
    assert!(text.contains("warm.cube") && text.contains("(address)"), "{text}");
}

#[test]
fn two_that_want_the_same_result_make_it_once() {
    let (t, first, second) = (TempDir::new("jobs"), jobs(), jobs());
    let asked = request("slow", json!({ "steps": 50 }));
    second.wait_listing().unwrap();
    let a = first.start(asked.clone(), &t.join("a"), Options::default());
    running(&a);
    let b = second.start(asked, &t.join("a"), Options::default());
    until("the second waits", || b.status().progress.stage == Stage::Waiting);
    assert!(matches!(end(&a), State::Done(_)) && matches!(end(&b), State::Done(_)));
    assert_eq!((a.status().reused, b.status().reused), (false, true));

    // one that waits can be cancelled, and any job by its folder
    let long = request("slow", json!({ "steps": 5000 }));
    let a = first.start(long.clone(), &t.join("a"), Options::default());
    running(&a);
    let b = second.start(long, &t.join("a"), Options::default());
    until("the second waits", || b.status().progress.stage == Stage::Waiting);
    b.cancel();
    assert_eq!(end(&b), State::Cancelled);
    assert_eq!(a.status().state, State::Running);
    assert!(cancel(&t.join("a"), Duration::from_secs(10)).unwrap());
    assert_eq!(end(&a), State::Cancelled);
    assert!(!cancel(&t.join("a"), Duration::from_secs(10)).unwrap(), "nothing is made there any more");
}

#[test]
fn a_file_becomes_a_task_and_the_list_follows() {
    let (t, jobs) = (TempDir::new("jobs"), jobs());
    let before = jobs.wait_listing().unwrap().tasks.len();
    let file = t.join("mine.txt");
    std::fs::write(&file, "no name").unwrap();
    assert!(jobs.import(&file).unwrap_err().to_string().contains("no name on its first line"));
    std::fs::write(&file, "Mine\nforget me").unwrap();
    assert_eq!(jobs.import(&file).unwrap(), ["mine"]);
    let tasks = jobs.wait_listing().unwrap().tasks.clone();
    assert_eq!(tasks.len(), before + 1);

    // changed since it was listed: the scene's hash says so before anything runs
    let old = tasks.last().unwrap().hash.clone();
    std::fs::write(&file, "Mine\nforget it").unwrap();
    jobs.import(&file).unwrap();
    let stale = Request {
        hash: old,
        ..request("mine", json!({}))
    };
    assert_eq!(failure(&jobs.start(stale, &t.join("a"), Options::default())).0, Code::TaskChanged);

    // it goes by itself: the application is told without asking
    let run = jobs.start(request("mine", json!({})), &t.join("a"), Options::default());
    assert!(matches!(end(&run), State::Done(_)), "{:?}", run.status());
    until("the list is short again", || jobs.listing().unwrap().tasks.len() == before);
}

fn copy(fingerprint: &str) -> Request {
    let asked = json!({ "task": "copy", "inputs": { "words": {} }, "fingerprints": { "words": fingerprint } });
    serde_json::from_value(asked).unwrap()
}

#[test]
fn a_result_made_elsewhere_is_used_whatever_is_set_up_here() {
    let (t, jobs) = (TempDir::new("jobs"), jobs());
    let listing = jobs.wait_listing().unwrap();
    let folder = t.join("a");
    let State::Done(made) = end(&jobs.start(request("where", json!({})), &folder, Options::default())) else {
        panic!()
    };
    // as a studio's machine made it: a target this one has not, and a default with another engine
    for asked in [
        Request {
            target: "studio-box".into(),
            backend: "one".into(),
            ..request("where", json!({}))
        },
        Request {
            backend: "zero".into(),
            ..request("where", json!({}))
        },
    ] {
        let mut record = (*made).clone();
        record.key = job::key_as_asked("test.jobs", &listing, &asked).unwrap();
        std::fs::write(folder.join("job.json"), serde_json::to_vec(&record).unwrap()).unwrap();
        let there = jobs.start(asked.clone(), &folder, Options::default());
        assert!(matches!(end(&there), State::Done(_)) && there.status().reused, "{:?}", there.status());
        assert_eq!(there.status().key, record.key);
        // not there, it is refused as before, and nothing is left
        let (code, why) = failure(&jobs.start(asked, &t.join("b"), Options::default()));
        assert!(matches!(code, Code::UnknownTarget | Code::TaskChanged), "{why}");
        assert_nothing_left(&t.join("b"));
    }
}

#[test]
fn inputs_are_written_by_the_one_that_makes_the_result_only() {
    let (t, first, second) = (TempDir::new("jobs"), jobs(), jobs());
    let folder = t.join("a");
    let writes = Arc::new(AtomicUsize::new(0));
    let writing = |words: PathBuf| Options {
        prepare: Some(Arc::new({
            let writes = writes.clone();
            move |inputs: &mut BTreeMap<String, Media>, step: &Preparing| {
                writes.fetch_add(1, Ordering::SeqCst);
                step.progress(0, 1, Message::new("writing", "Writing the words", Value::Null));
                std::thread::sleep(Duration::from_millis(300));
                step.go()?;
                std::fs::write(&words, "hello")?;
                inputs.get_mut("words").unwrap().path = words.display().to_string();
                Ok(())
            }
        })),
        ..Default::default()
    };
    second.wait_listing().unwrap();
    let a = first.start(copy("scene:1"), &folder, writing(t.join("one.txt")));
    until("the first writes", || a.status().progress.message.id == "writing");
    let b = second.start(copy("scene:1"), &folder, writing(t.join("two.txt")));
    until("the second waits", || b.status().progress.stage == Stage::Waiting);
    assert!(matches!(end(&a), State::Done(_)) && matches!(end(&b), State::Done(_)));
    assert_eq!((a.status().reused, b.status().reused, writes.load(Ordering::SeqCst)), (false, true, 1));
    assert_eq!(std::fs::read_to_string(folder.join("result.txt")).unwrap(), "hello");
    assert!(!t.join("two.txt").exists());

    // its error ends the job with its words; without it, a file that is not there is refused
    let failing = Options {
        prepare: Some(Arc::new(|_: &mut BTreeMap<String, Media>, _: &Preparing| {
            Err(Fault::new(Code::BadInput, "the plate could not be exported", "free some space"))
        })),
        ..Default::default()
    };
    let (code, why) = failure(&first.start(copy("scene:2"), &t.join("b"), failing));
    assert!(
        code == Code::BadInput && why.contains("could not be exported") && why.contains("free some space"),
        "{why}"
    );
    assert_nothing_left(&t.join("b"));
    let (code, why) = failure(&first.start(copy("scene:2"), &t.join("b"), Options::default()));
    assert!(code == Code::BadInput && why.contains("names no file"), "{why}");
    // it sets paths, and nothing else of the key
    let lying = Options {
        prepare: Some(Arc::new(|inputs: &mut BTreeMap<String, Media>, _: &Preparing| {
            inputs.get_mut("words").unwrap().space = "srgb".into();
            Ok(())
        })),
        ..Default::default()
    };
    let (code, why) = failure(&first.start(copy("scene:2"), &t.join("b"), lying));
    assert!(code == Code::BadInput && why.contains("not only their paths"), "{why}");
}

#[test]
fn a_result_being_read_is_replaced_once_it_is_let_go() {
    let (t, jobs) = (TempDir::new("jobs"), jobs());
    let folder = t.join("k/result");
    let slow = |steps: u32, options: Options| jobs.start(request("slow", json!({ "steps": steps })), &folder, options);
    assert!(matches!(end(&slow(3, Options::default())), State::Done(_)));
    let reading = std::fs::File::open(folder.join("result.txt")).unwrap();
    let run = slow(40, Options::default());
    if cfg!(windows) {
        until("it waits for the reader", || run.status().progress.message.id == "waiting-for-readers");
    }
    drop(reading);
    assert!(matches!(end(&run), State::Done(_)), "{:?}", run.status());
    assert_eq!(std::fs::read_to_string(folder.join("result.txt")).unwrap().len(), 40);

    // one that is not let go in time: the new result is kept, and goes in place later
    let reading = std::fs::File::open(folder.join("result.txt")).unwrap();
    let run = slow(
        7,
        Options {
            publish_limit: Duration::from_millis(500),
            ..Default::default()
        },
    );
    if cfg!(windows) {
        let (code, why) = failure(&run);
        assert!(code == Code::BadFolder && why.contains("is kept beside it"), "{why}");
        drop(reading);
        assert_eq!(sweep(&t.join("k")).unwrap(), 1);
    } else {
        assert!(matches!(end(&run), State::Done(_)));
        drop(reading);
    }
    assert_eq!(std::fs::read_to_string(folder.join("result.txt")).unwrap().len(), 7);
    let again = slow(7, Options::default());
    assert!(matches!(end(&again), State::Done(_)) && again.status().reused);
    assert_ne!(Record::open(&folder).unwrap().run, "");
}

#[test]
fn a_sweep_takes_off_what_stopped_jobs_left() {
    let (t, jobs) = (TempDir::new("jobs"), jobs());
    let left = t.join("k/.gear-jobs/old.part-1-2-0/out");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join("f.exr"), vec![0u8; 1 << 16]).unwrap();
    let run = jobs.start(request("slow", json!({ "steps": 1 })), &t.join("k/new"), Options::default());
    assert!(matches!(end(&run), State::Done(_)));
    assert_eq!(sweep(&t.join("k")).unwrap(), 2);
    assert_nothing_left(&t.join("k/old"));
    assert!(Record::open(&t.join("k/new")).is_ok());
}

#[test]
fn the_temp_folder_can_be_on_another_disk() {
    let (t, jobs) = (TempDir::new("jobs"), jobs());
    let options = Options {
        temp: Some(t.join("local")),
        ..Default::default()
    };
    let run = jobs.start(request("slow", json!({ "steps": 2 })), &t.join("shared/a"), options);
    assert!(matches!(end(&run), State::Done(_)), "{:?}", run.status());
    let left: Vec<_> = std::fs::read_dir(t.join("local")).into_iter().flatten().flatten().collect();
    assert!(left.is_empty(), "{left:?}");
}
