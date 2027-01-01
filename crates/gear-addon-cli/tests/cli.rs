//! The `gear-addon` program, and the index's source files, end to end.

#[path = "../../gear-addon/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::process::Command;

use common::{format_addon, write, TempDir};
use gear_addon::Index;

/// Runs the tool; gives its exit code, standard output and standard error.
fn run(args: &[&str], dev: Option<&Path>) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gear-addon"));
    command.args(args);
    match dev {
        Some(path) => command.env("GEAR_ADDONS", path),
        None => command.env_remove("GEAR_ADDONS"),
    };
    let out = command.output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn ok(args: &[&str]) -> String {
    let (code, out, err) = run(args, None);
    assert_eq!(code, 0, "gear-addon {args:?} failed: {err}");
    out
}

fn fails(args: &[&str]) -> String {
    let (code, out, err) = run(args, None);
    assert_eq!(code, 1, "gear-addon {args:?} should fail; it printed: {out}");
    assert!(err.starts_with("gear-addon: "), "{err}");
    err
}

fn line<'a>(output: &'a str, label: &str) -> &'a str {
    output
        .lines()
        .find_map(|l| l.strip_prefix(label))
        .unwrap_or_else(|| panic!("no {label:?} line in:\n{output}"))
        .trim()
}

#[test]
fn pack_verify_install_list_disable_remove() {
    let temp = TempDir::new("cli");
    let source = temp.join("source");
    format_addon(&source, "test.formats", "1.0.0", "");
    let root = temp.join("root");
    let (source, root, out_dir) = (source.to_str().unwrap(), root.to_str().unwrap(), temp.path().to_str().unwrap());

    let packed = ok(&["pack", source, "-o", out_dir]);
    let package = line(&packed, "packed").to_string();
    assert!(package.ends_with("test.formats-1.0.0.gearaddon"), "{packed}");
    let sha256 = line(&packed, "sha256").to_string();
    assert_eq!(sha256.len(), 64);

    let verified = ok(&["verify", &package]);
    assert!(verified.starts_with("test.formats 1.0.0: Test formats by Test, MIT\n"), "{verified}");
    assert_eq!(line(&verified, "sha256"), sha256);
    assert_eq!(line(&verified, "size"), line(&packed, "size"));
    assert!(line(&verified, "files").starts_with("4 "), "{verified}");

    assert!(ok(&["list", "--root", root]).contains("no add-on found"));
    let installed = ok(&["install", &package, "--root", root]);
    assert!(installed.starts_with("installed test.formats 1.0.0 in "), "{installed}");
    let listed = ok(&["list", "--root", root]);
    assert!(
        listed.contains("test.formats 1.0.0  on") && listed.contains("installed from the file test.formats-1.0.0.gearaddon"),
        "{listed}"
    );
    assert!(listed.contains("provides format to gear-comp, gear-view"), "{listed}");
    assert!(listed.contains("category: Formats"), "{listed}");
    assert!(!listed.contains("binary only"));
    let for_render = ok(&["list", "--root", root, "--app", "gear-render", "--app-version", "1.0.0"]);
    assert!(!for_render.contains("provides"), "nothing in it is for that application: {for_render}");

    ok(&["disable", "test.formats", "--root", root]);
    assert!(ok(&["list", "--root", root]).contains("test.formats 1.0.0  off"));
    ok(&["enable", "test.formats", "--root", root]);
    assert!(ok(&["prune", "--root", root]).contains("nothing to remove"));
    ok(&["remove", "test.formats", "--root", root]);
    assert!(ok(&["list", "--root", root]).contains("no add-on found"));

    assert!(fails(&["remove", "test.formats", "--root", root]).contains("no add-on \"test.formats\" is installed"));
    assert!(fails(&["verify", source]).len() > 20);
    assert!(fails(&["install"]).contains("the package is missing"));
    assert!(fails(&["frobnicate"]).contains("unknown command"));
    assert!(fails(&["list", "--frobnicate"]).contains("unknown option"));
    assert!(fails(&["pack", source, "-o"]).contains("needs a value"));
    assert!(ok(&["help"]).contains("gear-addon pack"));
    assert!(ok(&[]).contains("gear-addon pack"));
}

#[test]
fn a_development_folder_is_listed_from_the_variable() {
    let temp = TempDir::new("clidev");
    format_addon(&temp.join("work/formats"), "test.formats", "0.1.0", "");
    let root = temp.join("root");
    let (code, out, err) = run(&["list", "--root", root.to_str().unwrap()], Some(&temp.join("work")));
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("test.formats 0.1.0  on") && out.contains("development folder"), "{out}");
}

const ENTRY: &str = r#"id = "gear.formats"
name = "Test formats"
category = "formats"
publisher = "Test"
official = true
description = "Formats for the tests."
license = "MIT"
source = "https://example.org/source"

[[release]]
version = "1.0.0"
apps = ["gear-view", "gear-comp"]
kinds = ["format"]
[release.requires]
gear-comp = "0.3.0"
[release.package.windows-x86_64]
url = "https://example.org/gear.formats-1.0.0-windows-x86_64.gearaddon"
sha256 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
size = 1000
[release.package.any]
url = "https://example.org/gear.formats-1.0.0.gearaddon"
sha256 = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
size = 3000
"#;

const SECOND_RELEASE: &str = r#"
[[release]]
version = "1.1.0"
[release.package.any]
url = "https://example.org/gear.formats-1.1.0.gearaddon"
sha256 = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
size = 3100
"#;

#[test]
fn the_index_is_built_from_its_source_files_and_checked() {
    let temp = TempDir::new("index");
    let dir = temp.join("index");
    write(&dir.join("gear.formats.toml"), ENTRY);
    write(&dir.join("README.md"), "not an index file");
    let (dir_s, json) = (dir.to_str().unwrap().to_string(), temp.join("index.json"));
    let json_s = json.to_str().unwrap().to_string();

    assert!(ok(&["index", "check", &dir_s]).contains("the index is valid (1 add-ons)"));
    assert!(ok(&["index", "build", &dir_s, "-o", &json_s]).contains("1 add-ons"));
    let first = std::fs::read_to_string(&json).unwrap();
    let index = Index::from_json(&first, false).unwrap();
    assert_eq!(index, Index::from_dir(&dir).unwrap());
    let release = &index.addons[0].releases[0];
    assert!(index.addons[0].official);
    assert_eq!(index.addons[0].category, gear_addon::Category::Formats);
    assert!(first.contains(r#""category": "formats""#));
    assert_eq!(release.apps, vec!["gear-comp", "gear-view"], "sorted");
    assert_eq!(release.packages["windows-x86_64"].sha256, "a".repeat(64), "lowercase");
    assert_eq!(release.packages["any"].size, 3000);
    ok(&["index", "build", &dir_s, "-o", &json_s]);
    assert_eq!(std::fs::read_to_string(&json).unwrap(), first, "the same files give the same document");

    // a new release passes the check against what is published; a changed one does not
    write(&dir.join("gear.formats.toml"), format!("{ENTRY}{SECOND_RELEASE}"));
    assert!(ok(&["index", "check", &dir_s, "--against", &json_s]).contains("valid"));
    write(&dir.join("gear.formats.toml"), ENTRY.replace("size = 3000", "size = 3001"));
    assert!(fails(&["index", "check", &dir_s, "--against", &json_s]).contains("gear.formats 1.0.0: a published release changed"));
    write(
        &dir.join("gear.formats.toml"),
        ENTRY.replace("[[release]]\nversion = \"1.0.0\"", "[[release]]\nversion = \"1.0.0\"\nyanked = true"),
    );
    assert!(
        ok(&["index", "check", &dir_s, "--against", &json_s]).contains("valid"),
        "withdrawing is allowed"
    );
    std::fs::remove_file(dir.join("gear.formats.toml")).unwrap();
    assert!(fails(&["index", "check", &dir_s, "--against", &json_s]).contains("removed from the index"));
    assert!(fails(&["index", "build", &dir_s]).contains("-o"));
}

#[test]
fn index_check_reserves_publishers_and_requires_a_known_category() {
    let temp = TempDir::new("indexrules");
    let dir = temp.path().to_str().unwrap();
    let check = ["index", "check", dir];
    let ordinary = ENTRY.replace("gear.formats", "acme.formats").replace("official = true\n", "");
    let file = temp.join("acme.formats.toml");
    write(&file, &ordinary);
    ok(&check);
    for category in ["", "category = \"sound\""] {
        write(&file, ordinary.replace("category = \"formats\"", category));
        let error = fails(&check);
        assert!(
            error.contains("category must be one of formats, image, scene, diffusion, review, pipeline, presets"),
            "{error}"
        );
    }
    write(&file, ENTRY.replace("gear.formats", "acme.formats"));
    write(&temp.join("gear.formats.toml"), ENTRY.replace("official = true", "official = false"));
    write(&temp.join("example.formats.toml"), ordinary.replace("acme.formats", "example.formats"));
    let error = fails(&check);
    for rule in [
        "example. is reserved for samples",
        "gear. requires official = true",
        "official = true requires an id starting with gear.",
    ] {
        assert!(error.contains(rule), "{error}");
    }
}

#[test]
fn every_mistake_in_an_index_file_is_reported_at_once() {
    let temp = TempDir::new("indexbad");
    let dir = temp.join("index");
    write(&dir.join("wrong-name.toml"), ENTRY);
    write(
        &dir.join("test.typo.toml"),
        ENTRY
            .replace("id = \"gear.formats\"", "id = \"test.typo\"")
            .replace("official = true", "oficial = true")
            .replace("size = 1000", "size = 1000\nsha = \"x\""),
    );
    write(
        &dir.join("test.http.toml"),
        ENTRY
            .replace("id = \"gear.formats\"", "id = \"test.http\"")
            .replace("https://example.org/gear.formats-1.0.0.gearaddon", "http://example.org/x")
            .replace(&"b".repeat(64), "1234"),
    );
    write(&dir.join("test.broken.toml"), "id = ");
    write(
        &dir.join("test.empty.toml"),
        "id = \"test.empty\"\nname = \"Empty\"\ncategory = \"formats\"\npublisher = \"Test\"\nlicense = \"MIT\"\n",
    );
    write(
        &dir.join("test.noversion.toml"),
        "id = \"test.noversion\"\nname = \"N\"\ncategory = \"formats\"\npublisher = \"Test\"\nlicense = \"MIT\"\n[[release]]\n",
    );
    let message = Index::from_dir(&dir).unwrap_err().to_string();
    for expected in [
        "wrong-name.toml: the file of add-on \"gear.formats\" must be named gear.formats.toml",
        "test.typo.toml: unknown key \"oficial\"",
        "test.typo.toml: release 1, package windows-x86_64: unknown key \"sha\"",
        "test.http 1.0.0, any: the package's address must start with https://",
        "test.http 1.0.0, any: \"1234\" is not a sha256",
        "test.broken.toml: not valid TOML",
        "test.empty: no release",
        "test.noversion.toml: missing field `version`",
    ] {
        assert!(message.contains(expected), "expected {expected:?} in:\n{message}");
    }
    assert!(Index::from_dir(&temp.join("nothing")).is_err());

    // an empty folder is a valid, empty index: the state of a new registry
    let empty = temp.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert_eq!(Index::from_dir(&empty).unwrap().addons.len(), 0);
}
