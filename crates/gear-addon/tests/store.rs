//! Finding, installing, switching off and removing add-ons, as an application does.

mod common;

use common::{copy_dir, examples, format_addon, format_manifest, store, write, TempDir};
use gear_addon::{pack, App, Error, Kind, Limits, Origin, Platform, Problem, Roots, Store, Version};

fn library_name() -> &'static str {
    match Platform::current().unwrap() {
        Platform::WindowsX86_64 => "formats.dll",
        Platform::LinuxX86_64 | Platform::LinuxAarch64 => "libformats.so",
        Platform::MacosAarch64 | Platform::MacosX86_64 => "libformats.dylib",
    }
}

#[test]
fn a_new_category_keeps_an_installed_add_on_usable() {
    let temp = TempDir::new("category");
    let dir = temp.join("user/test.formats/1.0.0");
    format_addon(&dir, "test.formats", "1.0.0", "");
    let manifest = format_manifest("test.formats", "1.0.0", "").replace("category = \"formats\"", "category = \"sound\"");
    write(&dir.join("addon.toml"), manifest);
    let store = store(&temp, "gear-comp", "0.3.0");
    let scan = store.scan();
    let addon = scan.get("test.formats").unwrap();
    assert_eq!(addon.manifest.addon.category, gear_addon::Category::Other);
    assert_eq!(addon.manifest.addon.category.name(), "Other");
    assert!(addon.manifest.warnings.iter().any(|w| w.contains("category") && w.contains("sound")));
    assert_eq!(scan.provided(&store.app, &Kind::Format).len(), 1);
}

#[test]
fn an_installed_package_is_found_with_where_it_came_from() {
    let temp = TempDir::new("install");
    let source = temp.join("source");
    format_addon(&source, "test.formats", "1.0.0", "");
    let packed = pack(&source, Some(temp.path())).unwrap();

    let store = store(&temp, "gear-comp", "0.3.0");
    assert!(store.scan().addons.is_empty(), "nothing before; the folders do not even exist");

    let installed = store.install_file(&packed.file).unwrap();
    assert_eq!(installed.dir, temp.join("user").join("test.formats").join("1.0.0"));
    assert_eq!(
        installed.origin,
        Origin::File {
            file: "test.formats-1.0.0.gearaddon".into(),
            sha256: packed.sha256.clone()
        }
    );
    assert!(installed.enabled && installed.problems.is_empty() && installed.usable());
    assert!(!installed.binary_only() && !installed.origin.official() && !installed.origin.listed());

    let scan = store.scan();
    assert_eq!(scan.addons.len(), 1);
    assert!(scan.shadowed.is_empty() && scan.skipped.is_empty());
    let found = scan.get("test.formats").unwrap();
    assert_eq!(found.origin, installed.origin);
    let libraries = scan.provided(&store.app, &Kind::Format);
    assert_eq!(libraries.len(), 1);
    assert_eq!(libraries[0].1.path, found.dir.join("bin").join(library_name()));
    assert!(libraries[0].1.path.is_file());
    assert!(scan.provided(&store.app, &Kind::Ofx).is_empty());

    // no leftovers in the per-user folder
    let names: Vec<String> = std::fs::read_dir(temp.join("user"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["test.formats"]);
}

#[test]
fn a_failed_install_leaves_nothing_and_keeps_what_was_there() {
    let temp = TempDir::new("failed");
    let source = temp.join("source");
    format_addon(&source, "test.formats", "1.0.0", "");
    let good = pack(&source, Some(&temp.join("good.gearaddon"))).unwrap();
    let store = store(&temp, "gear-comp", "0.3.0");
    store.install_file(&good.file).unwrap();
    let before = std::fs::read(temp.join("user/test.formats/1.0.0/bin").join(library_name())).unwrap();

    let bad = temp.join("bad.gearaddon");
    write(&bad, "not a package");
    assert!(store.install_file(&bad).is_err());
    let e = store
        .install_file_with(
            &good.file,
            &Limits {
                max_entries: 1,
                ..Limits::default()
            },
        )
        .unwrap_err();
    assert!(matches!(e, Error::TooLarge { .. }), "{e}");
    assert!(matches!(
        store.install_file(&temp.join("missing.gearaddon")).unwrap_err(),
        Error::Io { .. }
    ));

    let names: Vec<String> = std::fs::read_dir(temp.join("user"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["test.formats"], "no temporary folder left");
    assert_eq!(
        std::fs::read(temp.join("user/test.formats/1.0.0/bin").join(library_name())).unwrap(),
        before
    );
    assert_eq!(store.scan().addons.len(), 1);
}

#[test]
fn installing_the_same_version_again_replaces_it() {
    let temp = TempDir::new("again");
    let source = temp.join("source");
    format_addon(&source, "test.formats", "1.0.0", "");
    let first = pack(&source, Some(&temp.join("first.gearaddon"))).unwrap();
    write(&source.join("bin").join(library_name()), "a second build");
    let second = pack(&source, Some(&temp.join("second.gearaddon"))).unwrap();

    let store = store(&temp, "gear-comp", "0.3.0");
    store.install_file(&first.file).unwrap();
    let again = store.install_file(&second.file).unwrap();
    assert_eq!(
        std::fs::read_to_string(again.dir.join("bin").join(library_name())).unwrap(),
        "a second build"
    );
    assert_eq!(
        again.origin,
        Origin::File {
            file: "second.gearaddon".into(),
            sha256: second.sha256
        }
    );
    let scan = store.scan();
    assert_eq!((scan.addons.len(), scan.shadowed.len()), (1, 0));
}

#[test]
fn the_highest_version_wins_then_the_earlier_place() {
    let temp = TempDir::new("precedence");
    let store = store(&temp, "gear-comp", "0.3.0");
    format_addon(&temp.join("user/test.formats/1.0.0"), "test.formats", "1.0.0", "");
    format_addon(&temp.join("user/test.formats/1.2.0"), "test.formats", "1.2.0", "");
    format_addon(&temp.join("program-gear-comp/addons/formats"), "test.formats", "1.1.0", "");
    let scan = store.scan();
    let found = scan.get("test.formats").unwrap();
    assert_eq!(found.version(), &Version::new(1, 2, 0));
    assert_eq!(found.origin, Origin::Unknown, "in the per-user folder, with no record of an install");
    assert_eq!(
        scan.shadowed.iter().map(|a| a.version().to_string()).collect::<Vec<_>>(),
        vec!["1.1.0", "1.0.0"]
    );

    // the same version in a development folder comes first
    format_addon(&temp.join("dev/my-formats"), "test.formats", "1.2.0", "");
    let scan = store.scan();
    assert_eq!(scan.get("test.formats").unwrap().origin, Origin::Dev);
    assert_eq!(scan.shadowed.len(), 3);

    // a higher version shipped with the program wins over both
    format_addon(&temp.join("program-gear-comp/addons/newer"), "test.formats", "2.0.0-rc.1", "");
    let scan = store.scan();
    let found = scan.get("test.formats").unwrap();
    assert_eq!(
        (found.version().to_string(), found.origin.clone()),
        ("2.0.0-rc.1".to_string(), Origin::Bundled)
    );
    assert_eq!(scan.addons.len(), 1);
}

#[test]
fn a_development_folder_can_be_one_add_on() {
    let temp = TempDir::new("devroot");
    let app = App::new("gear-comp", "0.3.0", temp.join("program")).unwrap();
    format_addon(&temp.join("work/my-addon"), "test.formats", "0.0.1", "");
    let store = Store::with_roots(
        app,
        Roots {
            dev: vec![temp.join("work/my-addon"), temp.join("not-there")],
            bundled: None,
            user: None,
        },
    );
    let scan = store.scan();
    assert_eq!(scan.get("test.formats").unwrap().origin, Origin::Dev);
    assert!(matches!(
        store.install_file(&temp.join("x.gearaddon")).unwrap_err(),
        Error::Io { .. } | Error::NoUserFolder
    ));
    assert!(matches!(store.remove("test.formats").unwrap_err(), Error::NoUserFolder));
}

#[test]
fn a_version_the_application_can_use_wins_over_one_it_cannot() {
    let temp = TempDir::new("requires");
    format_addon(
        &temp.join("user/test.formats/1.0.0"),
        "test.formats",
        "1.0.0",
        "[requires]\ngear-comp = \"0.2.0\"\n",
    );
    format_addon(
        &temp.join("user/test.formats/2.0.0"),
        "test.formats",
        "2.0.0",
        "[requires]\ngear-comp = \"0.4.0\"\ngear-view = \"1.0.0\"\n",
    );

    let old = store(&temp, "gear-comp", "0.3.0");
    let scan = old.scan();
    assert_eq!(scan.get("test.formats").unwrap().version(), &Version::new(1, 0, 0));
    assert_eq!(
        scan.shadowed[0].problems,
        vec![Problem::NeedsNewerApp {
            needs: Version::new(0, 4, 0)
        }]
    );
    assert!(scan.shadowed[0].provided(&old.app, &Kind::Format).is_empty());
    assert!(old.prune().is_empty(), "the newer version is not the one in use here");

    let new = store(&temp, "gear-comp", "0.4.0");
    assert_eq!(new.scan().get("test.formats").unwrap().version(), &Version::new(2, 0, 0));
    assert!(
        new.prune().is_empty(),
        "2.0.0 asks more of gear-view than 1.0.0 did: another application may still need 1.0.0"
    );
    assert!(temp.join("user/test.formats/1.0.0").is_dir());

    // only one version, and too new for this application: found, with the reason, and gives nothing
    let alone = TempDir::new("requires-alone");
    format_addon(
        &alone.join("user/test.formats/2.0.0"),
        "test.formats",
        "2.0.0",
        "[requires]\ngear-comp = \"0.4.0\"\n",
    );
    let store = store(&alone, "gear-comp", "0.3.0-beta.6");
    let scan = store.scan();
    let found = scan.get("test.formats").unwrap();
    assert!(!found.usable());
    assert_eq!(found.problems[0].to_string(), "needs version 0.4.0 or later of this application");
    assert!(scan.provided(&store.app, &Kind::Format).is_empty());
}

#[test]
fn prune_removes_older_versions_and_old_leftovers() {
    let temp = TempDir::new("prune");
    let store = store(&temp, "gear-comp", "0.3.0");
    for version in ["1.0.0", "1.1.0", "1.2.0"] {
        format_addon(
            &temp.join("user/test.formats").join(version),
            "test.formats",
            version,
            "[requires]\ngear-view = \"0.1.0\"\n",
        );
    }
    format_addon(&temp.join("program-gear-comp/addons/shipped"), "test.shipped", "1.0.0", "");
    format_addon(&temp.join("user/test.shipped/0.9.0"), "test.shipped", "0.9.0", "");
    std::fs::create_dir_all(temp.join("user/.tmp-fresh")).unwrap();

    let mut removed = store.prune();
    removed.sort();
    assert_eq!(removed, vec![temp.join("user/test.formats/1.0.0"), temp.join("user/test.formats/1.1.0")]);
    assert!(temp.join("user/test.formats/1.2.0/addon.toml").is_file());
    assert!(
        temp.join("user/test.shipped/0.9.0").is_dir(),
        "kept: the newer one is this program's own, other applications do not see it"
    );
    assert!(
        temp.join("user/.tmp-fresh").is_dir(),
        "a leftover less than an hour old may be an install in progress"
    );
    assert!(store.prune().is_empty());
    let scan = store.scan();
    assert_eq!(scan.addons.len(), 2);
}

#[test]
fn switching_off_is_shared_and_survives() {
    let temp = TempDir::new("disable");
    let comp = store(&temp, "gear-comp", "0.3.0");
    let view = store(&temp, "gear-view", "1.0.0");
    format_addon(&temp.join("user/test.formats/1.0.0"), "test.formats", "1.0.0", "");
    format_addon(&temp.join("user/test.other/1.0.0"), "test.other", "1.0.0", "");

    comp.set_enabled("test.formats", false).unwrap();
    comp.set_enabled("test.formats", false).unwrap();
    assert_eq!(
        std::fs::read_to_string(temp.join("user/state.toml")).unwrap().trim(),
        "disabled = [\"test.formats\"]"
    );
    for store in [&comp, &view] {
        let scan = store.scan();
        let off = scan.get("test.formats").unwrap();
        assert!(!off.enabled && !off.usable());
        assert!(off.provided(&store.app, &Kind::Format).is_empty());
        assert!(scan.get("test.other").unwrap().enabled);
        assert_eq!(scan.provided(&store.app, &Kind::Format).len(), 1);
    }
    assert_eq!(view.disabled().into_iter().collect::<Vec<_>>(), vec!["test.formats"]);

    view.set_enabled("test.formats", true).unwrap();
    assert!(comp.scan().get("test.formats").unwrap().enabled);
    assert!(matches!(comp.set_enabled("Not An Id", false).unwrap_err(), Error::Invalid(_)));

    // a damaged state file switches nothing off, is reported, and is replaced by the next change
    write(&temp.join("user/state.toml"), "disabled = 3");
    let scan = comp.scan();
    assert!(scan.get("test.formats").unwrap().enabled);
    assert!(scan.skipped.iter().any(|(path, _)| path.ends_with("state.toml")));
    comp.set_enabled("test.other", false).unwrap();
    assert!(!comp.scan().get("test.other").unwrap().enabled);
    let names: Vec<String> = std::fs::read_dir(temp.join("user"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('.'))
        .collect();
    assert!(names.is_empty(), "no temporary state file left: {names:?}");
}

#[test]
fn only_the_entries_for_this_application_and_system_are_given() {
    let temp = TempDir::new("provided");
    let dir = temp.join("user/test.mixed/1.0.0");
    let here = Platform::current().unwrap().key();
    let elsewhere = Platform::ALL.iter().find(|p| p.key() != here).unwrap().key();
    let manifest = format!(
        "manifest = 1\n[addon]\nid = \"test.mixed\"\nname = \"Mixed\"\nversion = \"1.0.0\"\ncategory = \"formats\"\npublisher = \"Test\"\nlicense = \"Proprietary\"\n\
         [[provides]]\nkind = \"format\"\napps = [\"gear-view\"]\n[provides.files]\n{here} = \"bin/view-only.bin\"\n\
         [[provides]]\nkind = \"format\"\n[provides.files]\n{elsewhere} = \"bin/other-system.bin\"\n\
         [[provides]]\nkind = \"helper\"\nslot = \"tracker.guide\"\napps = [\"gear-comp\"]\n[provides.files]\n{here} = \"bin/guide.bin\"\n\
         [[provides]]\nkind = \"helper\"\nslot = \"matte.model\"\n[provides.files]\n{here} = \"bin/not-built.bin\"\n\
         [[provides]]\nkind = \"data\"\nslot = \"workflows\"\npath = \"data/workflows\"\n\
         [[provides]]\nkind = \"models\"\nslot = \"matte.model\"\n[[provides.fetch]]\nname = \"weights.bin\"\nurl = \"https://example.org/weights.bin\"\nsha256 = \"{}\"\nsize = 5\n\
         [[provides]]\nkind = \"hologram\"\npath = \"data\"\n",
        "0".repeat(64)
    );
    write(&dir.join("addon.toml"), manifest);
    for file in ["bin/view-only.bin", "bin/other-system.bin", "bin/guide.bin", "data/workflows/a.json"] {
        write(&dir.join(file), "x");
    }

    let comp = store(&temp, "gear-comp", "0.3.0");
    let scan = comp.scan();
    let addon = scan.get("test.mixed").unwrap();
    assert!(addon.binary_only());
    assert!(
        addon.provided(&comp.app, &Kind::Format).is_empty(),
        "one entry is for the viewer, the other for another system"
    );
    let helpers = addon.provided(&comp.app, &Kind::Helper);
    assert_eq!(helpers.len(), 1, "the helper that is not built is left out");
    assert_eq!(
        (helpers[0].slot.as_str(), helpers[0].path.clone()),
        ("tracker.guide", dir.join("bin").join("guide.bin"))
    );
    assert_eq!(addon.provided(&comp.app, &Kind::Data)[0].path, dir.join("data").join("workflows"));
    let models = addon.provided(&comp.app, &Kind::Models);
    assert_eq!(
        (models[0].path.clone(), models[0].fetch.len(), models[0].slot.as_str()),
        (dir.clone(), 1, "matte.model")
    );
    assert_eq!(addon.provided(&comp.app, &Kind::Other("hologram".into())).len(), 1);
    assert_eq!(
        addon.problems,
        vec![
            Problem::NoFileForPlatform { kind: Kind::Format },
            Problem::Missing {
                kind: Kind::Helper,
                path: "bin/not-built.bin".into()
            }
        ],
        "what is wrong for this application, and only for it"
    );
    assert!(addon.usable(), "these problems do not block the rest");
    assert_eq!(
        addon.kinds(&comp.app),
        vec![Kind::Format, Kind::Helper, Kind::Data, Kind::Models, Kind::Other("hologram".into())]
    );

    let view = store(&temp, "gear-view", "1.0.0");
    let scan = view.scan();
    let formats = scan.provided(&view.app, &Kind::Format);
    assert_eq!(formats.len(), 1);
    assert_eq!(formats[0].1.path, dir.join("bin").join("view-only.bin"));
    assert_eq!(scan.get("test.mixed").unwrap().provided(&view.app, &Kind::Helper).len(), 0);
}

#[test]
fn what_cannot_be_read_is_skipped_with_the_reason() {
    let temp = TempDir::new("skipped");
    let store = store(&temp, "gear-comp", "0.3.0");
    format_addon(&temp.join("user/test.formats/1.0.0"), "test.formats", "1.0.0", "");
    write(&temp.join("user/broken/addon.toml"), "manifest = 1\n[addon]\nid = \"oops\"\n");
    write(
        &temp.join("user/too.new/3.0.0/addon.toml"),
        format_manifest("too.new", "3.0.0", "").replace("manifest = 1", "manifest = 2"),
    );
    write(&temp.join("user/.hidden/addon.toml"), format_manifest("test.hidden", "1.0.0", ""));
    write(&temp.join("user/a/b/c/addon.toml"), format_manifest("test.deep", "1.0.0", ""));
    write(&temp.join("user/just-a-file.txt"), "x");
    format_addon(&temp.join("user/by-hand"), "test.byhand", "1.0.0", "");

    let scan = store.scan();
    assert_eq!(
        scan.addons.iter().map(|a| a.id()).collect::<Vec<_>>(),
        vec!["test.byhand", "test.formats"]
    );
    assert_eq!(scan.skipped.len(), 2, "{:?}", scan.skipped);
    let reasons: String = scan
        .skipped
        .iter()
        .map(|(p, why)| format!("{}: {why}\n", p.file_name().unwrap().to_string_lossy()))
        .collect();
    assert!(reasons.contains("broken: addon.toml:") && reasons.contains("add-on id"), "{reasons}");
    assert!(reasons.contains("3.0.0: ") && reasons.contains("too old"), "{reasons}");
    assert_eq!(
        scan.get("test.byhand").unwrap().problems,
        vec![Problem::Misplaced {
            expected: "test.byhand/1.0.0".into()
        }]
    );
}

#[test]
fn remove_takes_every_installed_version_and_nothing_else() {
    let temp = TempDir::new("remove");
    let store = store(&temp, "gear-comp", "0.3.0");
    format_addon(&temp.join("user/test.formats/1.0.0"), "test.formats", "1.0.0", "");
    format_addon(&temp.join("user/test.formats/1.1.0"), "test.formats", "1.1.0", "");
    format_addon(&temp.join("user/test.other/1.0.0"), "test.other", "1.0.0", "");
    format_addon(&temp.join("program-gear-comp/addons/shipped"), "test.shipped", "1.0.0", "");
    store.set_enabled("test.formats", false).unwrap();

    store.remove("test.formats").unwrap();
    assert!(!temp.join("user/test.formats").exists());
    assert!(store.disabled().is_empty(), "a later install starts switched on");
    assert!(matches!(store.remove("test.formats").unwrap_err(), Error::NotInstalled { .. }));
    assert!(matches!(store.remove("test.shipped").unwrap_err(), Error::NotRemovable { .. }));
    assert!(temp.join("program-gear-comp/addons/shipped/addon.toml").is_file());
    assert!(matches!(store.remove("../test.other").unwrap_err(), Error::Invalid(_)));
    assert_eq!(
        store.scan().addons.iter().map(|a| a.id()).collect::<Vec<_>>(),
        vec!["test.other", "test.shipped"]
    );
    let left: Vec<String> = std::fs::read_dir(temp.join("user"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".removed"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn the_example_add_ons_pack_and_install() {
    let temp = TempDir::new("examples");
    let store = store(&temp, "gear-comp", "0.3.0");
    for (folder, id, kind) in [
        ("workflows-addon", "example.workflows", Kind::Data),
        ("scripts-addon", "example.scripts", Kind::Scripts),
    ] {
        let packed = pack(&examples().join(folder), Some(temp.path())).unwrap();
        assert!(packed.manifest.warnings.is_empty(), "{folder}: {:?}", packed.manifest.warnings);
        let installed = store.install_file(&packed.file).unwrap();
        assert_eq!(installed.id(), id);
        assert!(installed.problems.is_empty(), "{folder}: {:?}", installed.problems);
        assert_eq!(installed.provided(&store.app, &kind).len(), 1, "{folder}");
    }
    // the format example names libraries that are not in the repository: build stand-ins
    let dir = temp.join("format-addon");
    copy_dir(&examples().join("format-addon"), &dir);
    let e = pack(&dir, Some(temp.path())).unwrap_err();
    assert!(e.to_string().contains("no platform has all its files"), "{e}");
    for library in ["example_format.dll", "libexample_format.so", "libexample_format.dylib"] {
        write(&dir.join("bin").join(library), "stand-in");
    }
    let packed = pack(&dir, Some(temp.path())).unwrap();
    let installed = store.install_file(&packed.file).unwrap();
    assert_eq!(installed.provided(&store.app, &Kind::Format).len(), 1);
    assert!(installed.binary_only());
}

/// On Windows a library in use cannot be moved. The add-on that holds it then stays whole:
/// nothing is half removed or half replaced.
#[cfg(windows)]
#[test]
fn a_file_in_use_stops_a_removal_or_a_replacement_and_nothing_is_lost() {
    use std::os::windows::fs::OpenOptionsExt;

    let temp = TempDir::new("inuse");
    let source = temp.join("source");
    format_addon(&source, "test.formats", "1.0.0", "");
    let packed = pack(&source, Some(temp.path())).unwrap();
    let store = store(&temp, "gear-comp", "0.3.0");
    let installed = store.install_file(&packed.file).unwrap();
    let library = installed.dir.join("bin").join(library_name());
    let before = std::fs::read(&library).unwrap();

    // as a loaded library is held: open, and not shared for deletion
    let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&library).unwrap();

    let e = store.remove("test.formats").unwrap_err();
    assert!(matches!(e, Error::InUse { .. }), "{e}");
    assert!(e.to_string().contains("close the Gear applications"));
    let e = store.install_file(&packed.file).unwrap_err();
    assert!(matches!(e, Error::InUse { .. }), "{e}");
    assert!(store.prune().is_empty());

    let scan = store.scan();
    assert_eq!(scan.addons.len(), 1);
    assert_eq!(scan.provided(&store.app, &Kind::Format)[0].1.path, library);
    assert_eq!(std::fs::read(&library).unwrap(), before);
    let names: Vec<String> = std::fs::read_dir(temp.join("user"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["test.formats"], "no temporary folder left");

    // a newer version installs beside the one in use
    format_addon(&source, "test.formats", "1.1.0", "");
    let newer = pack(&source, Some(temp.path())).unwrap();
    assert_eq!(store.install_file(&newer.file).unwrap().version(), &Version::new(1, 1, 0));
    assert_eq!(store.scan().get("test.formats").unwrap().version(), &Version::new(1, 1, 0));
    assert!(store.prune().is_empty(), "the old version is still in use: left for next time");
    assert!(library.is_file());

    drop(held);
    assert_eq!(store.prune(), vec![temp.join("user").join("test.formats").join("1.0.0")]);
    store.remove("test.formats").unwrap();
    assert!(store.scan().addons.is_empty());
}
