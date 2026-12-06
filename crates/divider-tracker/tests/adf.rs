//! ADF → markdown goldens on documents shaped like Atlassian's ADF examples.

mod golden;

use std::collections::HashMap;

#[test]
fn adf_goldens() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/adf");
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".json"))
        .collect();
    names.sort();
    assert!(!names.is_empty());
    let media = HashMap::from([("abc-1".to_owned(), "diagram.png".to_owned())]);
    for name in names {
        let doc: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join(&name)).unwrap()).unwrap();
        let md = divider_tracker::adf::to_markdown(&doc, &media);
        golden::check("adf", &name.replace(".json", ".md"), &format!("{md}\n"));
    }
}
