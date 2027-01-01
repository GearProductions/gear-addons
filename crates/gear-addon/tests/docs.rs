//! The examples written in the documentation are read by the crate, so they stay true.

use std::path::Path;

use gear_addon::Manifest;

/// The ```toml blocks of a document.
fn toml_blocks(document: &str) -> Vec<String> {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("docs").join(document)).unwrap();
    let text = text.replace("\r\n", "\n");
    let mut blocks = Vec::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find("```toml\n") {
        let body = &rest[start + 8..];
        let end = body.find("```").expect("a block that is closed");
        blocks.push(body[..end].to_string());
        rest = &body[end + 3..];
    }
    blocks
}

const HEADER: &str =
    "manifest = 1\n[addon]\nid = \"doc.example\"\nname = \"Example\"\nversion = \"1.0.0\"\ncategory = \"image\"\npublisher = \"Example\"\nlicense = \"MIT\"\n";

#[test]
fn the_manifests_of_the_add_on_page_are_valid() {
    let blocks = toml_blocks("ADDONS.md");
    let mut whole = 0;
    let mut parts = 0;
    for block in &blocks {
        // a whole manifest, or a part of one shown on its own
        let source = if block.starts_with("manifest = 1") {
            whole += 1;
            block.clone()
        } else {
            parts += 1;
            format!("{HEADER}{block}")
        };
        let manifest = Manifest::parse(&source).unwrap_or_else(|e| panic!("{e}\nin:\n{block}"));
        let real: Vec<&String> = manifest.warnings.iter().filter(|w| !w.contains("provides nothing")).collect();
        assert!(real.is_empty(), "{real:?}\nin:\n{block}");
    }
    assert!(whole >= 2 && parts >= 2, "the page shows whole manifests and parts ({whole}, {parts})");
}

#[test]
fn the_entry_of_the_jobs_page_is_the_example_s() {
    let blocks = toml_blocks("JOBS.md");
    assert_eq!(blocks.len(), 1);
    let shown = Manifest::parse(&format!("{HEADER}{}", blocks[0])).unwrap();
    assert!(
        shown.warnings.is_empty() || shown.warnings.iter().all(|w| w.contains("source")),
        "{:?}",
        shown.warnings
    );
    let example = Manifest::parse(include_str!("../../../examples/frame-average/addon.toml")).unwrap();
    assert_eq!(shown.provides[0].jobs, example.provides[0].jobs);
    assert!(example.provides[0].jobs.is_some());
}
