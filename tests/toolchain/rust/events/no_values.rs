//! Platform phase P4, part 1 (events): the publisher's refusals and the consumer's rejections of
//! `tests/toolchain/contract/platform_p4/no_values_events.veld` never repeat a value. A marker goes
//! through a value of the wrong shape, a violated invariant, a malformed envelope and a message whose
//! content type is another; every text is searched for it. Prints `events no values ok`.
use std::future::Future;
use std::sync::{Arc, Mutex};

use events_server::notes::notes::Noted;
use events_server::notes::reader_events::{ReaderEventHandlers, subscribe_reader_events};
use events_server::notes::writer_events::create_writer_publisher;
use events_server::veld::events::{ChannelOptions, ConsumerOptions, EventMeta, MemoryTransport, PublisherOptions, Transport};
use events_server::veld::{Error, block_on};

const MARKER: &str = "MARKER-3f9a71c2e5";
const ID: &str = "00000000-0000-4000-8000-000000000001";

struct Reader;

impl ReaderEventHandlers for Reader {
    fn noted(&self, _event: Noted, _meta: EventMeta) -> impl Future<Output = Result<(), Error>> + Send {
        std::future::ready(Ok(()))
    }
}

fn main() {
    let texts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let transport = Arc::new(MemoryTransport::new());
    let (rejected, violated) = (texts.clone(), texts.clone());
    let heard = Arc::new(Mutex::new(0usize));
    let counted = heard.clone();
    block_on(async {
        let t: Arc<dyn Transport> = transport.clone();
        subscribe_reader_events(
            t.clone(),
            Arc::new(Reader),
            ConsumerOptions::new()
                .on_event_rejected(move |e| {
                    let mut all = rejected.lock().unwrap();
                    all.push(e.message.clone());
                    all.extend(e.issues.iter().map(|i| i.message.clone()));
                    all.extend(e.violations.iter().map(|v| v.message.clone()));
                })
                .on_rule_violation(move |e| {
                    *counted.lock().unwrap() += 1;
                    violated.lock().unwrap().push(e.violation.message.clone());
                }),
        )
        .await
        .unwrap();
        // The publisher: a value of the wrong shape, a violated invariant.
        let writer = create_writer_publisher(t.clone(), PublisherOptions::new());
        for event in [
            Noted { id: MARKER.into(), text: MARKER.into(), count: 4 },
            Noted { id: ID.into(), text: "ab".into(), count: 3 },
            Noted { id: ID.into(), text: MARKER.into(), count: 3 },
            Noted { id: ID.into(), text: "ab".into(), count: 99 },
        ] {
            let err = writer.notes().noted(&event).await.unwrap_err();
            let mut all = texts.lock().unwrap();
            all.push(err.to_string());
            if let Some(p) = err.problem() {
                all.push(p.to_text());
            }
            all.extend(err.violations().iter().map(|v| v.message.clone()));
        }
        // The consumer: a malformed envelope, another content type, a value of the wrong shape and a
        // violated invariant, as the transport delivers them.
        let sig = Noted::VELD_SIG;
        let topic = "notes.v1";
        let message = |extra: &str, data: &str| {
            format!("{{\"specversion\":\"1.0\",\"id\":\"x\",\"source\":\"s\",\"type\":\"{sig}\"{extra},\"data\":{data}}}")
        };
        let wrong_shape = format!("{{\"id\":\"{MARKER}\",\"text\":\"{MARKER}\",\"count\":\"{MARKER}\"}}");
        let violated_rule = format!("{{\"id\":\"{ID}\",\"text\":\"ab\",\"count\":3}}");
        let bodies = [
            format!("{{\"{MARKER}\": "),
            message(&format!(",\"datacontenttype\":\"{MARKER}\""), "{}"),
            message("", &wrong_shape),
            message(",\"veldrules\":\"261f220ef575a3d9\"", &violated_rule),
            format!("{{\"specversion\":\"{MARKER}\"}}"),
            message(&format!(",\"time\":\"{MARKER}\",\"subject\":7"), "{}"),
        ];
        for body in bodies {
            t.publish(topic, None, body.as_bytes(), ChannelOptions::NONE).await.unwrap();
        }
        transport.idle().await;
    });
    let texts = texts.lock().unwrap();
    // The invariant is reached by the consumer too, with the digest of the event (`veldrules`).
    assert!(*heard.lock().unwrap() >= 1, "a violated rule was reported");
    assert!(texts.len() >= 8, "texts were collected ({})", texts.len());
    for text in texts.iter() {
        assert!(!text.contains(MARKER), "a message repeats the value: {text}");
    }
    println!("events no values ok: {}", texts.len());
}
