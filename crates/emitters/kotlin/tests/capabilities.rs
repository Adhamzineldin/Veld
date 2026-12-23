//! The capability matrix of `spec/targets/mobile.md` section 2, held against the generator.
#![allow(clippy::unwrap_used, clippy::panic)]
mod common;

use common::{compile_source, read, try_generate, without_ws};
use serde_json::json;
use veld_codegen::{DynGenerator, Role};
use veld_emit_kotlin::Kotlin;
use veld_ir::Feature;

/// The rows of the matrix: the features and the Kotlin column.
fn matrix() -> Vec<(String, String)> {
    let page = read("spec/targets/mobile.md");
    let rows = page
        .lines()
        .skip_while(|l| !l.starts_with("| Feature |"))
        .skip(2)
        .take_while(|l| l.starts_with('|'));
    let mut out = Vec::new();
    for row in rows {
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        for name in cells[1].split(',') {
            let name = name.trim().trim_matches('`').to_string();
            out.push((name, cells[2].to_string()));
        }
    }
    out
}

#[test]
fn the_generator_declares_what_the_matrix_says() {
    let caps = Kotlin.capabilities(Role::Client);
    let matrix = matrix();
    for feature in Feature::ALL {
        let name = feature.name();
        let row = matrix.iter().find(|(n, _)| n == name);
        let (_, says) = row.unwrap_or_else(|| panic!("`{name}` has no row in mobile.md"));
        // The gate is not told the framework, so `streaming_ws` is declared and checked by the
        // generator itself: the test below.
        let declared = matches!(says.as_str(), "yes" | "`okhttp` only");
        assert_eq!(caps.supports(feature), declared, "`{name}`: {says}");
    }
    for (name, _) in &matrix {
        assert!(
            Feature::ALL.iter().any(|f| f.name() == name),
            "mobile.md names `{name}`, which is no feature"
        );
    }
}

#[test]
fn a_web_socket_needs_okhttp_and_the_message_says_so() {
    let text = read("tests/toolchain/contract/streaming/live.veld");
    let ir = compile_source("live", &text);
    let found = try_generate(&ir, None, &json!({})).unwrap_err();
    let lines: Vec<u32> = text
        .lines()
        .zip(1..)
        .filter(|(l, _)| l.trim_start().starts_with("ws "))
        .map(|(_, n)| n)
        .collect();
    let origins: Vec<u32> = found
        .iter()
        .map(|d| d.origin.as_ref().unwrap().line)
        .collect();
    assert_eq!(origins, lines, "{found:?}");
    for d in &found {
        assert_eq!(d.code, "E0801");
        assert!(
            d.message.contains("framework = \"okhttp\""),
            "{}",
            d.message
        );
    }
    try_generate(&ir, Some("okhttp"), &json!({})).unwrap();
    let ir = compile_source("live", &without_ws(&text));
    try_generate(&ir, None, &json!({})).unwrap();
}

#[test]
fn a_framework_it_does_not_have_is_refused() {
    let ir = compile_source("live", "service S at \"/s\" {\n  get \"/\" f() -> 204\n}\n");
    let found = try_generate(&ir, Some("ktor"), &json!({})).unwrap_err();
    assert_eq!(found[0].code, "E0803", "{found:?}");
}
