//! Message catalogs (`spec/platform.md` section 22) over the production handler and the generated
//! client of the workspace of `tests/wire/messages` (an `ar` and a `pt-br` catalog), with a service
//! `Intake` appended whose body is a `Booking`, so that the invariants of a `Booking` can be sent.
//! Usage: `messages-http <cases.json> <catalogs.json>`; the second file is the catalogs as the
//! compiler read them (`Package.messages`). It checks
//!
//! - the 29 rows of `headers` and the 15 rows of `messages` through `choose_language` and
//!   `catalog_text` of the server's and the client's runtime, and the catalogs the data holds;
//! - one request per kind of rule over the production handler: the language, the text, the
//!   `messageKey` and `Content-Language` of the answer, the event the hook hears;
//! - the client: its keys, the keys of its local check, a response that carries `messageKey`.
//!
//! Prints `messages http ok`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use bookings_client::bookings::bookings::{Booking as ClientBooking, Status as ClientStatus};
use bookings_client::bookings::intake_client::{IntakeClient, IntakeRequest as ClientIntake};
use bookings_client::bookings::veld_messages::CATALOGS as CLIENT_CATALOGS;
use bookings_client::veld::client::{ClientOptions, HttpRequest, HttpResponse, Transport};
use bookings_client::veld::messages as client_messages;
use bookings_client::veld::Error as ClientError;
use bookings_server::bookings::bookings::{Booking, Stage, Status, Ticket, User};
use bookings_server::bookings::bookings_server::{
    BookingsFactLoaders, BookingsHandler, BookingsHooks, BookingsService, PayFacts, PayRequest,
};
use bookings_server::bookings::intake_server::{IntakeHandler, IntakeHooks, IntakeRequest, IntakeService};
use bookings_server::bookings::notes_server::{
    AddNoteFacts, AddNoteRequest, NotesDispatch, NotesFactLoaders, NotesHandler, NotesHooks, NotesService,
};
use bookings_server::bookings::tickets_server::{
    CloseFacts, CloseRequest, TicketsFactLoaders, TicketsHandler, TicketsHooks, TicketsService,
};
use bookings_server::bookings::veld_messages::CATALOGS;
use bookings_server::veld::messages as server_messages;
use bookings_server::veld::idempotency::MemoryIdempotencyStore;
use bookings_server::veld::rules::{RuleEvent, Transition};
use bookings_server::veld::server::{Body, Handler, Request, RequestContext, Response};
use bookings_server::veld::Error;
use serde_json::{json, Value};

const ID: &str = "00000000-0000-4000-8000-000000000001";
const USER_ID: &str = "00000000-0000-4000-8000-0000000000aa";

struct World {
    user: Mutex<User>,
    booking: Mutex<Booking>,
    /// What the handler of `pay` changes in the booking it answers with.
    revision: Mutex<Option<i64>>,
    status: Mutex<Option<Status>>,
    events: Mutex<Vec<RuleEvent>>,
    /// The ticket the loader of `close` finds.
    ticket: Mutex<Ticket>,
    /// The idempotency keys of `Notes`.
    store: MemoryIdempotencyStore,
}

fn user() -> User {
    User { id: USER_ID.into(), suspended: false, banned: false }
}

fn booking() -> Booking {
    Booking {
        id: ID.into(),
        status: Status::Pending,
        revision: 3,
        start: "2026-06-10T00:00:00Z".into(),
        end: "2026-06-12T00:00:00Z".into(),
        total: "10.00".into(),
    }
}

fn ticket() -> Ticket {
    Ticket { id: ID.into(), stage: Stage::Open, opened_at: "2000-01-01T00:00:00Z".into() }
}

struct Impl(Arc<World>);

impl BookingsService for Impl {
    async fn pay(
        &self,
        r: PayRequest,
        facts: PayFacts,
        _version: Option<i64>,
        _t: Transition<Status>,
        _c: &RequestContext,
    ) -> Result<Booking, Error> {
        let mut out = Booking { status: Status::Paid, id: r.id, ..facts.booking };
        if let Some(revision) = *self.0.revision.lock().unwrap() {
            out.revision = revision;
        }
        if let Some(status) = *self.0.status.lock().unwrap() {
            out.status = status;
        }
        Ok(out)
    }
}

impl BookingsFactLoaders for Impl {
    async fn booking(&self, _key: String, _ctx: &RequestContext) -> Result<Option<Booking>, Error> {
        Ok(Some(self.0.booking.lock().unwrap().clone()))
    }
}

impl IntakeService for Impl {
    async fn intake(&self, r: IntakeRequest, _c: &RequestContext) -> Result<Booking, Error> {
        Ok(r.body)
    }
}

impl TicketsService for Impl {
    async fn close(&self, _r: CloseRequest, facts: CloseFacts, _t: Transition<Stage>, _c: &RequestContext) -> Result<Ticket, Error> {
        Ok(Ticket { stage: Stage::Closed, ..facts.ticket })
    }
}

impl TicketsFactLoaders for Impl {
    async fn ticket(&self, _key: String, _ctx: &RequestContext) -> Result<Option<Ticket>, Error> {
        Ok(Some(self.0.ticket.lock().unwrap().clone()))
    }
}

impl NotesService for Impl {
    async fn add_note(&self, _r: AddNoteRequest, facts: AddNoteFacts, _version: Option<i64>, _c: &RequestContext) -> Result<Booking, Error> {
        Ok(facts.booking)
    }
}

impl NotesFactLoaders for Impl {
    async fn booking(&self, _key: String, _ctx: &RequestContext) -> Result<Option<Booking>, Error> {
        Ok(Some(self.0.booking.lock().unwrap().clone()))
    }
}

struct Hooks(Arc<World>);

impl NotesHooks for Hooks {
    type IdempotencyStore = MemoryIdempotencyStore;

    fn idempotency_store(&self) -> &MemoryIdempotencyStore {
        &self.0.store
    }
}

impl BookingsHooks for Hooks {
    async fn auth_bearer<'a>(&'a self, token: &'a str, _ctx: &'a RequestContext) -> Option<User> {
        (token == "me").then(|| self.0.user.lock().unwrap().clone())
    }

    fn on_rule_violation(&self, event: &RuleEvent) {
        self.0.events.lock().unwrap().push(event.clone());
    }
}

impl TicketsHooks for Hooks {
    async fn auth_bearer<'a>(&'a self, token: &'a str, _ctx: &'a RequestContext) -> Option<User> {
        (token == "me").then(|| self.0.user.lock().unwrap().clone())
    }

    fn on_rule_violation(&self, event: &RuleEvent) {
        self.0.events.lock().unwrap().push(event.clone());
    }
}

impl IntakeHooks for Hooks {
    fn on_rule_violation(&self, event: &RuleEvent) {
        self.0.events.lock().unwrap().push(event.clone());
    }
}

struct Servers {
    bookings: Handler<bookings_server::bookings::bookings_server::BookingsDispatch<Impl, Hooks, Impl>>,
    intake: Handler<bookings_server::bookings::intake_server::IntakeDispatch<Impl, Hooks>>,
    tickets: Handler<bookings_server::bookings::tickets_server::TicketsDispatch<Impl, Hooks, Impl>>,
    notes: Handler<NotesDispatch<Impl, Hooks, Impl>>,
}

struct Answer {
    status: u16,
    language: Option<String>,
    doc: Value,
    /// The bytes of the body, and whether the answer is a replay (`Veld-Idempotent-Replay`).
    body: Vec<u8>,
    replayed: bool,
    /// The rules digest of the service (`Veld-Rules`).
    rules: Option<String>,
}

impl Servers {
    async fn send(&self, method: &str, path: &str, body: Value, language: Option<&str>, extra: &[(&str, &str)]) -> Answer {
        let mut headers = vec![
            ("authorization".to_string(), "Bearer me".to_string()),
            ("content-type".to_string(), "application/json".to_string()),
        ];
        if let Some(l) = language {
            headers.push(("accept-language".into(), l.into()));
        }
        headers.extend(extra.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())));
        self.dispatch(method, path, body, headers).await
    }

    /// A request with exactly these headers (and a JSON body): for an endpoint without auth.
    async fn send_raw(&self, method: &str, path: &str, body: Value, headers: &[(&str, &str)]) -> Answer {
        let mut all = vec![("content-type".to_string(), "application/json".to_string())];
        all.extend(headers.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())));
        self.dispatch(method, path, body, all).await
    }

    async fn dispatch(&self, method: &str, path: &str, body: Value, headers: Vec<(String, String)>) -> Answer {
        let req = Request { method: method.into(), path: path.into(), query: String::new(), headers, body: body.to_string().into_bytes() };
        let resp: Response = match self.bookings.handle(req.clone()).await {
            Some(r) => r,
            None => match self.tickets.handle(req.clone()).await {
                Some(r) => r,
                None => match self.notes.handle(req.clone()).await {
                    Some(r) => r,
                    None => self.intake.handle(req).await.expect("a route"),
                },
            },
        };
        let bytes = match &resp.body {
            Body::Bytes(bytes) => bytes.clone(),
            _ => Vec::new(),
        };
        let doc = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let header = |name: &str| resp.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
        Answer { status: resp.status, language: header("content-language"), doc, body: bytes, replayed: header("veld-idempotent-replay").is_some(), rules: header("veld-rules") }
    }
}

fn intake_body(over: &[(&str, Value)]) -> Value {
    let mut body = json!({ "id": ID, "revision": "1", "start": "2026-06-12T00:00:00Z", "end": "2026-06-10T00:00:00Z", "total": "1.00" });
    for (k, v) in over {
        body[*k] = v.clone();
    }
    body
}

fn catalogs_of(file: &Value) -> BTreeMap<String, BTreeMap<String, String>> {
    serde_json::from_value(file.clone()).unwrap()
}

fn text_of(file: &BTreeMap<String, BTreeMap<String, String>>, language: &str, key: &str) -> String {
    file[language][key].clone()
}

/// The tables: the catalogs the data holds, and the rows of `cases.json` through the runtime of both roles.
fn tables(cases: &Value, catalogs: &BTreeMap<String, BTreeMap<String, String>>) {
    let held: BTreeMap<String, BTreeMap<String, String>> = CATALOGS
        .languages
        .iter()
        .map(|(tag, entries)| ((*tag).to_string(), entries.iter().map(|(k, t)| ((*k).to_string(), (*t).to_string())).collect()))
        .collect();
    assert_eq!(&held, catalogs, "the catalogs the server embeds");
    let held: BTreeMap<String, BTreeMap<String, String>> = CLIENT_CATALOGS
        .languages
        .iter()
        .map(|(tag, entries)| ((*tag).to_string(), entries.iter().map(|(k, t)| ((*k).to_string(), (*t).to_string())).collect()))
        .collect();
    assert_eq!(&held, catalogs, "the catalogs the client embeds");
    let languages: Vec<&str> = cases["languages"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
    assert_eq!(CATALOGS.tags(), languages);
    assert_eq!(CATALOGS.fixed, ["veld/transition", "veld/transition-not-due", "veld/version", "veld/not-permitted"]);
    let available = CATALOGS.tags();
    for row in cases["headers"].as_array().unwrap() {
        let header = row["header"].as_str();
        let want = row["language"].as_str().map(str::to_string);
        assert_eq!(server_messages::choose_language(header, &available), want, "header {header:?} (server)");
        assert_eq!(client_messages::choose_language(header, &CLIENT_CATALOGS.tags()), want, "header {header:?} (client)");
    }
    for row in cases["messages"].as_array().unwrap() {
        let header = row["header"].as_str();
        let chosen = server_messages::choose_language(header, &available);
        let (key, default) = (row["key"].as_str().unwrap(), row["default"].as_str().unwrap());
        let (text, language) = server_messages::catalog_text(&CATALOGS, chosen.as_deref(), key, default);
        let note = row["note"].as_str().unwrap_or("");
        assert_eq!(text, row["text"].as_str().unwrap(), "{note}: {header:?} {key}");
        assert_eq!(language.as_deref(), row["language"].as_str(), "{note}: the language");
        let chosen = client_messages::choose_language(header, &CLIENT_CATALOGS.tags());
        let (text, language) = client_messages::catalog_text(&CLIENT_CATALOGS, chosen.as_deref(), key, default);
        assert_eq!((text.as_str(), language.as_deref()), (row["text"].as_str().unwrap(), row["language"].as_str()), "{note} (client)");
    }
    // Every key of the cases that is not a denial is the key of a rule of the server or a fixed one.
    let known: Vec<&str> = CATALOGS.keys.iter().map(|(_, k)| *k).chain(CATALOGS.fixed).collect();
    for row in cases["keys"].as_array().unwrap().iter().filter(|r| r["kind"] != "denial") {
        let key = row["key"].as_str().unwrap();
        assert!(known.contains(&key), "{}: {key} is a key of the server", row["what"]);
    }
}

fn only_event(world: &World) -> RuleEvent {
    let mut events = world.events.lock().unwrap();
    assert!(!events.is_empty(), "the hook heard an event");
    events.remove(0)
}

fn violation_key(doc: &Value, i: usize) -> &str {
    doc["violations"][i]["messageKey"].as_str().unwrap_or_default()
}

fn violation_text(doc: &Value, i: usize) -> &str {
    doc["violations"][i]["message"].as_str().unwrap_or_default()
}

async fn invariants(s: &Servers, world: &World, ar: &BTreeMap<String, BTreeMap<String, String>>) {
    let key = "bookings/Booking.endAfterStart";
    let default = "A booking must end after it starts";
    let want: [(Option<&str>, String, Option<&str>); 7] = [
        (Some("ar"), text_of(ar, "ar", key), Some("ar")),
        (Some("pt-BR"), text_of(ar, "pt-br", key), Some("pt-br")),
        (None, default.into(), None),
        (Some("fr"), default.into(), None),
        (Some("pt"), default.into(), None),
        (Some("*"), default.into(), None),
        (Some("ar;q=0.2, pt-br"), text_of(ar, "pt-br", key), Some("pt-br")),
    ];
    for (header, text, language) in want {
        let a = s.send("POST", "/intake", intake_body(&[]), header, &[]).await;
        assert_eq!(a.status, 422, "{header:?}");
        assert_eq!(a.doc["violations"].as_array().unwrap().len(), 1);
        assert_eq!(violation_text(&a.doc, 0), text, "the violation in {header:?}");
        assert_eq!(violation_key(&a.doc, 0), key);
        assert_eq!(a.doc["data"]["issues"][0]["message"], json!(text), "the issue says the same");
        assert_eq!(a.doc["data"]["issues"][0]["code"], json!("rule"));
        assert_eq!(a.language.as_deref(), language, "Content-Language for {header:?}");
    }
    // A rule without a message has its key and the contract's text: no message came from a catalog.
    let a = s.send("POST", "/intake", intake_body(&[("start", json!("2026-06-10T00:00:00Z")), ("end", json!("2026-06-12T00:00:00Z")), ("total", json!("-1.00"))]), Some("ar"), &[]).await;
    assert_eq!(violation_key(&a.doc, 0), "bookings/Booking.totalKnown");
    assert_eq!(violation_text(&a.doc, 0), "violates rule totalKnown");
    assert_eq!(a.language, None);
    // Two violations, one from the catalog: the answer says so.
    let a = s.send("POST", "/intake", intake_body(&[("total", json!("-1.00"))]), Some("ar"), &[]).await;
    let mut keys: Vec<&str> = (0..2).map(|i| violation_key(&a.doc, i)).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["bookings/Booking.endAfterStart", "bookings/Booking.totalKnown"]);
    assert_eq!(a.language.as_deref(), Some("ar"));
    // A shape issue has no key and is not translated.
    let a = s.send("POST", "/intake", intake_body(&[("total", json!("x"))]), Some("ar"), &[]).await;
    assert_eq!(a.status, 422);
    assert_eq!(a.doc["data"]["issues"][0]["code"], json!("type"));
    assert!(a.doc.get("violations").is_none());
    assert_eq!(a.language, None);
    // The hook hears the key and the text of the contract.
    world.events.lock().unwrap().clear();
    s.send("POST", "/intake", intake_body(&[]), Some("ar"), &[]).await;
    assert_eq!(world.events.lock().unwrap().len(), 1);
    let event = only_event(world);
    assert_eq!(event.violation.message_key.as_deref(), Some(key));
    assert_eq!(event.violation.message, default);
    assert_eq!(event.to_json_key(), key);
}

trait EventKey {
    fn to_json_key(&self) -> String;
}

impl EventKey for RuleEvent {
    fn to_json_key(&self) -> String {
        self.violation.to_json()["messageKey"].as_str().unwrap_or_default().to_string()
    }
}

async fn pay(s: &Servers, amount: &str, language: Option<&str>, extra: Vec<(&'static str, &'static str)>) -> Answer {
    let mut headers = vec![("if-match", "\"3\"")];
    headers.extend(extra);
    s.send("POST", &format!("/bookings/{ID}/pay"), json!({ "amount": amount }), language, &headers).await
}

async fn statements(s: &Servers, world: &World, cat: &BTreeMap<String, BTreeMap<String, String>>) {
    // A named `require`: `pt-BR` lacks it, so the contract's text and no Content-Language; `ar` has it.
    let a = pay(s, "0.00", Some("pt-BR"), vec![]).await;
    assert_eq!(a.status, 422);
    assert_eq!(violation_text(&a.doc, 0), "The amount must be positive");
    assert_eq!(violation_key(&a.doc, 0), "bookings/Bookings.pay.notZero");
    assert_eq!(a.language, None);
    let a = pay(s, "0.00", Some("ar"), vec![]).await;
    let ar_not_zero = text_of(cat, "ar", "bookings/Bookings.pay.notZero");
    assert_eq!(violation_text(&a.doc, 0), ar_not_zero);
    assert_eq!(a.doc["data"]["issues"][0]["message"], json!(ar_not_zero));
    assert_eq!(a.language.as_deref(), Some("ar"));
    // An unnamed `require` has the key every unnamed one of the endpoint shares.
    let a = pay(s, "2000000.00", Some("ar"), vec![]).await;
    assert_eq!(violation_key(&a.doc, 0), "bookings/Bookings.pay.require");
    assert_eq!(violation_text(&a.doc, 0), text_of(cat, "ar", "bookings/Bookings.pay.require"));
    // The version guard: a fixed text, in the languages that have it.
    let guard = |language: &'static str| async move { s.send("POST", &format!("/bookings/{ID}/pay"), json!({ "amount": "5.00" }), Some(language), &[("if-match", "\"999\"")]).await };
    let a = guard("pt-br").await;
    assert_eq!(a.status, 412);
    assert_eq!(violation_key(&a.doc, 0), "veld/version");
    assert_eq!(violation_text(&a.doc, 0), text_of(cat, "pt-br", "veld/version"));
    assert_eq!(a.language.as_deref(), Some("pt-br"));
    let a = guard("ar").await;
    assert_eq!(violation_key(&a.doc, 0), "veld/version");
    assert_eq!(a.language, None, "ar has no text for it");
    // A move that is not legal.
    let original = booking();
    world.booking.lock().unwrap().status = Status::Paid;
    let a = pay(s, "5.00", Some("ar;q=0.2, pt-br"), vec![]).await;
    assert_eq!(a.status, 409);
    assert_eq!(violation_key(&a.doc, 0), "veld/transition");
    assert_eq!(violation_text(&a.doc, 0), text_of(cat, "pt-br", "veld/transition"));
    assert_eq!(a.language.as_deref(), Some("pt-br"));
    // The denial of a policy: the key of the `forbid` that was true, in the data and in the violation.
    *world.booking.lock().unwrap() = original.clone();
    world.user.lock().unwrap().suspended = true;
    world.events.lock().unwrap().clear();
    let a = pay(s, "5.00", Some("ar"), vec![]).await;
    assert_eq!(a.status, 403);
    let event = only_event(world);
    assert_eq!(event.violation.message_key.as_deref(), Some("bookings/Manage.forbid1"));
    assert_eq!(event.violation.message, "A suspended account cannot manage bookings");
    let ar_forbid = text_of(cat, "ar", "bookings/Manage.forbid1");
    assert_eq!(violation_key(&a.doc, 0), "bookings/Manage.forbid1");
    assert_eq!(violation_text(&a.doc, 0), ar_forbid);
    assert_eq!(a.doc["data"]["message"], json!(ar_forbid));
    assert_eq!(a.language.as_deref(), Some("ar"));
    let a = pay(s, "5.00", Some("pt-br"), vec![]).await;
    assert_eq!(violation_key(&a.doc, 0), "bookings/Manage.forbid1");
    assert_eq!(a.doc["data"]["message"], json!("A suspended account cannot manage bookings"), "the catalog lacks the forbid: the contract text");
    assert_eq!(a.language, None);
    // The third forbid, counting the one without a message.
    *world.user.lock().unwrap() = user();
    world.booking.lock().unwrap().status = Status::Cancelled;
    let a = pay(s, "5.00", Some("ar"), vec![]).await;
    assert_eq!(violation_key(&a.doc, 0), "bookings/Manage.forbid3");
    assert_eq!(a.doc["data"]["message"], json!("A cancelled booking cannot be managed"));
    assert_eq!(a.language, None);
    // A forbid without a message: the fixed text.
    *world.booking.lock().unwrap() = original.clone();
    world.user.lock().unwrap().banned = true;
    for (header, text, language) in [
        (Some("ar-EG"), text_of(cat, "ar", "veld/not-permitted"), Some("ar")),
        (Some("pt-br"), text_of(cat, "pt-br", "veld/not-permitted"), Some("pt-br")),
        (None, "not permitted".to_string(), None),
    ] {
        let a = pay(s, "5.00", header, vec![]).await;
        assert_eq!(a.status, 403);
        assert_eq!(violation_key(&a.doc, 0), "veld/not-permitted");
        assert_eq!(violation_text(&a.doc, 0), text);
        assert_eq!(a.doc["data"]["message"], json!(text));
        assert_eq!(a.language.as_deref(), language);
    }
    *world.user.lock().unwrap() = user();
    // An `ensure` is an output: the answer is a `500` with no text, and the hook hears the key.
    world.events.lock().unwrap().clear();
    *world.revision.lock().unwrap() = Some(-1);
    let a = pay(s, "5.00", Some("ar"), vec![]).await;
    assert_eq!(a.status, 500);
    assert_eq!(a.language, None);
    let event = only_event(world);
    assert_eq!(event.violation.message_key.as_deref(), Some("bookings/Bookings.pay.ensure"));
    assert_eq!(event.violation.message, "The revision never goes down");
    *world.revision.lock().unwrap() = None;
    // The target check of the move has the key of the transition.
    world.events.lock().unwrap().clear();
    *world.status.lock().unwrap() = Some(Status::Pending);
    pay(s, "5.00", Some("ar"), vec![]).await;
    assert_eq!(only_event(world).violation.message_key.as_deref(), Some("veld/transition"));
    *world.status.lock().unwrap() = None;
    // A request with no header: the answer carries none of it, as before.
    let a = pay(s, "0.00", None, vec![]).await;
    assert_eq!(a.language, None);
    assert_eq!(violation_key(&a.doc, 0), "bookings/Bookings.pay.notZero");
    assert_eq!(violation_text(&a.doc, 0), "The amount must be positive");
}

/// A transport that answers from a script.
#[derive(Clone, Default)]
struct Scripted(Arc<Mutex<VecDeque<(u16, String)>>>, Arc<Mutex<Option<String>>>);

impl Transport for Scripted {
    async fn send(&self, _req: HttpRequest) -> Result<HttpResponse, ClientError> {
        let (status, body) = self.0.lock().unwrap().pop_front().expect("a scripted reply");
        let headers = self.1.lock().unwrap().iter().map(|d| ("veld-rules".to_string(), d.clone())).collect();
        Ok(HttpResponse { status, headers, body: body.into_bytes() })
    }
}

async fn the_client(s: &Servers) {
    let transport = Scripted::default();
    let client = IntakeClient::new(transport.clone(), ClientOptions::new().base_url("http://intake.test")).unwrap();
    // A client rejects locally only after a response carried its rules digest (spec/rules.md 9.7):
    // one call first, answered as the server answers, with the digest the server sends.
    let served = s.send("POST", "/intake", intake_body(&[("start", json!("2026-06-10T00:00:00Z")), ("end", json!("2026-06-12T00:00:00Z"))]), None, &[]).await;
    *transport.1.lock().unwrap() = Some(served.rules.clone().expect("the server sends its rules digest"));
    transport.0.lock().unwrap().push_back((served.status, String::from_utf8(served.body.clone()).unwrap()));
    let first = ClientBooking {
        id: ID.into(),
        status: ClientStatus::Pending,
        revision: 1,
        start: "2026-06-10T00:00:00Z".into(),
        end: "2026-06-12T00:00:00Z".into(),
        total: "1.00".into(),
    };
    client.intake(ClientIntake { body: first }).await.unwrap();
    // The local check: the violation has the key of its rule and the contract's text.
    let bad = ClientBooking {
        id: ID.into(),
        status: ClientStatus::Pending,
        revision: 1,
        start: "2026-06-12T00:00:00Z".into(),
        end: "2026-06-10T00:00:00Z".into(),
        total: "1.00".into(),
    };
    let err = client.intake(ClientIntake { body: bad.clone() }).await.unwrap_err();
    let ClientError::Problem(p) = &err else { panic!("a problem: {err}") };
    assert_eq!(p.violations().len(), 1);
    assert_eq!(p.violations()[0].message_key.as_deref(), Some("bookings/Booking.endAfterStart"));
    assert_eq!(p.violations()[0].message, "A booking must end after it starts");
    // A response that carries `messageKey` keeps it.
    let sent = json!({
        "type": "veld:bookings/ValidationError", "title": "ValidationError", "status": 422, "operation": null,
        "data": { "issues": [] },
        "violations": [{ "rule": "veld:bookings/Booking.endAfterStart@x", "path": "$", "fields": [], "message": "texto", "messageKey": "bookings/Booking.endAfterStart" }]
    });
    transport.0.lock().unwrap().push_back((422, sent.to_string()));
    let lax = IntakeClient::new(transport, ClientOptions::new().base_url("http://intake.test").validate(false)).unwrap();
    if let Err(ClientError::Problem(p)) = lax.intake(ClientIntake { body: bad }).await {
        for v in p.violations() {
            assert_eq!(v.message_key.as_deref(), Some("bookings/Booking.endAfterStart"));
        }
    }
}

/// The key of a denial is the clause that denied, not the text it was found by: the two `forbid`s of
/// `Twin` say the same words and have two keys. A move that is not due has its fixed key.
async fn keys_of_clauses(s: &Servers, world: &World, ar: &BTreeMap<String, BTreeMap<String, String>>) {
    let close = |language: Option<&'static str>| async move { s.send("POST", &format!("/tickets/{ID}/close"), json!({}), language, &[]).await };
    world.user.lock().unwrap().suspended = true;
    let a = close(Some("ar")).await;
    assert_eq!(a.status, 403, "{:?}", a.doc);
    assert_eq!(violation_key(&a.doc, 0), "bookings/Twin.forbid1");
    assert_eq!(violation_text(&a.doc, 0), "Twin", "the first clause has no text in `ar`");
    assert_eq!(a.language, None);
    world.user.lock().unwrap().suspended = false;
    world.user.lock().unwrap().banned = true;
    world.events.lock().unwrap().clear();
    let a = close(Some("ar")).await;
    assert_eq!(a.status, 403, "{:?}", a.doc);
    assert_eq!(violation_key(&a.doc, 0), "bookings/Twin.forbid2", "the second clause, though it says the same words");
    assert_eq!(violation_text(&a.doc, 0), text_of(ar, "ar", "bookings/Twin.forbid2"));
    assert_eq!(a.language.as_deref(), Some("ar"));
    let event = only_event(world);
    assert_eq!(event.violation.message_key.as_deref(), Some("bookings/Twin.forbid2"), "the hook hears the key of the clause");
    world.user.lock().unwrap().banned = false;
    // A move that is not due yet: the fixed key, set where the refusal is made.
    world.ticket.lock().unwrap().opened_at = "2999-01-01T00:00:00Z".into();
    let a = close(Some("pt-br")).await;
    assert_eq!(a.status, 409, "{:?}", a.doc);
    assert_eq!(violation_key(&a.doc, 0), "veld/transition-not-due");
    // It is due: the move is made.
    world.ticket.lock().unwrap().opened_at = "2000-01-01T00:00:00Z".into();
    let a = close(None).await;
    assert_eq!(a.status, 201, "{:?}", a.doc);
}

/// A replayed idempotent answer is the one that was stored, in the language of the request that stored
/// it: the replay of a `422` stored for `ar` is the same bytes for `pt-br` and for no language, and
/// it keeps its `Content-Language`; it is not written again for the language of the replaying request.
async fn a_replay_is_the_answer_that_was_stored(s: &Servers, cat: &BTreeMap<String, BTreeMap<String, String>>) {
    let note = |language: Option<&'static str>, key: &'static str| async move {
        let mut headers = vec![("idempotency-key", key)];
        if let Some(l) = language {
            headers.push(("accept-language", l));
        }
        s.send_raw("POST", &format!("/notes/{ID}"), json!({ "amount": "0" }), &headers).await
    };
    let first = note(Some("ar"), "k1").await;
    assert_eq!(first.status, 422, "{:?}", first.doc);
    assert_eq!(violation_key(&first.doc, 0), "bookings/Notes.addNote.require");
    assert_eq!(violation_text(&first.doc, 0), text_of(cat, "ar", "bookings/Notes.addNote.require"));
    assert_eq!(first.language.as_deref(), Some("ar"));
    assert!(!first.replayed);
    for language in [Some("pt-br"), None, Some("fr")] {
        let again = note(language, "k1").await;
        assert!(again.replayed, "{language:?}: the answer is a replay");
        assert_eq!(again.body, first.body, "{language:?}: the bytes that were stored");
        assert_eq!(again.language.as_deref(), Some("ar"), "{language:?}: the language it was stored in");
    }
    // A key of its own, stored with no language and replayed for one: the contract's text stays.
    let first = note(None, "k2").await;
    assert_eq!(violation_text(&first.doc, 0), "The note must be positive");
    assert_eq!(first.language, None);
    let again = note(Some("pt-br"), "k2").await;
    assert!(again.replayed);
    assert_eq!(again.body, first.body, "not written again for pt-br");
    assert_eq!(again.language, None);
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cases: Value = serde_json::from_str(&std::fs::read_to_string(&args[1]).unwrap()).unwrap();
    let catalogs = catalogs_of(&serde_json::from_str(&std::fs::read_to_string(&args[2]).unwrap()).unwrap());
    tables(&cases, &catalogs);
    let world = Arc::new(World {
        user: Mutex::new(user()),
        booking: Mutex::new(booking()),
        revision: Mutex::new(None),
        status: Mutex::new(None),
        events: Mutex::new(Vec::new()),
        ticket: Mutex::new(ticket()),
        store: MemoryIdempotencyStore::new(),
    });
    let servers = Servers {
        bookings: BookingsHandler::create(Impl(world.clone()), Hooks(world.clone()), Impl(world.clone()), None).unwrap(),
        intake: IntakeHandler::create(Impl(world.clone()), Hooks(world.clone()), None).unwrap(),
        tickets: TicketsHandler::create(Impl(world.clone()), Hooks(world.clone()), Impl(world.clone()), None).unwrap(),
        notes: NotesHandler::create(Impl(world.clone()), Hooks(world.clone()), Impl(world.clone()), None).unwrap(),
    };
    invariants(&servers, &world, &catalogs).await;
    statements(&servers, &world, &catalogs).await;
    keys_of_clauses(&servers, &world, &catalogs).await;
    a_replay_is_the_answer_that_was_stored(&servers, &catalogs).await;
    the_client(&servers).await;
    println!("messages http ok");
}
