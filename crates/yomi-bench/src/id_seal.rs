use std::path::Path;
use std::process::{Command, Output};

fn check(rel: &str) -> Output {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/id-seal");
    Command::new(env!("CARGO"))
        .arg("check")
        .arg("--offline")
        .arg("--manifest-path")
        .arg(manifest)
        .arg("--color")
        .arg("never")
        .env("CARGO_TARGET_DIR", target)
        .output()
        .unwrap_or_else(|err| panic!("cargo did not start: {err}"))
}

fn output_text(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

fn reject_all(rel: &str, needles: &[&str]) {
    let output = check(rel);
    let text = output_text(&output);
    assert!(
        !output.status.success(),
        "{rel} compiled, so the seal did not fail\n{text}"
    );
    for needle in needles {
        assert!(
            text.contains(needle),
            "{rel} failed without `{needle}`\n{text}"
        );
    }
}

fn reject(rel: &str, needle: &str) {
    reject_all(rel, &[needle]);
}

fn accept(rel: &str) {
    let output = check(rel);
    let text = output_text(&output);
    assert!(output.status.success(), "{rel} did not compile\n{text}");
}

#[test]
fn remote_id_cannot_be_built_or_shown_outside_the_cap() {
    reject("seal/struct-literal/Cargo.toml", "private");
    reject("seal/from-raw/Cargo.toml", "from_raw");
    reject("seal/display/Cargo.toml", "Display");
    reject("seal/debug/Cargo.toml", "Debug");
    reject("seal/brand/Cargo.toml", "PartialEq");
    reject("seal/remote-brand/Cargo.toml", "PartialEq");
    reject("seal/field/Cargo.toml", "private");
    reject("seal/default/Cargo.toml", "Default");
    reject_all(
        "seal/convert/Cargo.toml",
        &["From<i64>", "TryFrom", "FromStr"],
    );
    reject_all("seal/view/Cargo.toml", &["AsRef", "Borrow", "Deref"]);
    reject("seal/serde/Cargo.toml", "Serialize");
    accept("seal/round-trip/Cargo.toml");
}
