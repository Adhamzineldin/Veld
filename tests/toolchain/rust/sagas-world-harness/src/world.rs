//! The world a generated orchestrator is run in for the script cases of the sagas: a clock that
//! moves only when the orchestrator waits or a scripted answer takes time, a transport that answers
//! by the script (the generated clients are real: they build the request and read the answer), and
//! a store that can kill the "process" after the n-th save or the n-th call. A kill is a process
//! that never continues: the save or the call never returns and its task is left hanging; the
//! "restart" is a second store object over the same data and a call of `resume_checkout_sagas`.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use checkout_server::checkout::checkout::{PaymentDeclined, RoomFull};
use checkout_server::checkout::checkout_sagas::{SAGAS, resume_checkout_sagas};
use checkout_server::checkout::checkout_server::{CheckoutHandler, CheckoutHooks, CheckoutService};
use checkout_server::prelude::{Internal, NotFound};
use checkout_server::runtime_config::{CheckoutServerClients, CheckoutServerRuntime, clients_with};
use checkout_server::veld::client::{ClientOptions, HttpRequest, HttpResponse, Transport};
use checkout_server::veld::idempotency::fingerprint;
use checkout_server::veld::sagas::{
    BoxFuture, Created, MemorySagaStore, ResumeOptions, SagaAnswer, SagaState, SagaStatus,
    SagaStepStatus, SagaStore, SagaTime, SagaTimeout,
};
use checkout_server::veld::server::{Body, Request, Response};
use checkout_server::veld::Error;
use serde_json::{Map, Value, json};
use tokio::sync::Notify;

/// A point at which the "process" dies.
#[derive(Clone, Debug)]
struct Stop {
    after_save: Option<usize>,
    after_call: Option<usize>,
    down_ms: i64,
}

#[derive(Default)]
struct Inner {
    calls: Vec<Value>,
    save_statuses: Vec<String>,
    compensated: Vec<String>,
    stuck: Vec<SagaState>,
    restarts: usize,
    saves: usize,
    /// The most the call that is being made may take: the end of its window, as the orchestrator says.
    limit_ms: i64,
    timed_out: bool,
    /// The last state that was saved.
    last: Option<SagaState>,
    attempts: BTreeMap<String, usize>,
    stops_save: Vec<Stop>,
    stops_call: Vec<Stop>,
    down: i64,
}

pub struct World {
    case: Value,
    id: String,
    start_ms: i64,
    /// The names of the steps of the saga of the case, for the keys.
    steps: Vec<String>,
    now: Arc<AtomicI64>,
    data: MemorySagaStore,
    /// The claims of the process that is alive: a process that dies takes its claims with it (its
    /// leases lapse), so a restart forgets them without moving the clock.
    claims: Mutex<BTreeMap<String, (String, i64)>>,
    inner: Mutex<Inner>,
    crashed: Notify,
}

fn stops_of(case: &Value) -> Vec<Stop> {
    case["script"]["stops"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|s| Stop {
                    after_save: s["after_save"].as_u64().map(|n| n as usize),
                    after_call: s["after_call"].as_u64().map(|n| n as usize),
                    down_ms: s["down_ms"].as_i64().unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn status_text(status: SagaStatus) -> String {
    serde_json::to_value(status).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

impl World {
    fn new(case: &Value) -> Arc<World> {
        let start_ms = case["start_ms"].as_i64().unwrap_or(0);
        let now = Arc::new(AtomicI64::new(start_ms));
        let clock = Arc::clone(&now);
        let name = case["endpoint"].as_str().and_then(|e| e.split('.').nth(1)).unwrap_or("");
        let steps = SAGAS
            .plans
            .iter()
            .find(|p| SAGAS.endpoints[p.endpoint].name == name)
            .map(|p| p.steps.iter().map(|s| s.name.to_string()).collect())
            .unwrap_or_default();
        let stops = stops_of(case);
        let inner = Inner {
            limit_ms: i64::MAX,
            stops_save: stops.iter().filter(|s| s.after_save.is_some()).cloned().collect(),
            stops_call: stops.iter().filter(|s| s.after_call.is_some()).cloned().collect(),
            ..Inner::default()
        };
        Arc::new(World {
            case: case.clone(),
            id: case["id"].as_str().unwrap_or("").to_string(),
            start_ms,
            steps,
            now,
            data: MemorySagaStore::with_clock(move || clock.load(Ordering::SeqCst)),
            claims: Mutex::new(BTreeMap::new()),
            inner: Mutex::new(inner),
            crashed: Notify::new(),
        })
    }

    fn now(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }

    fn advance(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }

    /// The process dies: whoever called goes on never.
    async fn crash(&self, down_ms: i64) -> Infallible {
        self.inner.lock().unwrap().down = down_ms;
        self.crashed.notify_one();
        std::future::pending::<Infallible>().await
    }

    /// `claim` of the store: one orchestrator holds a saga until its lease ends, and the same
    /// orchestrator renews it.
    fn claim(&self, id: &str, owner: &str, until_ms: i64) -> bool {
        let mut claims = self.claims.lock().unwrap();
        if let Some((holder, until)) = claims.get(id) {
            if holder != owner && *until > self.now() {
                return false;
            }
        }
        claims.insert(id.to_string(), (owner.to_string(), until_ms));
        true
    }

    /// The process is started again: the clock moves on, and the claims of the process that died lapse.
    fn restart(&self) {
        self.claims.lock().unwrap().clear();
        let down = {
            let mut inner = self.inner.lock().unwrap();
            inner.restarts += 1;
            inner.down
        };
        self.advance(down);
    }

    /// A save was made: counted, remembered, and maybe the last one the process makes.
    async fn saved(&self, state: &SagaState) {
        let stop = {
            let mut inner = self.inner.lock().unwrap();
            inner.saves += 1;
            inner.save_statuses.push(status_text(state.status));
            inner.last = Some(state.clone());
            let n = inner.saves;
            let at = inner.stops_save.iter().position(|s| s.after_save == Some(n));
            at.map(|i| inner.stops_save.remove(i))
        };
        if let Some(stop) = stop {
            match self.crash(stop.down_ms).await {}
        }
    }

    fn parse(&self, key: &str) -> (String, bool) {
        for step in &self.steps {
            if key == format!("{}.{step}", self.id) {
                return (step.clone(), false);
            }
            if key == format!("{}.{step}.undo", self.id) {
                return (step.clone(), true);
            }
        }
        panic!("a call with the key {key}, which is no step of {}", self.case["endpoint"]);
    }

    /// One call of a step or of an undo: its effect is the record, its answer the script's.
    async fn call(&self, req: HttpRequest) -> Result<HttpResponse, Error> {
        let key = req
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("idempotency-key"))
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let (step, undo) = self.parse(&key);
        let (service, endpoint, args) = route(&req);
        let (attempt, stop, limit) = {
            let mut inner = self.inner.lock().unwrap();
            let attempt = inner.attempts.entry(key.clone()).or_insert(0);
            *attempt += 1;
            let attempt = *attempt;
            let learning = !undo
                && inner
                    .last
                    .as_ref()
                    .and_then(|s| s.step(&step))
                    .is_some_and(|s| s.status == SagaStepStatus::Unknown);
            let phase = if undo { "undo" } else if learning { "learn" } else { "step" };
            let n = inner.calls.len() + 1;
            inner.calls.push(json!({
                "n": n, "phase": phase, "step": step, "service": service, "endpoint": endpoint,
                "key": key, "attempt": attempt, "args": args, "at_ms": self.now() - self.start_ms,
            }));
            let at = inner.stops_call.iter().position(|s| s.after_call == Some(n));
            let stop = at.map(|i| inner.stops_call.remove(i));
            (attempt, stop, inner.limit_ms)
        };
        if let Some(stop) = stop {
            match self.crash(stop.down_ms).await {}
        }
        let script = if undo { &self.case["script"]["undos"] } else { &self.case["script"]["steps"] };
        let answer = match script[&step].as_array().filter(|l| !l.is_empty()) {
            None => json!({ "kind": "ok" }),
            Some(list) => list[(attempt - 1).min(list.len() - 1)].clone(),
        };
        let after = answer["after_ms"].as_i64().unwrap_or(0);
        if after > limit {
            self.advance(limit);
            self.inner.lock().unwrap().timed_out = true;
            return Err(Error::Transport("the call ran out of time".into()));
        }
        self.advance(after);
        match answer["kind"].as_str().unwrap_or("") {
            "ok" => {
                if undo {
                    self.inner.lock().unwrap().compensated.push(step);
                }
                Ok(ok_response(&endpoint, answer.get("value")))
            }
            "none" => Err(Error::Transport("no answer".into())),
            "error" => Ok(error_response(&answer)),
            other => panic!("the script answers `{other}`"),
        }
    }

    /// The hooks of one "process": a store object of its own over the data of the world.
    fn hooks(self: &Arc<World>) -> Hooks {
        let runtime = CheckoutServerRuntime::from_value(
            &json!({ "services": { "checkout": { "url": "http://checkout.test" } } }),
        )
        .unwrap();
        let clients = clients_with(&runtime, ClientOptions::new(), || FakeTransport(Arc::clone(self))).unwrap();
        Hooks { world: Arc::clone(self), view: View { world: Arc::clone(self) }, clients, time: FakeTime(Arc::clone(self)) }
    }
}

/// `(service, endpoint, args)` of a request, as the reference records a call: the arguments by
/// parameter name.
fn route(req: &HttpRequest) -> (String, String, Value) {
    let rest = req.url.split_once("://").map_or(req.url.as_str(), |(_, r)| r);
    let path = rest.find('/').map_or("/", |i| &rest[i..]);
    let path = path.split('?').next().unwrap_or(path).trim_end_matches('/');
    let body: Value = req.body.as_ref().and_then(|b| serde_json::from_slice(b).ok()).unwrap_or(Value::Null);
    let by_id = |prefix: &str| path.strip_prefix(prefix).map(|id| json!({ "id": pct_decode(id) }));
    let found = match path {
        "/rooms/hold" => Some(("Rooms", "hold", json!({ "body": body }))),
        "/payments/charge" => Some(("Payments", "charge", json!({ "body": body }))),
        _ => by_id("/rooms/release/")
            .map(|a| ("Rooms", "release", a))
            .or_else(|| by_id("/payments/refund/").map(|a| ("Payments", "refund", a)))
            .or_else(|| by_id("/bookings/confirm/").map(|a| ("Bookings", "confirm", a))),
    };
    let (service, endpoint, args) = found.unwrap_or_else(|| panic!("a request to {path}, which no step calls"));
    (service.to_string(), endpoint.to_string(), args)
}

/// The text of a path segment: `%XX` is the byte it names.
fn pct_decode(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn ok_response(endpoint: &str, value: Option<&Value>) -> HttpResponse {
    if matches!(endpoint, "release" | "refund") {
        return HttpResponse { status: 204, headers: vec![], body: vec![] };
    }
    HttpResponse {
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: value.cloned().unwrap_or(Value::Null).to_string().into_bytes(),
    }
}

/// A declared error as problem+json, at the status the script says or the declaration has.
fn error_response(answer: &Value) -> HttpResponse {
    let decl = answer["decl"].as_str().unwrap_or("");
    let (sig, declared) = match decl {
        "RoomFull" => (RoomFull::VELD_SIG, 409),
        "PaymentDeclined" => (PaymentDeclined::VELD_SIG, 402),
        "NotFound" => (NotFound::VELD_SIG, 404),
        "Internal" => (Internal::VELD_SIG, 500),
        other => panic!("the script answers {other}, which is no error of the contract"),
    };
    let status = answer["status"].as_u64().unwrap_or(declared);
    let body = json!({
        "type": sig, "title": decl, "status": status, "operation": null,
        "data": answer.get("data").cloned().unwrap_or_else(|| json!({})),
    });
    HttpResponse {
        status: u16::try_from(status).unwrap(),
        headers: vec![("content-type".into(), "application/problem+json".into())],
        body: body.to_string().into_bytes(),
    }
}

/// The transport of the generated clients: it answers by the script.
#[derive(Clone)]
pub struct FakeTransport(Arc<World>);

impl Transport for FakeTransport {
    fn send(&self, req: HttpRequest) -> impl Future<Output = Result<HttpResponse, Error>> + Send {
        let world = Arc::clone(&self.0);
        async move { world.call(req).await }
    }
}

/// The time of the orchestrator: the clock of the world, a sleep that moves it, and a limit that
/// tells the transport how long the call has and says whether it ran out.
pub struct FakeTime(Arc<World>);

impl SagaTime for FakeTime {
    fn now_ms(&self) -> i64 {
        self.0.now()
    }

    fn sleep(&self, ms: u64) -> BoxFuture<'_, ()> {
        self.0.advance(i64::try_from(ms).unwrap_or(i64::MAX));
        Box::pin(std::future::ready(()))
    }

    fn limit<'a>(
        &'a self,
        ms: i64,
        call: BoxFuture<'a, Result<Value, Error>>,
    ) -> BoxFuture<'a, Result<Result<Value, Error>, SagaTimeout>> {
        Box::pin(async move {
            {
                let mut inner = self.0.inner.lock().unwrap();
                inner.limit_ms = ms;
                inner.timed_out = false;
            }
            let out = call.await;
            let late = std::mem::take(&mut self.0.inner.lock().unwrap().timed_out);
            if late { Err(SagaTimeout) } else { Ok(out) }
        })
    }
}

/// The store of one "process": the data is the world's, the identity is this object's.
pub struct View {
    world: Arc<World>,
}

impl SagaStore for View {
    fn create<'a>(&'a self, state: &'a SagaState) -> impl Future<Output = Result<Created, Error>> + Send + 'a {
        async move {
            let made = self.world.data.create_now(state)?;
            if made == Created::Created {
                self.world.saved(state).await;
            }
            Ok(made)
        }
    }

    fn save<'a>(&'a self, state: &'a SagaState) -> impl Future<Output = Result<(), Error>> + Send + 'a {
        async move {
            self.world.data.save_now(state)?;
            self.world.saved(state).await;
            Ok(())
        }
    }

    fn load<'a>(&'a self, id: &'a str) -> impl Future<Output = Result<Option<SagaState>, Error>> + Send + 'a {
        std::future::ready(self.world.data.load_now(id))
    }

    fn unfinished(&self, limit: usize) -> impl Future<Output = Result<Vec<SagaState>, Error>> + Send + '_ {
        std::future::ready(self.world.data.unfinished_now(limit))
    }

    fn claim<'a>(
        &'a self,
        id: &'a str,
        owner: &'a str,
        until_ms: i64,
    ) -> impl Future<Output = Result<bool, Error>> + Send + 'a {
        std::future::ready(Ok(self.world.claim(id, owner, until_ms)))
    }
}

struct Svc;

impl CheckoutService for Svc {}

pub struct Hooks {
    world: Arc<World>,
    view: View,
    clients: CheckoutServerClients<FakeTransport>,
    time: FakeTime,
}

impl CheckoutHooks for Hooks {
    type SagaStore = View;
    type SagaTransport = FakeTransport;

    fn saga_store(&self) -> &View {
        &self.view
    }

    fn saga_clients(&self) -> &CheckoutServerClients<FakeTransport> {
        &self.clients
    }

    fn on_saga_stuck<'a>(&'a self, state: &'a SagaState) -> impl Future<Output = ()> + Send + 'a {
        self.world.inner.lock().unwrap().stuck.push(state.clone());
        std::future::ready(())
    }

    fn saga_time(&self) -> &dyn SagaTime {
        &self.time
    }
}

pub struct Outcome {
    world: Arc<World>,
    response: Option<Response>,
    state: Option<SagaState>,
}

/// The answer of a response as the reference writes it: the status, the name of the error and the body.
fn answer_of(res: &Response) -> Value {
    let header = |name: &str| res.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let body: Value = match &res.body {
        Body::Bytes(bytes) => serde_json::from_slice(bytes).unwrap_or(Value::Null),
        _ => Value::Null,
    };
    if header("content-type") == Some("application/problem+json") {
        json!({ "status": res.status, "error": body["title"], "body": body["data"] })
    } else {
        json!({ "status": res.status, "error": null, "body": body })
    }
}

/// The fingerprint the runtime computes for the parameters of the endpoint.
fn fingerprint_of(endpoint: &str, params: &Value) -> String {
    let ep = SAGAS.endpoints.iter().find(|e| e.name == endpoint).unwrap();
    let mut map = Map::new();
    for p in ep.params.iter().filter(|p| !p.stream) {
        if let Some(wire) = params.get(p.name) {
            let typed = p.schema.from_wire(wire, false);
            map.insert(p.name.to_string(), p.schema.to_wire_fingerprint(&typed));
        }
    }
    fingerprint(&map)
}

type Pending<'a> = Pin<Box<dyn Future<Output = Option<Response>> + 'a>>;

/// Runs one case through the generated handler, with the stops and restarts its script asks for.
pub async fn run_case(case: &Value) -> Outcome {
    let world = World::new(case);
    let name = case["endpoint"].as_str().and_then(|e| e.split_once('.')).map_or("", |(_, n)| n);
    let ep = SAGAS.endpoints.iter().find(|e| e.name == name).expect("an endpoint of the service");
    let params = &case["params"];
    if let Some(e) = case["script"].get("existing") {
        let fp = match e["fingerprint"].as_str() {
            Some("$same") => fingerprint_of(name, params),
            Some(other) => other.to_string(),
            None => String::new(),
        };
        let existing = SagaState {
            id: world.id.clone(),
            operation: ep.sig.to_string(),
            scope: case["scope"].as_str().map(str::to_string),
            fingerprint: fp,
            status: serde_json::from_value(e["status"].clone()).unwrap(),
            parameters: BTreeMap::new(),
            deadline: 0,
            steps: vec![],
            failed_step: None,
            answer: serde_json::from_value::<Option<SagaAnswer>>(e["answer"].clone()).unwrap(),
        };
        world.data.create_now(&existing).unwrap();
    }
    let runtime = CheckoutServerRuntime::from_value(
        &json!({ "services": { "checkout": { "url": "http://checkout.test" } } }),
    )
    .unwrap();
    let handler = CheckoutHandler::create(Svc, world.hooks(), &runtime).unwrap();
    let request = Request {
        method: "POST".into(),
        path: ep.path.to_string(),
        query: String::new(),
        headers: vec![
            ("idempotency-key".into(), world.id.clone()),
            ("content-type".into(), "application/json".into()),
        ],
        body: params["body"].to_string().into_bytes(),
    };
    let mut pending: Pending<'_> = Box::pin(handler.handle(request));
    let response = loop {
        tokio::select! {
            res = &mut pending => break res,
            () = world.crashed.notified() => {
                world.restart();
                // Another process takes over what the first left in the store; its hooks must outlive its future.
                let hooks: &'static Hooks = Box::leak(Box::new(world.hooks()));
                let options = ResumeOptions { owner: Some("process".into()), lease_ms: 1000, batch: 100 };
                pending = Box::pin(async move {
                    resume_checkout_sagas(hooks, &options).await.unwrap();
                    None
                });
            }
        }
    };
    let state = world.data.load_now(&world.id).unwrap();
    Outcome { world, response, state }
}

fn same(a: &Value, b: &Value) -> bool {
    a == b
}

/// What differs between a run and what its case expects: the calls with their keys, arguments and
/// virtual times, the saves, the final state and the answer.
pub fn differences(case: &Value, out: &Outcome) -> Vec<String> {
    let want = &case["expect"];
    let mut problems = Vec::new();
    let mut check = |what: &str, ok: bool, expected: &Value, actual: &Value| {
        if !ok {
            problems.push(format!("{what}: expected {expected}, found {actual}"));
        }
    };
    let inner = out.world.inner.lock().unwrap();
    let existing = case["script"].get("existing").is_some();
    let status = out.state.as_ref().map_or(Value::Null, |s| json!(status_text(s.status)));
    check("status", status == want["status"], &want["status"], &status);
    if !want["answer"].is_null() {
        // A request that went through is answered by its response; one that was stopped and resumed, by the saved answer.
        let saved = out.state.as_ref().map_or(Value::Null, |s| json!(s.answer));
        let reply = if existing || (inner.restarts == 0 && out.response.is_some()) {
            out.response.as_ref().map_or(Value::Null, answer_of)
        } else {
            saved.clone()
        };
        check("answer", same(&reply, &want["answer"]), &want["answer"], &reply);
        if !existing {
            check("saved answer", same(&saved, &want["answer"]), &want["answer"], &saved);
        }
    }
    // The `status` member of a problem document says the status the response has (a passed error is
    // answered with the status the step answered, in both).
    if let Some(res) = &out.response {
        let is_problem = res.headers.iter().any(|(k, v)| k == "content-type" && v == "application/problem+json");
        if let (true, Body::Bytes(bytes)) = (is_problem, &res.body) {
            let member = serde_json::from_slice::<Value>(bytes).map_or(Value::Null, |doc| doc["status"].clone());
            check("problem status member", member == json!(res.status), &json!(res.status), &member);
        }
    }
    let compensated = json!(inner.compensated);
    let want_compensated = if want["compensated"].is_null() { json!([]) } else { want["compensated"].clone() };
    check("compensated", same(&compensated, &want_compensated), &want_compensated, &compensated);
    let stuck = json!(!inner.stuck.is_empty());
    let want_stuck = json!(want["stuck_hook"].as_bool().unwrap_or(false));
    check("stuck_hook", stuck == want_stuck, &want_stuck, &stuck);
    let restarts = json!(inner.restarts);
    let want_restarts = json!(want["restarts"].as_u64().unwrap_or(0));
    check("restarts", restarts == want_restarts, &want_restarts, &restarts);
    let replayed = json!(out
        .response
        .as_ref()
        .is_some_and(|r| r.headers.iter().any(|(k, v)| k == "veld-idempotent-replay" && v == "true")));
    let want_replayed = json!(want["replayed"].as_bool().unwrap_or(false));
    check("replayed", replayed == want_replayed, &want_replayed, &replayed);
    if !want["save_statuses"].is_null() {
        let saves = json!(inner.save_statuses);
        check("saves", same(&saves, &want["save_statuses"]), &want["save_statuses"], &saves);
    }
    if !want["step_statuses"].is_null() {
        let actual: Map<String, Value> = out
            .state
            .as_ref()
            .map(|s| s.steps.iter().map(|x| (x.name.clone(), json!(x.status))).collect())
            .unwrap_or_default();
        let actual = Value::Object(actual);
        check("steps", same(&actual, &want["step_statuses"]), &want["step_statuses"], &actual);
    }
    let wanted = want["calls"].as_array().cloned().unwrap_or_default();
    if wanted.len() != inner.calls.len() {
        let seen: Vec<String> = inner.calls.iter().map(|c| format!("{} {}", c["step"], c["key"])).collect();
        problems.push(format!("calls: expected {} calls, found {}", wanted.len(), seen.join(", ")));
        return problems;
    }
    for (i, (expected, actual)) in wanted.iter().zip(&inner.calls).enumerate() {
        for (member, value) in expected.as_object().into_iter().flatten() {
            if !same(&actual[member], value) {
                problems.push(format!("call {} `{member}`: expected {value}, found {}", i + 1, actual[member]));
            }
        }
    }
    problems
}
