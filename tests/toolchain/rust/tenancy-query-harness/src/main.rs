//! A `@tenant` member of a query object (`spec/platform.md` sections 3 and 9.1) over the production
//! handler, generated from `tests/toolchain/contract/platform_p1/tenancy_query.veld`: a query that
//! lacks the member is not a `422` and the handler sees a placeholder, never a value the caller
//! wrote; one that carries it is kept as received and validated like any member (a value that is not
//! a uuid is a `422`); the application sets the tenant from the caller; a value of another tenant in
//! the answer is never sent (`500`, one event). The program prints `tenancy query ok`.

use std::sync::{Arc, Mutex};

use bookings_server::bookings::bookings::{Filter, Room, User};
use bookings_server::bookings::finder_server::{FinderDispatch, FinderHandler, FinderHooks, FinderService, ListRequest};
use bookings_server::veld::rules::{Outcome, Position, RuleEvent};
use bookings_server::veld::server::{Handler, Request, RequestContext};
use bookings_server::veld::Error;
use serde_json::Value;

const T1: &str = "00000000-0000-4000-8000-0000000000a1";
const T2: &str = "00000000-0000-4000-8000-0000000000b2";
const ID: &str = "00000000-0000-4000-8000-000000000001";
const NIL: &str = "00000000-0000-0000-0000-000000000000";

#[derive(Default)]
struct World {
    /// The query the handler saw last, and how often it ran.
    seen: Mutex<Option<Filter>>,
    ran: Mutex<usize>,
    events: Mutex<Vec<RuleEvent>>,
}

struct Impl(Arc<World>);

impl FinderService for Impl {
    /// One room: in the tenant the query carried, else in the caller's.
    async fn list(&self, request: ListRequest, ctx: &RequestContext) -> Result<Vec<Room>, Error> {
        *self.0.ran.lock().unwrap() += 1;
        let given = request.query.tenant_id.clone();
        let tenant = if given == NIL {
            ctx.principal::<User>().and_then(|u| u.tenant_id.clone()).unwrap_or_default()
        } else {
            given
        };
        let title = request.query.title.clone().unwrap_or_else(|| "none".into());
        *self.0.seen.lock().unwrap() = Some(request.query);
        Ok(vec![Room { id: ID.into(), tenant_id: tenant, title }])
    }
}

struct Hooks(Arc<World>);

impl FinderHooks for Hooks {
    async fn auth_bearer<'a>(&'a self, token: &'a str, _ctx: &'a RequestContext) -> Option<User> {
        (token == "t1").then(|| User { id: ID.into(), tenant_id: Some(T1.into()) })
    }

    fn on_rule_violation(&self, event: &RuleEvent) {
        self.0.events.lock().unwrap().push(event.clone());
    }
}

type Server = Handler<FinderDispatch<Impl, Hooks>>;

fn get(server: &Server, query: &str) -> (u16, Value) {
    let headers = vec![("authorization".to_string(), "Bearer t1".to_string())];
    let request = Request { method: "GET".into(), path: "/finder".into(), query: query.into(), headers, body: Vec::new() };
    let response = bookings_server::veld::block_on(server.handle(request)).expect("a route");
    let doc = match &response.body {
        bookings_server::veld::server::Body::Bytes(bytes) => serde_json::from_slice(bytes).unwrap_or(Value::Null),
        _ => Value::Null,
    };
    (response.status, doc)
}

fn seen(world: &World) -> Filter {
    world.seen.lock().unwrap().clone().expect("the handler ran")
}

fn main() {
    let world = Arc::new(World::default());
    let server: Server = FinderHandler::create(Impl(world.clone()), Hooks(world.clone()), None).unwrap();

    // A query without the member: not a 422, and the handler sees a placeholder, not a tenant.
    let (status, doc) = get(&server, "title=a");
    assert_eq!(status, 200, "{doc}");
    let filter = seen(&world);
    assert_eq!(filter.tenant_id, NIL, "the placeholder of a member the query lacks (rust.md 18.3)");
    assert_eq!(filter.title.as_deref(), Some("a"));
    assert_eq!(doc[0]["tenantId"], T1, "the application sets the tenant from the caller");

    // A query that carries the caller's own tenant: kept as received, answered.
    let (status, doc) = get(&server, &format!("tenantId={T1}&title=b"));
    assert_eq!(status, 200, "{doc}");
    assert_eq!(seen(&world).tenant_id, T1, "a member the query carries is kept as received");

    // A query that carries another tenant: kept as received (no rule reads it), and what is answered
    // in that tenant is never sent.
    world.events.lock().unwrap().clear();
    let (status, doc) = get(&server, &format!("tenantId={T2}&title=c"));
    assert_eq!(seen(&world).tenant_id, T2, "the other tenant reaches the handler as received");
    assert_eq!(status, 500, "{doc}");
    assert!(!doc.to_string().contains(T2), "nothing of the other tenant in the body: {doc}");
    let events = world.events.lock().unwrap();
    assert_eq!(events.len(), 1, "one violation event");
    assert_eq!((events[0].position, events[0].outcome), (Position::Output, Outcome::Rejected));
    drop(events);

    // The rule of `Filter` reads the tenant and is false for any value: it is skipped for a request
    // (9.1), so the two queries above that carry the member were answered, not a 422.

    // Validated like any member: a value that is not a uuid is a 422 and the handler is not called.
    let before = *world.ran.lock().unwrap();
    let (status, doc) = get(&server, "tenantId=nope");
    assert_eq!(status, 422, "{doc}");
    assert_eq!(*world.ran.lock().unwrap(), before, "the handler is not called");

    println!("tenancy query ok");
}
