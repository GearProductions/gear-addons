//! Run the same commands as the application, with no window behind them.

use gear_addon::{App, Installed};
use gear_addon_live::{commands, host::Session, json, CommandError, Value};
use std::process::ExitCode;
use std::time::Duration;

const HELP: &str = "gear-addon command list [ID]
gear-addon command run ID COMMAND [--set name=value ...] [--timeout S]
gear-addon command run ID --steps FILE [--keep-going] [--timeout S]
  FILE is a JSON list of commands and arguments, or - for standard input. The timeout is per step.";

pub fn main(args: impl Iterator<Item = String>) -> ExitCode {
    let mut args = args.peekable();
    if matches!(args.peek().map(String::as_str), None | Some("help" | "--help" | "-h")) {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match run(args) {
        Ok(code) => code,
        Err(e) => {
            println!("{}", json!(e));
            eprintln!("gear-addon: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(mut args: impl Iterator<Item = String>) -> Result<ExitCode, CommandError> {
    let mut options = super::Args::default();
    let mut settings = Vec::new();
    let mut timeout = None;
    let mut steps = None;
    let mut keep_going = false;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| CommandError::bad_argument(format!("{arg} needs a value")));
        match arg.as_str() {
            "--steps" if steps.is_none() => steps = Some(value()?),
            "--keep-going" => keep_going = true,
            "--set" => {
                let pair = value()?;
                let (name, text) = pair.split_once('=').ok_or_else(|| CommandError::bad_argument("--set takes name=value"))?;
                settings.push((name.to_owned(), text.to_owned()));
            }
            "--timeout" => {
                timeout = Some(
                    value()?
                        .parse()
                        .ok()
                        .and_then(|s| Duration::try_from_secs_f64(s).ok())
                        .ok_or_else(|| CommandError::bad_argument("--timeout takes a number of seconds"))?,
                );
            }
            "--app" => options.app = Some(value()?),
            "--app-version" => options.app_version = Some(value()?),
            "--root" => options.root = Some(value()?.into()),
            _ if arg.starts_with('-') => return Err(CommandError::bad_argument(format!("unknown option {arg}"))),
            _ => options.words.push(arg),
        }
    }
    let store = super::store(&options).map_err(|e| CommandError::bad_argument(e.to_string()))?;
    let scan = store.scan();
    let app = options.app.as_ref().map(|_| &store.app);
    let addon = |id: &str| scan.get(id).filter(|a| a.usable()).ok_or_else(|| commands::unavailable(id));
    let limit = timeout.unwrap_or(Duration::from_secs(30));
    let answer = match (options.words.as_slice(), steps) {
        ([run, id], Some(file)) if run == "run" && settings.is_empty() => {
            return run_steps(addon(id)?, app, &file, keep_going, limit);
        }
        ([list, ids @ ..], None) if list == "list" && ids.len() <= 1 && settings.is_empty() && timeout.is_none() && !keep_going => {
            let installed = match ids.first() {
                Some(id) => std::slice::from_ref(addon(id)?),
                None => &scan.addons,
            };
            commands::catalog(installed, app)?
        }
        ([run, id, name], None) if run == "run" && !keep_going => {
            let program = commands::program(addon(id)?, app, name)?;
            let spec = program.commands.iter().find(|c| c.id == *name).unwrap();
            let mut arguments = json!({});
            for (key, text) in settings {
                let kind = spec.settings.iter().find(|s| s.id == key).map(|s| s.kind.as_str());
                arguments[key] = match kind {
                    Some("text" | "choice" | "file") => json!(text),
                    _ => serde_json::from_str(&text).unwrap_or_else(|_| json!(text)),
                };
            }
            Session::standalone(&program.path).command(&program.commands, name, &arguments, limit)?
        }
        _ => return Err(CommandError::bad_argument(HELP)),
    };
    println!("{answer}");
    Ok(ExitCode::SUCCESS)
}

fn run_steps(addon: &Installed, app: Option<&App>, file: &str, keep_going: bool, limit: Duration) -> Result<ExitCode, CommandError> {
    let input = if file == "-" {
        std::io::read_to_string(std::io::stdin().lock())
    } else {
        std::fs::read_to_string(file)
    }
    .map_err(|e| CommandError::bad_argument(format!("reading {file}: {e}")))?;
    let steps: Vec<Value> = serde_json::from_str(&input).map_err(|e| CommandError::bad_argument(format!("--steps: {e}")))?;
    let mut program = None;
    let mut calls = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        let invalid = || CommandError::bad_argument(format!("step {} needs a command and an arguments object", i + 1));
        let fields = step.as_object().filter(|s| s.len() == 2).ok_or_else(invalid)?;
        let name = fields.get("command").and_then(Value::as_str).ok_or_else(invalid)?;
        let arguments = fields.get("arguments").ok_or_else(invalid)?;
        let owner = match &program {
            Some(p) => p,
            None => program.insert(commands::program(addon, app, name)?),
        };
        let call = commands::prepare(&owner.commands, name, arguments).map_err(|mut e| {
            e.error = format!("step {} ({name}): {}", i + 1, e.error);
            e
        })?;
        calls.push((name, call));
    }
    let Some(program) = program else { return Ok(ExitCode::SUCCESS) };
    let session = Session::standalone(&program.path);
    let mut code = ExitCode::SUCCESS;
    for (name, call) in calls {
        match session.run_prepared(call, limit) {
            Ok(result) => println!("{}", json!({"command": name, "result": result})),
            Err(error) => {
                println!("{}", json!({"command": name, "error": error}));
                code = ExitCode::FAILURE;
                if !keep_going {
                    break;
                }
            }
        }
    }
    Ok(code)
}
