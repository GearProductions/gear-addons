//! Both sides of a command, with the real pipes and no window.

#[path = "../../gear-addon/tests/common/mod.rs"]
mod common;

use common::{write, TempDir};
use gear_addon::{App, Manifest, Platform, Roots, Store};
use gear_addon_live::host::{AppInfo, Call, Session};
use gear_addon_live::wire::Input;
use gear_addon_live::{commands, json, CommandError, CommandResult, CommandSpec, Value};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

const PROGRAM: &str = env!("CARGO_BIN_EXE_gear-addon-test-program");
const LIMIT: Duration = Duration::from_secs(10);

fn manifest() -> String {
    let platform = Platform::current().unwrap().key();
    let mut source = format!(
        r#"manifest = 1
[addon]
id = "test.cut"
name = "Cut"
category = "review"
version = "1.0.0"
license = "MIT"
publisher = "Test"
[[provides]]
kind = "program"
apps = ["gear-comp"]
[provides.files]
{platform} = "cut{}"
[[provides.command]]
id = "echo"
name = "Echo"
summary = "Read back the arguments"
changes = true
[[provides.command.setting]]
id = "to"
name = "Direction"
kind = "choice"
options = ["next", "previous"]
[[provides.command.setting]]
id = "steps"
name = "Steps"
kind = "integer"
min = 1
max = 3
default = 1
[[provides.command.setting]]
id = "note"
name = "Note"
kind = "text"
optional = true
[[provides.command]]
id = "open"
summary = "Open a scene and seek"
schema = "schemas/open.json"
"#,
        std::env::consts::EXE_SUFFIX
    );
    for id in ["increment", "refuse", "plain", "bad", "crash", "wait", "unimplemented"] {
        source.push_str(&format!("[[provides.command]]\nid = \"{id}\"\nsummary = \"Test {id}\"\n"));
    }
    source
}

fn schema() -> Value {
    json!({"type": "object", "oneOf": [{"required":["offset"]},{"required":["start"]}], "properties":{"offset":{"type":"integer"}}})
}

fn store(temp: &TempDir) -> Store {
    let dir = temp.join("dev");
    write(&dir.join("addon.toml"), manifest());
    write(&dir.join("schemas/open.json"), schema().to_string());
    std::fs::copy(PROGRAM, dir.join(format!("cut{}", std::env::consts::EXE_SUFFIX))).unwrap();
    Store::with_roots(
        App::new("gear-comp", "1.0.0", temp.path()).unwrap(),
        Roots {
            dev: vec![dir],
            user: Some(temp.join("user")),
            bundled: None,
        },
    )
}

struct Host {
    session: Session,
    commands: Vec<CommandSpec>,
    news: Receiver<()>,
}

impl Host {
    fn new() -> Self {
        let session = Session::new(Path::new(PROGRAM), AppInfo::default());
        let (tx, news) = channel();
        session.on_news(move || {
            let _ = tx.send(());
        });
        let commands = Manifest::parse(&manifest()).unwrap().provides.remove(0).commands;
        Self { session, commands, news }
    }

    fn call(&self, name: &str, args: Value) -> CommandResult {
        self.session.command(&self.commands, name, &args, LIMIT)
    }

    fn open(&self) -> std::thread::JoinHandle<CommandResult> {
        let session = self.session.clone();
        let commands = self.commands.clone();
        std::thread::spawn(move || session.command(&commands, "open", &json!({"offset":-5}), LIMIT))
    }

    fn next(&self, method: &str) -> Call {
        let start = Instant::now();
        loop {
            for (paint, _) in self.session.take_paints(1) {
                self.session.shown(1, paint.seq);
            }
            let mut calls = self.session.take_calls();
            if let Some(call) = calls.pop() {
                assert!(calls.is_empty());
                assert_eq!(call.method, method);
                return call;
            }
            self.news.recv_timeout(LIMIT.saturating_sub(start.elapsed())).unwrap();
        }
    }
}

#[test]
fn the_application_lists_without_starting_and_dispatches_on_the_panels_session() {
    let temp = TempDir::new("commands");
    let store = store(&temp);
    let [list, run] = commands::table();
    assert_eq!(list.name, "addon_commands");
    assert_eq!(run.name, "addon_command");
    assert_eq!(run.schema["required"], json!(["addon", "command", "arguments"]));
    let catalog = || commands::run(&store, &list.name, &json!({}), LIMIT, |_, _| panic!("started for a list")).unwrap();
    let result = catalog();
    let addon = &result["addons"][0];
    assert_eq!(addon["id"], "test.cut");
    assert_eq!(addon["name"], "Cut");
    let echo = &addon["commands"][0];
    assert_eq!(echo["name"], "echo");
    assert_eq!(echo["title"], "Echo");
    assert!(addon["commands"][1].get("title").is_none());
    assert_eq!(echo["summary"], "Read back the arguments");
    assert_eq!(echo["changes"], true);
    assert_eq!(echo["schema"]["required"], json!(["to"]));
    assert_eq!(echo["schema"]["additionalProperties"], false);
    assert_eq!(echo["schema"]["properties"]["to"]["enum"], json!(["next", "previous"]));
    assert_eq!(echo["schema"]["properties"]["note"], json!({"type":"string","title":"Note"}));
    assert_eq!(
        echo["schema"]["properties"]["steps"],
        json!({"type":"integer","minimum":1.0,"maximum":3.0,"title":"Steps","default":1})
    );
    assert_eq!(addon["commands"][1]["schema"], schema());
    assert_eq!(addon["commands"][1]["changes"], false);
    let session = Session::new(&temp.join(&format!("dev/cut{}", std::env::consts::EXE_SUFFIX)), AppInfo::default());
    let dispatch = |name| {
        commands::run(
            &store,
            &run.name,
            &json!({"addon":"test.cut","command":name,"arguments":{}}),
            LIMIT,
            |_, _| session.clone(),
        )
    };
    assert_eq!(dispatch("echo").unwrap_err().code, "bad_argument");
    assert_eq!(session.process(), None);
    assert_eq!(dispatch("increment").unwrap()["count"], 1);
    assert_eq!(dispatch("increment").unwrap()["count"], 2);
    assert_eq!(
        dispatch("refuse").unwrap_err(),
        CommandError::new("no_clip", "No clip").hint("Select a clip")
    );
    store.set_enabled("test.cut", false).unwrap();
    assert_eq!(catalog(), json!({"addons":[]}));
    assert_eq!(dispatch("increment").unwrap_err().code, "unknown_addon");
}

#[test]
fn a_damaged_add_on_is_named_and_does_not_hide_the_others() {
    let temp = TempDir::new("damaged");
    let mut store = store(&temp);
    let other = temp.join("other");
    write(&other.join("addon.toml"), manifest().replace("test.cut", "test.other"));
    write(&other.join("schemas/open.json"), "{ not json");
    std::fs::copy(PROGRAM, other.join(format!("cut{}", std::env::consts::EXE_SUFFIX))).unwrap();
    store.roots.dev.push(other);
    let answer = commands::run(&store, "addon_commands", &json!({}), LIMIT, |_, _| panic!("started for a list")).unwrap();
    let find = |id: &str| answer["addons"].as_array().unwrap().iter().find(|a| a["id"] == id).unwrap().clone();
    assert!(find("test.cut")["error"].is_null());
    assert_eq!(find("test.cut")["commands"][0]["name"], "echo");
    assert_eq!(find("test.other")["commands"], json!([]));
    assert!(find("test.other")["error"]["error"].as_str().unwrap().contains("schemas/open.json"));
}

#[test]
fn checks_precede_start_and_only_objects_come_back() {
    let h = Host::new();
    for (args, key) in [
        (json!({}), "to"),
        (json!({"to":1}), "to"),
        (json!({"to":"now"}), "to"),
        (json!({"to":"next", "steps":0}), "steps"),
        (json!({"to":"next", "steps":1.5}), "steps"),
        (json!({"to":"next", "note":null}), "note"),
        (json!({"to":"next", "other":1}), "other"),
    ] {
        let error = h.call("echo", args).unwrap_err();
        assert_eq!(error.code, "bad_argument");
        assert!(error.error.contains(key));
    }
    assert_eq!(h.call("open", json!([])).unwrap_err().code, "bad_argument");
    assert_eq!(h.call("missing", json!({})).unwrap_err().code, "unknown_command");
    assert_eq!(h.session.process(), None);
    assert_eq!(h.call("echo", json!({"to":"next"})).unwrap(), json!({"to":"next", "steps":1}));
    assert_eq!(
        h.call("echo", json!({"to":"next","note":""})).unwrap(),
        json!({"to":"next","steps":1,"note":""})
    );
    assert_eq!(h.call("unimplemented", json!({})).unwrap_err().code, "unknown_command");
    assert_eq!(h.call("bad", json!({})).unwrap_err().code, "bad_answer");
    assert_eq!(h.call("plain", json!({})).unwrap_err(), CommandError::new("failed", "no selection"));
    assert_eq!(h.call("wait", json!({})).unwrap_err().code, "timeout");
}

#[test]
fn during_a_callback_another_command_runs_and_the_panel_draws_its_new_state() {
    let h = Host::new();
    let s = &h.session;
    s.set_state(&json!({"document":"old.comp"}));
    let first = h.open();
    let open = h.next("command");
    assert_eq!(open.command().unwrap(), ("open", &json!({"offset": -5})));
    let input = Input {
        size: [320.0, 200.0],
        pixels_per_point: 1.0,
        ..Default::default()
    };
    assert!(s.send_input(1, "counter", input));
    assert_eq!(h.next("drawn").params["count"], 0);
    assert_eq!(h.call("increment", json!({})).unwrap()["count"], 1);
    assert_eq!(h.next("drawn").params["count"], 1);
    s.close_view(1);
    s.answer(open.id, Ok((json!({}), vec![])));
    s.set_state(&json!({"document":null}));
    assert_eq!(h.call("increment", json!({})).unwrap()["count"], 2);
    assert!(s.take_calls().is_empty());
    s.set_state(&json!({"document":"new.comp"}));
    let seek = h.next("command");
    assert_eq!(seek.command().unwrap(), ("seek", &json!({"document":"new.comp"})));
    s.answer(seek.id, Ok((json!({"frame":42}), vec![])));
    assert_eq!(first.join().unwrap().unwrap(), json!({"frame":42}));

    let refused = h.open();
    let error = CommandError::new("cancelled", "Open cancelled").hint("Choose a scene");
    s.answer(h.next("command").id, Err(error.clone()));
    assert_eq!(refused.join().unwrap(), Err(error));

    let malformed = h.open();
    s.answer(h.next("command").id, Ok((json!([]), vec![])));
    assert_eq!(malformed.join().unwrap().unwrap_err().code, "bad_answer");
}

#[test]
fn a_timeout_leaves_the_program_running_and_a_crash_answers_every_call() {
    let h = Host::new();
    let s = &h.session;
    assert_eq!(h.call("increment", json!({})).unwrap()["count"], 1);
    let error = s.command(&h.commands, "open", &json!({}), Duration::from_millis(50)).unwrap_err();
    assert_eq!(error.code, "timeout");
    s.answer(h.next("command").id, Err("too late".into()));
    assert_eq!(h.call("increment", json!({})).unwrap()["count"], 2);
    let open = h.open();
    h.next("command");
    assert_eq!(h.call("crash", json!({})).unwrap_err().code, "program_ended");
    assert_eq!(open.join().unwrap().unwrap_err().code, "program_ended");
    assert_eq!(h.call("increment", json!({})).unwrap()["count"], 1);
}

fn tool(temp: &TempDir, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gear-addon"));
    command
        .arg("command")
        .args(args)
        .arg("--root")
        .arg(temp.join("user"))
        .env("GEAR_ADDONS", temp.join("dev"));
    command
}

#[test]
fn the_tool_returns_json_and_only_the_application_call_needs_an_application() {
    let temp = TempDir::new("cli");
    let store = store(&temp);
    let cli = |args: &[&str], code| {
        let out = tool(&temp, args).output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let all = cli(&["list"], 0);
    assert_eq!(all, cli(&["list", "test.cut"], 0));
    assert_eq!(all["addons"][0]["commands"][1]["schema"], schema());
    assert_eq!(cli(&["list", "--app", "gear-view"], 0), json!({"addons":[]}));
    assert_eq!(
        cli(&["run", "test.cut", "echo", "--set", "to=next", "--set", "steps=2"], 0),
        json!({"to":"next","steps":2})
    );
    assert_eq!(cli(&["run", "test.cut", "echo"], 1)["code"], "bad_argument");
    assert_eq!(cli(&["run", "test.cut", "open", "--set", "offset=-7"], 1)["code"], "no_application");
    assert_eq!(
        cli(&["run", "test.cut", "refuse"], 1),
        json!({"code":"no_clip","error":"No clip","hint":"Select a clip"})
    );
    assert_eq!(cli(&["run", "test.cut", "wait", "--timeout", "0.01"], 1)["code"], "timeout");
    for args in [
        &["run", "test.cut", "increment", "--steps", "-"][..],
        &["run", "test.cut", "--steps", "-", "--set", "to=next"],
        &["run", "test.cut", "increment", "--keep-going"],
    ] {
        assert_eq!(cli(args, 1)["code"], "bad_argument");
    }
    store.set_enabled("test.cut", false).unwrap();
    assert_eq!(cli(&["list"], 0), json!({"addons":[]}));
    assert_eq!(cli(&["run", "test.cut", "increment"], 1)["code"], "unknown_addon");
}

#[test]
fn steps_share_a_session_and_a_refusal_counts_even_when_the_tool_keeps_going() {
    let temp = TempDir::new("steps");
    store(&temp);
    let file = temp.join("steps.json");
    let run = |steps: Value, args: &[&str], code| {
        write(&file, steps.to_string());
        let mut command = tool(&temp, &["run", "test.cut"]);
        command.arg("--steps");
        if args.contains(&"-") {
            command.stdin(Stdio::from(std::fs::File::open(&file).unwrap()));
        } else {
            command.arg(&file);
        }
        let out = command.args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    let increment = json!({"command":"increment","arguments":{}});
    let first = json!({"command":"increment","result":{"count":1}});
    let second = json!({"command":"increment","result":{"count":2}});
    let steps = json!([increment, {"command":"refuse","arguments":{}}, increment]);
    let refused = json!({"command":"refuse","error":{"code":"no_clip","error":"No clip","hint":"Select a clip"}});
    assert_eq!(run(steps.clone(), &[], 1), [first.clone(), refused.clone()]);
    assert_eq!(run(steps, &["-", "--keep-going"], 1), [first.clone(), refused, second]);
    let echo = json!({"command":"echo","arguments":{"to":"next","note":"cut"}});
    assert_eq!(
        run(json!([increment, echo]), &[], 0),
        [first, json!({"command":"echo","result":{"to":"next","steps":1,"note":"cut"}})]
    );
    let wait = json!({"command":"wait","arguments":{}});
    let timeout = json!({"command":"wait","error":{"code":"timeout","error":"timed out waiting for \"wait\""}});
    assert_eq!(
        run(json!([wait, wait]), &["--timeout", "0.01", "--keep-going"], 1),
        [timeout.clone(), timeout]
    );
    for (bad, code) in [
        (json!({"command":"missing","arguments":{}}), "unknown_command"),
        (json!({"command":"echo","arguments":{"to":"now"}}), "bad_argument"),
        (json!({"command":"increment","arguments":[]}), "bad_argument"),
        (json!({"command":"increment"}), "bad_argument"),
    ] {
        let lines = run(json!([increment, bad]), &["--keep-going"], 1);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["code"], code);
    }
}
