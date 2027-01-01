//! The network part, against a small server on this machine: an index is fetched, a package it
//! lists is downloaded, checked and installed, a model file is fetched once.
#![cfg(feature = "registry")]

mod common;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use common::{format_addon, store, TempDir};
use gear_addon::index::{Entry, Index, Package, Release};
use gear_addon::registry::{download, fetch_index};
use gear_addon::{pack, Error, Fetch, Kind, Origin, Packed, Platform, Version};

/// Serves fixed bodies over HTTP on a free port of this machine, and counts the requests.
struct Server {
    port: u16,
    bodies: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Server {
            port: listener.local_addr().unwrap().port(),
            bodies: Default::default(),
            requests: Default::default(),
        };
        let (bodies, requests) = (server.bodies.clone(), server.requests.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut request = Vec::new();
                let mut byte = [0u8; 1];
                while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
                    request.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&request);
                let path = text.split_whitespace().nth(1).unwrap_or("").to_string();
                requests.lock().unwrap().push(path.clone());
                let body = bodies.lock().unwrap().get(&path).cloned();
                let (status, body) = match body {
                    Some(body) => ("200 OK", body),
                    None => ("404 Not Found", b"not here".to_vec()),
                };
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&body));
            }
        });
        server
    }

    fn put(&self, path: &str, body: impl Into<Vec<u8>>) {
        self.bodies.lock().unwrap().insert(path.to_string(), body.into());
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn requests(&self, path: &str) -> usize {
        self.requests.lock().unwrap().iter().filter(|p| *p == path).count()
    }
}

fn package_of(temp: &TempDir, id: &str, version: &str) -> Packed {
    let source = temp.join(&format!("source-{id}-{version}"));
    format_addon(&source, id, version, "");
    pack(&source, Some(temp.path())).unwrap()
}

/// An index with one add-on and one release, whose package is served at `path`.
fn index_for(server: &Server, id: &str, version: &str, path: &str, sha256: &str, size: u64) -> Index {
    Index {
        index: 1,
        addons: vec![Entry {
            id: id.to_string(),
            name: "Test formats".into(),
            category: gear_addon::Category::Formats,
            publisher: "Test".into(),
            official: true,
            description: String::new(),
            license: "MIT".into(),
            source: String::new(),
            homepage: String::new(),
            releases: vec![Release {
                version: Version::parse(version).unwrap(),
                yanked: false,
                requires: Default::default(),
                apps: vec!["gear-comp".into()],
                kinds: vec!["format".into()],
                packages: [(
                    "any".to_string(),
                    Package {
                        url: server.url(path),
                        sha256: sha256.to_string(),
                        size,
                    },
                )]
                .into(),
            }],
        }],
    }
}

fn user_leftovers(temp: &TempDir) -> Vec<String> {
    match std::fs::read_dir(temp.join("user")) {
        Ok(entries) => entries
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with('.'))
            .collect(),
        Err(_) => Vec::new(),
    }
}

#[test]
fn an_add_on_is_installed_from_an_index() {
    let temp = TempDir::new("fromindex");
    let server = Server::start();
    let packed = package_of(&temp, "gear.formats", "1.0.0");
    server.put("/packages/gear.formats-1.0.0.gearaddon", std::fs::read(&packed.file).unwrap());
    server.put(
        "/index.json",
        index_for(
            &server,
            "gear.formats",
            "1.0.0",
            "/packages/gear.formats-1.0.0.gearaddon",
            &packed.sha256,
            packed.size,
        )
        .to_json(),
    );

    let store = store(&temp, "gear-comp", "0.3.0");
    let address = server.url("/index.json");
    let index = fetch_index(&address).unwrap();
    let available = index.available(&store.app, Platform::current().unwrap());
    assert_eq!(available.len(), 1);
    let offer = available[0];

    let mut seen = Vec::new();
    let installed = store
        .install_from_index(&address, offer.entry, offer.release, offer.package, &mut |done, of| {
            seen.push((done, of));
            true
        })
        .unwrap();
    assert_eq!(seen.last(), Some(&(packed.size, packed.size)));
    assert_eq!(
        installed.origin,
        Origin::Index {
            index: address.clone(),
            url: offer.package.url.clone(),
            sha256: packed.sha256.clone(),
            official: true
        }
    );
    assert!(installed.origin.official() && installed.origin.listed());
    assert_eq!(installed.dir, temp.join("user").join("gear.formats").join("1.0.0"));
    assert!(
        user_leftovers(&temp).is_empty(),
        "the downloaded file is gone: {:?}",
        user_leftovers(&temp)
    );

    // found again by a later scan, with the same record
    let scan = store.scan();
    assert_eq!(scan.get("gear.formats").unwrap().origin, installed.origin);
    assert_eq!(scan.provided(&store.app, &Kind::Format).len(), 1);
    assert!(index
        .available(&common::app(&temp, "gear-render", "1.0.0"), Platform::current().unwrap())
        .is_empty());
}

#[test]
fn what_does_not_match_the_index_is_not_installed() {
    let temp = TempDir::new("mismatch");
    let server = Server::start();
    let packed = package_of(&temp, "gear.formats", "1.0.0");
    let bytes = std::fs::read(&packed.file).unwrap();
    server.put("/p.gearaddon", bytes.clone());
    let store = store(&temp, "gear-comp", "0.3.0");
    let attempt = |index: &Index| {
        let entry = &index.addons[0];
        let release = &entry.releases[0];
        store
            .install_from_index("http://127.0.0.1/index.json", entry, release, &release.packages["any"], &mut |_, _| true)
            .unwrap_err()
    };

    // another sha256 than the index pins
    let e = attempt(&index_for(&server, "gear.formats", "1.0.0", "/p.gearaddon", &"0".repeat(64), packed.size));
    assert!(
        matches!(
            e,
            Error::Mismatch {
                what: "the download's sha256",
                ..
            }
        ),
        "{e}"
    );
    // more bytes, and fewer, than the index says
    let e = attempt(&index_for(
        &server,
        "gear.formats",
        "1.0.0",
        "/p.gearaddon",
        &packed.sha256,
        packed.size - 10,
    ));
    assert!(
        matches!(
            e,
            Error::Mismatch {
                what: "the download's size",
                ..
            }
        ),
        "{e}"
    );
    let e = attempt(&index_for(
        &server,
        "gear.formats",
        "1.0.0",
        "/p.gearaddon",
        &packed.sha256,
        packed.size + 10,
    ));
    assert!(
        matches!(
            e,
            Error::Mismatch {
                what: "the download's size",
                ..
            } | Error::Network(_)
        ),
        "{e}"
    );
    // the right bytes, but the package is another add-on, or another version, than the index says
    let e = attempt(&index_for(&server, "gear.other", "1.0.0", "/p.gearaddon", &packed.sha256, packed.size));
    assert!(
        matches!(
            e,
            Error::Mismatch {
                what: "the package's add-on id",
                ..
            }
        ),
        "{e}"
    );
    let e = attempt(&index_for(&server, "gear.formats", "2.0.0", "/p.gearaddon", &packed.sha256, packed.size));
    assert!(
        matches!(
            e,
            Error::Mismatch {
                what: "the package's version",
                ..
            }
        ),
        "{e}"
    );
    // not there, stopped by the user, and an address that is not allowed
    let e = attempt(&index_for(
        &server,
        "gear.formats",
        "1.0.0",
        "/missing.gearaddon",
        &packed.sha256,
        packed.size,
    ));
    assert!(matches!(e, Error::Network(_)), "{e}");
    let index = index_for(&server, "gear.formats", "1.0.0", "/p.gearaddon", &packed.sha256, packed.size);
    let release = &index.addons[0].releases[0];
    let e = store
        .install_from_index("x", &index.addons[0], release, &release.packages["any"], &mut |_, _| false)
        .unwrap_err();
    assert!(matches!(e, Error::Cancelled), "{e}");
    let mut elsewhere = index.clone();
    elsewhere.addons[0].releases[0].packages.get_mut("any").unwrap().url = "http://example.org/p.gearaddon".into();
    let e = attempt(&elsewhere);
    assert!(matches!(&e, Error::Network(why) if why.contains("only https://")), "{e}");

    assert!(store.scan().addons.is_empty(), "nothing was installed");
    assert!(user_leftovers(&temp).is_empty(), "nothing was left: {:?}", user_leftovers(&temp));
}

#[test]
fn an_index_that_breaks_the_rules_is_refused() {
    let server = Server::start();
    server.put("/garbage.json", "<html>not an index</html>");
    server.put("/future.json", "{\"index\": 5, \"addons\": []}");
    let mut plain = index_for(&server, "gear.formats", "1.0.0", "/p", &"a".repeat(64), 5);
    plain.addons[0].releases[0].packages.get_mut("any").unwrap().url = "http://example.org/p.gearaddon".into();
    server.put("/plain-http.json", plain.to_json());
    server.put(
        "/empty.json",
        Index {
            index: 1,
            addons: Vec::new(),
        }
        .to_json(),
    );

    assert!(matches!(fetch_index(&server.url("/garbage.json")).unwrap_err(), Error::Index(_)));
    assert!(fetch_index(&server.url("/future.json")).unwrap_err().to_string().contains("too old"));
    assert!(fetch_index(&server.url("/plain-http.json")).unwrap_err().to_string().contains("https://"));
    assert!(matches!(fetch_index(&server.url("/missing.json")).unwrap_err(), Error::Network(_)));
    assert!(
        matches!(fetch_index("http://example.org/index.json").unwrap_err(), Error::Network(_)),
        "plain http is this machine only"
    );
    assert!(matches!(fetch_index("ftp://example.org/index.json").unwrap_err(), Error::Network(_)));
    assert_eq!(fetch_index(&server.url("/empty.json")).unwrap().addons.len(), 0);
}

#[test]
fn a_model_file_is_fetched_once_and_checked() {
    let temp = TempDir::new("fetch");
    let server = Server::start();
    let weights = vec![42u8; 70_000];
    server.put("/weights.bin", weights.clone());
    let sha256 = {
        let file = temp.join("weights.bin");
        std::fs::write(&file, &weights).unwrap();
        gear_addon::sha256_file(&file).unwrap().0
    };
    let store = store(&temp, "gear-comp", "0.3.0");
    let fetch = Fetch {
        name: "small/weights.bin".into(),
        url: server.url("/weights.bin"),
        sha256: sha256.clone(),
        size: 70_000,
        license: "Apache-2.0".into(),
    };

    assert_eq!(store.fetched("test.models", &fetch), None);
    let path = store.fetch("test.models", &fetch, &mut |_, _| true).unwrap();
    assert_eq!(
        path,
        temp.join("user").join(".fetched").join("test.models").join("small").join("weights.bin")
    );
    assert_eq!(std::fs::read(&path).unwrap(), weights);
    assert_eq!(store.fetched("test.models", &fetch), Some(path.clone()));
    assert_eq!(store.fetch("test.models", &fetch, &mut |_, _| true).unwrap(), path);
    assert_eq!(server.requests("/weights.bin"), 1, "the second call found the file");
    assert!(store.scan().addons.is_empty(), "fetched files are not add-ons");

    // a file cut short on disk is not trusted: fetched again
    std::fs::write(&path, b"cut").unwrap();
    assert_eq!(store.fetched("test.models", &fetch), None);
    store.fetch("test.models", &fetch, &mut |_, _| true).unwrap();
    assert_eq!(server.requests("/weights.bin"), 2);

    // a new version of the add-on names other content under the same name: fetched again, and
    // refused when what comes is not what the manifest promises
    let other = Fetch {
        sha256: "1".repeat(64),
        ..fetch.clone()
    };
    assert_eq!(store.fetched("test.models", &other), None);
    let e = store.fetch("test.models", &other, &mut |_, _| true).unwrap_err();
    assert!(
        matches!(
            e,
            Error::Mismatch {
                what: "the download's sha256",
                ..
            }
        ),
        "{e}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), weights, "the file that was there is untouched");
    assert_eq!(
        store.fetched("test.models", &fetch),
        None,
        "but it lost its mark: it will be checked again"
    );
    assert!(matches!(
        store.fetch("../escape", &fetch, &mut |_, _| true).unwrap_err(),
        Error::Invalid(_)
    ));

    // a plain download, to a file of the caller's choosing
    let dest = temp.join("direct.bin");
    download(&server.url("/weights.bin"), &sha256.to_uppercase(), 70_000, &dest, &mut |_, _| true).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), weights);
    assert!(download(&server.url("/weights.bin"), &sha256, 70_000, &dest, &mut |done, _| done < 1).is_err());
    assert_eq!(
        std::fs::read(&dest).unwrap(),
        weights,
        "a download that fails leaves the file that was there"
    );
    let parts: Vec<_> = std::fs::read_dir(temp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".part"))
        .collect();
    assert!(parts.is_empty(), "{parts:?}");
}
