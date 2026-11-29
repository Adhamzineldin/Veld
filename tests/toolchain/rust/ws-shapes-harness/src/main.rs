//! A WebSocket endpoint whose messages hold a `@visible` field and a tenant-scoped value
//! (`spec/platform.md` section 9.2, `spec/targets/rust.md` section 18), generated from
//! `tests/toolchain/contract/rust_align/ws_shapes.veld` with one catalog `ar`, over real sockets: each
//! message the server sends is shown to the caller and tenant-checked as a response is, and a
//! violation of a message the client sent has its `messageKey`, untranslated.
//!
//! Prints `ws shapes ok`.

use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use room_server::room::room::User;
use room_server::room::room_server::{RoomHandler, RoomHooks, RoomService, TalkRequest};
use room_server::veld::rules::{Outcome, Position, RuleEvent};
use room_server::veld::server::{RequestContext, WsSession};
use room_server::veld::Error;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

const MINE: &str = "00000000-0000-4000-8000-0000000000a1";
const OTHER: &str = "00000000-0000-4000-8000-0000000000b2";

struct Impl;

impl RoomService for Impl {
    async fn talk(&self, _request: TalkRequest, _ctx: &RequestContext, mut ws: WsSession<room_server::room::room::Note, room_server::room::room::Note>) -> Result<(), Error> {
        while let Some(message) = ws.recv().await {
            let message = message?;
            ws.send(message)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct World {
    events: Mutex<Vec<RuleEvent>>,
}

struct Hooks(Arc<World>);

impl RoomHooks for Hooks {
    async fn auth_bearer<'a>(&'a self, token: &'a str, _ctx: &'a RequestContext) -> Option<User> {
        let roles = match token {
            "plain" => vec![],
            "admin" => vec!["admin".to_string()],
            _ => return None,
        };
        Some(User { id: MINE.into(), roles, tenant_id: Some(MINE.into()) })
    }

    fn on_rule_violation(&self, event: &RuleEvent) {
        self.0.events.lock().unwrap().push(event.clone());
    }
}

async fn serve() -> (String, Arc<World>) {
    let world = Arc::new(World::default());
    let handler = RoomHandler::create(Impl, Hooks(world.clone()), None).unwrap();
    let router = room_server::adapters::axum::router(handler);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("ws://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (base, world)
}

struct Raw {
    socket: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
}

impl Raw {
    /// A socket for the caller `token`, which asks for Arabic.
    async fn open(base: &str, token: &str) -> Raw {
        let mut request = format!("{base}/room/talk?access_token={token}").into_client_request().unwrap();
        request.headers_mut().insert("accept-language", "ar".parse().unwrap());
        let (socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
        Raw { socket }
    }

    async fn say(&mut self, message: &Value) {
        self.socket.send(Message::Text(message.to_string().into())).await.unwrap();
    }

    async fn frame(&mut self) -> Value {
        loop {
            match self.socket.next().await {
                Some(Ok(Message::Text(t))) => return serde_json::from_str(&t).unwrap(),
                Some(Ok(_)) => {}
                other => panic!("expected a text frame, got {other:?}"),
            }
        }
    }

    async fn close_code(&mut self) -> u16 {
        loop {
            match self.socket.next().await {
                Some(Ok(Message::Close(frame))) => return frame.map_or(1005, |f| u16::from(f.code)),
                Some(Ok(_)) => {}
                other => panic!("expected a close frame, got {other:?}"),
            }
        }
    }
}

#[tokio::main]
async fn main() {
    let (base, world) = serve().await;
    let note = |tenant: &str| json!({ "text": "hi", "tenantId": tenant, "secret": "s3" });

    // A message the server sends is shown to the caller: the secret is for an admin only.
    let mut plain = Raw::open(&base, "plain").await;
    plain.say(&note(MINE)).await;
    assert_eq!(plain.frame().await, json!({ "data": { "text": "hi", "tenantId": MINE } }), "a plain caller does not see the secret");
    let mut admin = Raw::open(&base, "admin").await;
    admin.say(&note(MINE)).await;
    assert_eq!(admin.frame().await, json!({ "data": { "text": "hi", "tenantId": MINE, "secret": "s3" } }), "an admin does");

    // A message that holds a value of another tenant is not sent: the conversation ends with `Internal`.
    world.events.lock().unwrap().clear();
    plain.say(&note(OTHER)).await;
    let frame = plain.frame().await;
    assert_eq!(frame["error"]["title"], "Internal", "{frame}");
    assert_eq!(plain.close_code().await, 1011);
    let events = world.events.lock().unwrap().clone();
    assert_eq!(events.len(), 1, "one event for the value of the other tenant: {events:?}");
    assert!(matches!(events[0].position, Position::Output) && matches!(events[0].outcome, Outcome::Rejected));

    // A violation of a message the client sent has its `messageKey`, and the text is the contract's:
    // no language is read for a socket, though the upgrade asked for Arabic.
    let mut caller = Raw::open(&base, "plain").await;
    caller.say(&json!({ "text": "toolong", "tenantId": MINE })).await;
    let frame = caller.frame().await;
    let violation = &frame["error"]["violations"][0];
    assert_eq!(violation["messageKey"], "room/Note.shortText", "{frame}");
    assert_eq!(violation["message"], "too long", "{frame}");
    assert_eq!(caller.close_code().await, 1008);
    println!("ws shapes ok");
}
