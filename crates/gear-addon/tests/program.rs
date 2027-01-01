//! The manifest of the example program, and what is refused in one.

use gear_addon::{Kind, Manifest};

#[test]
fn commands_use_node_ids_and_settings_but_can_require_an_argument() {
    let good = r#"manifest = 1
[addon]
id = "test.cut"
name = "Cut"
version = "1.0.0"
category = "review"
publisher = "Test"
license = "MIT"
[[provides]]
kind = "program"
[provides.files]
windows-x86_64 = "cut.exe"
[[provides.command]]
id = "step"
summary = "Step to another cut"
[[provides.command.setting]]
id = "to"
name = "Direction"
kind = "choice"
options = ["next", "previous"]
"#;
    let m = Manifest::parse(good).unwrap();
    assert!(m.warnings.is_empty());
    let command = &m.provides[0].commands[0];
    assert!(!command.changes && command.settings[0].default.is_null());
    let optional = Manifest::parse(&format!("{good}optional = true")).unwrap();
    assert!(optional.warnings.is_empty());
    assert!(optional.provides[0].commands[0].settings[0].optional);
    assert!(command.name.is_empty());
    let named = Manifest::parse(&good.replace("summary =", "name = \"Step\"\nsummary =")).unwrap();
    assert!(named.warnings.is_empty());
    assert_eq!(named.provides[0].commands[0].name, "Step");
    let warning = good.replace("summary =", "mystery = 1\nsummary =") + "other = false\n";
    assert_eq!(Manifest::parse(&warning).unwrap().warnings.len(), 2);
    for (from, to) in [
        ("kind = \"program\"", "kind = \"format\""),
        ("id = \"step\"", "id = \"bad id\""),
        ("summary =", "changes = 1\nsummary ="),
        ("summary =", "schema = \"a.json\"\nsummary ="),
        ("summary =", "unknown ="),
        ("summary =", "name = 1\nsummary ="),
        ("kind = \"choice\"", "kind = \"unknown\""),
        ("options =", "default = \"other\"\noptions ="),
        ("options =", "unknown ="),
    ] {
        assert!(Manifest::parse(&good.replace(from, to)).is_err(), "{to}");
    }
    for extra in [
        "optional = 1",
        "optional = true\ndefault = \"next\"",
        "[[provides.command]]\nid = \"step\"\nsummary = \"Again\"",
        "[[provides.command]]\nid = \"save\"\nsummary = \"Save\"\nschema = \"../a.json\"",
        "[[provides.command]]\nid = \"save\"\nname = \"Save\"\nsummary = \"Save\"\nschema = \"a.json\"",
        "[[provides.command.setting]]\nid = \"to\"\nname = \"To\"\nkind = \"text\"",
    ] {
        assert!(Manifest::parse(&format!("{good}{extra}")).is_err(), "{extra}");
    }
}

#[test]
fn a_program_declares_that_it_runs_jobs() {
    let good = include_str!("../../../examples/frame-average/addon.toml").replace("\r\n", "\n") + "imports = [\"json\"]\n";
    let m = Manifest::parse(&good).unwrap();
    let jobs = m.provides[0].jobs.as_ref().unwrap();
    let warning = Manifest::parse(&format!("{good}optional = true")).unwrap();
    assert!(warning.warnings.iter().any(|w| w.contains("unknown key \"optional\"")));
    assert_eq!(
        (jobs.name.as_str(), jobs.imports.as_slice()),
        ("Frame Average", &["json".to_string()][..])
    );
    for (from, to) in [
        ("kind = \"program\"", "kind = \"scripts\""),
        (
            "name = \"Frame Average\"\ndescription = \"Averages the frames of a clip over time\"",
            "name = 3",
        ),
        ("imports = [\"json\"]", "imports = \"json\""),
    ] {
        assert!(good.contains(from) && Manifest::parse(&good.replace(from, to)).is_err(), "{to}");
    }
}

#[test]
fn a_program_declares_its_nodes_and_panels() {
    let good = include_str!("../../../examples/tone-curve/addon.toml").replace("\r\n", "\n");
    let m = Manifest::parse(&good).unwrap();
    let p = &m.provides[0];
    assert_eq!((p.kind.clone(), p.nodes.len(), p.panels.len()), (Kind::Program, 1, 1));
    assert_eq!(
        (p.nodes[0].id.as_str(), p.nodes[0].inputs.len(), p.panels[0].size),
        ("curve", 1, [420.0, 640.0])
    );
    assert!(p.nodes[0].pointwise);
    assert_eq!(p.commands[0].id, "preset");
    assert!(p.commands[0].changes);
    assert_eq!(p.commands[0].settings[0].options, ["Straight", "Contrast", "Faded", "Negative"]);
    // a node that does not say so is not pointwise
    let plain = Manifest::parse(&good.replacen("pointwise = true\n", "", 1)).unwrap();
    assert!(!plain.provides[0].nodes[0].pointwise);
    let mix = &p.nodes[0].settings[1];
    assert_eq!((mix.kind.as_str(), mix.min, mix.max, mix.hidden), ("number", Some(0.0), Some(1.0), false));
    let warning = Manifest::parse(&good.replace("id = \"mix\"", "optional = true\nid = \"mix\"")).unwrap();
    assert!(warning.warnings.iter().any(|w| w.contains("unknown key \"optional\"")));
    assert!(!warning.provides[0].nodes[0].settings[1].optional);
    for (from, to) in [
        ("kind = \"program\"", "kind = \"format\""),
        ("id = \"mix\"", "id = \"points\""),
        ("kind = \"number\"", "kind = \"nothing\""),
        ("id = \"mix\"", "id = \"../mix\""),
        ("pointwise = true", "pointwise = \"yes\""),
        ("inputs = [\"Source\"]", "inputs = [\"Source\", \"Matte\"]"),
    ] {
        assert!(good.contains(from) && Manifest::parse(&good.replacen(from, to, 1)).is_err(), "{to}");
    }
}
