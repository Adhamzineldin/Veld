//! What an application writes against a generated server: the interfaces it implements, their
//! members in the words of the contract, and a stub for each (`spec/agent-cli.md` sections 5 and
//! 9). `veld generate --stubs` writes the stubs and `veld check --impl` reads the members, so both
//! know the same names.

use veld_ir::{Endpoint, Ir, Service};

/// What a stub says when it is called, and how `veld check --impl` recognises one.
pub const STUB_MARK: &str = "veld stub: ";

/// The interfaces of the services of one server target, in contract order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Handlers {
    pub parts: Vec<Part>,
}

/// What the members of a [`Part`] are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartKind {
    /// One member per endpoint of a service.
    Operations,
    /// One loader per fact of a service.
    Facts,
    /// One handler per `on` line of a service.
    Events,
}

/// One generated interface that the application implements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub kind: PartKind,
    /// The name of the service in the contract.
    pub service: String,
    /// The generated interface: `BookingsService`.
    pub type_name: String,
    /// The generated name an application passes an implementation to: `createBookingsHandler`.
    pub entry: String,
    pub members: Vec<Member>,
    pub stub: Stub,
}

/// One member of a generated interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// Its name in the generated code.
    pub code: String,
    /// Its name in the contract.
    pub contract: String,
}

/// A file with an implementation whose members all fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stub {
    /// Relative to the source directory of the application, with `/` separators.
    pub path: String,
    pub text: String,
}

/// The message of a stub: `veld stub: Bookings.createBooking is not written yet`.
#[must_use]
pub fn stub_message(service: &str, member: &str) -> String {
    format!("{STUB_MARK}{service}.{member} is not written yet")
}

/// The first line of a stub file, after the comment marker of its language.
pub const STUB_HEADER: &str =
    "Written once by `veld generate --stubs`: this file is yours, and Veld never overwrites it.";

/// What the comment of an operation's stub says: its docs, its route, and the examples that are
/// its acceptance tests.
#[must_use]
pub fn operation_notes(ir: &Ir, svc: &Service, ep: &Endpoint) -> Vec<String> {
    let mut out: Vec<String> = ep
        .docs
        .iter()
        .flat_map(|d| d.lines())
        .map(str::to_string)
        .collect();
    out.push(format!("{} {}", ep.method.as_str().to_uppercase(), ep.path));
    out.extend(received(ep));
    let examples: Vec<String> = ir
        .examples
        .iter()
        .filter(|x| x.service == Some(svc.id) && x.endpoint == ep.name)
        .map(|x| format!("\"{}\"", x.name))
        .collect();
    if !examples.is_empty() {
        out.push(format!("Examples: {}", examples.join(", ")));
    }
    out
}

/// What the handler is given, in the words of the contract.
fn received(ep: &Endpoint) -> Option<String> {
    let names: Vec<String> = ep
        .params
        .iter()
        .map(|p| format!("`{}`", p.name))
        .chain(ep.rules.facts.iter().map(|f| format!("the fact `{}`", f.name)))
        .chain(ep.rules.transition.iter().map(|t| {
            let (from, to) = (t.from.join(" or "), &t.to);
            format!("the transition ({from} -> {to}: write it only while the stored state is still the old one)")
        }))
        .collect();
    (!names.is_empty()).then(|| format!("Gets: {}", names.join(", ")))
}

/// The members of the subscriber of a service, by the names `code` gives them.
#[must_use]
pub fn event_members(svc: &Service, code: impl Fn(&str) -> String) -> Vec<Member> {
    svc.subscriptions
        .iter()
        .flat_map(|s| &s.handlers)
        .map(|h| Member {
            code: code(&h.name),
            contract: h.name.clone(),
        })
        .collect()
}
