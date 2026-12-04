//! A persistent worker refuses bad messages without losing its committed generation.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

#[test]
fn protocol_is_persistent_and_refusals_are_atomic() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_scippy"))
        .arg("notes")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut send = |value: Value| -> Value {
        writeln!(input, "{value}").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let profile = json!({"format_version":1,"extractor_version":1,"pack_digests":{
        "markdown":format!("sha256:{}","a".repeat(64)),
        "markdown_inline":format!("sha256:{}","b".repeat(64)),
        "yaml":format!("sha256:{}","c".repeat(64))
    }});
    assert_eq!(
        send(json!({"format_version":1,"command":"ping"}))["value"]["generation"],
        0
    );
    let reset = json!({"format_version":1,"id":"reset","command":"reset","base_generation":0,
        "profile":profile,"sources":[],"attachments":[]});
    let response = send(reset.clone());
    assert_eq!(response["id"], "reset");
    assert_eq!(response["value"]["generation"], 1);
    assert_eq!(send(reset)["ok"], false);
    assert_eq!(
        send(json!({"format_version":99,"command":"snapshot"}))["ok"],
        false
    );
    let snapshot = send(json!({"format_version":1,"command":"snapshot"}));
    assert_eq!(snapshot["value"]["generation"], 1);
    assert_eq!(snapshot["value"]["changed"], json!({}));
    // A refused reset keeps the previous index. A refused update keeps records and generation.
    let text = "[[B]]";
    let hash = "a11e28a2ee2a07e948476c6bf323fd714328e46d6289b98515154b6a835a881f";
    let source = |span: [usize; 2]| {
        let mut note = serde_json::to_value(scippy_loci::analyze_note(
            text.as_bytes(),
            &scippy_loci::Settings::default(),
        ))
        .unwrap();
        note["relations"][0]["span"] = json!(span);
        json!({"path":"A.md","sha256":hash,"text":text,"status":"indexed","note":note})
    };
    let good = send(
        json!({"format_version":1,"id":"r2","command":"reset","base_generation":1,
        "profile":profile,"sources":[source([0,5])],"attachments":[]}),
    );
    assert_eq!(good["ok"], true, "{good}");
    let before = send(json!({"format_version":1,"command":"snapshot"}));
    assert_eq!(before["value"]["generation"], 2);
    let refused = send(
        json!({"format_version":1,"command":"reset","base_generation":2,
        "profile":profile,"sources":[source([3,1])],"attachments":[]}),
    );
    assert_eq!(refused["ok"], false);
    assert_eq!(
        send(json!({"format_version":1,"command":"snapshot"})),
        before
    );
    let refused = send(
        json!({"format_version":1,"command":"update","base_generation":2,
        "profile":profile,"changes":[{"path":"A.md","base_sha256":hash,"source":source([0,99])}]}),
    );
    assert_eq!(refused["ok"], false);
    assert_eq!(
        send(json!({"format_version":1,"command":"snapshot"})),
        before
    );
    drop(send);
    drop(input);
    assert!(child.wait().unwrap().success());
}
