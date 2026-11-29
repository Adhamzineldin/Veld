//! Platform phase P4, part 1: no message repeats a value (`spec/rules.md` 19.3). A marker string goes
//! through every path of `tests/toolchain/contract/platform_p4/no_values.veld` that produces a
//! message, in the production handler of the server and in the client; every message, `detail`,
//! `title`, issue, violation, header and `on_error` text is collected and searched for it. The
//! program prints `no values ok`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use probe_client::probe::probe::{Payment as ClientPayment, Shape as ClientShape, Status as ClientStatus, Transfer as ClientTransfer};
use probe_client::probe::probe_client::{ByIdRequest as CById, ByNameRequest as CByName, ProbeClient, ShapesRequest as CShapes};
use probe_client::veld::Error as CError;
use probe_client::veld::client::{ClientOptions, HttpRequest, HttpResponse, Transport};
use probe_server::probe::probe::{Booking, Status, User};
use probe_server::probe::probe_server::{
    ByIdRequest, ByNameRequest, PayFacts, PayRequest, ProbeFactLoaders, ProbeHandler, ProbeHooks, ProbeService, ShapesRequest,
};
use probe_server::runtime_config::{ConfigError, ProbeServerRuntime};
use probe_server::veld::idempotency::MemoryIdempotencyStore;
use probe_server::veld::server::{Body, Handler, Request, RequestContext};
use probe_server::veld::Error;
use serde_json::{json, Value};

const MARKER: &str = "MARKER-3f9a71c2e5";
const ID: &str = "00000000-0000-4000-8000-000000000001";

/// Every text the runtime wrote, with where it came from.
#[derive(Default)]
struct Texts(Mutex<Vec<(String, String)>>);

impl Texts {
    fn note(&self, where_: &str, text: &str) {
        self.0.lock().unwrap().push((where_.to_string(), text.to_string()));
    }

    /// The messages of a JSON document: `message`, `detail`, `title` and `error` members, in `issues`,
    /// `violations` and `data`. A path may hold a map key, so paths are not messages.
    fn document(&self, where_: &str, doc: &Value) {
        match doc {
            Value::String(s) => self.note(where_, s),
            Value::Array(items) => items.iter().for_each(|i| self.document(where_, i)),
            Value::Object(map) => map.iter().for_each(|(k, v)| {
                if matches!(k.as_str(), "message" | "detail" | "title" | "error") {
                    self.document(where_, v);
                } else if matches!(k.as_str(), "issues" | "violations" | "data") {
                    self.document(where_, v);
                }
            }),
            _ => {}
        }
    }
}

struct World {
    texts: Texts,
    /// What the fact loader answers: the total of the booking.
    total: Mutex<String>,
    /// The rules digest the server sent (`Veld-Rules`).
    digest: Mutex<Option<String>>,
}

struct Impl(Arc<World>);

fn shape_of(body: probe_server::probe::probe::Shape) -> probe_server::probe::probe::Shape {
    body
}

impl ProbeService for Impl {
    async fn shapes(&self, r: ShapesRequest, _c: &RequestContext) -> Result<probe_server::probe::probe::Shape, Error> {
        Ok(shape_of(r.body))
    }

    async fn by_id(&self, _r: ByIdRequest, _c: &RequestContext) -> Result<probe_server::probe::probe::Shape, Error> {
        Err(Error::other("by_id is not implemented here"))
    }

    async fn by_name(&self, _r: ByNameRequest, _c: &RequestContext) -> Result<probe_server::probe::probe::Shape, Error> {
        Err(Error::other("by_name is not implemented here"))
    }

    async fn pay(
        &self,
        _r: PayRequest,
        facts: PayFacts,
        _v: Option<i64>,
        _t: probe_server::veld::rules::Transition<Status>,
        _c: &RequestContext,
    ) -> Result<Booking, Error> {
        Ok(Booking { status: Status::Paid, ..facts.booking })
    }
}

impl ProbeFactLoaders for Impl {
    async fn booking(&self, _key: String, _ctx: &RequestContext) -> Result<Option<Booking>, Error> {
        let total = self.0.total.lock().unwrap().clone();
        Ok(Some(Booking { id: ID.into(), status: Status::Pending, revision: 1, total }))
    }
}

struct Hooks(Arc<World>, MemoryIdempotencyStore);

impl ProbeHooks for Hooks {
    async fn auth_bearer<'a>(&'a self, token: &'a str, _ctx: &'a RequestContext) -> Option<User> {
        (token != "none").then(|| User { id: ID.into(), suspended: token == "suspended" })
    }

    fn on_error(&self, err: &Error, _ctx: &RequestContext) {
        self.0.texts.note("on_error", &err.to_string());
    }

    fn on_rule_violation(&self, event: &probe_server::veld::rules::RuleEvent) {
        self.0.texts.note("on_rule_violation", &event.violation.message);
        self.0.texts.note("on_rule_violation path", &event.violation.path);
    }

    type IdempotencyStore = MemoryIdempotencyStore;

    fn idempotency_store(&self) -> &MemoryIdempotencyStore {
        &self.1
    }

    fn idempotency_caller(&self, principal: &User, _ctx: &RequestContext) -> String {
        principal.id.clone()
    }
}

type Server = Handler<probe_server::probe::probe_server::ProbeDispatch<Impl, Hooks, Impl>>;

fn request(method: &str, path: &str, query: &str, headers: &[(&str, &str)], body: Option<String>) -> Request {
    let mut all: Vec<(String, String)> = headers.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect();
    let body = body.unwrap_or_default().into_bytes();
    if !body.is_empty() {
        all.push(("content-type".into(), "application/json".into()));
    }
    Request { method: method.into(), path: path.into(), query: query.into(), headers: all, body }
}

async fn send(world: &World, server: &Server, label: &str, req: Request) -> u16 {
    let Some(response) = server.handle(req).await else {
        world.texts.note(&format!("{label} (no route)"), "");
        return 404;
    };
    for (name, value) in &response.headers {
        if name == "veld-rules" {
            *world.digest.lock().unwrap() = Some(value.clone());
        }
        world.texts.note(&format!("{label}: header {name}"), value);
    }
    if let Body::Bytes(bytes) = &response.body {
        let text = String::from_utf8_lossy(bytes).into_owned();
        match serde_json::from_str::<Value>(&text) {
            Ok(doc) => world.texts.document(label, &doc),
            Err(_) => world.texts.note(label, &text),
        }
    }
    response.status
}

fn shape(over: &[(&str, Value)]) -> Value {
    let mut base = json!({
        "id": ID, "name": "abcd", "code": "ABC", "count": 4, "price": "1.00", "when": "2026-01-01T00:00:00Z",
        "status": "pending", "tags": ["a"], "extra": { "k": 1 }, "pay": { "kind": "card", "last4": "1234" },
        "email": "a@example.test", "blob": {}
    });
    for (k, v) in over {
        base[*k] = v.clone();
    }
    base
}

async fn the_server(world: &Arc<World>) {
    let server: Server = ProbeHandler::create(Impl(world.clone()), Hooks(world.clone(), MemoryIdempotencyStore::new()), Impl(world.clone()), None).unwrap();
    let auth = [("authorization", "Bearer me")];
    // Every field of a body with the marker as its value.
    for field in ["id", "name", "code", "count", "price", "when", "status", "tags", "extra", "pay", "email"] {
        let value = match field {
            "extra" => json!({ "k": MARKER }),
            "pay" => json!({ "kind": MARKER }),
            "tags" => json!([MARKER, 1]),
            _ => json!(MARKER),
        };
        send(world, &server, &format!("shape: {field}"), request("POST", "/probe/shapes", "", &auth, Some(shape(&[(field, value)]).to_string()))).await;
    }
    send(world, &server, "shape: a map key", request("POST", "/probe/shapes", "", &auth, Some(shape(&[("extra", json!({ MARKER: MARKER }))]).to_string()))).await;
    send(world, &server, "shape: not an object", request("POST", "/probe/shapes", "", &auth, Some(json!(MARKER).to_string()))).await;
    send(world, &server, "shape: not JSON", request("POST", "/probe/shapes", "", &auth, Some(format!("{{\"name\": \"{MARKER}")))).await;
    send(world, &server, "rule: violated", request("POST", "/probe/shapes", "", &auth, Some(shape(&[("count", json!(3)), ("name", json!(&MARKER[..8]))]).to_string()))).await;
    send(world, &server, "rule: cannot be evaluated", request("POST", "/probe/shapes", "", &auth, Some(shape(&[("count", json!(4))]).to_string()))).await;
    // Path, query and header.
    send(world, &server, "path, query and header", request("GET", &format!("/probe/by/{MARKER}"), "", &[("authorization", "Bearer me"), ("x-marker", MARKER)], None)).await;
    send(world, &server, "query", request("GET", &format!("/probe/by/{ID}"), &format!("size={MARKER}"), &[("authorization", "Bearer me"), ("x-marker", ID)], None)).await;
    send(world, &server, "an unknown name in the address", request("GET", &format!("/probe/name/{MARKER}"), "", &auth, None)).await;
    send(world, &server, "no route", request("GET", &format!("/nowhere/{MARKER}"), &format!("q={MARKER}"), &auth, None)).await;
    send(world, &server, "a refused caller", request("GET", &format!("/probe/name/{MARKER}"), "", &[("authorization", "Bearer none")], None)).await;
    send(world, &server, "a method that is not allowed", request("DELETE", &format!("/probe/name/{MARKER}"), "", &auth, None)).await;
    // `pay`: a body of the wrong type, a failing `require`, a bad key, a bad If-Match, a policy.
    let pay = |note: &str, amount: &str| json!({ "amount": amount, "note": note }).to_string();
    let path = format!("/probe/{ID}/pay");
    send(world, &server, "pay: a body of the wrong type", request("POST", &path, "", &auth, Some(pay(MARKER, MARKER)))).await;
    send(world, &server, "pay: a bad key", request("POST", &path, "", &[("authorization", "Bearer me"), ("idempotency-key", &format!("{MARKER}\u{1}"))], Some(pay(MARKER, "5.00")))).await;
    send(world, &server, "pay: a bad If-Match", request("POST", &path, "", &[("authorization", "Bearer me"), ("if-match", MARKER)], Some(pay(MARKER, "5.00")))).await;
    send(world, &server, "pay: a require that fails", request("POST", &path, "", &auth, Some(pay("ok-1", "0.00")))).await;
    send(world, &server, "pay: an unnamed require", request("POST", &path, "", &auth, Some(pay("ok-1", "5000.00")))).await;
    send(world, &server, "pay: a require with the marker", request("POST", &path, "", &auth, Some(pay(MARKER, "5.00")))).await;
    send(world, &server, "pay: a policy denial with a message", request("POST", &path, "", &[("authorization", "Bearer suspended")], Some(pay("ok-1", "5.00")))).await;
    // A fact whose total is not a decimal: the loader's own mistake.
    *world.total.lock().unwrap() = MARKER.to_string();
    send(world, &server, "pay: a fact that is not a decimal", request("POST", &path, "", &auth, Some(pay("ok-1", "5.00")))).await;
    *world.total.lock().unwrap() = "10.00".to_string();
    send(world, &server, "pay: a move", request("POST", &path, "", &auth, Some(pay("ok-1", "5.00")))).await;
    send(world, &server, "pay: a move again", request("POST", &path, "", &[("authorization", "Bearer me"), ("idempotency-key", MARKER)], Some(pay("ok-1", "5.00")))).await;
}

fn config_texts(texts: &Texts, label: &str, result: Result<ProbeServerRuntime, ConfigError>) {
    if let Err(e) = result {
        texts.note(label, &e.to_string());
        for p in e.problems() {
            texts.note(label, &p.message);
        }
    }
}

/// The runtime config: a value that is the marker where a mode, an object or a number is wanted. Its
/// messages take the path of the setting, never the value.
fn the_runtime_config(texts: &Texts) {
    config_texts(texts, "config: a mode", ProbeServerRuntime::from_value(&json!({ "rules": { "output": MARKER } })));
    config_texts(texts, "config: a table", ProbeServerRuntime::from_value(&json!({ "rules": MARKER })));
    config_texts(texts, "config: a root", ProbeServerRuntime::from_value(&json!(MARKER)));
    config_texts(texts, "config: a number", ProbeServerRuntime::from_value(&json!({ "rules": { "output": 7 } })));
    let mut map = std::collections::BTreeMap::new();
    map.insert("rules.output".to_string(), MARKER.to_string());
    config_texts(texts, "config: a flat map", ProbeServerRuntime::from_map(&map));
    config_texts(
        texts,
        "config: the environment",
        ProbeServerRuntime::from_env_with(&[("rules.output", "OUTPUT")], &|_| Some(MARKER.to_string())),
    );
}

/// A transport that answers from a script.
#[derive(Clone, Default)]
struct Scripted(Arc<Mutex<VecDeque<Result<(u16, String), CError>>>>, Arc<Mutex<Option<String>>>);

impl Transport for Scripted {
    async fn send(&self, _req: HttpRequest) -> Result<HttpResponse, CError> {
        match self.0.lock().unwrap().pop_front().expect("a scripted reply") {
            Ok((status, body)) => {
                let headers = self.1.lock().unwrap().iter().map(|d| ("veld-rules".to_string(), d.clone())).collect();
                Ok(HttpResponse { status, headers, body: body.into_bytes() })
            }
            Err(e) => Err(e),
        }
    }
}

fn error_texts(texts: &Texts, label: &str, err: &CError) {
    texts.note(label, &err.to_string());
    match err {
        CError::Problem(p) => texts.note(label, &p.to_text()),
        CError::Invalid(issues) => issues.iter().for_each(|i| {
            texts.note(label, &i.message);
        }),
        CError::Transport(m) | CError::Other(m) => texts.note(label, m),
        CError::Http { .. } => {}
    }
}

fn client_shape(over: impl FnOnce(&mut ClientShape)) -> ClientShape {
    let mut s = ClientShape {
        id: ID.into(),
        name: "abcd".into(),
        code: "ABC".into(),
        count: 4,
        price: "1.00".into(),
        when: "2026-01-01T00:00:00Z".into(),
        status: ClientStatus::Pending,
        tags: vec!["a".into()],
        extra: Default::default(),
        pay: ClientPayment::Transfer(ClientTransfer { iban: "x".into() }),
        email: "a@example.test".into(),
        blob: json!({}),
    };
    over(&mut s);
    s
}

async fn the_client(world: &World) {
    let texts = &world.texts;
    let transport = Scripted::default();
    let client = ProbeClient::new(transport.clone(), ClientOptions::new().base_url("http://probe.test")).unwrap();
    let unchecked = ProbeClient::new(transport.clone(), ClientOptions::new().base_url("http://probe.test").validate(false)).unwrap();
    // A client rejects locally only after a response carried its rules digest (spec/rules.md 9.7):
    // one call first, answered with the digest the server sent.
    *transport.1.lock().unwrap() = Some(world.digest.lock().unwrap().clone().expect("the server sent its rules digest"));
    transport.0.lock().unwrap().push_back(Ok((200, "{}".to_string())));
    let _ = client.by_id(CById { id: ID.into(), size: 1, trace: ID.into() }).await;
    *transport.1.lock().unwrap() = None;
    // The local check of a request.
    let bad = client_shape(|s| {
        s.id = MARKER.into();
        s.name = MARKER.into();
        s.code = MARKER.into();
        s.price = MARKER.into();
        s.when = MARKER.into();
        s.email = MARKER.into();
        s.extra.insert(MARKER.into(), 1);
    });
    if let Err(e) = client.shapes(CShapes { body: bad.clone() }).await {
        error_texts(texts, "client: the local check of a body", &e);
    }
    let odd = client_shape(|s| s.count = 3);
    if let Err(e) = client.shapes(CShapes { body: odd }).await {
        error_texts(texts, "client: a violated rule", &e);
    }
    if let Err(e) = client.by_id(CById { id: MARKER.into(), size: 1, trace: ID.into() }).await {
        error_texts(texts, "client: a path parameter", &e);
    }
    // What the server answers.
    let script: Vec<Result<(u16, String), CError>> = vec![
        Ok((200, format!("{{\"x\": \"{MARKER}"))),
        Ok((200, json!({ "id": MARKER, "count": MARKER }).to_string())),
        Ok((200, String::new())),
        Ok((418, json!({ "detail": MARKER }).to_string())),
        Ok((422, json!({ "type": "about:blank", "title": "ValidationError", "status": 422, "data": { "issues": [] }, "violations": [] }).to_string())),
        Err(CError::Transport("the connection broke".into())),
    ];
    for reply in script {
        transport.0.lock().unwrap().push_back(reply);
        match unchecked.by_name(CByName { name: MARKER.into() }).await {
            Err(e) => error_texts(texts, "client: an answer", &e),
            Ok(_) => texts.note("client: an answer", "ok"),
        }
    }
    // The real transport against a port that is closed: the address has the marker in its path.
    let real = ProbeClient::new(
        probe_client::veld::transport_reqwest::ReqwestTransport::new(),
        ClientOptions::new().base_url("http://127.0.0.1:1"),
    )
    .unwrap();
    match real.by_name(CByName { name: MARKER.into() }).await {
        Err(e) => error_texts(texts, "client: a connection that fails", &e),
        Ok(_) => panic!("nothing listens on port 1"),
    }
}

#[tokio::main]
async fn main() {
    let world = Arc::new(World { texts: Texts::default(), total: Mutex::new("10.00".into()), digest: Mutex::new(None) });
    the_server(&world).await;
    the_runtime_config(&world.texts);
    the_client(&world).await;
    let texts = world.texts.0.lock().unwrap();
    assert!(texts.len() > 60, "texts were collected ({})", texts.len());
    for (where_, text) in texts.iter() {
        assert!(!text.contains(MARKER), "{where_} repeats the value: {text}");
    }
    println!("no values ok: {}", texts.len());
}
