//! Sagas (`spec/platform.md` sections 17 and 18): the state a saga saves, the store, the
//! orchestrator that runs the steps and undoes them, and `resume`.
//!
//! The orchestrator is generic over a [`SagaHost`], which the generated module of a service
//! implements: it makes the call of a step through the clients the application gave, and says where
//! the store and the clock are. The time is injected ([`SagaTime`]): the clock, the wait between two
//! attempts and the limit of one call, so that a test drives a saga without waiting.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::error::Error;
use super::idempotency::sha256;
use super::schema::Schema;
use super::spec::EndpointSpec;

// ---------------------------------------------------------------------------
// The state (section 18, `SagaStore`)
// ---------------------------------------------------------------------------

/// Where a saga is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SagaStatus {
    /// The steps run.
    Running,
    /// A step failed: the steps that succeeded are being undone.
    Compensating,
    /// Every step succeeded.
    Completed,
    /// Every step that succeeded was undone.
    Compensated,
    /// An undo failed for good or ran out of time: a person is needed.
    Stuck,
}

impl SagaStatus {
    /// True for the states a saga does not leave.
    #[must_use]
    pub fn is_final(self) -> bool {
        matches!(self, SagaStatus::Completed | SagaStatus::Compensated | SagaStatus::Stuck)
    }
}

/// Where one step is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SagaStepStatus {
    /// Not answered yet.
    Pending,
    /// Succeeded, and not undone.
    Done,
    /// Answered a declared error, or was never made: nothing to undo.
    Failed,
    /// Got no answer: it may have happened.
    Unknown,
    /// Succeeded and its compensation succeeded.
    Undone,
}

/// The error a step answered: the declaration name, its signature, its status and its fields in wire form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SagaStepError {
    pub error: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub status: u16,
    pub data: Value,
}

/// One step in the state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SagaStepState {
    pub name: String,
    pub status: SagaStepStatus,
    /// The wire value of the success body, present from `done` on (`null` for a call without a body).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// The error, present when the step is `failed` by a declared error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<SagaStepError>,
}

/// What the saga answered, as the store keeps it for the key of the caller.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SagaAnswer {
    pub status: u16,
    /// The name of the error, `None` for a success.
    pub error: Option<String>,
    /// The body in wire form, `None` for an answer without a body.
    pub body: Option<Value>,
}

/// The state of one saga instance: plain data, the same members in every target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SagaState {
    /// The saga id: the key of the caller, in its scope.
    pub id: String,
    /// The signature of the operation.
    pub operation: String,
    /// The caller, for an endpoint whose keys are scoped to it.
    pub scope: Option<String>,
    /// The fingerprint of the request (`spec/rules.md` section 11.9).
    pub fingerprint: String,
    pub status: SagaStatus,
    /// The bound parameters, in wire form, by parameter name.
    pub parameters: BTreeMap<String, Value>,
    /// The time by which the last step must have answered, in milliseconds since the epoch.
    pub deadline: i64,
    /// One entry per step, in the order of the steps.
    pub steps: Vec<SagaStepState>,
    /// The step that failed, `None` while none has.
    #[serde(rename = "failedStep")]
    pub failed_step: Option<String>,
    /// The answer, `None` until the saga is over.
    pub answer: Option<SagaAnswer>,
}

impl SagaState {
    /// The state of the step called `name`.
    #[must_use]
    pub fn step(&self, name: &str) -> Option<&SagaStepState> {
        self.steps.iter().find(|s| s.name == name)
    }
}

/// What `create` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Created {
    /// The id was not known: the saga is now in the store.
    Created,
    /// The id exists.
    Exists,
}

/// Where sagas live. `create` is atomic: of two requests for an id the store does not know,
/// exactly one gets [`Created::Created`]. `save` replaces the state; `claim` gives one orchestrator
/// the saga until `until_ms` (a store that cannot claim atomically may let a call run twice, which
/// the keys make harmless).
pub trait SagaStore: Send + Sync + 'static {
    /// Saves a new saga unless its id exists.
    ///
    /// # Errors
    /// When the store cannot be reached.
    fn create<'a>(&'a self, state: &'a SagaState) -> impl Future<Output = Result<Created, Error>> + Send + 'a;

    /// Replaces the state of the saga.
    ///
    /// # Errors
    /// When the store cannot be reached.
    fn save<'a>(&'a self, state: &'a SagaState) -> impl Future<Output = Result<(), Error>> + Send + 'a;

    /// The saga with this id.
    ///
    /// # Errors
    /// When the store cannot be reached.
    fn load<'a>(&'a self, id: &'a str) -> impl Future<Output = Result<Option<SagaState>, Error>> + Send + 'a;

    /// The sagas that are `running` or `compensating`, at most `limit`.
    ///
    /// # Errors
    /// When the store cannot be reached.
    fn unfinished(&self, limit: usize) -> impl Future<Output = Result<Vec<SagaState>, Error>> + Send + '_;

    /// Gives `owner` the saga until `until_ms`; `false` when another owner holds it.
    ///
    /// # Errors
    /// When the store cannot be reached.
    fn claim<'a>(
        &'a self,
        id: &'a str,
        owner: &'a str,
        until_ms: i64,
    ) -> impl Future<Output = Result<bool, Error>> + Send + 'a;
}

type Clock = Box<dyn Fn() -> i64 + Send + Sync>;

/// A [`SagaStore`] in memory, for tests. It keeps copies, honours claims against its clock and
/// lists unfinished sagas in the order of their ids.
pub struct MemorySagaStore {
    entries: Mutex<BTreeMap<String, SagaState>>,
    claims: Mutex<BTreeMap<String, (String, i64)>>,
    clock: Clock,
}

impl std::fmt::Debug for MemorySagaStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemorySagaStore")
    }
}

impl Default for MemorySagaStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MemorySagaStore {
    /// An empty store whose claims expire by the system clock.
    #[must_use]
    pub fn new() -> Self {
        Self::with_clock(system_ms)
    }

    /// An empty store whose claims expire by `clock` (milliseconds since the epoch).
    #[must_use]
    pub fn with_clock(clock: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        MemorySagaStore {
            entries: Mutex::new(BTreeMap::new()),
            claims: Mutex::new(BTreeMap::new()),
            clock: Box::new(clock),
        }
    }

    fn table(&self) -> Result<std::sync::MutexGuard<'_, BTreeMap<String, SagaState>>, Error> {
        self.entries.lock().map_err(|_| Error::other("the saga store is poisoned"))
    }

    /// [`SagaStore::create`], without the future.
    ///
    /// # Errors
    /// When the table is poisoned.
    pub fn create_now(&self, state: &SagaState) -> Result<Created, Error> {
        let mut table = self.table()?;
        if table.contains_key(&state.id) {
            return Ok(Created::Exists);
        }
        table.insert(state.id.clone(), state.clone());
        Ok(Created::Created)
    }

    /// [`SagaStore::save`], without the future.
    ///
    /// # Errors
    /// When the table is poisoned.
    pub fn save_now(&self, state: &SagaState) -> Result<(), Error> {
        self.table()?.insert(state.id.clone(), state.clone());
        Ok(())
    }

    /// [`SagaStore::load`], without the future.
    ///
    /// # Errors
    /// When the table is poisoned.
    pub fn load_now(&self, id: &str) -> Result<Option<SagaState>, Error> {
        Ok(self.table()?.get(id).cloned())
    }

    /// [`SagaStore::unfinished`], without the future.
    ///
    /// # Errors
    /// When the table is poisoned.
    pub fn unfinished_now(&self, limit: usize) -> Result<Vec<SagaState>, Error> {
        let table = self.table()?;
        Ok(table
            .values()
            .filter(|s| matches!(s.status, SagaStatus::Running | SagaStatus::Compensating))
            .take(limit)
            .cloned()
            .collect())
    }

    /// [`SagaStore::claim`], without the future.
    ///
    /// # Errors
    /// When the table is poisoned.
    pub fn claim_now(&self, id: &str, owner: &str, until_ms: i64) -> Result<bool, Error> {
        let mut claims = self.claims.lock().map_err(|_| Error::other("the saga store is poisoned"))?;
        if let Some((holder, until)) = claims.get(id) {
            if holder != owner && *until > (self.clock)() {
                return Ok(false);
            }
        }
        claims.insert(id.to_string(), (owner.to_string(), until_ms));
        Ok(true)
    }
}

impl SagaStore for MemorySagaStore {
    fn create<'a>(&'a self, state: &'a SagaState) -> impl Future<Output = Result<Created, Error>> + Send + 'a {
        std::future::ready(self.create_now(state))
    }

    fn save<'a>(&'a self, state: &'a SagaState) -> impl Future<Output = Result<(), Error>> + Send + 'a {
        std::future::ready(self.save_now(state))
    }

    fn load<'a>(&'a self, id: &'a str) -> impl Future<Output = Result<Option<SagaState>, Error>> + Send + 'a {
        std::future::ready(self.load_now(id))
    }

    fn unfinished(&self, limit: usize) -> impl Future<Output = Result<Vec<SagaState>, Error>> + Send + '_ {
        std::future::ready(self.unfinished_now(limit))
    }

    fn claim<'a>(
        &'a self,
        id: &'a str,
        owner: &'a str,
        until_ms: i64,
    ) -> impl Future<Output = Result<bool, Error>> + Send + 'a {
        std::future::ready(self.claim_now(id, owner, until_ms))
    }
}

// ---------------------------------------------------------------------------
// Time (section 18.1, item 6)
// ---------------------------------------------------------------------------

/// The first wait after a call that got no answer, in milliseconds. It doubles up to [`BACKOFF_MAX_MS`].
pub const BACKOFF_START_MS: i64 = 200;
/// The longest wait between two attempts of a call, in milliseconds.
pub const BACKOFF_MAX_MS: i64 = 5000;

/// A boxed future, so that [`SagaTime`] can be used as `&dyn SagaTime`.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A call did not answer within the time it had: it counts as no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SagaTimeout;

/// What a test injects to drive the orchestrator without waiting: the clock, the wait between two
/// attempts, and the limit of one call.
pub trait SagaTime: Send + Sync {
    /// Milliseconds since the epoch.
    fn now_ms(&self) -> i64;

    /// Waits `ms` milliseconds.
    fn sleep(&self, ms: u64) -> BoxFuture<'_, ()>;

    /// Runs one call and gives up with [`SagaTimeout`] when it has not answered within `ms`
    /// milliseconds. The future of the call is dropped then, which cancels it.
    fn limit<'a>(
        &'a self,
        ms: i64,
        call: BoxFuture<'a, Result<Value, Error>>,
    ) -> BoxFuture<'a, Result<Result<Value, Error>, SagaTimeout>>;
}

fn system_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The real time: the system clock, `tokio::time::sleep` and `tokio::time::timeout`.
#[derive(Debug, Clone, Copy, Default)]
pub struct RealTime;

/// The time a hook gives when the application does not choose one.
pub static REAL_TIME: RealTime = RealTime;

impl SagaTime for RealTime {
    fn now_ms(&self) -> i64 {
        system_ms()
    }

    fn sleep(&self, ms: u64) -> BoxFuture<'_, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(ms)))
    }

    fn limit<'a>(
        &'a self,
        ms: i64,
        call: BoxFuture<'a, Result<Value, Error>>,
    ) -> BoxFuture<'a, Result<Result<Value, Error>, SagaTimeout>> {
        let wait = Duration::from_millis(u64::try_from(ms.max(0)).unwrap_or(0));
        Box::pin(async move { tokio::time::timeout(wait, call).await.map_err(|_| SagaTimeout) })
    }
}

// ---------------------------------------------------------------------------
// The plan the generator writes for a saga
// ---------------------------------------------------------------------------

/// One step of a plan.
#[derive(Debug, Clone, Copy)]
pub struct SagaStepPlan {
    pub name: &'static str,
    /// The step has a compensation.
    pub undo: bool,
}

/// The plan of one saga endpoint.
#[derive(Debug, Clone, Copy)]
pub struct SagaPlan {
    /// The index of the endpoint in the `ENDPOINTS` of the service.
    pub endpoint: usize,
    /// The time from the start within which the last step must have answered, in milliseconds.
    pub timeout_ms: i64,
    pub steps: &'static [SagaStepPlan],
    /// The signatures of the errors the saga passes through when a step answers them.
    pub passes: &'static [&'static str],
}

/// The sagas of a service and its endpoints.
#[derive(Debug, Clone, Copy)]
pub struct SagaSet {
    pub endpoints: &'static [EndpointSpec],
    pub plans: &'static [SagaPlan],
}

impl SagaSet {
    fn plan_of_endpoint(&self, endpoint: usize) -> Option<usize> {
        self.plans.iter().position(|p| p.endpoint == endpoint)
    }

    fn plan_of_operation(&self, operation: &str) -> Option<usize> {
        self.plans.iter().position(|p| self.endpoints.get(p.endpoint).is_some_and(|e| e.sig == operation))
    }

    fn failed_status(&self, plan: &SagaPlan) -> u16 {
        self.endpoints
            .get(plan.endpoint)
            .and_then(|e| e.errors.iter().find(|d| d.name == "SagaFailed"))
            .map_or(502, |d| d.status)
    }
}

/// What the generated module of a service gives the orchestrator.
pub trait SagaHost: Send + Sync {
    type Store: SagaStore;

    fn store(&self) -> &Self::Store;

    fn time(&self) -> &dyn SagaTime;

    /// Builds the request of the call of step `step` of plan `plan` (its compensation when `undo`)
    /// from the saved parameters and the values of the steps that answered, and drops it. `Err` when
    /// an argument cannot be built (an evaluation error such as a division by zero, a value that does
    /// not fit its type): the step then fails at once and no call is made. Building is pure, so
    /// [`SagaHost::call`] builds the same request again for each attempt.
    ///
    /// # Errors
    /// When the request cannot be built.
    fn build(&self, plan: usize, step: usize, undo: bool, state: &SagaState, key: &str) -> Result<(), Error>;

    /// Makes the call of step `step` of plan `plan` (its compensation when `undo`) with the key
    /// `key`, through the clients the application gave. `Ok` is the wire value of the success body
    /// (`null` for none).
    fn call<'a>(
        &'a self,
        plan: usize,
        step: usize,
        undo: bool,
        state: &'a SagaState,
        key: &'a str,
    ) -> impl Future<Output = Result<Value, Error>> + Send + 'a;

    /// Called once when a saga ends `stuck`: it needs a person. The state stays in the store.
    fn stuck<'a>(&'a self, state: &'a SagaState) -> impl Future<Output = ()> + Send + 'a;
}

// ---------------------------------------------------------------------------
// The id and the keys (section 18.1, item 5)
// ---------------------------------------------------------------------------

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The id of a saga: the key of the caller, and for a scoped endpoint 16 hex characters of the
/// SHA-256 of the caller, a dot, the key.
#[must_use]
pub fn saga_id(caller: Option<&str>, key: &str) -> String {
    match caller {
        None => key.to_string(),
        Some(c) => format!("{}.{key}", hex(&sha256(c.as_bytes())[..8])),
    }
}

/// The idempotency key of a call: `<id>.<step>` or `<id>.<step>.undo`; above 255 characters, the
/// SHA-256 of that text.
#[must_use]
pub fn step_key(id: &str, step: &str, undo: bool) -> String {
    let text = if undo { format!("{id}.{step}.undo") } else { format!("{id}.{step}") };
    if text.len() <= 255 { text } else { hex(&sha256(text.as_bytes())) }
}

// ---------------------------------------------------------------------------
// What the generated calls use
// ---------------------------------------------------------------------------

/// The parameters of the saga as its request struct: wire form to typed form, then decoded.
///
/// # Errors
/// [`Error::Invalid`] when the saved parameters do not fit the request.
pub fn params<T: DeserializeOwned>(ep: &EndpointSpec, state: &SagaState) -> Result<T, Error> {
    let mut args = Map::new();
    for p in ep.params.iter().filter(|p| !p.stream) {
        if let Some(wire) = state.parameters.get(p.name) {
            args.insert(p.name.to_string(), p.schema.from_wire(wire, false));
        }
    }
    super::server::decode_args(args)
}

/// The value a step answered, as the type its client returns: wire form to typed form, then decoded.
///
/// # Errors
/// [`Error::Other`] when the step has no value or it does not fit the type.
pub fn fact<T: DeserializeOwned>(schema: Option<&'static Schema>, state: &SagaState, step: &str) -> Result<T, Error> {
    let wire = state.step(step).and_then(|s| s.value.as_ref()).cloned().unwrap_or(Value::Null);
    let typed = schema.map_or(wire.clone(), |s| s.from_wire(&wire, false));
    serde_json::from_value(typed).map_err(|_| Error::other(format!("the value of step `{step}` does not fit its type")))
}

/// A value of the saga's own types as typed JSON, for the argument of a call.
///
/// # Errors
/// [`Error::Other`] when it cannot be serialised.
pub fn typed<T: Serialize>(value: &T) -> Result<Value, Error> {
    serde_json::to_value(value).map_err(Error::other)
}

/// The request struct of a call, from the arguments in typed JSON by parameter name.
///
/// # Errors
/// [`Error::Invalid`] when they do not fit.
pub fn request<T: DeserializeOwned>(args: Map<String, Value>) -> Result<T, Error> {
    super::server::decode_args(args)
}

/// The typed JSON of a value that the rules runtime computed.
///
/// # Errors
/// [`Error::Other`] when the computation failed (an overflow, a division by zero) or the value
/// cannot be serialised.
pub fn computed<T: Serialize, E: std::fmt::Debug>(value: Result<T, E>) -> Result<Value, Error> {
    match value {
        Ok(v) => serde_json::to_value(v).map_err(Error::other),
        Err(why) => Err(Error::other(format!("an argument of a saga call could not be computed: {why:?}"))),
    }
}

/// An object value: its members by wire name.
#[must_use]
pub fn object<const N: usize>(members: [(&'static str, Value); N]) -> Value {
    Value::Object(members.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// What a call answered, as the wire value the state keeps: `schema` is the success schema of the
/// endpoint called.
///
/// # Errors
/// The error of the call, or [`Error::Other`] when the value cannot be serialised.
pub fn outcome<T: Serialize>(schema: Option<&'static Schema>, answer: Result<T, Error>) -> Result<Value, Error> {
    let value = serde_json::to_value(answer?).map_err(Error::other)?;
    Ok(schema.map_or(Value::Null, |s| s.to_wire(&value, false, false)))
}

/// What a call without a body answered.
///
/// # Errors
/// The error of the call.
pub fn outcome_unit(answer: Result<(), Error>) -> Result<Value, Error> {
    answer.map(|()| Value::Null)
}

// ---------------------------------------------------------------------------
// The orchestrator
// ---------------------------------------------------------------------------

/// What one call came to.
enum Outcome {
    Ok(Value),
    /// A declared error below 500: the step failed for good.
    Declared(SagaStepError),
    /// No answer arrived in time. `attempted` is false when no call was made at all.
    Gave { attempted: bool },
    /// An argument of the call cannot be built: no call was made, and none will be.
    Unbuilt,
}

/// Why an orchestrator stops before the saga is over.
enum Halt {
    /// The claim on the saga was refused: another orchestrator runs it, so this one saves nothing
    /// more and makes no further call.
    Lost,
    /// The store failed, or a state could not be saved.
    Failed(Error),
}

impl From<Error> for Halt {
    fn from(err: Error) -> Halt {
        Halt::Failed(err)
    }
}

/// What one attempt came to.
enum Tried {
    Answer(Outcome),
    /// No answer: a `5xx`, a failure of the connection, a failure to read the answer.
    None,
    /// The call did not answer within its window.
    Late,
}

fn classify(err: Error) -> Tried {
    match err {
        Error::Problem(p) if p.status < 500 => {
            Tried::Answer(Outcome::Declared(SagaStepError { error: p.title, ty: p.sig, status: p.status, data: p.data }))
        }
        Error::Http { status, body } if status < 500 => {
            let data = serde_json::from_str(&body).unwrap_or(Value::Null);
            Tried::Answer(Outcome::Declared(SagaStepError { error: "Unexpected".into(), ty: String::new(), status, data }))
        }
        _ => Tried::None,
    }
}

/// The sagas a resumer of this process is running, by the name it claims under, the operation and
/// the saga id: a second `resume` of the same name (an interval that fires while the first still
/// runs) leaves them alone, which the claim cannot do, because it is granted again to the owner that
/// holds it. The mark does not depend on the store object. The operation keeps the sagas of two
/// services apart; two stores of one service in one process under one configured name still share
/// the marks of their ids.
static LIVE: Mutex<BTreeSet<(String, String, String)>> = Mutex::new(BTreeSet::new());

/// Marks a saga as run by `owner` in this process until it is dropped. A run whose future is
/// dropped, or that ends any other way, is no longer marked.
struct Live {
    key: (String, String, String),
}

impl Live {
    /// `None` when `owner` already runs the saga here.
    fn enter(owner: &str, operation: &str, id: &str) -> Option<Live> {
        let key = (owner.to_string(), operation.to_string(), id.to_string());
        let mut set = LIVE.lock().ok()?;
        set.insert(key.clone()).then_some(Live { key })
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Ok(mut set) = LIVE.lock() {
            set.remove(&self.key);
        }
    }
}

/// How long a claim lasts when the orchestrator that starts a saga holds it, in milliseconds. A
/// resumer takes the lease of its [`ResumeOptions`].
const DEFAULT_LEASE_MS: i64 = 60_000;

static OWNERS: AtomicU64 = AtomicU64::new(0);

/// A random number that differs from one process to the next (the keys of the standard hasher are
/// drawn from the system when the process starts), so that the names of two replicas, which may
/// have one process id and one counter (two containers), do not meet.
fn process_nonce() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    static NONCE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *NONCE.get_or_init(|| std::collections::hash_map::RandomState::new().build_hasher().finish())
}

/// A name no other orchestrator has, in this process or in another: the name of a claim is how a
/// store tells orchestrators apart, and it grants a claim again to the name that holds it.
fn new_owner() -> String {
    format!("saga-{}-{:016x}-{}", std::process::id(), process_nonce(), OWNERS.fetch_add(1, Ordering::Relaxed))
}

struct Run<'a, H: SagaHost> {
    host: &'a H,
    set: &'static SagaSet,
    plan_ix: usize,
    plan: &'static SagaPlan,
    state: SagaState,
    /// True from a restart until the forward steps are looked at again.
    restarted: bool,
    /// The name this orchestrator holds the claim of the saga under.
    owner: String,
    /// How long a claim lasts, in milliseconds.
    lease_ms: i64,
}

impl<H: SagaHost> Run<'_, H> {
    fn now(&self) -> i64 {
        self.host.time().now_ms()
    }

    async fn save(&self) -> Result<(), Error> {
        self.host.store().save(&self.state).await
    }

    /// Takes or renews the claim of the saga for one lease: `Halt::Lost` when another orchestrator
    /// holds it, after which this one makes no call and saves nothing.
    async fn claim(&self) -> Result<(), Halt> {
        let until = self.now().saturating_add(self.lease_ms);
        if self.host.store().claim(&self.state.id, &self.owner, until).await? {
            Ok(())
        } else {
            Err(Halt::Lost)
        }
    }

    fn key(&self, step: usize, undo: bool) -> String {
        step_key(&self.state.id, self.plan.steps.get(step).map_or("", |s| s.name), undo)
    }

    /// One attempt: an answer, a declared error below 500 (the step failed for good), or no answer.
    async fn try_call(&self, step: usize, undo: bool, key: &str, left: i64) -> Tried {
        let call = Box::pin(self.host.call(self.plan_ix, step, undo, &self.state, key));
        match self.host.time().limit(left, call).await {
            Err(SagaTimeout) => Tried::Late,
            Ok(Ok(value)) => Tried::Answer(Outcome::Ok(value)),
            Ok(Err(err)) => classify(err),
        }
    }

    /// Calls until it answers or the clock reaches `window_end`. After a call that got no answer
    /// the orchestrator waits 200 ms, then twice as long, up to 5 s; the wait is not cut at the end
    /// of the window, a call in flight is. The arguments are built before the first attempt (a call
    /// that cannot be built is never made), and the claim is renewed before every call.
    async fn attempt(&self, step: usize, undo: bool, window_end: i64) -> Result<Outcome, Halt> {
        let key = self.key(step, undo);
        if self.host.build(self.plan_ix, step, undo, &self.state, &key).is_err() {
            return Ok(Outcome::Unbuilt);
        }
        let mut delay = BACKOFF_START_MS;
        let mut attempted = false;
        while self.now() < window_end {
            self.claim().await?;
            attempted = true;
            match self.try_call(step, undo, &key, window_end - self.now()).await {
                Tried::Late => return Ok(Outcome::Gave { attempted }),
                Tried::Answer(outcome) => return Ok(outcome),
                Tried::None => {
                    self.host.time().sleep(u64::try_from(delay).unwrap_or(0)).await;
                    delay = (delay * 2).min(BACKOFF_MAX_MS);
                }
            }
        }
        Ok(Outcome::Gave { attempted })
    }

    fn failure_answer(&self, compensated: bool) -> SagaAnswer {
        let failed = self.state.failed_step.as_deref().and_then(|n| self.state.step(n));
        if compensated {
            if let Some(err) = failed.and_then(|s| s.error.as_ref()) {
                if self.plan.passes.contains(&err.ty.as_str()) {
                    return SagaAnswer { status: err.status, error: Some(err.error.clone()), body: Some(err.data.clone()) };
                }
            }
        }
        SagaAnswer {
            status: self.set.failed_status(self.plan),
            error: Some("SagaFailed".to_string()),
            body: Some(json!({ "step": self.state.failed_step.clone().unwrap_or_default(), "compensated": compensated })),
        }
    }

    async fn fail_step(&mut self, step: usize, status: SagaStepStatus, error: Option<SagaStepError>) -> Result<(), Error> {
        let held = &mut self.state.steps[step];
        held.status = status;
        held.error = error;
        self.state.failed_step = Some(held.name.clone());
        self.state.status = SagaStatus::Compensating;
        self.save().await
    }

    async fn complete(&mut self) -> Result<(), Error> {
        let last = self.state.steps.last().and_then(|s| s.value.clone());
        let has_body = self.set.endpoints.get(self.plan.endpoint).is_some_and(|e| e.success.is_some());
        let status = self.set.endpoints.get(self.plan.endpoint).map_or(200, |e| e.status);
        let body = if has_body { Some(last.unwrap_or(Value::Null)) } else { None };
        self.state.answer = Some(SagaAnswer { status, error: None, body });
        self.state.status = SagaStatus::Completed;
        self.save().await
    }

    /// Runs the call of step `i`. `false` when the step failed and the saga now compensates, or the
    /// saga is over.
    async fn run_step(&mut self, step: usize) -> Result<bool, Halt> {
        let got = self.attempt(step, false, self.state.deadline).await?;
        match got {
            Outcome::Ok(value) => {
                let held = &mut self.state.steps[step];
                held.status = SagaStepStatus::Done;
                held.value = Some(value);
                if self.state.steps.iter().all(|s| s.status == SagaStepStatus::Done) {
                    self.complete().await?;
                    return Ok(false);
                }
                self.save().await?;
                Ok(true)
            }
            Outcome::Declared(error) => {
                self.fail_step(step, SagaStepStatus::Failed, Some(error)).await?;
                Ok(false)
            }
            Outcome::Gave { attempted } => {
                let status = if attempted { SagaStepStatus::Unknown } else { SagaStepStatus::Failed };
                self.fail_step(step, status, None).await?;
                Ok(false)
            }
            Outcome::Unbuilt => {
                // Nothing was sent, so there is nothing to learn and nothing to undo: the step failed.
                self.fail_step(step, SagaStepStatus::Failed, None).await?;
                Ok(false)
            }
        }
    }

    async fn forward(&mut self) -> Result<(), Halt> {
        if std::mem::take(&mut self.restarted) && self.now() >= self.state.deadline {
            // A saga that was down past its deadline fails at the step that was running: it may have been called.
            let at = self.state.steps.iter().position(|s| s.status == SagaStepStatus::Pending);
            match at {
                None => self.complete().await?,
                Some(i) => self.fail_step(i, SagaStepStatus::Unknown, None).await?,
            }
            return Ok(());
        }
        for i in 0..self.plan.steps.len() {
            if self.state.steps[i].status == SagaStepStatus::Pending && !self.run_step(i).await? {
                return Ok(());
            }
        }
        self.complete().await?;
        Ok(())
    }

    /// The saga needs a person: it is `stuck`, and the hook is called.
    async fn stick(&mut self) -> Result<(), Error> {
        self.state.answer = Some(self.failure_answer(false));
        self.state.status = SagaStatus::Stuck;
        self.save().await?;
        self.host.stuck(&self.state).await;
        Ok(())
    }

    /// Repeats the call of a step that got no answer, with the same key, to learn what it did.
    /// `false` when the saga is stuck.
    async fn learn(&mut self, step: usize) -> Result<bool, Halt> {
        let window = self.now().saturating_add(self.plan.timeout_ms);
        let got = self.attempt(step, false, window).await?;
        let held = &mut self.state.steps[step];
        match got {
            // No answer, or a call that cannot be built: what the step did stays unknown.
            Outcome::Gave { .. } | Outcome::Unbuilt => {
                self.stick().await?;
                return Ok(false);
            }
            Outcome::Ok(value) => {
                held.status = SagaStepStatus::Done;
                held.value = Some(value);
            }
            Outcome::Declared(error) => {
                held.status = SagaStepStatus::Failed;
                held.error = Some(error);
            }
        }
        self.save().await?;
        Ok(true)
    }

    /// Runs the compensation of step `i`, if it has one. `false` when the saga is stuck.
    async fn undo(&mut self, step: usize) -> Result<bool, Halt> {
        if !self.plan.steps[step].undo {
            return Ok(true);
        }
        let window = self.now().saturating_add(self.plan.timeout_ms);
        if let Outcome::Ok(_) = self.attempt(step, true, window).await? {
            self.state.steps[step].status = SagaStepStatus::Undone;
            self.save().await?;
            Ok(true)
        } else {
            self.stick().await?;
            Ok(false)
        }
    }

    async fn compensate(&mut self) -> Result<(), Halt> {
        for i in (0..self.plan.steps.len()).rev() {
            if self.state.steps[i].status == SagaStepStatus::Unknown && !self.learn(i).await? {
                return Ok(());
            }
            if self.state.steps[i].status == SagaStepStatus::Done && !self.undo(i).await? {
                return Ok(());
            }
        }
        self.state.answer = Some(self.failure_answer(true));
        self.state.status = SagaStatus::Compensated;
        self.save().await?;
        Ok(())
    }

    async fn drive(&mut self) -> Result<(), Halt> {
        loop {
            match self.state.status {
                SagaStatus::Running => self.forward().await?,
                SagaStatus::Compensating => self.compensate().await?,
                SagaStatus::Completed | SagaStatus::Compensated | SagaStatus::Stuck => return Ok(()),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The saga endpoint
// ---------------------------------------------------------------------------

/// A saga the server is about to start: what the request says.
#[derive(Debug, Clone)]
pub struct NewSaga {
    /// The id ([`saga_id`]).
    pub id: String,
    /// The caller text, for an endpoint whose keys are scoped to the caller.
    pub scope: Option<String>,
    /// The fingerprint of the request (`spec/rules.md` section 11.9).
    pub fingerprint: String,
    /// The bound parameters in wire form, by parameter name.
    pub parameters: BTreeMap<String, Value>,
}

/// Why a request cannot start a saga.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conflict {
    /// The key names a saga started with other parameters, or another operation.
    Other,
    /// The key names a saga that has not ended.
    Running,
}

/// What a request for a saga is answered.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// The answer of the saga. `replayed` when it is an answer saved by an earlier request.
    Answer { answer: SagaAnswer, replayed: bool },
    Conflict(Conflict),
}

fn new_state(set: &SagaSet, plan: &SagaPlan, new: NewSaga, now: i64) -> SagaState {
    SagaState {
        id: new.id,
        operation: set.endpoints.get(plan.endpoint).map_or(String::new(), |e| e.sig.to_string()),
        scope: new.scope,
        fingerprint: new.fingerprint,
        status: SagaStatus::Running,
        parameters: new.parameters,
        deadline: now.saturating_add(plan.timeout_ms),
        steps: plan
            .steps
            .iter()
            .map(|s| SagaStepState { name: s.name.to_string(), status: SagaStepStatus::Pending, value: None, error: None })
            .collect(),
        failed_step: None,
        answer: None,
    }
}

/// Looks the saga of `new.id` up. A new id creates the saga and runs it to its end; an id that
/// exists is a conflict (other parameters, or still running) or the saved answer.
///
/// # Errors
/// When the store fails, or the saga ends without an answer. The state stays in the store, and
/// `resume` goes on with it.
pub async fn start<H: SagaHost>(host: &H, set: &'static SagaSet, endpoint: usize, new: NewSaga) -> Result<Reply, Error> {
    let plan_ix = set.plan_of_endpoint(endpoint).ok_or_else(|| Error::other("the endpoint is not a saga"))?;
    let plan = &set.plans[plan_ix];
    let state = new_state(set, plan, new, host.time().now_ms());
    if host.store().create(&state).await? == Created::Exists {
        let held = host.store().load(&state.id).await?.ok_or_else(|| Error::other("the saga is gone"))?;
        if held.fingerprint != state.fingerprint || held.operation != state.operation {
            return Ok(Reply::Conflict(Conflict::Other));
        }
        return Ok(match held.answer {
            Some(answer) if held.status.is_final() => Reply::Answer { answer, replayed: true },
            Some(_) | None => Reply::Conflict(Conflict::Running),
        });
    }
    // The orchestrator that starts a saga claims it right after `create`, under a name of its own: a
    // resumer that listed the saga meanwhile and won the claim runs it, and this request is told the
    // saga is still running.
    let mut run = Run { host, set, plan_ix, plan, state, restarted: false, owner: new_owner(), lease_ms: DEFAULT_LEASE_MS };
    let driven = match run.claim().await {
        Ok(()) => run.drive().await,
        Err(halt) => Err(halt),
    };
    match driven {
        Ok(()) => {}
        Err(Halt::Lost) => return Ok(Reply::Conflict(Conflict::Running)),
        Err(Halt::Failed(err)) => return Err(err),
    }
    match run.state.answer.take() {
        Some(answer) => Ok(Reply::Answer { answer, replayed: false }),
        None => Err(Error::other("the saga ended without an answer")),
    }
}

// ---------------------------------------------------------------------------
// Resuming after a crash (section 18, item 6)
// ---------------------------------------------------------------------------

/// What `resume` is told.
#[derive(Debug, Clone)]
pub struct ResumeOptions {
    /// The name a resumer claims sagas under. Default: one of its own. A name stands for one
    /// orchestrator: two resumers that run at the same time must not share one in a process (the
    /// second leaves the sagas of the first alone) or across processes (the store grants the claim
    /// again to the owner that holds it).
    pub owner: Option<String>,
    /// How long a claim lasts, in milliseconds; the orchestrator renews it before every call.
    /// Default 60000.
    pub lease_ms: i64,
    /// How many unfinished sagas one `resume` asks the store for. Default 100.
    pub batch: usize,
}

impl Default for ResumeOptions {
    fn default() -> Self {
        ResumeOptions { owner: None, lease_ms: 60_000, batch: 100 }
    }
}

/// What `resume` did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResumeReport {
    /// The ids of the sagas this call went on with, in the order of the store.
    pub resumed: Vec<String>,
    /// How many unfinished sagas it left alone: another orchestrator holds them (or took them over
    /// while this one ran them), no plan knows them, or they ended while it waited.
    pub skipped: usize,
}

/// Asks the store for the sagas that are `running` or `compensating`, claims each, and goes on
/// where the saved state ends: a `running` saga before its deadline repeats the step that has no
/// saved answer (its key is the same), one past its deadline fails at that step. It saves nothing
/// when it picks a saga up. Run it when the server starts and on an interval.
///
/// # Errors
/// When the store fails, or a saga it went on with could not be saved.
pub async fn resume<H: SagaHost>(host: &H, set: &'static SagaSet, options: &ResumeOptions) -> Result<ResumeReport, Error> {
    let owner = options.owner.clone().unwrap_or_else(new_owner);
    let mut report = ResumeReport::default();
    for listed in host.store().unfinished(options.batch).await? {
        let Some(plan_ix) = set.plan_of_operation(&listed.operation) else {
            report.skipped += 1;
            continue;
        };
        let plan = &set.plans[plan_ix];
        // The mark is taken before the first await of this saga, and kept until it is dropped.
        let Some(_live) = Live::enter(&owner, &listed.operation, &listed.id).filter(|_| listed.steps.len() == plan.steps.len()) else {
            report.skipped += 1;
            continue;
        };
        let until = host.time().now_ms().saturating_add(options.lease_ms);
        let claimed = host.store().claim(&listed.id, &owner, until).await?;
        // What was listed may have moved on, and the listing may be old: the saga is read again after
        // the claim, and one that has ended is left alone.
        let held = if claimed { host.store().load(&listed.id).await? } else { None };
        let Some(state) = held.filter(|s| !s.status.is_final()) else {
            report.skipped += 1;
            continue;
        };
        let id = state.id.clone();
        let mut run = Run { host, set, plan_ix, plan, state, restarted: true, owner: owner.clone(), lease_ms: options.lease_ms };
        match run.drive().await {
            Ok(()) => report.resumed.push(id),
            // Another orchestrator took the saga over while this one ran it.
            Err(Halt::Lost) => report.skipped += 1,
            Err(Halt::Failed(err)) => return Err(err),
        }
    }
    Ok(report)
}
