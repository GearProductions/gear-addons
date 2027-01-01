//! `gear-addon job`: the jobs of the installed add-ons, with no application open. It answers in
//! JSON, one object a line, for a script or an agent. Nothing here installs, starts or opens a
//! server: a task that needs that done says so, and a person does it in the add-on's panel.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gear_addon::{App, Installed, JobsSpec, Kind as Provides, SettingSpec, Store};
use gear_addon_live::host::{AppInfo, Session};
use gear_addon_live::job::{self, hashes, Code, Fault, Kind, Media, Record, Request, Stage, Task};
use gear_addon_live::runs::{self, Jobs, Options, State, STOP_LIMIT};
use serde_json::{json, Value};

const HELP: &str = "\
gear-addon job: runs the jobs of the installed add-ons

  gear-addon job list [<add-on>] [--takes <kind>] [--gives <kind>]
                                           the tasks there are now, one a line
  gear-addon job describe <add-on> <task>  a task whole: inputs, settings, outputs
  gear-addon job targets <add-on>          the places it can run its jobs in, the default first
  gear-addon job run <add-on> <task> -o <folder> [options]
                                           run a task; its result is the folder
  gear-addon job cancel <folder>           stop the job that makes this result, from anywhere
  gear-addon job result <folder>           the record of a result, once its files are checked
  gear-addon job import <add-on> <file>    make tasks of a file, if the add-on can

Options of run:
  --in <input>=<file>        an input; for a clip, plate.####.exr, with @1001-1010 behind it for
                             part of its frames; for a text, the words
  --space <space>            the colour space of the inputs' files: acescg, srgb, rec709, raw...
  --rate <n> --aspect <n>    their frames per second, their pixels' width over height
                             (these three also take <input>=<value>, for one input)
  --target <target>          where to run it, by name; without it, the default
  --set <setting>=<value>    a setting; the others have their default
  --format <output>=<ending> the format wanted for an output
  --ocio <config>            an OCIO config, for the spaces that are its own
  --job <request.json>       a request as in docs/JOBS.md, that the options above add to
  --again                    run it even if the folder has this very result
  --check                    say what would run, and the result's key; run nothing

Kinds: picture, clip, mask, audio, mesh, text.
It ends with 0 when done, 1 when it failed (the reason also on the standard error), 2 when
cancelled. A job stops when this program does.
";

#[derive(Default)]
struct Args {
    words: Vec<String>,
    root: Option<PathBuf>,
    app: Option<String>,
    app_version: Option<String>,
    out: Option<PathBuf>,
    takes: Option<Kind>,
    gives: Option<Kind>,
    inputs: Vec<(String, String)>,
    settings: Vec<(String, String)>,
    formats: Vec<(String, String)>,
    spaces: Vec<String>,
    rates: Vec<String>,
    aspects: Vec<String>,
    target: Option<String>,
    ocio: Option<String>,
    job: Option<PathBuf>,
    again: bool,
    check: bool,
}

fn pair(option: &str, text: String) -> Result<(String, String), String> {
    let (name, value) = text
        .split_once('=')
        .ok_or_else(|| format!("{option} takes <name>=<value>, not \"{text}\""))?;
    Ok((name.to_string(), value.to_string()))
}

fn kind(text: String) -> Result<Kind, String> {
    Kind::parse(&text).ok_or_else(|| {
        let kinds: Vec<&str> = Kind::ALL.iter().map(|k| k.as_str()).collect();
        format!("\"{text}\" is not a kind: {}", kinds.join(", "))
    })
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args::default();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "-o" | "--out" => a.out = Some(value()?.into()),
            "--root" => a.root = Some(value()?.into()),
            "--app" => a.app = Some(value()?),
            "--app-version" => a.app_version = Some(value()?),
            "--takes" => a.takes = Some(kind(value()?)?),
            "--gives" => a.gives = Some(kind(value()?)?),
            "--in" => a.inputs.push(pair("--in", value()?)?),
            "--set" => a.settings.push(pair("--set", value()?)?),
            "--format" => a.formats.push(pair("--format", value()?)?),
            "--space" => a.spaces.push(value()?),
            "--rate" => a.rates.push(value()?),
            "--aspect" => a.aspects.push(value()?),
            "--target" => a.target = Some(value()?),
            "--ocio" => a.ocio = Some(value()?),
            "--job" => a.job = Some(value()?.into()),
            "--again" => a.again = true,
            "--check" => a.check = true,
            "--help" | "-h" => a.words.insert(0, "help".into()),
            option if option.starts_with('-') && option.len() > 1 => return Err(format!("unknown option {option}")),
            _ => a.words.push(arg),
        }
    }
    Ok(a)
}

fn say(v: Value) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}").and_then(|()| out.flush());
}

fn need<'a>(a: &'a Args, position: usize, what: &str) -> Result<&'a str, Fault> {
    let word = a.words.get(position).map(String::as_str);
    word.ok_or_else(|| Fault::from(format!("{what} is missing; run gear-addon job help")))
}

pub fn main(args: impl Iterator<Item = String>) -> ExitCode {
    let done = parse(args).map_err(Fault::from).and_then(|a| run(&a));
    match done {
        Ok(code) => code,
        Err(fault) => {
            say(json!({ "state": "failed", "fault": fault }));
            eprintln!("gear-addon: {fault}");
            ExitCode::FAILURE
        }
    }
}

fn run(a: &Args) -> Result<ExitCode, Fault> {
    match a.words.first().map_or("help", String::as_str) {
        "help" => print!("{HELP}"),
        "list" => return list(a),
        "describe" => {
            let (jobs, _) = open(a, need(a, 1, "the add-on's id")?)?;
            let listing = jobs.wait_listing()?;
            say(json!(listing.task(need(a, 2, "the task's id")?)?));
        }
        "targets" => {
            let (jobs, _) = open(a, need(a, 1, "the add-on's id")?)?;
            for (i, t) in jobs.wait_listing()?.targets.iter().enumerate() {
                let mut line = json!(t);
                line["default"] = json!(i == 0);
                line["available"] = json!(t.unavailable.is_none());
                say(line);
            }
        }
        "run" => return run_task(a),
        "cancel" => {
            let folder = Path::new(need(a, 1, "the result's folder")?);
            // the time the one that runs it gives its program, and what it needs to tidy
            say(json!({ "cancelled": runs::cancel(folder, STOP_LIMIT + Duration::from_secs(10))? }));
        }
        "result" => say(json!(Record::open(Path::new(need(a, 1, "the result's folder")?))?)),
        "import" => {
            let (jobs, _) = open(a, need(a, 1, "the add-on's id")?)?;
            say(json!({ "tasks": jobs.import(Path::new(need(a, 2, "the file")?))? }));
        }
        other => return Err(format!("unknown command job {other}; run gear-addon job help").into()),
    }
    Ok(ExitCode::SUCCESS)
}

fn store(a: &Args) -> Result<Store, Fault> {
    super::open_store(a.root.as_deref(), a.app.as_deref(), a.app_version.as_deref()).map_err(|e| e.to_string().into())
}

/// The jobs of an add-on, if its program runs any. Nothing is started yet.
fn jobs_of(a: &Args, store: &Store, addon: &Installed) -> Result<Option<(Jobs, JobsSpec)>, Fault> {
    let mut entries = addon.manifest.provides.iter().filter(|p| p.kind == Provides::Program);
    let Some((entry, spec)) = entries.find_map(|p| p.jobs.as_ref().map(|j| (p, j))) else {
        return Ok(None);
    };
    // an entry for some applications only is looked at as one of them would, unless --app says which
    let app = match entry.apps.first() {
        Some(id) if a.app.is_none() => App::new(id, "999999.0.0", PathBuf::new()).map_err(|e| e.to_string())?,
        _ => store.app.clone(),
    };
    let found = addon.provided(&app, &Provides::Program).into_iter().find(|p| p.jobs.is_some());
    let Some(provided) = found else {
        let why = match addon.problems.first() {
            _ if !addon.enabled => "it is switched off".to_string(),
            Some(problem) => problem.to_string(),
            None => "it has no program for this system or this application".to_string(),
        };
        return Err(format!("{} cannot be used: {why}", addon.id()).into());
    };
    let info = AppInfo {
        id: store.app.id.clone(),
        version: env!("CARGO_PKG_VERSION").into(),
        language: "en".into(),
    };
    let session = Session::new(&provided.path, info);
    let jobs = Jobs::new(&session, addon.id(), &addon.version().to_string());
    Ok(Some((jobs, spec.clone())))
}

fn open(a: &Args, id: &str) -> Result<(Jobs, JobsSpec), Fault> {
    let store = store(a)?;
    let scan = store.scan();
    let addon = scan.get(id).ok_or_else(|| {
        let ids: Vec<&str> = scan.addons.iter().map(Installed::id).collect();
        Fault::from(format!("no add-on \"{id}\" is installed")).fix(format!("installed: {}", ids.join(", ")))
    })?;
    jobs_of(a, &store, addon)?.ok_or_else(|| format!("{id} runs no jobs").into())
}

fn list(a: &Args) -> Result<ExitCode, Fault> {
    let mut found: Vec<(String, Result<Jobs, Fault>)> = Vec::new();
    if let Some(id) = a.words.get(1) {
        found.push((id.clone(), Ok(open(a, id)?.0)));
    } else {
        let store = store(a)?;
        for addon in &store.scan().addons {
            match jobs_of(a, &store, addon) {
                Ok(None) => {}
                Ok(Some((jobs, _))) => found.push((addon.id().into(), Ok(jobs))),
                Err(fault) => found.push((addon.id().into(), Err(fault))),
            }
        }
    }
    // all are asked at once: one that has a server to wait for does not hold the others
    let asked: Vec<_> = found
        .into_iter()
        .map(|(id, jobs)| (id, std::thread::spawn(move || jobs?.wait_listing())))
        .collect();
    let mut code = ExitCode::SUCCESS;
    for (id, tasks) in asked {
        let tasks = match tasks.join().unwrap_or_else(|_| Err("the add-on could not be asked".into())) {
            Ok(tasks) => tasks,
            Err(fault) => {
                say(json!({ "addon": id, "fault": fault }));
                eprintln!("gear-addon: {id}: {fault}");
                code = ExitCode::FAILURE;
                continue;
            }
        };
        for t in &tasks.tasks {
            if a.takes.is_some_and(|k| !t.takes(k)) || a.gives.is_some_and(|k| !t.gives(k)) {
                continue;
            }
            let ports = |ports: &[job::Port]| -> Value { ports.iter().map(|p| (p.id.clone(), json!(p.kind))).collect() };
            let spaces: Value = t
                .inputs
                .iter()
                .filter(|p| !p.space.is_empty())
                .map(|p| (p.id.clone(), json!(p.space)))
                .collect();
            let mut line = json!({
                "addon": id,
                "task": t.id,
                "name": t.name,
                "description": t.description,
                "group": t.group,
                "inputs": ports(&t.inputs),
                "input_spaces": spaces,
                "outputs": ports(&t.outputs),
                "available": t.unavailable.is_none(),
            });
            if !t.targets.is_empty() {
                line["targets"] = json!(t.targets);
            }
            if let Some(u) = &t.unavailable {
                line["unavailable"] = json!(u);
            }
            say(line);
        }
    }
    Ok(code)
}

/// A setting's value as it is written on the command line. What is not of its kind is left as it
/// is: the request's check says what fits.
fn setting(spec: Option<&SettingSpec>, text: &str) -> Value {
    match spec.map(|s| s.kind.as_str()) {
        Some("text" | "choice" | "file") | None => json!(text),
        Some(_) => serde_json::from_str(text).unwrap_or_else(|_| json!(text)),
    }
}

/// An input as it is written on the command line: a file, `plate.####.exr`, `plate.####.exr@1-9`.
fn media(text: &str, over_range: bool) -> Result<Media, String> {
    let range = |s: &str| -> Option<(i32, i32)> {
        // the first number may be below zero
        let dash = s.get(1..)?.find('-')? + 1;
        Some((s[..dash].parse().ok()?, s[dash + 1..].parse().ok()?))
    };
    if let Some((path, (first, last))) = text.rsplit_once('@').and_then(|(p, r)| Some((p, range(r)?))) {
        return Ok(Media::frames(path, first, last));
    }
    if !over_range {
        return Ok(Media::file(text));
    }
    let Some((start, end)) = hashes(text) else {
        return Err(format!("{text}: a clip is named plate.####.exr, #### being the frame's number"));
    };
    let name_at = text[..start].rfind(['/', '\\']).map_or(0, |i| i + 1);
    let folder = if name_at == 0 { "." } else { &text[..name_at] };
    let mut found: Option<(i32, i32)> = None;
    for entry in std::fs::read_dir(folder).map_err(|e| format!("{folder}: {e}"))?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let number = name.strip_prefix(&text[name_at..start]).and_then(|n| n.strip_suffix(&text[end..]));
        // the name the number gives back is the file's: not one with more or fewer zeros
        let number = number
            .and_then(|n| n.parse().ok())
            .filter(|n| job::frame_path(&text[name_at..], *n) == name);
        if let Some(n) = number {
            found = Some(found.map_or((n, n), |(a, b)| (a.min(n), b.max(n))));
        }
    }
    let (first, last) = found.ok_or_else(|| format!("no file is named {text}"))?;
    Ok(Media::frames(text, first, last))
}

/// The value given for an input: its own (`plate=24`), or the one for all.
fn of_input<'a>(values: &'a [String], input: &str) -> Option<&'a str> {
    let own = values.iter().find_map(|v| v.split_once('=').filter(|v| v.0 == input).map(|v| v.1));
    own.or_else(|| values.iter().find(|v| !v.contains('=')).map(String::as_str))
}

fn request(a: &Args, task: &Task) -> Result<Request, Fault> {
    let mut r = match &a.job {
        Some(path) => {
            let text = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let v: Value = serde_json::from_slice(&text).map_err(|e| format!("{}: {e}", path.display()))?;
            // a word that is not one of a request's would be a wish that nobody hears
            const KNOWN: &str = "task, hash, target, backend, inputs, settings, formats, ocio, fingerprints";
            let odd = v.as_object().and_then(|v| v.keys().find(|k| !KNOWN.split(", ").any(|n| n == *k)));
            if let Some(odd) = odd {
                return Err(format!("{}: a request has no \"{odd}\"; it has {KNOWN}", path.display()).into());
            }
            let r: Request = serde_json::from_value(v).map_err(|e| format!("{}: {e}", path.display()))?;
            if !r.task.is_empty() && r.task != task.id {
                return Err(format!("{}: it is a request for the task \"{}\"", path.display(), r.task).into());
            }
            r
        }
        None => Request::default(),
    };
    r.task = task.id.clone();
    for (id, text) in &a.inputs {
        let port = task.inputs.iter().find(|p| p.id == *id);
        let m = match port.is_some_and(|p| p.kind == Kind::Text) {
            true => Media::words(text),
            false => media(text, port.is_some_and(|p| p.range)).map_err(|e| Fault::new(Code::BadInput, format!("input \"{id}\": {e}"), ""))?,
        };
        r.inputs.insert(id.clone(), m);
    }
    for (id, m) in r.inputs.iter_mut().filter(|(_, m)| m.text.is_none()) {
        let number = |text: &str| text.parse::<f64>().map_err(|_| format!("\"{text}\" is not a number"));
        if let Some(space) = of_input(&a.spaces, id) {
            m.space = space.into();
        }
        if let Some(rate) = of_input(&a.rates, id) {
            m.rate = Some(number(rate)?);
        }
        if let Some(aspect) = of_input(&a.aspects, id) {
            m.pixel_aspect = number(aspect)?;
        }
    }
    for (id, text) in &a.settings {
        let spec = task.settings.iter().find(|s| s.id == *id);
        r.settings.insert(id.clone(), setting(spec, text));
    }
    r.formats.extend(a.formats.iter().cloned());
    if let Some(target) = &a.target {
        r.target = target.clone();
    }
    if let Some(ocio) = &a.ocio {
        r.ocio = ocio.clone();
    }
    Ok(r)
}

fn run_task(a: &Args) -> Result<ExitCode, Fault> {
    let id = need(a, 1, "the add-on's id")?;
    let (jobs, _) = open(a, id)?;
    let listing = jobs.wait_listing()?;
    let task = listing.task(need(a, 2, "the task's id")?)?;
    let request = request(a, task)?;
    if a.check {
        let mut request = job::check(&listing, &request)?;
        job::fingerprint(task, &mut request, &|| true)?;
        let key = job::key(id, &listing, &request)?;
        say(json!({ "key": key, "refusal": listing.refusal(&request), "request": request }));
        return Ok(ExitCode::SUCCESS);
    }
    let out = a.out.as_deref().ok_or("run needs -o <the result's folder>")?;
    let options = Options {
        again: a.again,
        ..Default::default()
    };
    let run = jobs.start(request, out, options);
    let mut said: Option<(Instant, Stage)> = None;
    let state = run.wait(|s| {
        // one line a second is enough to follow it, and one for each stage
        let p = &s.progress;
        if said.is_none_or(|(t, stage)| stage != p.stage || t.elapsed() >= Duration::from_secs(1)) {
            said = Some((Instant::now(), p.stage));
            let state = if s.state == State::Cancelling { "cancelling" } else { "running" };
            say(json!({ "state": state, "progress": p }));
        }
    });
    match state {
        State::Done(record) => {
            let reused = run.status().reused;
            say(json!({ "state": "done", "folder": run.folder(), "reused": reused, "result": *record }));
            Ok(ExitCode::SUCCESS)
        }
        State::Cancelled => {
            say(json!({ "state": "cancelled" }));
            Ok(ExitCode::from(2))
        }
        State::Failed(fault) => Err(fault),
        State::Running | State::Cancelling => Err("the job was left before its end".into()),
    }
}
