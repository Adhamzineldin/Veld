//! The capture of `on_rule_violation` (`spec/rules.md` section 17.3) over the production handler of
//! `tests/toolchain/contract/platform_p4/capture.veld`, generated with `capture-violations = true`: an
//! input violation with the principal and `@pii` values at two depths, a failing `require` with
//! two facts, an optional fact that is found, one that is not asked for and one the loader does not
//! find, secrets in the body, the fact and the principal, an output violation (`ensure`), an
//! endpoint without auth, the clock to the millisecond, the option turned off and a hook of the
//! application that turns it off. Every event that carries a capture is written, as the JSON of
//! `RuleEvent::to_json`, to the file named by the first argument (`captures.json` by default) for
//! the Rust test, which gives each to `veld_testing::from_violation`. Prints `capture http ok`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use bookings_server::bookings::bookings::{Booking, Card, Guest, NewStay, User};
use bookings_server::bookings::bookings_server::{
    BookingsDispatch, BookingsFactLoaders, BookingsHandler, BookingsHooks, BookingsService, CreateRequest, OpenStayRequest, PayFacts,
    PayRequest, TotalFacts, TotalRequest,
};
use bookings_server::veld::rules::{Outcome, Position, RuleEvent};
use bookings_server::veld::server::{Body, Handler, Request, RequestContext};
use bookings_server::veld::Error;
use serde_json::{json, Value};

const ID: &str = "00000000-0000-4000-8000-000000000001";
const COUPON: &str = "00000000-0000-4000-8000-0000000000cc";
const USER_ID: &str = "00000000-0000-4000-8000-0000000000aa";
/// 2026-06-01T00:00:00Z.
const NOW_MS: u64 = 1_780_272_000_000;
const NOW: &str = "2026-06-01T00:00:00Z";
const OLD_KEYS: [&str; 6] = ["elapsedMicros", "operation", "outcome", "position", "rule", "violation"];

fn booking(total: &str) -> Booking {
    Booking {
        id: ID.into(),
        guest: Guest { name: "Ada".into(), phone: Some("+20100000000".into()) },
        total: total.into(),
        card: Some(Card { number: "4111".into(), holder: "Ada".into() }),
    }
}

struct World {
    /// What the loader of `discount` answers.
    discount: Mutex<Option<Booking>>,
    /// The total the handler of `total` answers with.
    over_total: Mutex<String>,
    /// The reading of the clock in milliseconds.
    now_ms: Mutex<u64>,
    /// What the hook `capture_violations` answers.
    capture: Mutex<bool>,
    events: Mutex<Vec<RuleEvent>>,
}

struct Impl(Arc<World>);

impl BookingsService for Impl {
    async fn create(&self, r: CreateRequest, _c: &RequestContext) -> Result<NewStay, Error> {
        Ok(r.body)
    }

    async fn pay(&self, _r: PayRequest, _f: PayFacts, _c: &RequestContext) -> Result<Booking, Error> {
        Ok(booking("10.00"))
    }

    async fn total(&self, _r: TotalRequest, _f: TotalFacts, _c: &RequestContext) -> Result<Booking, Error> {
        Ok(booking(&self.0.over_total.lock().unwrap()))
    }

    async fn open_stay(&self, r: OpenStayRequest, _c: &RequestContext) -> Result<NewStay, Error> {
        Ok(r.body)
    }
}

impl BookingsFactLoaders for Impl {
    async fn booking(&self, _key: String, _ctx: &RequestContext) -> Result<Option<Booking>, Error> {
        Ok(Some(booking("10.00")))
    }

    async fn discount(&self, _key: String, _ctx: &RequestContext) -> Result<Option<Booking>, Error> {
        Ok(self.0.discount.lock().unwrap().clone())
    }
}

struct Hooks(Arc<World>);

impl BookingsHooks for Hooks {
    async fn auth_bearer<'a>(&'a self, token: &'a str, _ctx: &'a RequestContext) -> Option<User> {
        (token == "me").then(|| User { id: USER_ID.into(), email: "me@example.test".into(), password: "hunter2".into(), roles: Vec::new() })
    }

    fn on_rule_violation(&self, event: &RuleEvent) {
        self.0.events.lock().unwrap().push(event.clone());
    }

    fn capture_violations(&self) -> bool {
        *self.0.capture.lock().unwrap()
    }

    fn clock(&self, _ctx: &RequestContext) -> std::time::SystemTime {
        UNIX_EPOCH + Duration::from_millis(*self.0.now_ms.lock().unwrap())
    }
}

type Server = Handler<BookingsDispatch<Impl, Hooks, Impl>>;

fn serve(world: &Arc<World>) -> Server {
    BookingsHandler::create(Impl(world.clone()), Hooks(world.clone()), Impl(world.clone()), None).unwrap()
}

fn request(method: &str, path: &str, query: &str, auth: bool, body: Option<Value>) -> Request {
    let mut headers = Vec::new();
    if auth {
        headers.push(("authorization".to_string(), "Bearer me".to_string()));
    }
    let body = body.map(|b| b.to_string().into_bytes()).unwrap_or_default();
    if !body.is_empty() {
        headers.push(("content-type".into(), "application/json".into()));
    }
    Request { method: method.into(), path: path.into(), query: query.into(), headers, body }
}

async fn send(server: &Server, req: Request) -> u16 {
    let response = server.handle(req).await.expect("a route");
    if let Body::Bytes(bytes) = &response.body {
        let _ = bytes;
    }
    response.status
}

fn only(world: &World) -> RuleEvent {
    let mut events = world.events.lock().unwrap();
    assert_eq!(events.len(), 1, "one event, got {}", events.len());
    events.remove(0)
}

fn stay() -> Value {
    json!({
        "guests": 2,
        "start": "2026-06-12T00:00:00Z",
        "end": "2026-06-10T00:00:00Z",
        "guest": { "name": "Ada", "phone": "+20100000000" },
        "companions": [{ "name": "Bo" }, { "name": "Cy", "phone": "+20100000001" }]
    })
}

fn payment(number: &str) -> Value {
    json!({ "amount": "99.00", "card": { "number": number, "holder": "Ada" } })
}

/// What `from_violation` reads: the event, by the case it is for.
fn keep(written: &mut Vec<Value>, name: &str, kind: &str, event: &RuleEvent) {
    written.push(json!({ "name": name, "kind": kind, "event": event.to_json() }));
}

fn capture_json(event: &RuleEvent) -> Value {
    event.capture.as_ref().expect("the event has a capture").to_json()
}

#[tokio::main]
async fn main() {
    let world = Arc::new(World {
        discount: Mutex::new(Some(booking("10.00"))),
        over_total: Mutex::new("-1.00".into()),
        now_ms: Mutex::new(NOW_MS),
        capture: Mutex::new(true),
        events: Mutex::new(Vec::new()),
    });
    let server = serve(&world);
    let mut written: Vec<Value> = Vec::new();

    // An input violation: the body with `@pii` values at two depths, and the principal.
    assert_eq!(send(&server, request("POST", "/bookings", "", true, Some(stay()))).await, 422);
    let event = only(&world);
    assert_eq!((event.position, event.outcome), (Position::Input, Outcome::Rejected));
    assert_eq!(event.violation.message, "The stay must end after it starts");
    assert_eq!(
        capture_json(&event),
        json!({
            "service": "Bookings",
            "endpoint": "create",
            "operation": event.operation,
            "params": { "body": {
                "guests": 2,
                "start": "2026-06-12T00:00:00Z",
                "end": "2026-06-10T00:00:00Z",
                "guest": { "name": "Ada" },
                "companions": [{ "name": "Bo" }, { "name": "Cy" }]
            } },
            "facts": {},
            "principal": { "id": USER_ID, "roles": [] },
            "now": NOW,
            "redacted": ["params.body.companions[1].phone", "params.body.guest.phone", "principal.email", "principal.password"]
        })
    );
    assert!(event.operation.starts_with("veld:bookings/Bookings.create@"));
    keep(&mut written, "an input violation with the principal and pii at two depths", "input", &event);

    // A `require` that fails with a fact, an optional fact that is found, the principal and secrets
    // in the body, the fact and the principal.
    let pay = format!("/bookings/{ID}/pay");
    assert_eq!(send(&server, request("POST", &pay, &format!("coupon={COUPON}"), true, Some(payment("4242")))).await, 422);
    let event = only(&world);
    assert_eq!(event.violation.message, "The amount is more than the booking costs");
    let cleaned = json!({ "id": ID, "guest": { "name": "Ada" }, "total": "10.00", "card": { "holder": "Ada" } });
    assert_eq!(
        capture_json(&event),
        json!({
            "service": "Bookings",
            "endpoint": "pay",
            "operation": event.operation,
            "params": { "id": ID, "body": { "amount": "99.00", "card": { "holder": "Ada" } }, "coupon": COUPON },
            "facts": { "booking": cleaned, "discount": cleaned },
            "principal": { "id": USER_ID, "roles": [] },
            "now": NOW,
            "redacted": [
                "facts.booking.card.number",
                "facts.booking.guest.phone",
                "facts.discount.card.number",
                "facts.discount.guest.phone",
                "params.body.card.number",
                "principal.email",
                "principal.password"
            ]
        })
    );
    keep(&mut written, "a require with facts, an optional fact and secrets", "input", &event);

    // The optional fact is not asked for (no coupon): `null`, and the parameter is absent.
    assert_eq!(send(&server, request("POST", &pay, "", true, Some(payment("4242")))).await, 422);
    let event = only(&world);
    let capture = capture_json(&event);
    assert_eq!(capture["facts"]["discount"], Value::Null, "an optional fact that was not asked for is null");
    assert!(capture["params"].get("coupon").is_none(), "a parameter that was not sent is absent");
    keep(&mut written, "an optional fact that is not loaded", "input", &event);

    // The optional fact is asked for and the loader does not find it: `null`.
    *world.discount.lock().unwrap() = None;
    send(&server, request("POST", &pay, &format!("coupon={COUPON}"), true, Some(payment("4242")))).await;
    let event = only(&world);
    let capture = capture_json(&event);
    assert_eq!(capture["facts"]["discount"], Value::Null, "an optional fact the loader did not find is null");
    assert_eq!(capture["params"]["coupon"], json!(COUPON));
    assert!(capture["facts"].get("booking").is_some_and(|b| !b.is_null()));
    keep(&mut written, "an optional fact the loader did not find", "input", &event);
    *world.discount.lock().unwrap() = Some(booking("10.00"));

    // An output violation (`ensure`): the capture holds what the request had.
    assert_eq!(send(&server, request("GET", &format!("/bookings/{ID}/total"), "", true, None)).await, 500);
    let event = only(&world);
    assert_eq!(event.position, Position::Output);
    assert_eq!(event.violation.message, "The total is never negative");
    let capture = capture_json(&event);
    assert_eq!(capture["params"], json!({ "id": ID }));
    assert_eq!(capture["facts"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["booking"]);
    assert_eq!(
        capture["redacted"],
        json!(["facts.booking.card.number", "facts.booking.guest.phone", "principal.email", "principal.password"])
    );
    keep(&mut written, "an output violation", "output", &event);

    // No auth, no principal, no fact: `principal` is null.
    assert_eq!(send(&server, request("POST", "/bookings/open", "", false, Some(stay()))).await, 422);
    let event = only(&world);
    let capture = capture_json(&event);
    assert_eq!(capture["principal"], Value::Null);
    assert_eq!(capture["facts"], json!({}));
    assert_eq!(capture["redacted"], json!(["params.body.companions[1].phone", "params.body.guest.phone"]));
    assert_eq!(capture["now"], json!(NOW));
    keep(&mut written, "no auth and no principal", "input", &event);

    // The clock is the one reading of the request, to the millisecond.
    *world.now_ms.lock().unwrap() = NOW_MS + 10 * 3_600_000 + 20 * 60_000 + 30_045;
    send(&server, request("POST", "/bookings", "", true, Some(stay()))).await;
    assert_eq!(capture_json(&only(&world))["now"], json!("2026-06-01T10:20:30.045Z"));

    // The hook turns the capture off: the event is what it was before, with the same members.
    *world.capture.lock().unwrap() = false;
    assert_eq!(send(&server, request("POST", "/bookings", "", true, Some(stay()))).await, 422);
    let event = only(&world);
    assert!(event.capture.is_none());
    let json = event.to_json();
    let mut keys: Vec<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, OLD_KEYS);

    let path = std::env::args().nth(1).unwrap_or_else(|| "captures.json".to_string());
    std::fs::write(&path, serde_json::to_string(&written).unwrap()).unwrap();
    println!("capture http ok");
}
