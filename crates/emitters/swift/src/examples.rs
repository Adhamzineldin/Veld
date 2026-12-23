//! Calls for the README, written from the contract: a value for every argument that is needed, and
//! the endpoint that shows the thing best. The tests compile every one.

use std::cmp::Reverse;

use veld_ir::{
    AuthKind, Binding, Constraints, DeclId, DeclKind, Endpoint, Field, PackageKind, Scalar,
    Service, ServiceId, StringFormat, Type,
};

use crate::client::{KEY, Kind, kind, members, parameters};
use crate::models::{arm_idents, case_of};
use crate::names;
use crate::tree::{Form, Tree};
use crate::types::field_idents;
use crate::util::{swift_double, swift_str};

/// How deep the models of an example may be nested.
const DEPTH: usize = 4;

/// An endpoint with everything an example says about it.
pub struct Example<'t> {
    pub service: &'t Service,
    pub endpoint: &'t Endpoint,
    /// The type of the client.
    pub class: &'t str,
    /// The method of the client.
    pub method: String,
    /// `.init(id: UUID())`; empty for an endpoint that needs nothing.
    pub request: String,
    /// Whether the values fit the constraints of the contract. No text is made up for a pattern.
    fits: bool,
}

/// The endpoint that `wanted` accepts with the best example: one that takes something, whose values
/// fit, of the service with the most to offer.
pub fn best<'t>(tree: &'t Tree<'_>, wanted: impl Fn(&Endpoint) -> bool) -> Option<Example<'t>> {
    let all = tree.services.iter().flat_map(|id| {
        let endpoints = &tree.service(*id).endpoints;
        (0..endpoints.len()).map(move |i| (*id, i))
    });
    all.filter(|(id, i)| {
        let ep = &tree.service(*id).endpoints[*i];
        ep.deprecated.is_none() && wanted(ep)
    })
    .filter_map(|(id, i)| Example::new(tree, id, i))
    .min_by_key(|e| e.cost(tree))
}

/// Whether the endpoint takes a body.
#[must_use]
pub fn has_body(ep: &Endpoint) -> bool {
    kind(ep) == Kind::Http && ep.params.iter().any(|p| p.binding == Binding::Body)
}

impl<'t> Example<'t> {
    fn new(tree: &'t Tree<'_>, id: ServiceId, at: usize) -> Option<Self> {
        let service = tree.service(id);
        let endpoint = service.endpoints.get(at)?;
        let mut values = Values {
            tree,
            fits: true,
            moments: 0,
        };
        let args = values.request(endpoint)?;
        Some(Self {
            service,
            endpoint,
            class: tree.client_name(id),
            method: members(service).swap_remove(at).method,
            request: if args.is_empty() {
                String::new()
            } else {
                format!(".init({args})")
            },
            fits: values.fits,
        })
    }

    /// What makes an example worse, the most important first.
    fn cost(&self, tree: &Tree<'_>) -> (bool, bool, bool, Reverse<usize>, bool, usize) {
        (
            !self.fits,
            self.request.is_empty(),
            self.endpoint.success.ty.is_none(),
            // The service with the most to offer is the one the contract is about.
            Reverse(self.service.endpoints.len()),
            self.own_error(tree).is_none(),
            self.request.len(),
        )
    }

    /// The name of the client in the examples.
    #[must_use]
    pub fn client(&self) -> String {
        names::member(&self.service.name)
    }

    /// `OrdersClient(ClientOptions(baseURL: "...", bearer: { "token" }))`, with the credentials the
    /// service asks for.
    #[must_use]
    pub fn construct(&self) -> String {
        let mut args = vec!["baseURL: \"https://api.example.com\"".to_string()];
        for (kind, arg) in [
            (AuthKind::Bearer, "bearer: { \"token\" }"),
            (
                AuthKind::Basic,
                "basic: { BasicCredentials(username: \"user\", password: \"password\") }",
            ),
            (AuthKind::ApiKey, "apiKey: { \"key\" }"),
        ] {
            if self.service.endpoints.iter().any(|e| e.auth.kind == kind) {
                args.push(arg.to_string());
            }
        }
        format!("{}(ClientOptions({}))", self.class, args.join(", "))
    }

    /// The first error the endpoint declares that is not one of Veld's own.
    #[must_use]
    pub fn own_error(&self, tree: &Tree<'_>) -> Option<DeclId> {
        let mut errors = self.endpoint.errors.iter().map(|e| e.decl);
        errors.find(|id| tree.ir.package(tree.ir.decl(*id).package).kind != PackageKind::Prelude)
    }

    /// The message a WebSocket example sends, when there is one.
    #[must_use]
    pub fn message(&self, tree: &Tree<'_>) -> Option<String> {
        let p = self.endpoint.params.iter().find(|p| p.stream)?;
        Values {
            tree,
            fits: true,
            moments: 0,
        }
        .of(&p.ty, &p.constraints, DEPTH)
    }
}

/// Makes a value of every type, in the form a request takes.
struct Values<'t, 'a> {
    tree: &'t Tree<'a>,
    fits: bool,
    /// How many moments it made: each is later than the one before, as `start` and `end` are.
    moments: i64,
}

impl Values<'_, '_> {
    /// The arguments of a request that cannot be left out.
    fn request(&mut self, ep: &Endpoint) -> Option<String> {
        let mut args = Vec::new();
        for (p, ident) in parameters(ep) {
            if !p.optional {
                let value = self.of(&p.ty, &p.constraints, DEPTH)?;
                args.push(format!("{}: {value}", names::label(&ident)));
            }
        }
        if ep.idempotency.as_ref().is_some_and(|i| i.required) {
            args.push(format!("{KEY}: UUID().uuidString"));
        }
        Some(args.join(", "))
    }

    fn of(&mut self, ty: &Type, c: &Constraints, depth: usize) -> Option<String> {
        let none = Constraints::default();
        match ty {
            Type::Scalar(s) => Some(self.scalar(*s, c)),
            Type::List(x) => Some(format!("[{}]", self.of(x, &none, depth)?)),
            Type::Map(x) => Some(format!("[\"key\": {}]", self.of(x, &none, depth)?)),
            // Only an answer has pages.
            Type::Page(_) => None,
            Type::Decl(id) => self.decl(*id, depth.checked_sub(1)?),
        }
    }

    fn decl(&mut self, id: DeclId, depth: usize) -> Option<String> {
        let d = self.tree.ir.decl(id);
        let name = self.tree.form_name(id, Form::Input);
        match &d.kind {
            DeclKind::Model(m) => Some(format!("{name}({})", self.fields(&m.fields, depth)?)),
            DeclKind::Enum(e) => Some(format!("{name}.{}", case_of(d, &e.variants.first()?.name)?)),
            DeclKind::Union(u) => {
                let value = self.decl(u.arms.first()?.decl, depth.checked_sub(1)?)?;
                Some(format!("{name}.{}({value})", arm_idents(u).first()?))
            }
            DeclKind::Error(_) | DeclKind::Const(_) | DeclKind::Event(_) => None,
        }
    }

    /// The fields a request carries that have no default.
    fn fields(&mut self, fields: &[Field], depth: usize) -> Option<String> {
        let mut args = Vec::new();
        for (f, ident) in fields.iter().zip(field_idents(fields)) {
            let left_out =
                f.optional || f.default.is_some() || f.server_set() || f.derived.is_some();
            if !left_out {
                let value = self.of(&f.ty, &f.constraints, depth)?;
                args.push(format!("{}: {value}", names::label(&ident)));
            }
        }
        Some(args.join(", "))
    }

    fn scalar(&mut self, s: Scalar, c: &Constraints) -> String {
        match s {
            Scalar::String => swift_str(&self.text(c)),
            Scalar::Int | Scalar::Long => format!("{:.0}", number(c)),
            Scalar::Float => swift_double(number(c)),
            Scalar::Decimal => format!("VeldDecimal({:.0})", number(c)),
            Scalar::Bool => "true".to_string(),
            Scalar::Date => "VeldDate(year: 2026, month: 1, day: 31)!".to_string(),
            Scalar::Time => "VeldTime(\"09:30:00\")!".to_string(),
            Scalar::Datetime => {
                self.moments += 1;
                match self.moments - 1 {
                    0 => "VeldInstant.now()".to_string(),
                    hours => {
                        let later = format!("Date().addingTimeInterval({})", hours * 3600);
                        format!("VeldInstant({later})!")
                    }
                }
            }
            Scalar::Uuid => "UUID()".to_string(),
            Scalar::Bytes => "Data([1, 2, 3])".to_string(),
            Scalar::Json => "Json.string(\"text\")".to_string(),
        }
    }

    /// A text of a length the contract allows. A pattern is not solved.
    fn text(&mut self, c: &Constraints) -> String {
        self.fits &= c.pattern.is_none();
        let known = match c.format {
            Some(StringFormat::Email) => "ada@example.com",
            Some(StringFormat::Uri) => "https://example.com",
            Some(StringFormat::Hostname) => "example.com",
            Some(StringFormat::Ipv4) => "192.0.2.1",
            Some(StringFormat::Ipv6) => "2001:db8::1",
            None => return self.sized("text", c),
        };
        known.to_string()
    }

    fn sized(&mut self, base: &str, c: &Constraints) -> String {
        let at_least = c.min_len.map_or(0, |n| usize::try_from(n).unwrap_or(0));
        let at_most = c
            .max_len
            .map_or(usize::MAX, |n| usize::try_from(n).unwrap_or(usize::MAX));
        // A very long text helps nobody.
        self.fits &= at_least <= 40;
        let length = base.len().max(at_least.min(40)).min(at_most);
        base.chars().cycle().take(length).collect()
    }
}

/// One, or the nearest whole number the contract allows.
fn number(c: &Constraints) -> f64 {
    let low = c.min.map_or(1.0, |min| min.ceil().max(1.0));
    c.max.map_or(low, |max| low.min(max.floor()))
}
