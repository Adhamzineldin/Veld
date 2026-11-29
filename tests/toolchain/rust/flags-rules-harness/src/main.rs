//! Flagged invariants of a request body over the production handler (`spec/platform.md` section 11),
//! generated from `tests/toolchain/contract/platform_p2/flags_rules.veld`: the flags are read after
//! binding and validation, never for a request that step 4 refuses, and the rules of step 5 then run
//! with the readings in force (a flagged invariant that is off is not checked, one that is on is).
//!
//! Prints `flags rules ok`.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use visits_server::veld::Error;
use visits_server::veld::flags::{FlagContext, FlagProvider};
use visits_server::veld::server::RequestContext;
use visits_server::visits::visits::Stay;
use visits_server::visits::visits_server::{BookStayRequest, GetStayRequest, VisitsHandler, VisitsHooks, VisitsService};

/// A provider that records every flag it is asked, in order.
#[derive(Default)]
struct Provider {
    on: Mutex<BTreeSet<String>>,
    asked: Mutex<Vec<String>>,
}

impl FlagProvider for Provider {
    async fn is_on<'a>(&'a self, name: &'a str, _context: &'a FlagContext) -> Result<bool, Error> {
        self.asked.lock().unwrap().push(name.to_string());
        Ok(self.on.lock().unwrap().contains(name))
    }
}

struct World {
    provider: Provider,
}

struct Impl;

impl VisitsService for Impl {
    async fn book_stay(&self, _request: BookStayRequest, _ctx: &RequestContext) -> Result<(), Error> {
        Ok(())
    }

    async fn get_stay(&self, _request: GetStayRequest, _ctx: &RequestContext) -> Result<Stay, Error> {
        Err(Error::other("not used"))
    }
}

struct Hooks(Arc<World>);

impl VisitsHooks for Hooks {
    type Flags = Provider;

    fn flags(&self) -> &Provider {
        &self.0.provider
    }
}

struct Server {
    base: String,
    w: Arc<World>,
}

async fn serve() -> Server {
    let w = Arc::new(World { provider: Provider::default() });
    let handler = VisitsHandler::create(Impl, Hooks(w.clone()), None).unwrap();
    let router = visits_server::adapters::axum::router(handler);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Server { base, w }
}

fn turn(s: &Server, on: &[&str]) {
    *s.w.provider.on.lock().unwrap() = on.iter().map(ToString::to_string).collect();
}

/// What the provider was asked since the last call, sorted.
fn asked(s: &Server) -> Vec<String> {
    let mut log = s.w.provider.asked.lock().unwrap();
    let mut names = std::mem::take(&mut *log);
    names.sort();
    names
}

async fn book(s: &Server, body: Value) -> (u16, Value) {
    let response = reqwest::Client::new()
        .post(format!("{}/stays/", s.base))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    let text = response.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

fn stay(days: i64, guests: i64) -> Value {
    let end = format!("2026-06-{:02}T00:00:00Z", 1 + days);
    json!({ "start": "2026-06-01T00:00:00Z", "end": end, "guests": guests })
}

#[tokio::main]
async fn main() {
    let s = serve().await;

    // A request that step 4 refuses never reaches the provider: a body that is not JSON, a field of
    // the wrong type, a missing field.
    for body in [json!("not an object"), json!({ "start": "2026-06-01T00:00:00Z", "end": "x", "guests": 1 }), json!({ "guests": 1 })] {
        let (status, doc) = book(&s, body).await;
        assert_eq!(status, 422, "{doc}");
        assert!(asked(&s).is_empty(), "a request refused at step 4 asks no flag");
    }
    let raw = reqwest::Client::new().post(format!("{}/stays/", s.base)).header("content-type", "application/json").body("{nope").send().await.unwrap();
    assert_eq!(raw.status().as_u16(), 422);
    assert!(asked(&s).is_empty(), "a body that is not JSON asks no flag");

    // A request that binds reads each flag once, and step 5 runs with the readings in force: the
    // flagged invariants that are off are not checked, though the body breaks them.
    let (status, doc) = book(&s, stay(20, 9)).await;
    assert_eq!(status, 204, "both flagged invariants are off: {doc}");
    assert_eq!(asked(&s), ["shortStays", "smallGroups"], "once each, after binding");
    turn(&s, &["shortStays"]);
    let (status, doc) = book(&s, stay(20, 9)).await;
    assert_eq!(status, 422, "{doc}");
    assert_eq!(doc["violations"].as_array().unwrap().len(), 1, "only the stay that is too long: {doc}");
    assert_eq!(asked(&s).len(), 2);
    turn(&s, &["shortStays", "smallGroups"]);
    let (status, doc) = book(&s, stay(20, 9)).await;
    assert_eq!(status, 422);
    assert_eq!(doc["violations"].as_array().unwrap().len(), 2, "both: {doc}");
    // An invariant that has no flag is checked whatever the flags say.
    let (status, _) = book(&s, stay(1, 0)).await;
    assert_eq!(status, 422);
    println!("flags rules ok");
}
