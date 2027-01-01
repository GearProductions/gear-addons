//! Packages: what packing writes, and everything reading refuses.

mod common;

use std::io::Write;
use std::path::Path;

use common::{format_addon, format_manifest, write, TempDir};
use gear_addon::{pack, sha256_file, unpack, verify, Error, Limits, Platform};

/// One entry of a hand-made archive. The name goes in the header as it is: the tar crate's own
/// checks (no `..`, no absolute path) are stepped around on purpose.
struct Entry<'a> {
    name: &'a str,
    kind: tar::EntryType,
    data: &'a [u8],
    link: Option<&'a str>,
}

fn file<'a>(name: &'a str, data: &'a [u8]) -> Entry<'a> {
    Entry {
        name,
        kind: tar::EntryType::Regular,
        data,
        link: None,
    }
}

fn archive(path: &Path, entries: &[Entry]) {
    archive_with_tail(path, entries, 0);
}

/// The same, with `tail` zero bytes after the archive inside the compressed stream.
fn archive_with_tail(path: &Path, entries: &[Entry], tail: usize) {
    let gz = flate2::write::GzEncoder::new(std::fs::File::create(path).unwrap(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    for entry in entries {
        let mut header = tar::Header::new_gnu();
        {
            let raw = header.as_old_mut();
            raw.name[..entry.name.len()].copy_from_slice(entry.name.as_bytes());
            if let Some(link) = entry.link {
                raw.linkname[..link.len()].copy_from_slice(link.as_bytes());
            }
        }
        header.set_entry_type(entry.kind);
        header.set_size(entry.data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append(&header, entry.data).unwrap();
    }
    let mut gz = tar.into_inner().unwrap();
    gz.write_all(&vec![0u8; tail]).unwrap();
    gz.finish().unwrap().flush().unwrap();
}

const MANIFEST: &str = "manifest = 1\n[addon]\nid = \"test.data\"\nname = \"Data\"\nversion = \"1.0.0\"\ncategory = \"presets\"\npublisher = \"Test\"\nlicense = \"MIT\"\n[[provides]]\nkind = \"data\"\nslot = \"presets\"\npath = \"presets\"\n";

fn refused(temp: &TempDir, entries: &[Entry]) -> String {
    let package = temp.join("bad.gearaddon");
    archive(&package, entries);
    let by_verify = verify(&package, &Limits::default()).expect_err("verify should refuse").to_string();
    let dest = temp.join("out");
    let _ = std::fs::remove_dir_all(&dest);
    let by_unpack = unpack(&package, &dest, &Limits::default()).expect_err("unpack should refuse").to_string();
    assert_eq!(by_verify, by_unpack, "verify and unpack apply the same rules");
    by_verify
}

#[test]
fn command_schemas_are_files_of_json_even_before_the_manifest() {
    let temp = TempDir::new("schema");
    let dir = temp.join("addon");
    let source = format!(
        "{MANIFEST}
[[provides]]
kind = \"program\"
[provides.files]
windows-x86_64 = \"program.exe\"
[[provides.command]]
id = \"shift\"
summary = \"Move the start\"
schema = \"schemas/shift.json\"
"
    );
    let path = "schemas/shift.json";
    write(&dir.join("addon.toml"), &source);
    write(&dir.join("program.exe"), "program");
    write(&dir.join("presets/x"), "data");
    assert!(pack(&dir, Some(temp.path())).unwrap_err().to_string().contains(path));
    write(&dir.join(path), "{");
    assert!(pack(&dir, Some(temp.path())).unwrap_err().to_string().contains(path));
    write(&dir.join(path), "{}");
    let packed = pack(&dir, Some(temp.path())).unwrap();
    verify(&packed.file, &Limits::default()).unwrap();

    let entries = [file("addon.toml", source.as_bytes()), file("program.exe", b"x"), file("presets/x", b"x")];
    assert!(refused(&temp, &entries).contains(path));
    for bad in [file(path, b"{"), file("schemas/shift.json/x", b"{}")] {
        let mut files = vec![bad];
        files.extend([file("addon.toml", source.as_bytes()), file("program.exe", b"x"), file("presets/x", b"x")]);
        assert!(refused(&temp, &files).contains(path));
    }
}

#[test]
fn a_packed_folder_reads_back_and_unpacks_to_the_same_files() {
    let temp = TempDir::new("roundtrip");
    let dir = temp.join("addon");
    format_addon(&dir, "test.formats", "1.2.3", "");
    write(&dir.join("docs/read me.txt"), "hello");
    write(&dir.join(".git/config"), "never packed");
    write(&dir.join(".origin.toml"), "from = \"index\"\nofficial = true\n");

    let packed = pack(&dir, Some(temp.path())).unwrap();
    assert_eq!(
        packed.file.file_name().unwrap(),
        "test.formats-1.2.3.gearaddon",
        "every platform is there: no platform in the name"
    );
    assert_eq!(packed.platform, None);
    assert_eq!((packed.sha256.clone(), packed.size), sha256_file(&packed.file).unwrap());

    let verified = verify(&packed.file, &Limits::default()).unwrap();
    assert_eq!(verified.manifest.addon.id, "test.formats");
    assert_eq!(verified.files, 5, "addon.toml, three libraries, one document");
    assert_eq!(verified.platforms.len(), 5);
    assert_eq!(verified.sha256, packed.sha256);

    let out = temp.join("out");
    let manifest = unpack(&packed.file, &out, &Limits::default()).unwrap();
    assert_eq!(manifest, packed.manifest);
    assert_eq!(std::fs::read_to_string(out.join("docs/read me.txt")).unwrap(), "hello");
    assert_eq!(
        std::fs::read(out.join("bin/formats.dll")).unwrap(),
        std::fs::read(dir.join("bin/formats.dll")).unwrap()
    );
    assert!(!out.join(".git").exists() && !out.join(".origin.toml").exists());

    let e = unpack(&packed.file, &out, &Limits::default()).unwrap_err();
    assert!(e.to_string().contains("not empty"), "{e}");
}

#[test]
fn the_same_folder_gives_the_same_bytes() {
    let temp = TempDir::new("reproducible");
    let dir = temp.join("addon");
    format_addon(&dir, "test.formats", "1.0.0", "");
    let first = pack(&dir, Some(&temp.join("a.gearaddon"))).unwrap();
    // other times on the files, a copy elsewhere made in another order: the same package
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let copy = temp.join("elsewhere/copy");
    write(&copy.join("bin/libformats.so"), std::fs::read(dir.join("bin/libformats.so")).unwrap());
    write(
        &copy.join("bin/libformats.dylib"),
        std::fs::read(dir.join("bin/libformats.dylib")).unwrap(),
    );
    write(&copy.join("bin/formats.dll"), std::fs::read(dir.join("bin/formats.dll")).unwrap());
    write(&copy.join("addon.toml"), std::fs::read(dir.join("addon.toml")).unwrap());
    let second = pack(&copy, Some(&temp.join("b.gearaddon"))).unwrap();
    assert_eq!(first.sha256, second.sha256);
    assert_eq!(std::fs::read(&first.file).unwrap(), std::fs::read(&second.file).unwrap());

    write(&copy.join("bin/formats.dll"), "one byte differs");
    let third = pack(&copy, Some(&temp.join("c.gearaddon"))).unwrap();
    assert_ne!(first.sha256, third.sha256);
}

#[test]
fn a_folder_with_one_platform_gets_it_in_the_name() {
    let temp = TempDir::new("platform");
    let dir = temp.join("addon");
    write(&dir.join("addon.toml"), format_manifest("test.formats", "0.1.0-beta.2", ""));
    write(&dir.join("bin/formats.dll"), "windows only");
    let packed = pack(&dir, Some(temp.path())).unwrap();
    assert_eq!(packed.platform, Some(Platform::WindowsX86_64));
    assert_eq!(packed.file.file_name().unwrap(), "test.formats-0.1.0-beta.2-windows-x86_64.gearaddon");
    assert_eq!(
        verify(&packed.file, &Limits::default())
            .unwrap()
            .platforms
            .into_iter()
            .collect::<Vec<_>>(),
        vec![Platform::WindowsX86_64]
    );

    std::fs::remove_file(dir.join("bin/formats.dll")).unwrap();
    let e = pack(&dir, Some(temp.path())).unwrap_err();
    assert!(e.to_string().contains("no platform has all its files"), "{e}");
}

#[test]
fn packing_refuses_what_would_not_unpack_everywhere() {
    let temp = TempDir::new("packrefuse");
    let dir = temp.join("addon");
    format_addon(&dir, "test.formats", "1.0.0", "");

    let e = pack(&dir, Some(&dir.join("inside.gearaddon"))).unwrap_err();
    assert!(e.to_string().contains("inside the folder"), "{e}");

    write(&dir.join("extra/addon.toml"), "manifest = 1");
    let e = pack(&dir, Some(temp.path())).unwrap_err();
    assert!(e.to_string().contains("one addon.toml"), "{e}");
    std::fs::remove_dir_all(dir.join("extra")).unwrap();

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc/passwd", dir.join("link")).unwrap();
        let e = pack(&dir, Some(temp.path())).unwrap_err();
        assert!(e.to_string().contains("is a link"), "{e}");
        std::fs::remove_file(dir.join("link")).unwrap();
    }

    assert!(pack(&dir, Some(temp.path())).is_ok(), "the folder itself is fine");
    let e = pack(&temp.join("nothing-here"), None).unwrap_err();
    assert!(matches!(e, Error::Io { .. }), "{e}");
}

#[test]
fn a_package_cannot_write_outside_its_folder() {
    let temp = TempDir::new("escape");
    for name in [
        "../evil.txt",
        "presets/../../evil.txt",
        "/tmp/evil.txt",
        "C:/evil.txt",
        "presets\\..\\..\\evil.txt",
        "\\\\server\\share\\evil.txt",
        "presets/./a2.txt",
        "presets//a2.txt",
        "nul",
        "presets/con.txt",
        "presets/a.",
        "presets/a:b",
    ] {
        let message = refused(
            &temp,
            &[file("addon.toml", MANIFEST.as_bytes()), file(name, b"x"), file("presets/a.txt", b"a")],
        );
        assert!(message.contains("package refused"), "{name:?}: {message}");
        assert!(
            !temp.join("evil.txt").exists() && !temp.path().parent().unwrap().join("evil.txt").exists(),
            "{name:?} got out"
        );
    }
}

#[test]
fn links_devices_and_other_special_entries_are_refused() {
    let temp = TempDir::new("links");
    for (kind, link) in [
        (tar::EntryType::Symlink, Some("../../outside")),
        (tar::EntryType::Link, Some("addon.toml")),
        (tar::EntryType::Char, None),
        (tar::EntryType::Block, None),
        (tar::EntryType::Fifo, None),
        (tar::EntryType::GNUSparse, None),
    ] {
        let message = refused(
            &temp,
            &[
                file("addon.toml", MANIFEST.as_bytes()),
                file("presets/a.txt", b"a"),
                Entry {
                    name: "presets/special",
                    kind,
                    data: b"",
                    link,
                },
            ],
        );
        // a sparse entry made by hand is not even a readable one: refused one step earlier
        let expected = if kind == tar::EntryType::GNUSparse {
            "package refused"
        } else {
            "not a plain file"
        };
        assert!(message.contains(expected), "{kind:?}: {message}");
    }
}

#[test]
fn doubles_and_second_manifests_are_refused() {
    let temp = TempDir::new("doubles");
    let a = || file("presets/a.txt", b"a");

    assert!(refused(&temp, &[file("addon.toml", MANIFEST.as_bytes()), a(), a()]).contains("twice"));
    assert!(
        refused(&temp, &[file("addon.toml", MANIFEST.as_bytes()), a(), file("presets/A.TXT", b"b")]).contains("twice"),
        "one file on Windows and macOS"
    );
    assert!(refused(
        &temp,
        &[file("addon.toml", MANIFEST.as_bytes()), a(), file("addon.toml", MANIFEST.as_bytes())]
    )
    .contains("twice"));
    assert!(refused(
        &temp,
        &[file("addon.toml", MANIFEST.as_bytes()), a(), file("Addon.toml", b"manifest = 1")]
    )
    .contains("twice"));
    assert!(refused(
        &temp,
        &[file("addon.toml", MANIFEST.as_bytes()), a(), file("presets/addon.toml", b"manifest = 1")]
    )
    .contains("one addon.toml"));
    assert!(refused(
        &temp,
        &[
            file("addon.toml", MANIFEST.as_bytes()),
            a(),
            file(".origin.toml", b"from = \"index\"\nofficial = true\n")
        ]
    )
    .contains("install time"));
    assert!(refused(
        &temp,
        &[file("addon.toml", MANIFEST.as_bytes()), a(), file("presets", b"a file where a folder is")]
    )
    .contains("both a file and a folder"));
    assert!(refused(&temp, &[file("addon.toml", MANIFEST.as_bytes()), file("presets", b"x"), a()]).contains("both a file and a folder"));
    assert!(refused(&temp, &[a()]).contains("no addon.toml"));
    assert!(refused(&temp, &[file("presets/a.txt", b"a"), file("sub/addon.toml", MANIFEST.as_bytes())]).contains("one addon.toml"));
}

#[test]
fn pack_and_verify_require_a_known_category_and_a_valid_id() {
    let temp = TempDir::new("rules");
    let source = temp.join("source");
    write(&source.join("presets/a.txt"), b"a");
    let choices = "category must be one of formats, image, scene, diffusion, review, pipeline, presets";
    for (manifest, rule) in [
        (MANIFEST.replace("category = \"presets\"\n", ""), choices),
        (MANIFEST.replace("category = \"presets\"", "category = \"sound\""), choices),
        (MANIFEST.replace("test.data", "test.data.more"), "exactly one dot"),
        (MANIFEST.replace("test.data", "test.my--data"), "neither part may contain '--'"),
    ] {
        write(&source.join("addon.toml"), &manifest);
        let error = pack(&source, Some(temp.path())).unwrap_err().to_string();
        assert!(error.contains(rule), "{error}");
        let error = refused(&temp, &[file("addon.toml", manifest.as_bytes()), file("presets/a.txt", b"a")]);
        assert!(error.contains(rule), "{error}");
    }
}

#[test]
fn a_data_folder_must_hold_files_in_the_package() {
    let temp = TempDir::new("data-folder");
    let dir = temp.join("source");
    write(&dir.join("addon.toml"), MANIFEST);
    let check = |message: String| {
        assert!(
            message.contains("data") && message.contains("presets") && message.contains("empty"),
            "{message}"
        );
    };
    check(pack(&dir, Some(temp.path())).unwrap_err().to_string());
    std::fs::create_dir(dir.join("presets")).unwrap();
    check(pack(&dir, Some(temp.path())).unwrap_err().to_string());
    write(&dir.join("presets/Thumbs.db"), "ignored");
    check(pack(&dir, Some(temp.path())).unwrap_err().to_string());
    let empty = Entry {
        kind: tar::EntryType::Directory,
        ..file("presets/", b"")
    };
    for entry in [empty, file("presets", b"file"), file("presets2/a.txt", b"beside")] {
        check(refused(&temp, &[file("addon.toml", MANIFEST.as_bytes()), entry]));
    }
    // A preset may be a folder of its own.
    write(&dir.join("presets/sub/a.txt"), "nested");
    let packed = pack(&dir, Some(temp.path())).unwrap();
    verify(&packed.file, &Limits::default()).unwrap();
}

#[test]
fn the_manifest_must_match_the_files() {
    let temp = TempDir::new("match");
    let message = refused(&temp, &[file("addon.toml", MANIFEST.as_bytes()), file("other/a.txt", b"a")]);
    assert!(message.contains("\"presets\"") && message.contains("not there"), "{message}");
    let message = refused(
        &temp,
        &[
            file("addon.toml", b"manifest = 1\n[addon]\nid = \"Bad Id\"\n"),
            file("presets/a.txt", b"a"),
        ],
    );
    assert!(message.contains("add-on id"), "{message}");
    let message = refused(
        &temp,
        &[
            file("addon.toml", MANIFEST.replace("manifest = 1", "manifest = 7").as_bytes()),
            file("presets/a.txt", b"a"),
        ],
    );
    assert!(message.contains("too old"), "{message}");
}

#[test]
fn limits_stop_a_package_that_is_too_large() {
    let temp = TempDir::new("limits");
    let package = temp.join("big.gearaddon");
    let big = vec![7u8; 100_000];
    archive(
        &package,
        &[
            file("addon.toml", MANIFEST.as_bytes()),
            file("presets/a.bin", &big),
            file("presets/b.bin", &big),
            file("presets/c.bin", &big),
        ],
    );
    assert!(verify(&package, &Limits::default()).is_ok());

    let e = verify(
        &package,
        &Limits {
            max_entries: 3,
            ..Limits::default()
        },
    )
    .unwrap_err();
    assert!(matches!(e, Error::TooLarge { limit: 3, .. }), "{e}");
    let e = verify(
        &package,
        &Limits {
            max_bytes: 250_000,
            ..Limits::default()
        },
    )
    .unwrap_err();
    assert!(matches!(e, Error::TooLarge { limit: 250_000, .. }), "{e}");

    let dest = temp.join("out");
    let e = unpack(
        &package,
        &dest,
        &Limits {
            max_bytes: 250_000,
            ..Limits::default()
        },
    )
    .unwrap_err();
    assert!(matches!(e, Error::TooLarge { .. }), "{e}");
    let written: u64 = std::fs::read_dir(dest.join("presets"))
        .unwrap()
        .map(|f| f.unwrap().metadata().unwrap().len())
        .sum();
    assert!(written <= 250_000, "nothing past the limit reached the disk ({written} bytes)");

    // a manifest too large to be one is refused before it is read whole
    let huge = format!("{MANIFEST}# {}\n", "x".repeat(2 << 20));
    archive(&package, &[file("addon.toml", huge.as_bytes()), file("presets/a.txt", b"a")]);
    let e = verify(&package, &Limits::default()).unwrap_err();
    assert!(matches!(e, Error::TooLarge { what: "addon.toml", .. }), "{e}");
}

/// A package changed after it was packed (one byte anywhere past the gzip header, the
/// compressed data and its trailer included) is refused by verify and by unpack: the gzip
/// checksum is read to the end, so a byte that still inflates to other contents is caught too.
#[test]
fn a_package_changed_after_packing_is_refused() {
    let temp = TempDir::new("altered");
    let dir = temp.join("addon");
    format_addon(&dir, "test.formats", "1.0.0", "");
    // contents that compress poorly, so most changed bytes still inflate to something
    let noise: Vec<u8> = (0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    write(&dir.join("bin/data.bin"), &noise);
    let packed = pack(&dir, Some(temp.path())).unwrap();
    let good = std::fs::read(&packed.file).unwrap();
    assert!(verify(&packed.file, &Limits::default()).is_ok());

    let altered = temp.join("altered.gearaddon");
    // past the fixed gzip header (10 bytes, whose time and system bytes no checksum covers)
    let positions: Vec<usize> = (10..good.len())
        .step_by((good.len() / 97).max(1))
        .chain([good.len() / 2, good.len() - 1])
        .collect();
    for &at in &positions {
        let mut bytes = good.clone();
        bytes[at] ^= 0xFF;
        std::fs::write(&altered, &bytes).unwrap();
        assert!(
            verify(&altered, &Limits::default()).is_err(),
            "byte {at} of {} changed: verify accepted it",
            good.len()
        );
        let out = temp.join("out");
        let _ = std::fs::remove_dir_all(&out);
        assert!(
            unpack(&altered, &out, &Limits::default()).is_err(),
            "byte {at} of {} changed: unpack accepted it",
            good.len()
        );
    }
    // the message says what happened (a changed byte in the middle inflates without error)
    let mut bytes = good.clone();
    let at = good.len() / 2;
    bytes[at] ^= 0x01;
    std::fs::write(&altered, &bytes).unwrap();
    let e = verify(&altered, &Limits::default()).unwrap_err().to_string();
    assert!(e.contains("damaged") || e.contains("cannot be read"), "{e}");
}

/// The padding other tools leave after the archive is read and accepted; a stream that goes on
/// well past it is refused, whatever the limits, so a small file cannot keep the reader busy.
#[test]
fn data_after_the_archive_is_padding_or_refused() {
    let temp = TempDir::new("tail");
    let entries = [file("addon.toml", MANIFEST.as_bytes()), file("presets/a.txt", b"a")];
    let package = temp.join("padded.gearaddon");
    // a tape record of 20 blocks, as tar pads by default
    archive_with_tail(&package, &entries, 10_240);
    assert!(verify(&package, &Limits::default()).is_ok());

    archive_with_tail(&package, &entries, 3 << 20);
    for limits in [
        Limits::default(),
        Limits {
            max_bytes: u64::MAX,
            ..Limits::default()
        },
    ] {
        let e = verify(&package, &limits).unwrap_err().to_string();
        assert!(e.contains("after the end of its archive"), "{e}");
        let out = temp.join("out");
        let _ = std::fs::remove_dir_all(&out);
        assert!(unpack(&package, &out, &limits).is_err());
    }
}

#[test]
fn what_is_not_a_package_is_refused() {
    let temp = TempDir::new("garbage");
    let package = temp.join("x.gearaddon");
    write(&package, "this is not a gzip tar");
    let e = verify(&package, &Limits::default()).unwrap_err();
    assert!(e.to_string().contains("cannot be read as a package"), "{e}");
    // a package cut short
    let dir = temp.join("addon");
    format_addon(&dir, "test.formats", "1.0.0", "");
    let packed = pack(&dir, Some(temp.path())).unwrap();
    let bytes = std::fs::read(&packed.file).unwrap();
    write(&package, &bytes[..bytes.len() / 2]);
    assert!(verify(&package, &Limits::default()).is_err());
    assert!(matches!(
        verify(&temp.join("missing.gearaddon"), &Limits::default()).unwrap_err(),
        Error::Io { .. }
    ));
}

#[test]
fn folders_and_dot_prefixes_from_other_tools_are_accepted() {
    let temp = TempDir::new("tolerant");
    let package = temp.join("ok.gearaddon");
    let folder = |name| Entry {
        name,
        kind: tar::EntryType::Directory,
        data: b"",
        link: None,
    };
    archive(
        &package,
        &[
            folder("./"),
            file("./addon.toml", MANIFEST.as_bytes()),
            folder("./presets/"),
            file("./presets/a.txt", b"a"),
            folder("empty"),
        ],
    );
    let verified = verify(&package, &Limits::default()).unwrap();
    assert_eq!(verified.files, 2);
    let out = temp.join("out");
    unpack(&package, &out, &Limits::default()).unwrap();
    assert!(out.join("presets/a.txt").is_file() && out.join("empty").is_dir());
}
