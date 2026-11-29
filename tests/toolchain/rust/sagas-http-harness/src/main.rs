//! A saga over real requests (`spec/platform.md` sections 17 and 18): the generated `Shop` server
//! and its orchestrator with the memory store, and the generated `Rooms` and `Payments` served for
//! real (`src/lib.rs`); the orchestrator calls them through the generated clients over HTTP.
//!
//! Covered: a saga that completes; one that fails at each step and is compensated in reverse
//! order; a compensation that is refused ends `stuck` and calls the hook; the same key again
//! replays, `SagaFailed` included; another body with the key is `409`; a saga that still runs is
//! `409`; a request that is dropped while its saga runs leaves the saga running (it goes on in its
//! own task); the keys of two callers do not meet; a missing key is `422` and a missing
//! credential `401`; the step services see the keys of 18.1 and the credentials of the
//! orchestrator, never the caller's; the generated client calls the saga like any `post`.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sagas_http_harness::*;
use serde_json::{Value, json};
use shop_server::shop::shop_sagas::resume_shop_sagas;
use shop_server::veld::sagas::{MemorySagaStore, ResumeOptions, SagaState, SagaStatus, saga_id};
use shop_server::veld::server::Handler;
use shop_server::shop::shop_server::ShopDispatch;

const OTHER: &str = "this idempotency key was used with other parameters";
const RUNNING: &str = "a request with this idempotency key is still running";

fn order() -> Value {
    json!({ "roomId": "r-1", "amount": 100 })
}

type Shop = Handler<ShopDispatch<ShopImpl, ShopApp<StoreRef>>>;

struct Rig {
    ledger: Arc<Ledger>,
    store: Arc<MemorySagaStore>,
    /// The store object of the handler: another hooks value over it is the same process.
    view: Arc<StoreRef>,
    url: String,
    stuck: Arc<Mutex<Vec<SagaState>>>,
    handler: Shop,
    _steps: Running,
}

async fn rig() -> Rig {
    let ledger = Arc::new(Ledger::default());
    let steps = serve_steps(&ledger).await;
    let store = Arc::new(MemorySagaStore::new());
    let stuck = Arc::new(Mutex::new(Vec::new()));
    let view = Arc::new(StoreRef(Arc::clone(&store)));
    let app = ShopApp { store: Arc::clone(&view), clients: orchestrator_clients(&steps.url), stuck: Arc::clone(&stuck) };
    let url = steps.url.clone();
    Rig { ledger, store, view, url, stuck, handler: shop_handler(app), _steps: steps }
}

impl Rig {
    /// Hooks over the same store object as the handler's: a resumer in the same process.
    fn same_process(&self) -> ShopApp<StoreRef> {
        ShopApp { store: Arc::clone(&self.view), clients: orchestrator_clients(&self.url), stuck: Arc::clone(&self.stuck) }
    }
}

async fn book(r: &Rig, token: &str, key: &str, body: &Value) -> (u16, Option<String>, Value, bool) {
    read(&r.handler.handle(book_request(Some(token), Some(key), body)).await)
}

fn open(r: &Rig) -> (usize, usize) {
    r.ledger.open_effects()
}

async fn completes() {
    let r = rig().await;
    let out = book(&r, "alice", "k-1", &order()).await;
    assert_eq!((out.0, &out.2), (201, &json!({ "id": "b-1" })), "{out:?}");
    assert_eq!(
        (r.ledger.holds.lock().unwrap().len(), r.ledger.charges.lock().unwrap().len(), r.ledger.confirms.lock().unwrap().len()),
        (1, 1, 1)
    );
    // The id of the saga is the key in the scope of the caller: 16 hex characters of the digest, a dot, the key.
    assert!(r.store.unfinished_now(10).unwrap().is_empty());
    let id = saga_id(Some("alice"), "k-1");
    let state = r.store.load_now(&id).unwrap().expect("the saga is in the store");
    assert_eq!(state.status, SagaStatus::Completed);
    assert_eq!(state.scope.as_deref(), Some("alice"));
    let (digest, key) = id.split_once('.').unwrap();
    assert!(digest.len() == 16 && digest.bytes().all(|b| b.is_ascii_hexdigit()) && key == "k-1", "{id}");
    // The step services saw the keys of section 18.1 and the credentials of the orchestrator.
    let wanted: Vec<(String, String)> = ["hold", "charge", "confirm"].iter().map(|s| ((*s).to_string(), format!("{id}.{s}"))).collect();
    assert_eq!(r.ledger.keys(), wanted);
    let seen = r.ledger.seen.lock().unwrap();
    assert!(seen.iter().all(|s| s.authorization.as_deref() == Some("Bearer orchestrator")), "never the caller's credentials");
}

async fn fails_at_each_step() {
    // The first step is refused with an error the saga declares: it is answered as it was, nothing is undone.
    let r = rig().await;
    r.ledger.fail_hold.store(true, Ordering::SeqCst);
    let out = book(&r, "alice", "k-1", &order()).await;
    assert_eq!((out.0, out.1.as_deref(), &out.2), (409, Some("RoomFull"), &json!({ "capacity": 0 })), "{out:?}");
    assert_eq!(r.ledger.ops(), ["hold"]);
    // The second: the room is released, and the answer is the declared error of the step.
    let r = rig().await;
    r.ledger.fail_charge.store(true, Ordering::SeqCst);
    let out = book(&r, "alice", "k-1", &order()).await;
    assert_eq!((out.0, out.1.as_deref(), &out.2), (402, Some("PaymentDeclined"), &json!({ "reason": "funds" })), "{out:?}");
    assert_eq!(r.ledger.ops(), ["hold", "charge", "release"]);
    assert_eq!(open(&r), (0, 0));
    assert!(r.ledger.keys()[2].1.ends_with(".hold.undo"));
    // The last: an error the saga does not declare is `502 SagaFailed`, and both steps are undone in reverse order.
    let r = rig().await;
    r.ledger.fail_confirm.store(true, Ordering::SeqCst);
    let out = book(&r, "alice", "k-1", &order()).await;
    assert_eq!((out.0, out.1.as_deref(), &out.2), (502, Some("SagaFailed"), &json!({ "step": "confirm", "compensated": true })), "{out:?}");
    assert_eq!(r.ledger.ops(), ["hold", "charge", "confirm", "refund", "release"]);
    assert_eq!(open(&r), (0, 0));
}

async fn stuck_compensation() {
    let r = rig().await;
    r.ledger.fail_confirm.store(true, Ordering::SeqCst);
    r.ledger.fail_refund.store(true, Ordering::SeqCst);
    let out = book(&r, "alice", "k-1", &order()).await;
    assert_eq!((out.0, out.1.as_deref(), &out.2), (502, Some("SagaFailed"), &json!({ "step": "confirm", "compensated": false })), "{out:?}");
    assert_eq!(r.stuck.lock().unwrap().len(), 1, "on_saga_stuck is called once");
    assert_eq!(r.stuck.lock().unwrap()[0].status, SagaStatus::Stuck);
    let state = r.store.load_now(&saga_id(Some("alice"), "k-1")).unwrap().unwrap();
    assert_eq!(state.status, SagaStatus::Stuck, "the state stays in the store");
    // The room is not released: the saga stops where the compensation failed.
    assert_eq!(open(&r), (1, 1));
    // Again: the saved answer, `SagaFailed` included, with the replay header.
    let again = book(&r, "alice", "k-1", &order()).await;
    assert_eq!((again.0, again.1.as_deref(), &again.2, again.3), (502, Some("SagaFailed"), &json!({ "step": "confirm", "compensated": false }), true));
    assert_eq!(r.stuck.lock().unwrap().len(), 1);
}

async fn keys() {
    let r = rig().await;
    let first = book(&r, "alice", "k-1", &order()).await;
    assert!(!first.3);
    let calls = r.ledger.seen.lock().unwrap().len();
    // The same key and body: the answer again, no call.
    let again = book(&r, "alice", "k-1", &order()).await;
    assert_eq!((again.0, &again.2, again.3), (201, &first.2, true));
    assert_eq!(r.ledger.seen.lock().unwrap().len(), calls);
    // The same key and another body: `409 Conflict` with the message of 11.10.
    let other = book(&r, "alice", "k-1", &json!({ "roomId": "r-2", "amount": 100 })).await;
    assert_eq!((other.0, other.1.as_deref(), &other.2), (409, Some("Conflict"), &json!({ "message": OTHER })));
    // Another caller with the same key starts a saga of its own.
    let bob = book(&r, "bob", "k-1", &order()).await;
    assert_eq!((bob.0, bob.3), (201, false));
    assert_eq!(r.ledger.seen.lock().unwrap().len(), calls * 2);
    // No key, no saga: `422`, and the store is not touched.
    let none = read(&r.handler.handle(book_request(Some("alice"), None, &order())).await);
    assert_eq!(none.0, 422);
    // No credentials: `401`.
    let anonymous = read(&r.handler.handle(book_request(None, Some("k-9"), &order())).await);
    assert_eq!(anonymous.0, 401);
    assert!(r.store.load_now("k-9").unwrap().is_none());
    // A key that is not a key is `422` too, and no saga starts.
    let bad = read(&r.handler.handle(book_request(Some("alice"), Some("a b"), &order())).await);
    assert_eq!(bad.0, 422);
}

async fn still_running() {
    let r = rig().await;
    r.ledger.gated.store(true, Ordering::SeqCst);
    let first = r.handler.handle(book_request(Some("alice"), Some("k-1"), &order()));
    tokio::pin!(first);
    // The first request is polled until the step service has it, and it waits there.
    tokio::select! {
        res = &mut first => panic!("the saga ended while a step was held: {:?}", read(&res)),
        () = r.ledger.entered.notified() => {}
    }
    let conflict = book(&r, "alice", "k-1", &order()).await;
    assert_eq!((conflict.0, conflict.1.as_deref(), &conflict.2), (409, Some("Conflict"), &json!({ "message": RUNNING })));
    r.ledger.gated.store(false, Ordering::SeqCst);
    r.ledger.open.notify_one();
    assert_eq!(read(&first.await).0, 201);
}

/// A request that is dropped while its saga runs (a client that went away, the `@timeout` of an
/// endpoint): the saga goes on in its own task and ends `completed`; the same key then replays.
async fn dropped_request() {
    let r = rig().await;
    r.ledger.gated.store(true, Ordering::SeqCst);
    {
        let first = r.handler.handle(book_request(Some("alice"), Some("k-1"), &order()));
        tokio::pin!(first);
        tokio::select! {
            res = &mut first => panic!("the saga ended while a step was held: {:?}", read(&res)),
            () = r.ledger.entered.notified() => {}
        }
        // The request future is dropped here.
    }
    let id = saga_id(Some("alice"), "k-1");
    assert_eq!(r.store.load_now(&id).unwrap().unwrap().status, SagaStatus::Running);
    // An interval `resume` in the same process, over the same store object, leaves it alone: the
    // task that runs it is marked, however its request ended. Nothing is called again.
    let report = resume_shop_sagas(&r.same_process(), &ResumeOptions::default()).await.unwrap();
    assert!(report.resumed.is_empty() && report.skipped == 1, "{report:?}");
    assert_eq!(r.ledger.seen.lock().unwrap().len(), 1, "no second hold");
    let running = book(&r, "alice", "k-1", &order()).await;
    assert_eq!((running.0, running.1.as_deref(), &running.2), (409, Some("Conflict"), &json!({ "message": RUNNING })));
    r.ledger.gated.store(false, Ordering::SeqCst);
    r.ledger.open.notify_one();
    let mut state = r.store.load_now(&id).unwrap().unwrap();
    for _ in 0..500 {
        if state.status == SagaStatus::Completed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        state = r.store.load_now(&id).unwrap().unwrap();
    }
    assert_eq!(state.status, SagaStatus::Completed, "the saga went on without its request");
    assert_eq!(open(&r), (1, 1));
    let again = book(&r, "alice", "k-1", &order()).await;
    assert_eq!((again.0, &again.2, again.3), (201, &json!({ "id": "b-1" }), true));
    assert_eq!(r.ledger.holds.lock().unwrap().len(), 1);
}

async fn through_the_client() {
    use shop_client::shop::shop::Order;
    use shop_client::shop::shop_client::{BookRequest, ShopClient};
    use shop_client::veld::client::ClientOptions;
    let r = rig().await;
    let shop = serve(shop_server::adapters::axum::router(r.handler.clone())).await;
    let client = ShopClient::reqwest(ClientOptions::new().base_url(shop.url.clone()).header("authorization", "Bearer alice")).unwrap();
    // To a client the saga is an ordinary `post` with a required key.
    let request = || BookRequest { body: Order { room_id: "r-1".into(), amount: 100 }, idempotency_key: "k-client".into() };
    assert_eq!(client.book(request()).await.unwrap().id, "b-1");
    assert_eq!(client.book(request()).await.unwrap().id, "b-1");
    assert_eq!(r.ledger.holds.lock().unwrap().len(), 1);
    r.ledger.fail_charge.store(true, Ordering::SeqCst);
    let declined = BookRequest { body: Order { room_id: "r-1".into(), amount: 100 }, idempotency_key: "k-declined".into() };
    match client.book(declined).await {
        Err(shop_client::veld::Error::Problem(p)) => assert_eq!(p.title, "PaymentDeclined"),
        other => panic!("expected PaymentDeclined, got {other:?}"),
    }
}

#[tokio::main]
async fn main() {
    let work = async {
        completes().await;
        fails_at_each_step().await;
        stuck_compensation().await;
        keys().await;
        still_running().await;
        dropped_request().await;
        through_the_client().await;
    };
    tokio::time::timeout(Duration::from_secs(60), work).await.expect("the scenarios finish");
    println!("sagas http ok");
}
