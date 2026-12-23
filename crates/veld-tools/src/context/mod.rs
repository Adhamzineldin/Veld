//! The compact contract of `veld context` (`spec/agent-cli.md` section 6): what a coding agent
//! has to know, resolved and in the contract's own words, without layout or repetition.
//!
//! [`context`] works it out, [`Context::text`] prints it. Both are pure and deterministic.

mod decls;
mod endpoints;
mod text;

#[cfg(test)]
mod tests;

use serde::Serialize;
use veld_ir::{Ir, PackageId, PackageKind, Type};

/// The contracts of some packages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Context {
    pub packages: Vec<PackageContext>,
}

/// One service or library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PackageContext {
    pub name: String,
    pub kind: PackageKind,
    /// The packages whose services this one calls.
    pub consumes: Vec<String>,
    pub services: Vec<ServiceContext>,
    pub types: Vec<TypeContext>,
    pub policies: Vec<PolicyContext>,
    pub channels: Vec<ChannelContext>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServiceContext {
    pub name: String,
    pub prefix: String,
    /// `none`, `bearer`, `basic` or `apiKey(X-Key)`: what an endpoint uses unless it says more.
    pub auth: String,
    /// `user: User`.
    pub principal: Option<String>,
    pub docs: Option<String>,
    pub publishes: Vec<String>,
    /// `BookingEvents (group notifications): BookingPaid -> sendReceipt`.
    pub subscribes: Vec<String>,
    pub endpoints: Vec<EndpointContext>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EndpointContext {
    pub name: String,
    pub method: String,
    /// The full route.
    pub path: String,
    /// `body: NewBooking`, with the binding when it is not the usual one.
    pub params: Vec<String>,
    /// `201 Booking`.
    pub success: String,
    pub errors: Vec<ErrorContext>,
    pub auth: String,
    /// `@idempotent`, `@timeout(500ms)` and the like.
    pub marks: Vec<String>,
    /// The statements of the endpoint block, in the order the server runs them.
    pub rules: Vec<String>,
    /// The names of its examples.
    pub examples: Vec<String>,
    pub docs: Option<String>,
    pub file: String,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ErrorContext {
    pub name: String,
    pub status: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TypeContext {
    pub name: String,
    /// `model`, `error`, `enum`, `union`, `const` or `event`.
    pub kind: String,
    /// What it is: `{ id: uuid, guests: int @min(1) }`, `pending | paid`.
    pub definition: String,
    /// Its invariants, or the flows of a state machine.
    pub rules: Vec<String>,
    pub docs: Option<String>,
    pub file: String,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PolicyContext {
    /// `ManageBooking(user: User, booking: Booking)`.
    pub signature: String,
    pub clauses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChannelContext {
    pub name: String,
    pub topic: String,
    pub events: Vec<String>,
}

/// The compact contract of the packages `wanted` accepts by name, in name order.
#[must_use]
pub fn context(ir: &Ir, wanted: &dyn Fn(&str) -> bool) -> Context {
    let mut packages: Vec<PackageContext> = ir
        .packages
        .iter()
        .filter(|p| p.kind != PackageKind::Prelude && wanted(&p.name))
        .map(|p| package(ir, p.id))
        .collect();
    packages.sort_by(|a, b| a.name.cmp(&b.name));
    Context { packages }
}

fn package(ir: &Ir, id: PackageId) -> PackageContext {
    let p = ir.package(id);
    PackageContext {
        name: p.name.clone(),
        kind: p.kind,
        consumes: ir.consumes.get(&p.name).cloned().unwrap_or_default(),
        services: ir
            .services
            .iter()
            .filter(|s| s.package == id)
            .map(|s| endpoints::service(ir, s))
            .collect(),
        types: decls::types(ir, id),
        policies: decls::policies(ir, id),
        channels: decls::channels(ir, id),
    }
}

/// A type as a contract writes it. A declaration of another package has its package in front.
fn type_text(ir: &Ir, home: PackageId, ty: &Type) -> String {
    match ty {
        Type::Scalar(s) => s.name().to_owned(),
        Type::List(t) => format!("{}[]", type_text(ir, home, t)),
        Type::Map(t) => format!("Map<string, {}>", type_text(ir, home, t)),
        Type::Page(t) => format!("Page<{}>", type_text(ir, home, t)),
        Type::Decl(id) => decl_name(ir, home, *id),
    }
}

/// `Booking`, or `@acme/money:Price` for a declaration of another package.
fn decl_name(ir: &Ir, home: PackageId, id: veld_ir::DeclId) -> String {
    let d = ir.decl(id);
    let package = ir.package(d.package);
    if d.package == home || package.kind == PackageKind::Prelude {
        d.name.clone()
    } else {
        format!("{}:{}", package.name, d.name)
    }
}

/// The first sentence or line of a doc comment: enough to know what a thing is for.
fn brief(docs: Option<&str>) -> Option<String> {
    let first = docs?.lines().map(str::trim).find(|l| !l.is_empty())?;
    let end = first.find(". ").map_or(first.len(), |i| i + 1);
    Some(first.get(..end).unwrap_or(first).to_string())
}

/// `` message "..." `` after a rule that has one.
fn message(text: Option<&str>) -> String {
    text.map_or(String::new(), |m| format!(" message {m:?}"))
}

/// ` @flag(x)` and ` @rollout(audit)` after a rule that has them.
fn gates(flag: Option<&str>, audited: bool) -> String {
    let flag = flag.map_or(String::new(), |f| format!(" @flag(\"{f}\")"));
    let audit = if audited { " @rollout(audit)" } else { "" };
    format!("{flag}{audit}")
}
