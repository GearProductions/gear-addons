The program is `crates/example-helper` of this repository. Build it
(`cargo build --release -p gear-addon-helper`), copy it in `bin/`, then `gear-addon pack`
this folder. The tests of `crates/example-helper` do exactly that and call the installed helper.
