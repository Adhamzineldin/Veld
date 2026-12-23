//! `spec/targets/mobile.md` section 2 is a claim about this crate: what the generator declares is
//! what the Swift column of the matrix says.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;

use veld_codegen::{DynGenerator, Role};
use veld_emit_swift::Swift;
use veld_ir::Feature;

/// The Swift column of the matrix by feature name.
fn matrix() -> BTreeMap<String, bool> {
    let spec = common::read("spec/targets/mobile.md");
    let section = spec.split("## 2. Capability matrix").nth(1).unwrap();
    let section = section.split("\n## ").next().unwrap();
    let mut rows = BTreeMap::new();
    for line in section.lines().filter(|l| l.starts_with("| `")) {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        let supported = match cells[3] {
            "yes" => true,
            "n/a" => false,
            other => panic!("a cell of the matrix that is neither: {other}"),
        };
        for name in cells[1].split(',') {
            rows.insert(name.trim().trim_matches('`').to_string(), supported);
        }
    }
    rows
}

#[test]
fn the_client_declares_what_the_matrix_says() {
    let caps = Swift.capabilities(Role::Client);
    let mut rows = matrix();
    for feature in Feature::ALL {
        let name = serde_json::to_value(feature).unwrap();
        let name = name.as_str().unwrap();
        let row = rows
            .remove(name)
            .unwrap_or_else(|| panic!("no row for {name}"));
        assert_eq!(caps.supports(feature), row, "{name}");
    }
    assert!(rows.is_empty(), "rows for unknown features: {rows:?}");
}

#[test]
fn the_generator_makes_clients_only() {
    assert_eq!(Swift.roles(), [Role::Client]);
}
