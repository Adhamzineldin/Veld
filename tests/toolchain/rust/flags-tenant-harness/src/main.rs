//! The caller's tenant in the flag context (`spec/platform.md` section 11), generated from
//! `tests/toolchain/contract/rust_align/flags_tenant.veld`: the text the tenant check compares (a
//! `uuid` in lower case), absent for a caller without a tenant and for an endpoint without auth.
//!
//! Prints `flags tenant ok`.

use std::sync::{Arc, Mutex};

use rooms_server::rooms::rooms::{Notice, Room, User};
use rooms_server::rooms::rooms_server::{
    BookRoomFacts, BookRoomRequest, PeekNoticeFacts, PeekNoticeRequest, RoomsFactLoaders, RoomsHandler, RoomsHooks, RoomsService,
};
use rooms_server::veld::Error;
use rooms_server::veld::flags::{FlagContext, FlagProvider};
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
}

struct Impl;

impl RoomsService for Impl {
    async fn book_room(&self, _r: BookRoomRequest, facts: BookRoomFacts, _c: &RequestContext) -> Result<Room, Error> {
        Ok(facts.room)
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

    fn flags(&self) -> &Provider {
        &self.0.provider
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
    let w = Arc::new(World { provider: Provider::default() });
    let handler = RoomsHandler::create(Impl, Hooks(w.clone()), Loaders, None).unwrap();
    let router = rooms_server::adapters::axum::router(handler);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let seen = |w: &World| std::mem::take(&mut *w.provider.seen.lock().unwrap());

    assert_eq!(post(&base, "book", Some("member")).await, 200);
    assert_eq!(seen(&w), [Some(TENANT.to_ascii_lowercase())], "the text the tenant check compares");
    assert_eq!(post(&base, "book", Some("drifter")).await, 404, "a caller without a tenant owns nothing");
    assert_eq!(seen(&w), [None], "no tenant: none in the context");
    assert_eq!(post(&base, "peek", None).await, 200);
    assert_eq!(seen(&w), [None], "an endpoint without auth has no caller");
    println!("flags tenant ok");
}
