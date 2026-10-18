//! The editor pages and the Rust side agree: every payload the pages produced in
//! scripts/ui-check/check.js parses into tools::Params, and every tool that opens an editor has one.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use shiftdrop::catalog::{Caps, WedgeId, WheelKind, kind_of, opens_editor, wedges};
use shiftdrop::tools::Params;
use shiftdrop::webui::editor_key;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

// Numbers compared as f64 so 2 and 2.0 count as the same value.
fn norm(v: &Value) -> Value {
    match v {
        Value::Number(n) => json!(n.as_f64()),
        Value::Array(a) => Value::Array(a.iter().map(norm).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), norm(v))).collect()),
        x => x.clone(),
    }
}

#[test]
fn every_payload_the_editor_pages_send_parses_into_params_without_losing_fields() {
    let text = std::fs::read_to_string(root().join("scripts/ui-check/params.json")).expect("run node scripts/ui-check/check.js first");
    let list: Vec<Value> = serde_json::from_str(&text).expect("params.json is JSON");
    assert!(list.len() >= 22, "only {} payloads captured", list.len());
    for item in &list {
        let name = item["name"].as_str().unwrap_or("?");
        let p: Params = serde_json::from_value(item["params"].clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let back = serde_json::to_value(&p).expect("serialises");
        assert_eq!(norm(&back), norm(&item["params"]), "{name}: the page sent something Params doesn't keep");
    }
}

#[test]
fn every_tool_that_opens_an_editor_has_a_page() {
    let caps = Caps { heic_encode: true, word: true, excel: true, powerpoint: true, cutout_model: true };
    let samples = ["a.jpg", "a.cr2", "a.svg", "a.gif", "a.mp3", "a.mp4", "a.pdf", "a.docx", "a.zip"];
    let mut seen = 0;
    for s in samples {
        for many in [1usize, 3] {
            let files: Vec<PathBuf> = (0..many).map(|i| PathBuf::from(format!("{i}{s}"))).collect();
            let kind = kind_of(&files[0]);
            for w in wedges(WheelKind::Tools, &files, &caps) {
                let WedgeId::Tool(t) = w.id else { continue };
                if !opens_editor(t, kind) {
                    continue;
                }
                let key = editor_key(t, kind);
                let page = root().join("ui").join("tools").join(format!("{key}.js"));
                let src = std::fs::read_to_string(&page).unwrap_or_else(|_| panic!("{t:?} on {s} x{many} opens ui/tools/{key}.js, which is missing"));
                assert!(src.contains(&format!("Editors.{key} =")), "ui/tools/{key}.js doesn't register Editors.{key}");
                seen += 1;
            }
        }
    }
    assert!(seen > 20);
}
