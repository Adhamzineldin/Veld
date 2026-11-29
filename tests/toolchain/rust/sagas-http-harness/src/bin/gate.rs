//! The gate of `spec/platform.md` section 21, with the memory store and real HTTP between the
//! services: the orchestrator is stopped after every save and resumed, for a saga that completes
//! and for sagas that fail at each step, and every run ends `completed` or `compensated` with each
//! call's effect present once or undone once. Two resumers on one store do not double an effect.
//!
//! A stop is a process that never continues: the save never returns, the request never answers and
//! its task is left hanging; the "restart" is a second store object over the same data (another
//! process) and `resume_shop_sagas`.
//!
//! Every orchestrator holds a claim while it runs (`spec/platform.md` 18.1 item 13): a resumer leaves
//! a saga that a live orchestrator runs, one that holds an old listing leaves a saga that has ended,
//! and an orchestrator whose renewal is refused stops at once and saves nothing more. A process that
//! dies takes its claims with it: its lease lapses, which `Process` models by giving them up when it
//! dies.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sagas_http_harness::*;
use serde_json::json;
use shop_server::shop::shop_sagas::resume_shop_sagas;
use shop_server::veld::Error;
use shop_server::veld::sagas::{
    Created, MemorySagaStore, ResumeOptions, SagaState, SagaStatus, SagaStepStatus, SagaStore, saga_id,
};
use std::future::Future;
use tokio::sync::Notify;

/// A "process": a view of the data of the store that can be told to die after its n-th save.
struct Process {
    data: Arc<MemorySagaStore>,
    die_after: usize,
    saves: AtomicUsize,
    died: Arc<Notify>,
    /// How many times a claim was asked for, and how many of them were granted.
    claims: AtomicUsize,
    granted: AtomicUsize,
    /// From this claim on (1 is the first) the store refuses every claim: `0` never.
    refuse_from: usize,
    /// The claims this process holds, by saga id and owner.
    held: Mutex<BTreeMap<String, String>>,
    /// An old listing of the unfinished sagas, handed out instead of the store's.
    listing: Option<Vec<SagaState>>,
}

impl Process {
    fn new(data: &Arc<MemorySagaStore>, die_after: usize) -> Process {
        Process {
            data: Arc::clone(data),
            die_after,
            saves: AtomicUsize::new(0),
            died: Arc::new(Notify::new()),
            claims: AtomicUsize::new(0),
            granted: AtomicUsize::new(0),
            refuse_from: 0,
            held: Mutex::new(BTreeMap::new()),
            listing: None,
        }
    }

    async fn counted(&self) {
        let n = self.saves.fetch_add(1, Ordering::SeqCst) + 1;
        if n == self.die_after {
            // The process dies, and its leases lapse.
            let held: Vec<(String, String)> = self.held.lock().unwrap().iter().map(|(i, o)| (i.clone(), o.clone())).collect();
            for (id, owner) in held {
                self.data.claim_now(&id, &owner, 0).unwrap();
            }
            self.died.notify_one();
            std::future::pending::<()>().await;
        }
    }
}

impl SagaStore for Process {
    fn create<'a>(&'a self, state: &'a SagaState) -> impl Future<Output = Result<Created, Error>> + Send + 'a {
        async move {
            let made = self.data.create_now(state)?;
            if made == Created::Created {
                self.counted().await;
            }
            Ok(made)
        }
    }

    fn save<'a>(&'a self, state: &'a SagaState) -> impl Future<Output = Result<(), Error>> + Send + 'a {
        async move {
            self.data.save_now(state)?;
            self.counted().await;
            Ok(())
        }
    }

    fn load<'a>(&'a self, id: &'a str) -> impl Future<Output = Result<Option<SagaState>, Error>> + Send + 'a {
        std::future::ready(self.data.load_now(id))
    }

    fn unfinished(&self, limit: usize) -> impl Future<Output = Result<Vec<SagaState>, Error>> + Send + '_ {
        std::future::ready(match &self.listing {
            Some(old) => Ok(old.clone()),
            None => self.data.unfinished_now(limit),
        })
    }

    fn claim<'a>(&'a self, id: &'a str, owner: &'a str, until_ms: i64) -> impl Future<Output = Result<bool, Error>> + Send + 'a {
        let asked = self.claims.fetch_add(1, Ordering::SeqCst) + 1;
        if self.refuse_from > 0 && asked >= self.refuse_from {
            return std::future::ready(Ok(false));
        }
        let got = self.data.claim_now(id, owner, until_ms);
        if matches!(got, Ok(true)) {
            self.granted.fetch_add(1, Ordering::SeqCst);
            self.held.lock().unwrap().insert(id.to_string(), owner.to_string());
        }
        std::future::ready(got)
    }
}

#[derive(Clone, Copy, Debug)]
enum Failure {
    None,
    Hold,
    Charge,
    Confirm,
}

fn configure(ledger: &Ledger, failure: Failure) {
    use std::sync::atomic::Ordering::SeqCst;
    ledger.fail_hold.store(matches!(failure, Failure::Hold), SeqCst);
    ledger.fail_charge.store(matches!(failure, Failure::Charge), SeqCst);
    ledger.fail_confirm.store(matches!(failure, Failure::Confirm), SeqCst);
}

fn app(store: Process, url: &str, stuck: &Arc<Mutex<Vec<SagaState>>>) -> ShopApp<Process> {
    app_of(Arc::new(store), url, stuck)
}

/// The hooks over a process the test keeps a handle on.
fn app_of(store: Arc<Process>, url: &str, stuck: &Arc<Mutex<Vec<SagaState>>>) -> ShopApp<Process> {
    ShopApp { store, clients: orchestrator_clients(url), stuck: Arc::clone(stuck) }
}

fn order() -> serde_json::Value {
    json!({ "roomId": "r-1", "amount": 100 })
}

/// One run: stopped after the `n`-th save (`0`: never), then resumed. Whether the run reached the stop.
async fn run(failure: Failure, n: usize) -> bool {
    let ledger = Arc::new(Ledger::default());
    configure(&ledger, failure);
    let steps = serve_steps(&ledger).await;
    let data = Arc::new(MemorySagaStore::new());
    let first = Process::new(&data, n);
    let died = Arc::clone(&first.died);
    let stuck = Arc::new(Mutex::new(Vec::new()));
    let handler = shop_handler(app(first, &steps.url, &stuck));
    let request = handler.handle(book_request(Some("alice"), Some("k-1"), &order()));
    tokio::pin!(request);
    let stopped = tokio::select! {
        _ = &mut request => false,
        () = died.notified() => true,
    };
    let id = saga_id(Some("alice"), "k-1");
    let where_ = format!("stop after save {n} ({failure:?})");
    if stopped {
        // After the last save there is nothing to take over: the state is already `completed` or `compensated`.
        let left = data.load_now(&id).unwrap();
        let unfinished = left.is_some_and(|s| matches!(s.status, SagaStatus::Running | SagaStatus::Compensating));
        // Another process takes over the saga that was left.
        let second = app(Process::new(&data, 0), &steps.url, &stuck);
        let options = ResumeOptions { owner: Some(format!("process-{n}")), ..ResumeOptions::default() };
        let report = resume_shop_sagas(&second, &options).await.unwrap();
        assert_eq!(report.resumed, if unfinished { vec![id.clone()] } else { vec![] }, "{where_}");
    }
    let state = data.load_now(&id).unwrap().unwrap_or_else(|| panic!("{where_}: no saga"));
    let done = matches!(failure, Failure::None);
    assert_eq!(state.status, if done { SagaStatus::Completed } else { SagaStatus::Compensated }, "{where_}");
    assert!(stuck.lock().unwrap().is_empty(), "{where_}");
    // Each effect is present once, or undone once: the balance is zero when it failed, one of each when it did not.
    assert_eq!(ledger.open_effects(), if done { (1, 1) } else { (0, 0) }, "{where_}");
    assert!(
        count(&ledger.holds) <= 1 && count(&ledger.charges) <= 1 && count(&ledger.releases) <= 1 && count(&ledger.refunds) <= 1,
        "{where_}"
    );
    assert_eq!(count(&ledger.confirms), usize::from(done), "{where_}");
    stopped
}

async fn every_stop() {
    for failure in [Failure::None, Failure::Hold, Failure::Charge, Failure::Confirm] {
        let mut stops = 0;
        for n in 1.. {
            if !run(failure, n).await {
                break;
            }
            stops += 1;
        }
        assert!(stops >= 2, "{failure:?}: the run saves more than once");
    }
}

/// Two processes resume one saga that was left: one of them takes it, the effects are not doubled.
async fn two_resumers() {
    let ledger = Arc::new(Ledger::default());
    let steps = serve_steps(&ledger).await;
    let data = Arc::new(MemorySagaStore::new());
    let stuck = Arc::new(Mutex::new(Vec::new()));
    // The process dies after the save that follows the first step.
    let first = Process::new(&data, 2);
    let died = Arc::clone(&first.died);
    let handler = shop_handler(app(first, &steps.url, &stuck));
    let _lost = tokio::spawn(async move { handler.handle(book_request(Some("alice"), Some("k-1"), &order())).await });
    died.notified().await;
    let (a, b) = (app(Process::new(&data, 0), &steps.url, &stuck), app(Process::new(&data, 0), &steps.url, &stuck));
    let options = ResumeOptions::default();
    let (ra, rb) = tokio::join!(resume_shop_sagas(&a, &options), resume_shop_sagas(&b, &options));
    let mut resumed = [ra.unwrap().resumed.len(), rb.unwrap().resumed.len()];
    resumed.sort_unstable();
    assert_eq!(resumed, [0, 1], "one resumer takes the saga, the other leaves it alone");
    assert_eq!(ledger.open_effects(), (1, 1));
    assert_eq!((count(&ledger.holds), count(&ledger.charges), count(&ledger.confirms)), (1, 1, 1));
    let state = data.load_now(&saga_id(Some("alice"), "k-1")).unwrap().unwrap();
    assert_eq!(state.status, SagaStatus::Completed);
}

fn count(l: &Mutex<Vec<String>>) -> usize {
    l.lock().unwrap().len()
}

/// A resumer that holds an old listing, after the orchestrator that ran the saga has finished it: it
/// does nothing (it reads the saga again after the claim and finds it ended).
async fn stale_listing() {
    let ledger = Arc::new(Ledger::default());
    let steps = serve_steps(&ledger).await;
    let data = Arc::new(MemorySagaStore::new());
    let stuck = Arc::new(Mutex::new(Vec::new()));
    let first = Process::new(&data, 2);
    let died = Arc::clone(&first.died);
    let handler = shop_handler(app(first, &steps.url, &stuck));
    let _lost = tokio::spawn(async move { handler.handle(book_request(Some("alice"), Some("k-1"), &order())).await });
    died.notified().await;
    let id = saga_id(Some("alice"), "k-1");
    let listing = data.unfinished_now(100).unwrap();
    assert_eq!(listing.iter().map(|s| s.id.clone()).collect::<Vec<_>>(), [id.clone()], "the saga was left running");
    // Another process finishes it. Its lease ends afterwards (the time passes), so the old listing can claim it.
    let finisher = ResumeOptions { owner: Some("finisher".into()), ..ResumeOptions::default() };
    let done = resume_shop_sagas(&app(Process::new(&data, 0), &steps.url, &stuck), &finisher).await.unwrap();
    assert_eq!(done.resumed, [id.clone()]);
    data.claim_now(&id, "finisher", 0).unwrap();
    let before = serde_json::to_value(data.load_now(&id).unwrap().unwrap()).unwrap();
    let effects = (count(&ledger.holds), count(&ledger.charges), count(&ledger.confirms), ledger.seen.lock().unwrap().len());
    let mut late = Process::new(&data, 0);
    late.listing = Some(listing);
    let late = Arc::new(late);
    let report = resume_shop_sagas(&app_of(Arc::clone(&late), &steps.url, &stuck), &ResumeOptions::default()).await.unwrap();
    assert!(report.resumed.is_empty(), "a saga that has ended is left alone: {report:?}");
    assert_eq!(report.skipped, 1);
    assert_eq!(late.granted.load(Ordering::SeqCst), 1, "the claim was granted: it is the reload that left the saga alone");
    assert_eq!(late.saves.load(Ordering::SeqCst), 0, "nothing was saved");
    assert_eq!(serde_json::to_value(data.load_now(&id).unwrap().unwrap()).unwrap(), before);
    assert_eq!(
        (count(&ledger.holds), count(&ledger.charges), count(&ledger.confirms), ledger.seen.lock().unwrap().len()),
        effects,
        "no call was made"
    );
}

/// A resumer meets a saga that a live orchestrator is running (it is in the middle of a call): it
/// leaves it alone, and the saga ends once.
async fn live_orchestrator() {
    let ledger = Arc::new(Ledger::default());
    let steps = serve_steps(&ledger).await;
    let data = Arc::new(MemorySagaStore::new());
    let stuck = Arc::new(Mutex::new(Vec::new()));
    ledger.gated.store(true, Ordering::SeqCst);
    let handler = shop_handler(app(Process::new(&data, 0), &steps.url, &stuck));
    let request = handler.handle(book_request(Some("alice"), Some("k-1"), &order()));
    tokio::pin!(request);
    tokio::select! {
        res = &mut request => panic!("the saga ended while a step was held: {:?}", read(&res)),
        () = ledger.entered.notified() => {}
    }
    let id = saga_id(Some("alice"), "k-1");
    // The saga is `running` in the store and a resumer in another process sees it, but the starter holds the claim.
    let other = Arc::new(Process::new(&data, 0));
    let report = resume_shop_sagas(&app_of(Arc::clone(&other), &steps.url, &stuck), &ResumeOptions::default()).await.unwrap();
    assert!(report.resumed.is_empty(), "one saga is run by one orchestrator at a time: {report:?}");
    assert_eq!(report.skipped, 1);
    assert_eq!(other.granted.load(Ordering::SeqCst), 0);
    ledger.gated.store(false, Ordering::SeqCst);
    ledger.open.notify_one();
    let answer = read(&request.await);
    assert_eq!(answer.0, 201, "{answer:?}");
    assert_eq!(data.load_now(&id).unwrap().unwrap().status, SagaStatus::Completed);
    assert_eq!((count(&ledger.holds), count(&ledger.charges), count(&ledger.confirms)), (1, 1, 1));
}

/// An orchestrator whose renewal is refused stops at once: no call, nothing more saved, and the
/// request is told the saga is running.
async fn refused_renewal() {
    let ledger = Arc::new(Ledger::default());
    let steps = serve_steps(&ledger).await;
    let data = Arc::new(MemorySagaStore::new());
    let stuck = Arc::new(Mutex::new(Vec::new()));
    // The first claim (right after `create`) is granted; the renewal before the first call is refused.
    let mut only = Process::new(&data, 0);
    only.refuse_from = 2;
    let only = Arc::new(only);
    let handler = shop_handler(app_of(Arc::clone(&only), &steps.url, &stuck));
    let response = read(&handler.handle(book_request(Some("alice"), Some("k-1"), &order())).await);
    assert_eq!((response.0, response.1.as_deref()), (409, Some("Conflict")), "another orchestrator has the saga: {response:?}");
    assert_eq!(only.saves.load(Ordering::SeqCst), 1, "only the save that created the saga");
    assert!(ledger.seen.lock().unwrap().is_empty(), "no call was made");
    let state = data.load_now(&saga_id(Some("alice"), "k-1")).unwrap().unwrap();
    assert_eq!(state.status, SagaStatus::Running);
    assert!(state.steps.iter().all(|s| s.status == SagaStepStatus::Pending));
}

#[tokio::main]
async fn main() {
    let work = async {
        every_stop().await;
        two_resumers().await;
        stale_listing().await;
        live_orchestrator().await;
        refused_renewal().await;
    };
    tokio::time::timeout(Duration::from_secs(120), work).await.expect("the gate finishes");
    println!("sagas gate ok");
}
