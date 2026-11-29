//! The test handler of a server with sagas does not serve a saga endpoint
//! (`spec/platform.md` 18.1 item 13): it is not in its routes, so a request for one is no route
//! (`handle` and `invoke` answer `None`, which the axum adapter makes a `404`). Before, it reached a
//! `call` with no arm for it and was answered `500 Internal`.
//!
//! Needs the server generated with `testing = true`.

use std::future::Future;

use checkout_server::checkout::checkout_server::{CheckoutHooks, CheckoutService, ENDPOINTS};
use checkout_server::checkout::checkout_test_server::CheckoutTestHandler;
use checkout_server::runtime_config::{CheckoutServerClients, CheckoutServerRuntime, clients_with};
use checkout_server::veld::Error;
use checkout_server::veld::client::{ClientOptions, HttpRequest, HttpResponse, Transport};
use checkout_server::veld::sagas::MemorySagaStore;
use checkout_server::veld::server::Request;
use serde_json::json;

/// A transport that has no network: the test handler never calls a step.
#[derive(Clone)]
struct Dead;

impl Transport for Dead {
    fn send(&self, _req: HttpRequest) -> impl Future<Output = Result<HttpResponse, Error>> + Send {
        std::future::ready(Err(Error::Transport("no network".into())))
    }
}

struct Svc;

impl CheckoutService for Svc {}

struct Hooks {
    store: MemorySagaStore,
    clients: CheckoutServerClients<Dead>,
}

impl CheckoutHooks for Hooks {
    type SagaStore = MemorySagaStore;
    type SagaTransport = Dead;

    fn saga_store(&self) -> &MemorySagaStore {
        &self.store
    }

    fn saga_clients(&self) -> &CheckoutServerClients<Dead> {
        &self.clients
    }
}

fn request(path: &str) -> Request {
    Request {
        method: "POST".into(),
        path: path.to_string(),
        query: String::new(),
        headers: vec![
            ("idempotency-key".into(), "k-1".into()),
            ("content-type".into(), "application/json".into()),
        ],
        body: json!({ "roomId": "r-1", "amount": 100 }).to_string().into_bytes(),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let runtime =
        CheckoutServerRuntime::from_value(&json!({ "services": { "checkout": { "url": "http://checkout.test" } } })).unwrap();
    let clients = clients_with(&runtime, ClientOptions::new(), || Dead).unwrap();
    let hooks = Hooks { store: MemorySagaStore::new(), clients };
    let handler = CheckoutTestHandler::create(Svc, hooks);
    // Every endpoint of this service is a saga: none is served, whichever way it is reached.
    for ep in ENDPOINTS.iter() {
        let answered = handler.handle(request(ep.path)).await;
        assert!(answered.is_none(), "{}: the test handler served a saga endpoint: {answered:?}", ep.name);
        let invoked = handler.invoke(ep.name, request(ep.path)).await;
        assert!(invoked.is_none(), "{}: `invoke` served a saga endpoint: {invoked:?}", ep.name);
    }
    println!("sagas test handler ok");
}
