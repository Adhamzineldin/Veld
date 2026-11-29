//! The script cases of the sagas (`spec/platform.md` section 18) through the generated orchestrator
//! of `tests/toolchain/contract/sagas/checkout.veld`: the 29 cases of
//! `tests/rules/sagas/orchestrator.json` (`vectors`) and the 14 examples of
//! `tests/rules/endpoints/sagas.veld.pending` as script cases made by
//! `veld_rules::saga_example_case` (`examples`). The world is fake: a clock that moves only when
//! the orchestrator waits or a scripted answer takes time, a transport that answers by the script,
//! and a store that can kill the "process" after the n-th save or the n-th call.
//!
//! Usage: `sagas-world-harness vectors|examples <file of cases>`.

mod world;

use serde_json::Value;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(kind), Some(path)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: sagas-world-harness vectors|examples <file of cases>");
        std::process::exit(2);
    };
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let cases: Vec<Value> = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"));
    let want = if kind == "vectors" { 29 } else { 14 };
    assert_eq!(cases.len(), want, "the file holds {want} cases");
    let mut failures = Vec::new();
    for case in &cases {
        let outcome = world::run_case(case).await;
        let problems = world::differences(case, &outcome);
        if !problems.is_empty() {
            let name = case["name"].as_str().unwrap_or("?");
            failures.push(format!("{name}:\n  {}", problems.join("\n  ")));
        }
    }
    if !failures.is_empty() {
        eprintln!("{} of {} cases differ:\n{}", failures.len(), cases.len(), failures.join("\n"));
        std::process::exit(1);
    }
    println!("sagas {kind}: {} cases", cases.len());
}
