//! The caller's tenant in the flag context (`spec/platform.md` section 11), generated from
//! `tests/toolchain/contract/rust_align/flags_tenant.veld`: the text the tenant check compares (a
//! `uuid` in lower case), absent for a caller without a tenant and for an endpoint without auth.
//!
//! And a request refused at step 4 for its idempotency key reads no flag, evaluates no flagged
//! invariant of its body and reports nothing to the hook; the same body with a good key does.
//!
//! Prints `flags tenant ok`.

use std::sync::{Arc, Mutex};

use rooms_server::rooms::rooms::{Notice, Room, User};
use rooms_server::rooms::rooms_server::{
    BookRoomFacts, BookRoomRequest, BookStayRequest, PeekNoticeFacts, PeekNoticeRequest, RoomsFactLoaders, RoomsHandler, RoomsHooks,
    RoomsService,
};
use rooms_server::veld::Error;
use rooms_server::veld::flags::{FlagContext, FlagProvider};
use rooms_server::veld::idempotency::MemoryIdempotencyStore;
use rooms_server::veld::rules::RuleEvent;
use rooms_server::veld::server::RequestContext;

const ID: &str = "00000000-0000-4000-8000-000000000001";
/// The tenant of the caller, written with capitals: the context has it in lower case.
const TENANT: &str = "00000000-0000-4000-8000-0000000000AA";

/// A provider that records the tenant of every context it is given.
#[derive(Default)]
struct Provider {
    seen: Mutex<Vec<Option<String>>>,
}

impl FlagProvider for Provider {
    async fn is_on<'a>(&'a self, _name: &'a str, context: &'a FlagContext) -> Result<bool, Error> {
        self.seen.lock().unwrap().push(context.tenant.clone());
        Ok(true)
    }
}

struct World {
    provider: Provider,
    store: MemoryIdempotencyStore,
    /// What the hook heard of violated rules.
    events: Mutex<Vec<RuleEvent>>,
}

struct Impl;

impl RoomsService for Impl {
    async fn book_room(&self, _r: BookRoomRequest, facts: BookRoomFacts, _c: &RequestContext) -> Result<Room, Error> {
        Ok(facts.room)
    }

    async fn book_stay(&self, _r: BookStayRequest, _c: &RequestContext) -> Result<(), Error> {
        Ok(())
    }

    async fn peek_notice(&self, _r: PeekNoticeRequest, facts: PeekNoticeFacts, _c: &RequestContext) -> Result<Notice, Error> {
        Ok(facts.notice)
    }
}

struct Loaders;

impl RoomsFactLoaders for Loaders {
    async fn notice(&self, _key: String, _ctx: &RequestContext) -> Result<Option<Notice>, Error> {
        Ok(Some(Notice { id: ID.into(), open: true }))
    }

    async fn room(&self, _key: String, _ctx: &RequestContext) -> Result<Option<Room>, Error> {
        Ok(Some(Room { id: ID.into(), tenant_id: TENANT.into(), open: true }))
    }
}

struct Hooks(Arc<World>);

impl RoomsHooks for Hooks {
    type Flags = Provider;
    type IdempotencyStore = MemoryIdempotencyStore;

    fn flags(&self) -> &Provider {
        &self.0.provider
    }

    fn idempotency_store(&self) -> &MemoryIdempotencyStore {
        &self.0.store
    }

    fn on_rule_violation(&self, event: &RuleEvent) {
        self.0.events.lock().unwrap().push(event.clone());
    }

    async fn auth_bearer<'a>(&'a self, token: &'a str, _ctx: &'a RequestContext) -> Option<User> {
        match token {
            "member" => Some(User { id: ID.into(), tenant_id: Some(TENANT.into()) }),
            "drifter" => Some(User { id: ID.into(), tenant_id: None }),
            _ => None,
        }
    }
}

async fn post(base: &str, route: &str, token: Option<&str>) -> u16 {
    let mut request = reqwest::Client::new().post(format!("{base}/rooms/{ID}/{route}"));
    if let Some(t) = token {
        request = request.header("authorization", format!("Bearer {t}"));
    }
    request.send().await.unwrap().status().as_u16()
}

#[tokio::main]
async fn main() {
    let w = Arc::new(World { provider: Provider::default(), store: MemoryIdempotencyStore::new(), events: Mutex::new(Vec::new()) });
    let handler = RoomsHandler::create(Impl, Hooks(w.clone()), Loaders, None).unwrap();
    let router = rooms_server::adapters::axum::router(handler);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let seen = |w: &World| std::mem::take(&mut *w.provider.seen.lock().unwrap());

    assert_eq!(post(&base, "book", Some("member")).await, 201);
    // `book` reads two flags (`openOnly`, and `smallGroups`, the flagged invariant of `Stay`: every
    // endpoint reads the invariant flags of the tree), each once, each with the caller's tenant.
    let tenant = Some(TENANT.to_ascii_lowercase());
    assert_eq!(seen(&w), [tenant.clone(), tenant], "the text the tenant check compares");
    assert_eq!(post(&base, "book", Some("drifter")).await, 404, "a caller without a tenant owns nothing");
    assert_eq!(seen(&w), [None, None], "no tenant: none in the context");
    assert_eq!(post(&base, "peek", None).await, 201);
    assert_eq!(seen(&w), [None, None], "an endpoint without auth has no caller");

    // A request that step 4 refuses for its key: no flag is read, the flagged invariant is not evaluated
    // (nothing was read for it), nothing reaches the hook, and the answer has the issue of the header only.
    let stay = |key: &'static str| {
        let url = format!("{base}/rooms/stay");
        async move {
            let response = reqwest::Client::new()
                .post(url)
                .header("content-type", "application/json")
                .header("idempotency-key", key)
                .body(r#"{"guests":9}"#)
                .send()
                .await
                .unwrap();
            let status = response.status().as_u16();
            (status, serde_json::from_str::<serde_json::Value>(&response.text().await.unwrap()).unwrap_or_default())
        }
    };
    let (status, doc) = stay("bad key").await;
    assert_eq!(status, 422, "{doc}");
    assert!(doc.get("violations").is_none(), "the issue of the key only: {doc}");
    assert!(seen(&w).is_empty(), "no flag was read for a request that step 4 refused");
    assert!(w.events.lock().unwrap().is_empty(), "nothing reached the hook");
    // The same body with a good key: the flag is read, its invariant is on, and it is violated.
    let (status, doc) = stay("a-good-key").await;
    assert_eq!(status, 422, "{doc}");
    assert_eq!(doc["violations"].as_array().map(Vec::len), Some(1), "{doc}");
    assert_eq!(seen(&w), [None], "read once, for a caller with no tenant");
    println!("flags tenant ok");
}
