//! What a change touches: the operations and channels through which another package meets the
//! changed declaration. `veld diff` and `veld impact` turn that into the consumers affected.

use std::collections::BTreeSet;

use veld_ir::{Channel, DeclId, Endpoint, Ir, PackageId};

use super::usage::closure;
use super::{Change, endpoints};

/// An operation or a channel, by the package that offers it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Offered {
    pub package: String,
    /// `getBooking`, or `BookingEvents`.
    pub name: String,
}

/// What one change touches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Touched {
    /// The package that declares what changed.
    pub package: Option<String>,
    /// The declaration that changed; `None` when it is an operation or a channel.
    pub declaration: Option<String>,
    pub operations: BTreeSet<Offered>,
    pub channels: BTreeSet<Offered>,
}

/// The declarations every operation and channel of a contract reaches.
#[derive(Debug)]
struct Index<'a> {
    ir: &'a Ir,
    endpoints: Vec<(PackageId, &'a Endpoint, BTreeSet<DeclId>)>,
    channels: Vec<(&'a Channel, BTreeSet<DeclId>)>,
}

impl<'a> Index<'a> {
    fn of(ir: &'a Ir) -> Index<'a> {
        let endpoints = ir
            .services
            .iter()
            .flat_map(|s| s.endpoints.iter().map(move |e| (s.package, e)))
            .map(|(package, e)| (package, e, closure(ir, wire_types(e))))
            .collect();
        let channels = ir
            .channels
            .iter()
            .map(|c| (c, closure(ir, c.events.clone())))
            .collect();
        Index {
            ir,
            endpoints,
            channels,
        }
    }

    fn package(&self, id: PackageId) -> String {
        self.ir.package(id).name.clone()
    }

    fn collect(&self, subject: &str, out: &mut Touched) {
        let decl = self.ir.decls.iter().find(|d| d.qualified == subject);
        if let Some(d) = decl {
            out.package = Some(self.package(d.package));
            out.declaration = Some(d.name.clone());
        }
        let reaches = |set: &BTreeSet<DeclId>| decl.is_some_and(|d| set.contains(&d.id));
        for (package, e, set) in &self.endpoints {
            let own = endpoints::subject(e) == subject;
            if own {
                out.package = Some(self.package(*package));
            }
            if own || reaches(set) {
                out.operations.insert(Offered {
                    package: self.package(*package),
                    name: e.name.clone(),
                });
            }
        }
        for (c, set) in &self.channels {
            let own = c.qualified == subject;
            if own {
                out.package = Some(self.package(c.package));
            }
            if own || reaches(set) {
                out.channels.insert(Offered {
                    package: self.package(c.package),
                    name: c.name.clone(),
                });
            }
        }
    }
}

/// The declarations an endpoint puts on the wire.
fn wire_types(e: &Endpoint) -> Vec<DeclId> {
    let mut out = Vec::new();
    e.params.iter().for_each(|p| p.ty.collect_decls(&mut out));
    if let Some(t) = &e.success.ty {
        t.collect_decls(&mut out);
    }
    out.extend(e.errors.iter().map(|x| x.decl));
    out
}

/// What each of `changes` touches, in the same order. A change is looked up in both contracts,
/// so a removed operation is found in the old one and a new use in the new one.
#[must_use]
pub fn touched(old: &Ir, new: &Ir, changes: &[Change]) -> Vec<Touched> {
    let (old, new) = (Index::of(old), Index::of(new));
    changes
        .iter()
        .map(|c| {
            let mut out = Touched::default();
            old.collect(&c.subject, &mut out);
            new.collect(&c.subject, &mut out);
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::diff;
    use crate::testutil::ir;

    const OLD: &str = "model Guest { phone: string, name: string }\n\
        model Booking { guest: Guest }\nmodel Room { n: int }\n\
        service Bookings at \"/b\" {\n  get \"/{id}\" getBooking(id: uuid) -> Booking\n  \
        get \"/rooms\" listRooms() -> Room[]\n  delete \"/{id}\" drop(id: uuid) -> 204\n}\n";

    fn names(set: &BTreeSet<Offered>) -> Vec<&str> {
        set.iter().map(|o| o.name.as_str()).collect()
    }

    #[test]
    fn a_nested_type_touches_the_operations_that_carry_it() {
        let (old, new) = (ir(OLD), ir(&OLD.replace("phone: string, ", "")));
        let changes = diff(&old, &new);
        let t = &touched(&old, &new, &changes)[0];
        assert_eq!(t.declaration.as_deref(), Some("Guest"));
        assert_eq!(t.package.as_deref(), Some("app"));
        assert_eq!(names(&t.operations), ["getBooking"]);
    }

    #[test]
    fn a_removed_operation_is_found_in_the_old_contract() {
        let without = OLD.replace("  delete \"/{id}\" drop(id: uuid) -> 204\n", "");
        let (old, new) = (ir(OLD), ir(&without));
        let changes = diff(&old, &new);
        assert_eq!(changes.len(), 1);
        let t = &touched(&old, &new, &changes)[0];
        assert_eq!(t.declaration, None);
        assert_eq!(names(&t.operations), ["drop"]);
    }

    #[test]
    fn an_event_touches_its_channel() {
        let src = "event Paid { id: uuid, total: int }\nevent Left { id: uuid }\n\
            channel Bookings {\n  carries Paid, Left\n}\n";
        let (old, new) = (ir(src), ir(&src.replace(", total: int", "")));
        let changes = diff(&old, &new);
        let all = touched(&old, &new, &changes);
        assert!(
            all.iter().any(|t| names(&t.channels) == ["Bookings"]),
            "{changes:?} {all:?}"
        );
    }
}
