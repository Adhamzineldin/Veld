//! What the tests of the sagas over HTTP share (`spec/platform.md` sections 18 and 21): the two
//! services a saga calls, served for real from the generated server `steps-server`, with a ledger
//! of what they did, and the `Shop` server whose saga calls them through its generated clients.
//!
//! Each effect is counted once per idempotency key, because the generated handler of an
//! `@idempotent` endpoint answers a key it has seen from its store; the ledger shows that an
//! effect is present once or undone once.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use shop_server::runtime_config::{ShopServerClients, ShopServerRuntime, clients};
use shop_server::shop::shop_server::{ShopDispatch, ShopHandler, ShopHooks, ShopService};
use shop_server::veld::Error;
use shop_server::veld::client::ClientOptions;
use shop_server::veld::sagas::{Created, MemorySagaStore, SagaState, SagaStore};
use shop_server::veld::server::{Handler, Principal, Request, RequestContext, Response};
use shop_server::veld::transport_reqwest::ReqwestTransport;
use steps_server::shop::payments_server::{
    ChargeRequest, ConfirmRequest, PaymentsHandler, PaymentsHooks, PaymentsService, RefundRequest,
};
use steps_server::shop::rooms_server::{HoldRequest, ReleaseRequest, RoomsHandler, RoomsHooks, RoomsService};
use steps_server::shop::shop::{Booking, Charge, Hold, PaymentDeclined, RoomFull};
use steps_server::prelude::NotFound;
use steps_server::veld::Error as StepError;
use steps_server::veld::server::RequestContext as StepContext;
use steps_server::veld::idempotency::MemoryIdempotencyStore;
use tokio::sync::Notify;

/// One request a step service saw.
#[derive(Debug, Clone)]
pub struct Seen {
    pub op: String,
    pub key: String,
    pub authorization: Option<String>,
}

/// What the step services did, and what they are told to refuse.
#[derive(Default)]
pub struct Ledger {
    pub seen: Mutex<Vec<Seen>>,
    /// Effects: the keys under which each took place.
    pub holds: Mutex<Vec<String>>,
    pub releases: Mutex<Vec<String>>,
    pub charges: Mutex<Vec<String>>,
    pub refunds: Mutex<Vec<String>>,
    pub confirms: Mutex<Vec<String>>,
    pub fail_hold: AtomicBool,
    pub fail_charge: AtomicBool,
    pub fail_confirm: AtomicBool,
    pub fail_refund: AtomicBool,
    /// `hold` waits for `open` while this is on: a call that must still be running when another
    /// request arrives.
    pub gated: AtomicBool,
    pub entered: Notify,
    pub open: Notify,
}

fn len(list: &Mutex<Vec<String>>) -> usize {
    list.lock().unwrap().len()
}

impl Ledger {
    /// The rooms held and not released, and the charges not refunded.
    pub fn open_effects(&self) -> (usize, usize) {
        (
            len(&self.holds).saturating_sub(len(&self.releases)),
            len(&self.charges).saturating_sub(len(&self.refunds)),
        )
    }

    pub fn ops(&self) -> Vec<String> {
        self.seen.lock().unwrap().iter().map(|s| s.op.clone()).collect()
    }

    pub fn keys(&self) -> Vec<(String, String)> {
        self.seen.lock().unwrap().iter().map(|s| (s.op.clone(), s.key.clone())).collect()
    }

    fn note(&self, op: &str, ctx: &StepContext) -> String {
        let header = |name: &str| ctx.header(name).map(str::to_string);
        let key = header("idempotency-key").unwrap_or_default();
        self.seen.lock().unwrap().push(Seen { op: op.to_string(), key: key.clone(), authorization: header("authorization") });
        key
    }
}

pub struct RoomsImpl(pub Arc<Ledger>);

impl RoomsService for RoomsImpl {
    async fn hold(&self, _request: HoldRequest, ctx: &StepContext) -> Result<Hold, StepError> {
        let l = &self.0;
        let key = l.note("hold", ctx);
        l.entered.notify_one();
        if l.gated.load(Ordering::SeqCst) {
            l.open.notified().await;
        }
        if l.fail_hold.load(Ordering::SeqCst) {
            return Err(RoomFull { capacity: 0 }.into());
        }
        let mut holds = l.holds.lock().unwrap();
        holds.push(key);
        Ok(Hold { id: format!("h-{}", holds.len()), booking_id: format!("b-{}", holds.len()) })
    }

    async fn release(&self, _request: ReleaseRequest, ctx: &StepContext) -> Result<(), StepError> {
        let key = self.0.note("release", ctx);
        self.0.releases.lock().unwrap().push(key);
        Ok(())
    }
}

pub struct PaymentsImpl(pub Arc<Ledger>);

impl PaymentsService for PaymentsImpl {
    async fn charge(&self, _request: ChargeRequest, ctx: &StepContext) -> Result<Charge, StepError> {
        let l = &self.0;
        let key = l.note("charge", ctx);
        if l.fail_charge.load(Ordering::SeqCst) {
            return Err(PaymentDeclined { reason: "funds".into() }.into());
        }
        let mut charges = l.charges.lock().unwrap();
        charges.push(key);
        Ok(Charge { id: format!("c-{}", charges.len()) })
    }

    async fn refund(&self, _request: RefundRequest, ctx: &StepContext) -> Result<(), StepError> {
        let l = &self.0;
        let key = l.note("refund", ctx);
        if l.fail_refund.load(Ordering::SeqCst) {
            return Err(NotFound { resource: None }.into());
        }
        l.refunds.lock().unwrap().push(key);
        Ok(())
    }

    async fn confirm(&self, request: ConfirmRequest, ctx: &StepContext) -> Result<Booking, StepError> {
        let l = &self.0;
        let key = l.note("confirm", ctx);
        if l.fail_confirm.load(Ordering::SeqCst) {
            return Err(NotFound { resource: None }.into());
        }
        l.confirms.lock().unwrap().push(key);
        Ok(Booking { id: request.id })
    }
}

/// The idempotency store of a step service: a memory store.
pub struct StepHooks(pub MemoryIdempotencyStore);

impl RoomsHooks for StepHooks {
    type IdempotencyStore = MemoryIdempotencyStore;

    fn idempotency_store(&self) -> &MemoryIdempotencyStore {
        &self.0
    }
}

impl PaymentsHooks for StepHooks {
    type IdempotencyStore = MemoryIdempotencyStore;

    fn idempotency_store(&self) -> &MemoryIdempotencyStore {
        &self.0
    }
}

/// A server on a free port; the task that serves is aborted when it is dropped.
pub struct Running {
    pub url: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Serves a router on a free port of the loopback interface.
pub async fn serve(router: axum::Router) -> Running {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Running { url, task }
}

/// Serves both step services on one port. The handlers are the production ones, with a memory
/// store for their keys.
pub async fn serve_steps(ledger: &Arc<Ledger>) -> Running {
    let rooms = RoomsHandler::create(RoomsImpl(Arc::clone(ledger)), StepHooks(MemoryIdempotencyStore::new()));
    let payments = PaymentsHandler::create(PaymentsImpl(Arc::clone(ledger)), StepHooks(MemoryIdempotencyStore::new()));
    let router = steps_server::adapters::axum::router(rooms).merge(steps_server::adapters::axum::router(payments));
    serve(router).await
}

/// The clients of the orchestrator: the step services at `url`, with the credentials of the
/// orchestrator itself.
pub fn orchestrator_clients(url: &str) -> ShopServerClients<ReqwestTransport> {
    let runtime = ShopServerRuntime::from_value(&serde_json::json!({ "services": { "shop": { "url": url } } })).unwrap();
    clients(&runtime, ClientOptions::new().header("authorization", "Bearer orchestrator")).unwrap()
}

/// The runtime config of a `Shop` handler: the URL is never called by the tests that use it.
pub fn shop_runtime(url: &str) -> ShopServerRuntime {
    ShopServerRuntime::from_value(&serde_json::json!({ "services": { "shop": { "url": url } } })).unwrap()
}

/// What `Shop` does not implement: it has no method for its saga.
pub struct ShopImpl;

impl ShopService for ShopImpl {}

/// A saga store that is another object over the same data: a "process" of its own.
pub struct StoreRef(pub Arc<MemorySagaStore>);

impl SagaStore for StoreRef {
    fn create<'a>(&'a self, state: &'a SagaState) -> impl Future<Output = Result<Created, Error>> + Send + 'a {
        self.0.create(state)
    }

    fn save<'a>(&'a self, state: &'a SagaState) -> impl Future<Output = Result<(), Error>> + Send + 'a {
        self.0.save(state)
    }

    fn load<'a>(&'a self, id: &'a str) -> impl Future<Output = Result<Option<SagaState>, Error>> + Send + 'a {
        self.0.load(id)
    }

    fn unfinished(&self, limit: usize) -> impl Future<Output = Result<Vec<SagaState>, Error>> + Send + '_ {
        self.0.unfinished(limit)
    }

    fn claim<'a>(&'a self, id: &'a str, owner: &'a str, until_ms: i64) -> impl Future<Output = Result<bool, Error>> + Send + 'a {
        self.0.claim(id, owner, until_ms)
    }
}

/// The hooks of the `Shop` handler: the callers are `alice` and `bob`, whose token is their name.
/// `S` is the store: the memory store itself, or a view of it that dies.
pub struct ShopApp<S: SagaStore> {
    /// Shared: two hooks values over one `Arc` are one store object, and the orchestrator tells
    /// the sagas it runs from the address of that object.
    pub store: Arc<S>,
    pub clients: ShopServerClients<ReqwestTransport>,
    pub stuck: Arc<Mutex<Vec<SagaState>>>,
}

impl<S: SagaStore> ShopHooks for ShopApp<S> {
    type SagaStore = S;
    type SagaTransport = ReqwestTransport;

    fn auth_bearer<'a>(
        &'a self,
        token: &'a str,
        _ctx: &'a RequestContext,
    ) -> impl Future<Output = Option<Principal>> + Send + 'a {
        std::future::ready(Some(Principal::new(token.to_string())))
    }

    fn idempotency_caller(&self, principal: &Principal, _ctx: &RequestContext) -> String {
        principal.get::<String>().cloned().unwrap_or_default()
    }

    fn saga_store(&self) -> &S {
        &self.store
    }

    fn saga_clients(&self) -> &ShopServerClients<ReqwestTransport> {
        &self.clients
    }

    fn on_saga_stuck<'a>(&'a self, state: &'a SagaState) -> impl Future<Output = ()> + Send + 'a {
        self.stuck.lock().unwrap().push(state.clone());
        std::future::ready(())
    }
}

/// The `Shop` handler over `app`.
pub fn shop_handler<S: SagaStore>(app: ShopApp<S>) -> Handler<ShopDispatch<ShopImpl, ShopApp<S>>> {
    ShopHandler::create(ShopImpl, app, &shop_runtime("http://127.0.0.1:1")).unwrap()
}

/// `POST /shop/book` as `token` with the key.
pub fn book_request(token: Option<&str>, key: Option<&str>, body: &serde_json::Value) -> Request {
    let mut headers = vec![("content-type".to_string(), "application/json".to_string())];
    if let Some(token) = token {
        headers.push(("authorization".to_string(), format!("Bearer {token}")));
    }
    if let Some(key) = key {
        headers.push(("idempotency-key".to_string(), key.to_string()));
    }
    Request { method: "POST".into(), path: "/shop/book".into(), query: String::new(), headers, body: body.to_string().into_bytes() }
}

/// What a response holds, for the assertions: its status, the name of the error, its data and
/// whether it is a replay.
pub fn read(res: &Option<Response>) -> (u16, Option<String>, serde_json::Value, bool) {
    use shop_server::veld::server::Body;
    let res = res.as_ref().expect("a response");
    let header = |name: &str| res.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let body: serde_json::Value = match &res.body {
        Body::Bytes(b) => serde_json::from_slice(b).unwrap_or(serde_json::Value::Null),
        _ => serde_json::Value::Null,
    };
    let problem = header("content-type") == Some("application/problem+json");
    let replay = header("veld-idempotent-replay") == Some("true");
    if problem {
        (res.status, body["title"].as_str().map(str::to_string), body["data"].clone(), replay)
    } else {
        (res.status, None, body, replay)
    }
}
