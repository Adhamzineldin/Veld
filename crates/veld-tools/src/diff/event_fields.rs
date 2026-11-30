//! The fields of an event, judged for both sides of the stream (`spec/events.md` section 16): a
//! consumer generated from the old contract reads messages the new publisher writes, and a
//! consumer generated from the new contract reads messages the old publisher wrote.
//!
//! | Change | Result |
//! |---|---|
//! | an optional field, or one with a default, is added | compatible |
//! | a required field without a default is added | breaking: a new consumer cannot read old messages |
//! | a required field is removed, or a field's type changes | breaking: an old consumer rejects new messages |
//! | an optional field (or one with a default) is removed | possibly breaking |
//! | a field becomes required | breaking: a new consumer cannot read old messages |
//! | a field stops being required | breaking: an old consumer rejects the messages that leave it out |
//! | a constraint is tightened | breaking: a new consumer rejects old messages |
//! | a constraint is loosened | possibly breaking: an old consumer rejects the new values |
//! | docs, deprecation | compatible |
//!
//! A rule is judged by its digest in `events.rs`.

use std::collections::BTreeMap;

use veld_ir::{Decl, Field};

use super::decls::diff_docs;
use super::{Change, ChangeKind, Ctx, constraint_changes};

fn wire_map(fields: &[Field]) -> BTreeMap<&str, &Field> {
    fields.iter().map(|f| (f.wire.as_str(), f)).collect()
}

/// A field a message must carry: not optional and without a default (a consumer applies a
/// default, `spec/events.md` section 8, step 3). A derived field is never carried by a caller: the
/// subscriber computes it (`spec/rules.md` section 17.2).
fn required(f: &Field) -> bool {
    !f.optional && f.default.is_none() && f.derived.is_none()
}

/// Whether the field is required apart from being derived (compared when both sides are derived
/// or neither is; a change of derivedness is reported by `diff_derivedness`, `spec/rules.md`
/// section 17.2).
fn required_by_type(f: &Field) -> bool {
    !f.optional && f.default.is_none()
}

pub(super) fn diff_event_fields(ctx: &Ctx<'_>, o: &Decl, n: &Decl, out: &mut Vec<Change>) {
    let q = &o.qualified;
    let (old, new) = (wire_map(o.fields()), wire_map(n.fields()));
    for (w, of) in &old {
        match new.get(w) {
            Some(nf) => diff_field(ctx, q, (of, nf), out),
            None => out.push(removed(q, w, of)),
        }
    }
    for (w, nf) in &new {
        if !old.contains_key(w) {
            out.push(added(q, w, nf));
        }
    }
}

fn removed(q: &str, w: &str, f: &Field) -> Change {
    if f.derived.is_some() {
        Change::possibly_breaking(
            ChangeKind::FieldRemoved,
            q,
            format!(
                "derived field `{w}` was removed from the event: an old consumer that reads it sees it absent"
            ),
        )
    } else if required(f) {
        Change::breaking(
            ChangeKind::FieldRemoved,
            q,
            format!(
                "required field `{w}` was removed from the event: an old consumer rejects the new messages"
            ),
        )
    } else {
        Change::possibly_breaking(
            ChangeKind::FieldRemoved,
            q,
            format!(
                "optional field `{w}` was removed from the event: an old consumer that reads it sees it absent"
            ),
        )
    }
}

fn added(q: &str, w: &str, f: &Field) -> Change {
    if required(f) {
        Change::breaking(
            ChangeKind::RequiredFieldAdded,
            q,
            format!(
                "required field `{w}` was added to the event: a new consumer cannot read the old messages"
            ),
        )
    } else {
        Change::non_breaking(
            ChangeKind::FieldAdded,
            q,
            format!("field `{w}` was added to the event; it is optional or has a default"),
        )
    }
}

fn diff_field(ctx: &Ctx<'_>, q: &str, pair: (&Field, &Field), out: &mut Vec<Change>) {
    let (o, n) = pair;
    let w = &o.wire;
    if ctx.type_key(true, &o.ty) != ctx.type_key(false, &n.ty) {
        out.push(Change::breaking(
            ChangeKind::FieldTypeChanged,
            q,
            format!("type of field `{w}` changed: an old consumer rejects the new messages and a new one the old"),
        ));
    }
    // A derived field is not required of a message: a subscriber computes it again, so when only
    // the derivedness changes, what a message must carry is judged by `diff_derivedness` alone.
    let derivedness_changed = o.derived.is_some() != n.derived.is_some();
    if !derivedness_changed && !required_by_type(o) && required_by_type(n) {
        out.push(Change::breaking(
            ChangeKind::FieldBecameRequired,
            q,
            format!("field `{w}` became required: a new consumer cannot read the old messages that leave it out"),
        ));
    }
    if !derivedness_changed && required_by_type(o) && !required_by_type(n) {
        out.push(Change::breaking(
            ChangeKind::FieldBecameOptional,
            q,
            format!("field `{w}` is no longer required: an old consumer rejects the messages that leave it out"),
        ));
    }
    diff_derivedness(q, (o, n), out);
    for (name, tightened) in constraint_changes(&o.constraints, &n.constraints) {
        out.push(constraint(q, w, name, tightened));
    }
    diff_docs(
        q,
        w,
        (&o.docs, &n.docs),
        (&o.deprecated, &n.deprecated),
        out,
    );
}

/// Only consumers read an event, and a subscriber computes a derived field again, so a field that
/// becomes derived or stops being derived is a note (`spec/rules.md` section 17.2). A changed
/// expression is in the rules digest of the event, which `events.rs` reports.
fn diff_derivedness(q: &str, pair: (&Field, &Field), out: &mut Vec<Change>) {
    let (o, n) = pair;
    let w = &o.wire;
    match (&o.derived, &n.derived) {
        (None, Some(_)) => out.push(Change::non_breaking(
            ChangeKind::FieldBecameDerived,
            q,
            format!("field `{w}` became derived: a subscriber computes it again from the message"),
        )),
        (Some(_), None) => out.push(Change::non_breaking(
            ChangeKind::FieldNoLongerDerived,
            q,
            format!("field `{w}` is no longer derived: the publisher must supply it"),
        )),
        _ => {}
    }
}

fn constraint(q: &str, w: &str, name: &str, tightened: bool) -> Change {
    if tightened {
        Change::breaking(
            ChangeKind::ConstraintTightened,
            q,
            format!(
                "field `{w}`: {name} constraint tightened: a new consumer rejects the old messages that break it"
            ),
        )
    } else {
        Change::possibly_breaking(
            ChangeKind::ConstraintLoosened,
            q,
            format!(
                "field `{w}`: {name} constraint loosened: an old consumer rejects the new values it no longer allows"
            ),
        )
    }
}
