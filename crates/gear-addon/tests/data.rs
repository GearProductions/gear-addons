mod common;

use std::fs;

use common::{examples, format_addon, store, write, TempDir};
use gear_addon::pack;

const SLOT: &str = "gear-texture.export";
const ENTRY: &str = r#"
[[provides]]
kind = "data"
slot = "gear-texture.export"
path = "exports"
"#;

#[test]
fn the_data_example_packs_installs_and_reads_back() {
    let temp = TempDir::new("data-example");
    let store = store(&temp, "gear-texture", "1.0.0");
    let source = examples().join("data-only");
    let packed = pack(&source, Some(temp.path())).unwrap();
    let installed = store.install_file(&packed.file).unwrap();
    let data = store.scan().data_files(&store.app, SLOT, &["gtexport"]);
    assert!(data.problems.is_empty(), "{:?}", data.problems);
    assert_eq!(data.files.len(), 2);
    for (file, stem) in data.files.iter().zip(["color", "normal"]) {
        assert_eq!(file.addon_id, "example.game-maps");
        assert_eq!(file.addon_name, "Game Maps");
        assert_eq!(file.id, format!("example.game-maps/{stem}"));
        let relative = format!("exports/{stem}.gtexport");
        assert_eq!(file.path, installed.dir.join(&relative));
        assert_eq!(fs::read(&file.path).unwrap(), fs::read(source.join(relative)).unwrap());
    }
}

#[test]
fn a_slot_only_lists_usable_entries_for_this_app() {
    let temp = TempDir::new("data-slot");
    let store = store(&temp, "gear-texture", "1.0.0");
    let dev = temp.join("dev");
    for (id, entry) in [
        ("test.z", ENTRY.to_string()),
        ("test.a", ENTRY.to_string()),
        ("test.off", ENTRY.to_string()),
        ("test.new", format!("[requires]\ngear-texture = \"2.0.0\"\n{ENTRY}")),
        ("test.other", ENTRY.replace(SLOT, "gear-comp.groups")),
        ("test.restricted", format!("{ENTRY}apps = [\"gear-comp\"]")),
    ] {
        let dir = dev.join(id);
        format_addon(&dir, id, "1.0.0", &entry);
        write(&dir.join("exports/shared.JSON"), "opaque bytes");
        write(&dir.join("exports/readme.txt"), "skip");
    }
    store.set_enabled("test.off", false).unwrap();
    write(&dev.join("test.a/exports/another.gtexport"), "a");
    write(&dev.join("test.a/exports/nested/hidden.json"), "b");
    let data = store.scan().data_files(&store.app, SLOT, &["json", "gtexport"]);
    assert!(data.problems.is_empty(), "{:?}", data.problems);
    let ids: Vec<_> = data.files.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["test.a/another", "test.a/shared", "test.z/shared"]);
}

#[test]
fn bad_folders_and_duplicate_stems_leave_other_files_visible() {
    let temp = TempDir::new("data-bad");
    let store = store(&temp, "gear-texture", "1.0.0");
    let dir = temp.join("dev");
    let entries = [ENTRY.replace("exports", "missing"), ENTRY.replace("exports", "file"), ENTRY.to_string()].concat();
    format_addon(&dir, "test.maps", "1.0.0", &entries);
    write(&dir.join("file"), "not a folder");
    for name in ["a.json", "a.txt", "b.json"] {
        write(&dir.join("exports").join(name), name);
    }
    let data = store.scan().data_files(&store.app, SLOT, &["txt", "json"]);
    assert_eq!(data.files.len(), 2);
    assert_eq!(data.files[0].path, dir.join("exports/a.json"));
    assert_eq!(data.files[1].id, "test.maps/b");
    assert_eq!(data.problems.len(), 3);
    for path in ["missing", "file", "exports/a.txt"] {
        assert!(data.problems.iter().any(|(p, why)| *p == dir.join(path) && !why.is_empty()));
    }
}

#[cfg(windows)]
#[test]
fn an_unreadable_file_is_named_and_its_neighbour_is_listed() {
    use std::os::windows::fs::OpenOptionsExt;

    let temp = TempDir::new("data-locked");
    let store = store(&temp, "gear-texture", "1.0.0");
    let dir = temp.join("dev");
    format_addon(&dir, "test.maps", "1.0.0", ENTRY);
    let locked = dir.join("exports/locked.json");
    write(&locked, "locked");
    write(&dir.join("exports/free.json"), "free");
    let _held = fs::OpenOptions::new().read(true).share_mode(0).open(&locked).unwrap();
    let data = store.scan().data_files(&store.app, SLOT, &["json"]);
    assert_eq!(data.files.len(), 1);
    assert_eq!(data.files[0].id, "test.maps/free");
    assert_eq!(data.problems[0].0, locked);
}

#[cfg(any(unix, windows))]
#[test]
fn links_in_file_and_folder_paths_cannot_leave_the_addon() {
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir, symlink_file};

    let temp = TempDir::new("data-link");
    let store = store(&temp, "gear-texture", "1.0.0");
    let dir = temp.join("dev");
    let entries = format!("{ENTRY}{}", ENTRY.replace("exports", "link/nested"));
    format_addon(&dir, "test.maps", "1.0.0", &entries);
    write(&dir.join("exports/good.json"), "good");
    let outside = temp.join("outside/nested/bad.json");
    write(&outside, "outside");
    let link = dir.join("exports/bad.json");
    if let Err(e) = symlink_file(&outside, &link) {
        if cfg!(windows) && e.raw_os_error() == Some(1314) {
            eprintln!("Windows did not grant permission to make links");
            return;
        }
        panic!("{e}");
    }
    symlink_dir(temp.join("outside"), dir.join("link")).unwrap();
    let data = store.scan().data_files(&store.app, SLOT, &["json"]);
    assert_eq!(data.files.len(), 1);
    assert_eq!(data.files[0].id, "test.maps/good");
    assert_eq!(data.problems[0].0, link);
    assert_eq!(data.problems[1].0, dir.join("link/nested"));
}
