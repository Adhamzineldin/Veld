//! Calls for the README, written from the contract: a value for every argument that is needed, and
//! the shortest endpoint that shows the thing. The tests compile every one.

use std::cmp::Reverse;

use veld_ir::{
    AuthKind, Constraints, DeclId, DeclKind, Endpoint, Field, Method, PackageKind, Scalar, Service,
    StringFormat, Type,
};

use crate::client::{Requests, all_optional, class_name, method_names, shown};
use crate::models::{entries, properties};
use crate::names::{kt_str, property, unique};
use crate::tree::{FileCtx, Tree};
use crate::types::{double, long, nullable};

/// How deep the models of an example may be nested.
const DEPTH: usize = 4;

/// An endpoint with everything an example says about it.
pub struct Example<'a> {
    pub service: &'a Service,
    pub endpoint: &'a Endpoint,
    /// The function of the client.
    pub method: String,
    /// `GetOrderRequest(id = ...)`; empty for an endpoint without parameters.
    pub request: String,
    /// Whether the values fit the constraints of the contract. No text is made up for a pattern.
    fits: bool,
}

/// The endpoint that `wanted` accepts with the best example: one that takes something, whose values
/// fit, and with little to write.
pub fn best<'a>(
    fc: &mut FileCtx<'_, 'a>,
    requests: &Requests,
    wanted: impl Fn(&Endpoint) -> bool,
) -> Option<Example<'a>> {
    let tree: &Tree<'a> = fc.tree;
    let services = tree.services.iter().map(|s| tree.ir.service(*s));
    let all = services.flat_map(|s| (0..s.endpoints.len()).map(move |i| (s, i)));
    let (service, at) = all
        .filter(|(s, i)| s.endpoints[*i].deprecated.is_none() && wanted(&s.endpoints[*i]))
        .filter_map(|(s, i)| {
            // Each has a file of its own, so that none takes the names of another.
            let example = Example::new(&mut FileCtx::new(tree, "", &[]), requests, s, i)?;
            Some((example.cost(tree), (s, i)))
        })
        .min_by_key(|(cost, _)| *cost)?
        .1;
    Example::new(fc, requests, service, at)
}

impl<'a> Example<'a> {
    fn new(
        fc: &mut FileCtx<'_, 'a>,
        requests: &Requests,
        service: &'a Service,
        at: usize,
    ) -> Option<Self> {
        let endpoint = service.endpoints.get(at)?;
        let mut values = Values {
            fits: true,
            moments: 0,
        };
        let args = values.request(fc, endpoint)?;
        let request = if all_optional(endpoint) {
            String::new()
        } else {
            let package = fc.tree.package(service.package);
            let class = fc.name(&format!("{package}.{}", requests.get(service, at)));
            format!("{class}({args})")
        };
        Some(Self {
            service,
            endpoint,
            method: method_names(service).swap_remove(at),
            request,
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
}

impl Example<'_> {
    /// The name of the client in the examples.
    #[must_use]
    pub fn client(&self) -> String {
        property(&self.service.name)
    }

    /// `OrdersClient(ClientOptions(baseUrl = "...", bearer = { "token" }))`, with the credentials
    /// the service asks for.
    pub fn construct(&self, fc: &mut FileCtx<'_, '_>) -> String {
        let mut args = vec!["baseUrl = \"https://api.example.com\"".to_string()];
        for kind in [AuthKind::Bearer, AuthKind::Basic, AuthKind::ApiKey] {
            if !self.service.endpoints.iter().any(|e| e.auth.kind == kind) {
                continue;
            }
            args.push(match kind {
                AuthKind::Bearer => "bearer = { \"token\" }".to_string(),
                AuthKind::ApiKey => "apiKey = { \"key\" }".to_string(),
                AuthKind::Basic | AuthKind::None => {
                    let credentials = fc.rt("Credentials");
                    format!("basic = {{ {credentials}(\"user\", \"password\") }}")
                }
            });
        }
        let package = fc.tree.package(self.service.package);
        let class = fc.name(&format!("{package}.{}", class_name(self.service)));
        format!("{class}({}({}))", fc.rt("ClientOptions"), args.join(", "))
    }

    /// The first error the endpoint declares that is not one of Veld's own.
    #[must_use]
    pub fn own_error(&self, tree: &Tree<'_>) -> Option<DeclId> {
        let mut errors = self.endpoint.errors.iter().map(|e| e.decl);
        errors.find(|id| tree.ir.package(tree.ir.decl(*id).package).kind != PackageKind::Prelude)
    }

    /// The message a WebSocket example sends, when there is one.
    pub fn message(&self, fc: &mut FileCtx<'_, '_>) -> Option<String> {
        let p = self.endpoint.params.iter().find(|p| p.stream)?;
        Values {
            fits: true,
            moments: 0,
        }
        .of(fc, &p.ty, &p.constraints, DEPTH)
    }
}

/// Whether the endpoint is an ordinary call.
#[must_use]
pub fn is_call(ep: &Endpoint) -> bool {
    ep.method != Method::Ws && !ep.success.stream
}

/// Makes a value of every type.
struct Values {
    fits: bool,
    /// How many moments it made: each is later than the one before, as `start` and `end` are.
    moments: i64,
}

impl Values {
    /// The arguments of a request class that cannot be left out.
    fn request(&mut self, fc: &mut FileCtx<'_, '_>, ep: &Endpoint) -> Option<String> {
        let names = unique(shown(ep).map(|p| property(&p.name)).collect());
        let mut args = Vec::new();
        for (p, name) in shown(ep).zip(names).filter(|(p, _)| !p.optional) {
            args.push(format!(
                "{name} = {}",
                self.of(fc, &p.ty, &p.constraints, DEPTH)?
            ));
        }
        if ep.idempotency.as_ref().is_some_and(|i| i.required) {
            let uuid = fc.name("java.util.UUID");
            args.push(format!("idempotencyKey = {uuid}.randomUUID().toString()"));
        }
        Some(args.join(", "))
    }

    fn of(
        &mut self,
        fc: &mut FileCtx<'_, '_>,
        ty: &Type,
        c: &Constraints,
        depth: usize,
    ) -> Option<String> {
        let none = Constraints::default();
        match ty {
            Type::Scalar(s) => Some(self.scalar(fc, *s, c)),
            Type::List(x) => Some(format!("listOf({})", self.of(fc, x, &none, depth)?)),
            Type::Map(x) => {
                let value = self.of(fc, x, &none, depth)?;
                Some(format!("mapOf(\"key\" to {value})"))
            }
            // Only an answer has pages.
            Type::Page(_) => None,
            Type::Decl(id) => self.decl(fc, *id, depth.checked_sub(1)?),
        }
    }

    fn decl(&mut self, fc: &mut FileCtx<'_, '_>, id: DeclId, depth: usize) -> Option<String> {
        let d = fc.tree.ir.decl(id);
        match &d.kind {
            DeclKind::Model(m) => {
                let args = self.fields(fc, &m.fields, fc.tree.is_sent(id), depth)?;
                Some(format!("{}({args})", fc.decl(id)))
            }
            DeclKind::Enum(e) => Some(format!("{}.{}", fc.decl(id), entries(e).first()?)),
            DeclKind::Union(u) => {
                let arm = u.arms.first()?.decl;
                let value = self.decl(fc, arm, depth.checked_sub(1)?)?;
                let name = crate::models::arm_names(fc.tree.ir, d, u).swap_remove(0);
                Some(format!("{}.{name}({value})", fc.decl(id)))
            }
            DeclKind::Error(_) | DeclKind::Const(_) | DeclKind::Event(_) => None,
        }
    }

    /// The fields that have no default.
    fn fields(
        &mut self,
        fc: &mut FileCtx<'_, '_>,
        fields: &[Field],
        sent: bool,
        depth: usize,
    ) -> Option<String> {
        let mut args = Vec::new();
        for (f, name) in fields.iter().zip(properties(fields)) {
            if f.default.is_none() && !nullable(f, sent) {
                let value = self.of(fc, &f.ty, &f.constraints, depth)?;
                args.push(format!("{name} = {value}"));
            }
        }
        Some(args.join(", "))
    }

    fn scalar(&mut self, fc: &mut FileCtx<'_, '_>, s: Scalar, c: &Constraints) -> String {
        match s {
            Scalar::String => kt_str(&self.text(c)),
            Scalar::Int => format!("{:.0}", number(c)),
            Scalar::Long => long(number(c) as i64),
            Scalar::Float => double(number(c)),
            Scalar::Decimal => {
                let class = fc.name("java.math.BigDecimal");
                format!("{class}(\"{}\")", number(c))
            }
            Scalar::Bool => "true".to_string(),
            Scalar::Date => format!("{}.now()", fc.name("java.time.LocalDate")),
            Scalar::Time => format!("{}.now()", fc.name("java.time.LocalTime")),
            Scalar::Datetime => {
                let now = format!("{}.now()", fc.name("java.time.Instant"));
                self.moments += 1;
                match self.moments - 1 {
                    0 => now,
                    hours => format!("{now}.plusSeconds({})", hours * 3600),
                }
            }
            Scalar::Uuid => format!("{}.randomUUID()", fc.name("java.util.UUID")),
            Scalar::Bytes => format!("{}(byteArrayOf(1, 2, 3))", fc.rt("VeldBytes")),
            Scalar::Json => format!("{}.of(\"text\")", fc.rt("Json")),
        }
    }

    /// A text of a length the contract allows. A pattern is not solved.
    fn text(&mut self, c: &Constraints) -> String {
        self.fits &= c.pattern.is_none();
        let base = match c.format {
            Some(StringFormat::Email) => "ada@example.com",
            Some(StringFormat::Uri) => "https://example.com",
            Some(StringFormat::Hostname) => "example.com",
            Some(StringFormat::Ipv4) => "192.0.2.1",
            Some(StringFormat::Ipv6) => "2001:db8::1",
            None => "text",
        };
        if c.format.is_some() {
            return base.to_string();
        }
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
