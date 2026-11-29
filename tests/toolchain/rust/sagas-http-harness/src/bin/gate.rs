//! The gate of `spec/platform.md` section 21, with the memory store and real HTTP between the
//! services: the orchestrator is stopped after every save and resumed, for a saga that completes
//! and for sagas that fail at each step, and every run ends `completed` or `compensated` with each
//! call's effect present once or undone once. Two resumers on one store do not double an effect.
//!
//! A stop is a process that never continues: the save never returns, the request never answers and
//! its task is left hanging; the "restart" is a second store object over the same data (another
//! process) and `resume_shop_sagas`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sagas_http_harness::*;
use serde_json::json;
use shop_server::shop::shop_sagas::resume_shop_sagas;
use shop_server::veld::Error;
use shop_server::veld::sagas::{
    Created, MemorySagaStore, ResumeOptions, SagaState, SagaStatus, SagaStore, saga_id,
};
use std::future::Future;
use tokio::sync::Notify;

/// A "process": a view of the data of the store that can be told to die after its n-th save.
struct Process {
    data: Arc<MemorySagaStore>,
    die_after: usize,
    saves: AtomicUsize,
    died: Arc<Notify>,
}

impl Process {
    fn new(data: &Arc<MemorySagaStore>, die_after: usize) -> Process {
        Process { data: Arc::clone(data), die_after, saves: AtomicUsize::new(0), died: Arc::new(Notify::new()) }
    }

    async fn counted(&self) {
        let n = self.saves.fetch_add(1, Ordering::SeqCst) + 1;
        if n == self.die_after {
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
        std::future::ready(self.data.unfinished_now(limit))
    }

    fn claim<'a>(&'a self, id: &'a str, owner: &'a str, until_ms: i64) -> impl Future<Output = Result<bool, Error>> + Send + 'a {
        std::future::ready(self.data.claim_now(id, owner, until_ms))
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
    ShopApp { store: Arc::new(store), clients: orchestrator_clients(url), stuck: Arc::clone(stuck) }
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
    let count = |l: &Mutex<Vec<String>>| l.lock().unwrap().len();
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
    let count = |l: &Mutex<Vec<String>>| l.lock().unwrap().len();
    assert_eq!((count(&ledger.holds), count(&ledger.charges), count(&ledger.confirms)), (1, 1, 1));
    let state = data.load_now(&saga_id(Some("alice"), "k-1")).unwrap().unwrap();
    assert_eq!(state.status, SagaStatus::Completed);
}

#[tokio::main]
async fn main() {
    let work = async {
        every_stop().await;
        two_resumers().await;
    };
    tokio::time::timeout(Duration::from_secs(120), work).await.expect("the gate finishes");
    println!("sagas gate ok");
}
