//! `gear-addon job`, end to end: the way a script or an agent runs a job with no application.

#[path = "../../gear-addon/tests/common/mod.rs"]
mod common;

use common::{write, TempDir};
use gear_addon_live::{json, Value};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A folder of add-ons with the test program's in it.
fn addon(temp: &TempDir) {
    let name = format!("bin/jobs{}", std::env::consts::EXE_SUFFIX);
    let platform = gear_addon::Platform::current().map(|p| p.key().to_string()).unwrap();
    let manifest = format!(
        "manifest = 1\n[addon]\nid = \"test.jobs\"\nname = \"Test jobs\"\nversion = \"1.0.0\"\ncategory = \"pipeline\"\npublisher = \"Test\"\nlicense = \"MIT\"\n\
         source = \"https://example.org/source\"\n[[provides]]\nkind = \"program\"\napps = [\"gear-comp\"]\n\
         [provides.files]\n{platform} = \"{name}\"\n[provides.jobs]\nname = \"Test jobs\"\n"
    );
    write(&temp.join("dev/jobs/addon.toml"), manifest);
    let program = temp.join("dev/jobs").join(&name);
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_gear-addon-test-program"), program).unwrap();
}

fn command(temp: &TempDir, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_gear-addon"));
    c.arg("job").args(args).arg("--root").arg(temp.join("none"));
    c.env("GEAR_ADDONS", temp.join("dev")).current_dir(temp.path());
    c
}

/// Runs the tool; gives its exit code, its lines and its standard error.
fn job(temp: &TempDir, args: &[&str]) -> (i32, Vec<Value>, String) {
    let out = command(temp, args).output().unwrap();
    let lines = String::from_utf8(out.stdout).unwrap();
    let lines = lines.lines().map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")));
    (
        out.status.code().unwrap(),
        lines.collect(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let t0 = Instant::now();
    while !done() {
        assert!(t0.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn tasks_are_listed_described_and_run() {
    let t = TempDir::new("jobcli");
    addon(&t);
    let (code, lines, err) = job(&t, &["list"]);
    assert_eq!((code, lines.len()), (0, 10), "{err}");
    let shut = lines.iter().find(|l| l["task"] == "shut").unwrap();
    assert!(shut["available"] == false && shut["unavailable"]["person"] == true);
    assert_eq!(lines[0]["outputs"], json!({ "result": "mesh" }));
    assert_eq!(job(&t, &["list", "test.jobs", "--gives", "clip"]).1.len(), 0);
    assert_eq!(job(&t, &["describe", "test.jobs", "slow"]).1[0]["settings"][0]["max"], 10000.0);

    // what would run, and its key, before running it
    let (_, planned, _) = job(&t, &["run", "test.jobs", "slow", "--set", "steps=4", "--check"]);
    assert_eq!(planned[0]["request"]["settings"], json!({ "steps": 4, "marker": "" }));
    let (code, lines, err) = job(&t, &["run", "test.jobs", "slow", "--set", "steps=4", "-o", "out"]);
    let last = lines.last().unwrap();
    assert_eq!((code, &last["state"], &last["reused"]), (0, &json!("done"), &json!(false)), "{err}");
    assert_eq!(last["result"]["key"], planned[0]["key"]);
    assert!(lines[0]["state"] == "running" && lines[0]["progress"]["stage"].is_string());
    assert_eq!(std::fs::read_to_string(t.join("out/result.txt")).unwrap(), "xxxx");
    assert_eq!(job(&t, &["result", "out"]).1[0], last["result"]);

    // where it can run, and where it did
    let (_, targets, _) = job(&t, &["targets", "test.jobs"]);
    let shown: Vec<_> = targets
        .iter()
        .map(|l| (l["id"].as_str().unwrap(), l["default"] == true, l["available"] == true))
        .collect();
    assert_eq!(
        shown,
        [
            ("here", true, true),
            ("cloud", false, true),
            ("shut-cloud", false, false),
            ("away", false, false)
        ]
    );
    let (_, lines, _) = job(&t, &["run", "test.jobs", "where", "--target", "cloud", "-o", "where"]);
    assert_eq!(lines.last().unwrap()["result"]["target"], "cloud");

    // a request from a file, that the options add to
    write(&t.join("r.json"), json!({ "settings": { "steps": 9 } }).to_string());
    let (_, lines, _) = job(&t, &["run", "test.jobs", "slow", "--job", "r.json", "--set", "steps=4", "-o", "out"]);
    assert_eq!(lines.last().unwrap()["reused"], true);

    write(&t.join("mine.txt"), "Mine\nhello");
    assert_eq!(job(&t, &["import", "test.jobs", "mine.txt"]).1, [json!({ "tasks": ["mine"] })]);
}

#[test]
fn a_refusal_and_a_failure_say_why_and_what_to_do() {
    let t = TempDir::new("jobcli");
    addon(&t);
    // no word of a request gives leave to send pictures outside
    write(&t.join("leave.json"), json!({ "target": "shut-cloud", "allowed": true }).to_string());
    for (args, code, says) in [
        (
            &["run", "test.jobs", "slow", "--job", "leave.json", "-o", "out"][..],
            "failed",
            "a request has no \"allowed\"",
        ),
        (
            &["run", "test.jobs", "slow", "--target", "shut-cloud", "-o", "out"],
            "unavailable",
            "a person allows it",
        ),
        (
            &["run", "test.jobs", "slow", "--target", "moon", "-o", "out"],
            "unknown_target",
            "here, cloud",
        ),
        (&["run", "test.jobs", "nothing", "-o", "out"], "unknown_task", "its tasks: slow"),
        (
            &["run", "test.jobs", "slow", "--set", "steps=many", "-o", "out"],
            "bad_setting",
            "a whole number from 1 to 10000",
        ),
        (&["run", "test.jobs", "slow", "--in", "a=b", "-o", "out"], "bad_input", "no input"),
        (
            &["run", "test.jobs", "shut", "-o", "out"],
            "unavailable",
            "Install it in the add-on's panel",
        ),
        (&["run", "test.jobs", "crash", "-o", "out"], "crashed", "the cable was pulled"),
        (&["run", "test.jobs", "slow"], "failed", "-o"),
        (&["run", "test.nothing", "slow"], "failed", "installed: test.jobs"),
        (&["result", "out"], "failed", "job.json"),
        (&["install"], "failed", "unknown command job install"),
        (&["list", "--takes", "film"], "failed", "picture, clip"),
    ] {
        let (exit, lines, err) = job(&t, args);
        let last = lines.last().unwrap();
        assert_eq!(
            (exit, &last["state"], last["fault"]["code"].as_str().unwrap()),
            (1, &json!("failed"), code),
            "{args:?}"
        );
        assert!(err.contains("gear-addon: ") && err.contains(says), "{args:?}: {err}");
    }
    assert!(!t.join("out").exists());
}

/// Starts a job that would take minutes, and waits until it works.
fn long(t: &TempDir, marker: &Path) -> Child {
    let marker_set = format!("marker={}", marker.display());
    let args = ["run", "test.jobs", "slow", "--set", "steps=9999", "--set", &marker_set, "-o", "out"];
    let child = command(t, &args).stdout(Stdio::null()).spawn().unwrap();
    let beside = t.join(".gear-jobs");
    until("the job writes", || {
        let parts = std::fs::read_dir(&beside).into_iter().flatten().flatten();
        parts.into_iter().any(|p| p.path().join("out/result.txt").is_file())
    });
    child
}

#[test]
fn a_job_is_cancelled_from_another_terminal() {
    let t = TempDir::new("jobcli");
    addon(&t);
    let mut child = long(&t, &t.join("marker"));
    assert_eq!(job(&t, &["cancel", "out"]).1, [json!({ "cancelled": true })]);
    assert_eq!(child.wait().unwrap().code(), Some(2));
    assert!(t.join("marker").exists() && !t.join("out").exists());
    assert_eq!(job(&t, &["cancel", "out"]).1, [json!({ "cancelled": false })]);
}

#[test]
fn a_job_ends_with_the_one_that_runs_it_and_leaves_no_result() {
    let t = TempDir::new("jobcli");
    addon(&t);
    let mut child = long(&t, &t.join("marker"));
    child.kill().unwrap();
    child.wait().unwrap();
    until("the program takes the remote work off by itself", || t.join("marker").exists());
    assert!(!t.join("out").exists());
    // the next one finds the lock free, and clears what was left
    let (code, _, err) = job(&t, &["run", "test.jobs", "slow", "-o", "out"]);
    assert_eq!(code, 0, "{err}");
    let left: Vec<_> = std::fs::read_dir(t.join(".gear-jobs"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(left, ["out.lock"]);
}
