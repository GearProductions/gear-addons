//! Shared by the tests: temporary folders that remove themselves, and small add-on folders.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use gear_addon::{App, Roots, Store};

/// A folder of the system's temporary folder, removed when the value is dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(label: &str) -> TempDir {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "gear-addon-test-{}-{}-{label}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn join(&self, relative: &str) -> PathBuf {
        self.0.join(relative)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Writes a file, making its folders.
pub fn write(path: &Path, content: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// The repository's `examples` folder.
pub fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("examples")
}

/// Copies a folder and everything in it.
pub fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// The manifest of a format add-on with a library for every platform, for `gear-comp` and
/// `gear-view`. `extra` is appended (more tables).
pub fn format_manifest(id: &str, version: &str, extra: &str) -> String {
    format!(
        "manifest = 1\n\n[addon]\nid = \"{id}\"\nname = \"Test formats\"\nversion = \"{version}\"\ncategory = \"formats\"\npublisher = \"Test\"\nlicense = \"MIT\"\nsource = \"https://example.org/source\"\n\n{extra}\n[[provides]]\nkind = \"format\"\napps = [\"gear-comp\", \"gear-view\"]\n[provides.files]\nwindows-x86_64 = \"bin/formats.dll\"\nlinux-x86_64 = \"bin/libformats.so\"\nlinux-aarch64 = \"bin/libformats.so\"\nmacos-aarch64 = \"bin/libformats.dylib\"\nmacos-x86_64 = \"bin/libformats.dylib\"\n"
    )
}

/// Makes the folder of a format add-on, with stand-ins for its libraries.
pub fn format_addon(dir: &Path, id: &str, version: &str, extra: &str) {
    write(&dir.join("addon.toml"), format_manifest(id, version, extra));
    for library in ["formats.dll", "libformats.so", "libformats.dylib"] {
        write(&dir.join("bin").join(library), format!("stand-in for {library} of {id} {version}"));
    }
}

/// An application of this id and version, with its own empty program folder under `temp`.
pub fn app(temp: &TempDir, id: &str, version: &str) -> App {
    let program = temp.join(&format!("program-{id}"));
    std::fs::create_dir_all(&program).unwrap();
    App::new(id, version, program).unwrap()
}

/// A store whose three places are all under `temp`: `dev`, `program-<id>/addons`, `user`.
pub fn store(temp: &TempDir, id: &str, version: &str) -> Store {
    let app = app(temp, id, version);
    let roots = Roots {
        dev: vec![temp.join("dev")],
        bundled: Some(app.program_dir.join("addons")),
        user: Some(temp.join("user")),
    };
    Store::with_roots(app, roots)
}
