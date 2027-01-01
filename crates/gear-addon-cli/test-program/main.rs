//! An add-on's program whose jobs behave badly in every way the tests need: it is built with the
//! feature `test-program` only.

use gear_addon_live::program::{App, Code, Fault, Job, Kind, Media, Message, Port, Program, Stage, Target, Task, Tasks};
use gear_addon_live::{json, CommandError, SettingSpec};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn text_out(task: Task) -> Task {
    task.output(Port::new(Kind::Mesh, "result", "Result", &["txt"]))
}

fn write(job: &Job, name: &str, text: &str) -> Result<(), Fault> {
    Ok(std::fs::write(job.out(name), text)?)
}

/// Copies a text setting into a file, once per step, one step every 20 ms.
fn slow(job: &Job) -> Result<(), Fault> {
    let steps = job.integer("steps") as usize;
    let marker = job.text("marker").to_string();
    if !marker.is_empty() {
        // stands for the work of a remote machine, which only this takes off it
        job.on_cancel(move || std::fs::write(marker, "taken off").unwrap());
    }
    for i in 0..steps {
        let message = Message::new("step", "Step {step} of {steps}", json!({ "step": i + 1, "steps": steps }));
        job.progress(Stage::Running, i, steps, message)?;
        write(job, "result.txt", &"x".repeat(i + 1))?;
        std::thread::sleep(Duration::from_millis(20));
    }
    job.give("result", Media::file("result.txt"));
    Ok(())
}

/// Says it is done with something wrong, as `how` says.
fn liar(job: &Job) -> Result<(), Fault> {
    let how = job.text("how");
    if how == "outside" {
        std::fs::write(job.temp().join("result.txt"), "x")?;
        job.give("result", Media::file("../temp/result.txt"));
        return Ok(());
    }
    if how != "missing" {
        write(job, "result.txt", if how == "empty" { "" } else { "x" })?;
    }
    if how != "silent" {
        job.give("result", Media::file("result.txt"));
    }
    if how == "extra" {
        job.give("other", Media::file("result.txt"));
    }
    Ok(())
}

/// Tasks read from files handed over: the file's first line is the name, the rest what it writes.
struct Files {
    known: Mutex<Vec<(Task, String)>>,
    app: Mutex<Option<App>>,
}

impl Tasks for Files {
    fn list(&self) -> Vec<Task> {
        self.known.lock().unwrap().iter().map(|t| t.0.clone()).collect()
    }

    fn started(&self, app: &App) {
        *self.app.lock().unwrap() = Some(app.clone());
    }

    fn import(&self, file: &Path) -> Result<Vec<String>, Fault> {
        let text = std::fs::read_to_string(file)?;
        let (name, words) = text.split_once('\n').ok_or("the file has no name on its first line")?;
        let task = text_out(Task::new(&name.to_lowercase(), name, words)).group("Imported");
        let id = task.id.clone();
        let mut known = self.known.lock().unwrap();
        known.retain(|t| t.0.id != id);
        known.push((task, words.to_string()));
        Ok(vec![id])
    }

    fn run(&self, job: &Job) -> Result<(), Fault> {
        let words = self.known.lock().unwrap().iter().find(|t| t.0.id == job.task().id).unwrap().1.clone();
        if words.starts_with("forget") {
            // what a folder of tasks does when the user removes a file
            self.known.lock().unwrap().clear();
            self.app.lock().unwrap().as_ref().unwrap().tasks_changed();
        }
        write(job, "result.txt", &words)?;
        job.give("result", Media::file("result.txt"));
        Ok(())
    }
}

/// The default target has another engine under it, and nobody has told the application.
static SHIFTED: AtomicBool = AtomicBool::new(false);

fn targets() -> Vec<Target> {
    let engine = if SHIFTED.load(Ordering::SeqCst) { "two" } else { "one" };
    let away = Target::new("away", "The farm", "two");
    vec![
        Target::new("here", "This computer", engine),
        Target::new("cloud", "A cloud", "one").sends_outside(true),
        Target::new("shut-cloud", "Another cloud", "one").sends_outside(false),
        away.unavailable("No answer from http://192.0.2.1:8188/queue", "Start it", true),
    ]
}

fn main() {
    let how = ["missing", "empty", "outside", "silent", "extra"];
    let mut pending = None;
    let counter = Arc::new(Mutex::new(0));
    let shown = counter.clone();
    let mut last = None;
    Program::new("Test program", "1.0.0")
        .panel("counter", move |ui, app| {
            let count = *shown.lock().unwrap();
            ui.label(count.to_string());
            if last != Some(count) {
                last = Some(count);
                app.call("drawn", json!({"count": count}));
            }
        })
        .command("increment", move |_, _| {
            let mut count = counter.lock().unwrap();
            *count += 1;
            Ok(json!({"count": *count}))
        })
        .command("echo", |args, _| Ok(args.clone()))
        .command("refuse", |_, _| Err(CommandError::new("no_clip", "No clip").hint("Select a clip")))
        .command("plain", |_, _| Err("no selection".into()))
        .command("bad", |_, _| Ok(json!(7)))
        .command("crash", |_, _| std::process::exit(3))
        .command("open", |args, app| {
            app.command("open", args.clone()).recv().unwrap()?;
            app.wait_for(Duration::from_secs(10), |s| s["document"] == "new.comp")?;
            let (answer, _) = app.command("seek", json!({"document": app.document()})).recv().unwrap()?;
            Ok(answer)
        })
        .command("wait", |_, app| {
            app.wait_for(Duration::from_millis(100), |_| false)?;
            Ok(json!({}))
        })
        .panel("commands", move |ui, app| {
            let answer = pending.get_or_insert_with(|| app.commands());
            let Ok(result) = answer.try_recv() else { return };
            match result {
                Ok((list, _)) if list.is_array() => {
                    let name = list[0]["name"].as_str().unwrap();
                    pending = Some(app.command(name, json!({ "file": app.document() })));
                }
                Ok((value, _)) => pending = Some(app.command("remove", value)),
                Err(error) => {
                    ui.label(&error.error);
                    app.call("report", json!({ "error": error, "document": app.document() }));
                }
            }
        })
        .task(
            text_out(Task::new("slow", "Slow", "1"))
                .setting(SettingSpec::integer("steps", "Steps", 3, 1, 10_000))
                .setting(SettingSpec::text("marker", "Marker", "")),
            slow,
        )
        .task(text_out(Task::new("deaf", "Deaf", "1")), |job| {
            job.progress(Stage::Running, 0, 0, "Not listening")?;
            std::thread::sleep(Duration::from_secs(30));
            Ok(())
        })
        .task(text_out(Task::new("crash", "Crash", "1")), |job| {
            write(job, "result.txt", "half of i")?;
            job.progress(Stage::Writing, 1, 2, "Writing")?;
            eprintln!("the cable was pulled");
            std::process::exit(3);
        })
        .task(text_out(Task::new("panic", "Panic", "1")), |_| panic!("a bug"))
        .task(
            text_out(Task::new("liar", "Liar", "1")).setting(SettingSpec::choice("how", "How", &how)),
            liar,
        )
        .task(
            text_out(Task::new("secret", "Secret", "1")).setting(SettingSpec::file("look", "Look", &["cube"])),
            |job| {
                write(job, "result.txt", "x")?;
                job.warn("The model came from https://user:token@models.example/x, not the usual one");
                job.meta("server", json!("http://127.0.0.1:8188"));
                job.give("result", Media::file("result.txt"));
                Ok(())
            },
        )
        .task(
            text_out(Task::new("shut", "Shut", "1")).unavailable("The engine is not installed", "Install it in the add-on's panel", true),
            |_| Err(Fault::new(Code::Failed, "it ran", "")),
        )
        .task(
            text_out(Task::new("copy", "Copy", "1")).input(Port::new(Kind::Mesh, "words", "Words", &["txt"])),
            |job| {
                let words = std::fs::read_to_string(&job.input("words")?.path)?;
                write(job, "result.txt", &words)?;
                job.give("result", Media::file("result.txt"));
                Ok(())
            },
        )
        .task(text_out(Task::new("where", "Where", "1")), |job| {
            write(job, "result.txt", &job.target().unwrap().id)?;
            job.give("result", Media::file("result.txt"));
            Ok(())
        })
        .task(text_out(Task::new("shift", "Shift", "1")), |job| {
            SHIFTED.store(true, Ordering::SeqCst);
            Err(Fault::from("The server 192.0.2.1:8188 has another engine now").fix(format!("ask {}", job.task().id)))
        })
        .targets(targets)
        .tasks(Files {
            known: Mutex::default(),
            app: Mutex::default(),
        })
        .run();
}
