//! `gear-addon`: the command-line tool for add-on authors, for the index's checks, and for
//! looking at what is installed. It does what the applications do, through the same crate.

mod command;
mod job;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use gear_addon::{pack, verify, App, Error, Index, Installed, Limits, Origin, Roots, Store};

const HELP: &str = "\
gear-addon: packages and installs add-ons for the Gear applications

  gear-addon pack <folder> [-o <file or folder>]   make a .gearaddon package from an add-on's folder
  gear-addon verify <package>                      read a package through and check it
  gear-addon install <package>                     install a package for the current user
  gear-addon list                                  what is installed
  gear-addon remove <id>                           remove every installed version of an add-on
  gear-addon enable <id> | disable <id>            switch an add-on on or off, for every application
  gear-addon prune                                 remove older versions and leftovers
  gear-addon index build <folder> -o <index.json>  make the index document from its source files
  gear-addon index check <folder> [--against <index.json>]
                                                   check the source files; with --against, also that
                                                   nothing already published has changed
  gear-addon job ...                               list and run the jobs of installed add-ons:
                                                   see gear-addon job help
  gear-addon command list [ID]                     list add-on commands without starting a program
  gear-addon command run ID COMMAND [--set name=value ...] [--timeout S]
  gear-addon command run ID --steps FILE [--keep-going] [--timeout S]

Options for install, list, remove, enable, disable, prune, job and command:
  --root <folder>            use this folder in place of the per-user add-ons folder
  --app <id>                 look as this application would (list, job, command)
  --app-version <version>    with --app: the application's version

Development folders are read from the GEAR_ADDONS variable.
";

#[derive(Default)]
struct Args {
    words: Vec<String>,
    out: Option<PathBuf>,
    root: Option<PathBuf>,
    app: Option<String>,
    app_version: Option<String>,
    against: Option<PathBuf>,
}

fn parse(args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args::default();
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "-o" | "--out" => parsed.out = Some(value("-o")?.into()),
            "--root" => parsed.root = Some(value("--root")?.into()),
            "--app" => parsed.app = Some(value("--app")?),
            "--app-version" => parsed.app_version = Some(value("--app-version")?),
            "--against" => parsed.against = Some(value("--against")?.into()),
            option if option.starts_with('-') && option.len() > 1 => return Err(format!("unknown option {option}")),
            _ => parsed.words.push(arg),
        }
    }
    Ok(parsed)
}

fn store(args: &Args) -> Result<Store, Error> {
    open_store(args.root.as_deref(), args.app.as_deref(), args.app_version.as_deref())
}

fn open_store(root: Option<&Path>, app: Option<&str>, version: Option<&str>) -> Result<Store, Error> {
    // without --app the tool is no application: every add-on fits it, whatever it requires
    let app = App::new(app.unwrap_or("gear-addon"), version.unwrap_or("999999.0.0"), PathBuf::new())?;
    let mut roots = Roots::of(&app);
    roots.bundled = None;
    if let Some(root) = root {
        roots.user = Some(root.to_path_buf());
    }
    Ok(Store::with_roots(app, roots))
}

fn origin(origin: &Origin) -> String {
    match origin {
        Origin::Dev => "development folder".to_string(),
        Origin::Bundled => "shipped with the program".to_string(),
        Origin::File { file, .. } => format!("installed from the file {file}"),
        Origin::Index { official: true, .. } => "installed from the index, official".to_string(),
        Origin::Index { .. } => "installed from the index".to_string(),
        Origin::Unknown => "copied by hand".to_string(),
    }
}

fn describe(addon: &Installed, store: &Store, for_app: bool) {
    let a = &addon.manifest.addon;
    println!("{} {}  {}", a.id, a.version, if addon.enabled { "on" } else { "off" });
    println!("    category: {}", a.category.name());
    println!(
        "    {} by {}, {}{}",
        a.name,
        a.publisher,
        a.license,
        if addon.binary_only() { ", binary only" } else { "" }
    );
    println!("    {}", origin(&addon.origin));
    println!("    {}", addon.dir.display());
    for p in &addon.manifest.provides {
        if for_app && !p.serves(&store.app.id) {
            continue;
        }
        let apps = if p.apps.is_empty() {
            "any application".to_string()
        } else {
            p.apps.join(", ")
        };
        let slot = if p.slot.is_empty() { String::new() } else { format!(" ({})", p.slot) };
        println!("    provides {}{slot} to {apps}", p.kind);
        if let Some(jobs) = &p.jobs {
            println!(
                "    runs jobs: {}",
                if jobs.description.is_empty() { &jobs.name } else { &jobs.description }
            );
        }
    }
    for problem in &addon.problems {
        println!("    problem: {problem}");
    }
    for warning in &addon.manifest.warnings {
        println!("    warning: {warning}");
    }
}

fn need<'a>(args: &'a Args, position: usize, what: &str) -> Result<&'a str, String> {
    args.words
        .get(position)
        .map(String::as_str)
        .ok_or_else(|| format!("{what} is missing; run gear-addon help"))
}

fn run(args: Args) -> Result<(), String> {
    let text = |e: Error| e.to_string();
    let command = args.words.first().map(String::as_str).unwrap_or("help");
    match command {
        "help" | "--help" | "-h" => print!("{HELP}"),
        "version" | "--version" | "-V" => println!("gear-addon {}", env!("CARGO_PKG_VERSION")),
        "pack" => {
            let packed = pack(Path::new(need(&args, 1, "the add-on's folder")?), args.out.as_deref()).map_err(text)?;
            for warning in &packed.manifest.warnings {
                println!("warning: {warning}");
            }
            println!("packed  {}", packed.file.display());
            println!("sha256  {}", packed.sha256);
            println!("size    {}", packed.size);
        }
        "verify" => {
            let v = verify(Path::new(need(&args, 1, "the package")?), &Limits::default()).map_err(text)?;
            let a = &v.manifest.addon;
            println!(
                "{} {}: {} by {}, {}{}",
                a.id,
                a.version,
                a.name,
                a.publisher,
                a.license,
                if v.manifest.binary_only() { ", binary only" } else { "" }
            );
            println!("files   {} ({} bytes unpacked)", v.files, v.bytes);
            if !v.manifest.platforms().is_empty() {
                println!("systems {}", v.platforms.iter().map(|p| p.key()).collect::<Vec<_>>().join(", "));
            }
            println!("sha256  {}", v.sha256);
            println!("size    {}", v.size);
            for warning in &v.manifest.warnings {
                println!("warning: {warning}");
            }
        }
        "install" => {
            let store = store(&args).map_err(text)?;
            let addon = store.install_file(Path::new(need(&args, 1, "the package")?)).map_err(text)?;
            println!("installed {} {} in {}", addon.id(), addon.version(), addon.dir.display());
            for warning in &addon.manifest.warnings {
                println!("warning: {warning}");
            }
        }
        "list" => {
            let store = store(&args).map_err(text)?;
            let scan = store.scan();
            if scan.addons.is_empty() {
                println!("no add-on found");
            }
            for addon in &scan.addons {
                describe(addon, &store, args.app.is_some());
            }
            for addon in &scan.shadowed {
                println!("not in use: {} {} in {}", addon.id(), addon.version(), addon.dir.display());
            }
            for (path, why) in &scan.skipped {
                println!("skipped {}: {why}", path.display());
            }
        }
        "remove" => {
            let id = need(&args, 1, "the add-on's id")?;
            store(&args).map_err(text)?.remove(id).map_err(text)?;
            println!("removed {id}");
        }
        "enable" | "disable" => {
            let id = need(&args, 1, "the add-on's id")?;
            store(&args).map_err(text)?.set_enabled(id, command == "enable").map_err(text)?;
            println!("{id} is {}", if command == "enable" { "on" } else { "off" });
        }
        "prune" => {
            let removed = store(&args).map_err(text)?.prune();
            for path in &removed {
                println!("removed {}", path.display());
            }
            if removed.is_empty() {
                println!("nothing to remove");
            }
        }
        "index" => {
            let action = need(&args, 1, "build or check")?;
            let dir = Path::new(need(&args, 2, "the folder of the index's source files")?);
            let index = Index::from_dir(dir).map_err(text)?;
            match action {
                "build" => {
                    let out = args.out.as_deref().ok_or("index build needs -o <index.json>")?;
                    let part = PathBuf::from(format!("{}.part", out.display()));
                    std::fs::write(&part, index.to_json())
                        .and_then(|()| std::fs::rename(&part, out))
                        .map_err(|e| format!("writing {}: {e}", out.display()))?;
                    println!("wrote {} ({} add-ons)", out.display(), index.addons.len());
                }
                "check" => {
                    if let Some(before) = &args.against {
                        let old = std::fs::read_to_string(before).map_err(|e| format!("reading {}: {e}", before.display()))?;
                        let old = Index::from_json(&old, false).map_err(text)?;
                        let changes = index.changes_to_published(&old);
                        if !changes.is_empty() {
                            return Err(changes.join("\n"));
                        }
                    }
                    println!("the index is valid ({} add-ons)", index.addons.len());
                }
                other => return Err(format!("unknown index action {other}; run gear-addon help")),
            }
        }
        other => return Err(format!("unknown command {other}; run gear-addon help")),
    }
    Ok(())
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1).peekable();
    if args.next_if_eq("job").is_some() {
        return job::main(args);
    }
    if args.next_if_eq("command").is_some() {
        return command::main(args);
    }
    match parse(args).and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("gear-addon: {message}");
            ExitCode::FAILURE
        }
    }
}
