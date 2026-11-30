//! The language server on the platform syntax: annotations and their arguments, derived fields,
//! timed flows, flags, events, and sagas. Every test reads `tests/fixtures/platform.veld` (a
//! contract of its own, never `examples/`) and asserts on what the syntax tree answers, never on
//! the IR, so the answers do not depend on the contract compiling.

use std::fs;

use lsp_types::{CompletionItem, SymbolKind};

use crate::rules_tests::{CARET, absolute, complete_at, fx, has, labels, lacks};
use crate::workspace::Workspace;
use crate::{complete, outline, words};

const PLATFORM: &str = include_str!("../tests/fixtures/platform.veld");

/// The contract with the caret put where `marked` has it. `marked` is a piece of the contract
/// with `§` inside, so the text that follows the caret is still there and still valid.
fn caret(marked: &str) -> String {
    let plain = marked.replace(CARET, "");
    assert!(PLATFORM.contains(&plain), "the contract has no `{plain}`");
    PLATFORM.replacen(&plain, marked, 1)
}

/// The labels of the completion at the caret of `marked`.
fn at(marked: &str) -> Vec<String> {
    labels(&caret(marked))
}

/// The contract with `old` replaced by `new` (which holds the caret).
fn with(old: &str, new: &str) -> String {
    assert!(PLATFORM.contains(old), "the contract has no `{old}`");
    PLATFORM.replacen(old, new, 1)
}

fn items(marked: &str) -> Vec<CompletionItem> {
    complete_at(&caret(marked))
}

// ---- the contract ---------------------------------------------------------------------------

#[test]
fn the_platform_contract_compiles_without_errors() {
    let f = fx(PLATFORM);
    let errors: Vec<_> =
        f.a.index
            .diagnostics
            .iter()
            .filter(|d| d.severity == veld_compiler::Severity::Error)
            .map(|d| d.message.clone())
            .collect();
    assert!(errors.is_empty(), "{errors:?}");
}

// ---- hover: annotations ---------------------------------------------------------------------

#[test]
fn every_annotation_of_the_platform_says_what_it_does() {
    let f = fx(PLATFORM);
    for (context, word, said) in [
        ("@retry(max: 5", "retry", "retries a failed delivery"),
        ("@deadLetter", "deadLetter", "dead-letter"),
        ("@ordered", "ordered", "in the order they were published"),
        ("@timeout(seconds(5))", "timeout", "deadline"),
        ("@slo(p99: ms(300)", "slo", "latency percentiles"),
        ("@limit(10, per: minute", "limit", "rate limit"),
        ("@audited\nservice", "audited", "audit log"),
        ("name: string @pii", "pii", "personal data"),
        ("password: string @secret", "secret", "holds a secret"),
        // The context starts at the annotation: `tenantId` holds the word `tenant` too.
        ("@tenant", "tenant", "owns the value"),
        ("@retain(days(30)", "retain", "deletes it or anonymizes"),
        ("@visible(when:", "visible", "fails closed"),
    ] {
        let md = f.hover(context, word);
        assert!(md.contains(said), "@{word}: {md}");
        assert!(
            md.contains(&format!("@{word}")),
            "@{word} shows its usage: {md}"
        );
    }
}

#[test]
fn a_visible_expression_reads_the_fields_the_caller_and_the_roles() {
    let f = fx(PLATFORM);
    let ctx = "@visible(when: user.id == ownerId";
    let md = f.hover(ctx, "user");
    assert!(md.contains("The caller"), "{md}");
    let md = f.hover(ctx, "ownerId");
    assert!(md.contains("ownerId: uuid"), "{md}");
    assert_eq!(f.def_line(ctx, "ownerId"), f.line_of("ownerId: uuid"));
    let md = f.hover("\"support\" in user.roles", "roles");
    assert!(md.contains("roles: string[]"), "{md}");
    let md = f.hover("@visible(when: user.id", "when");
    assert!(md.contains("condition"), "{md}");
}

#[test]
fn retain_names_a_field_of_its_model() {
    let f = fx(PLATFORM);
    let ctx = "@retain(days(30), since: checkedOutAt, then: anonymize)";
    let md = f.hover(ctx, "checkedOutAt");
    assert!(md.contains("checkedOutAt?: datetime"), "{md}");
    assert_eq!(
        f.def_line(ctx, "checkedOutAt"),
        f.line_of("checkedOutAt?: datetime")
    );
    let md = f.hover(ctx, "since");
    assert!(md.contains("datetime"), "{md}");
}

// ---- hover and definition: derived fields ----------------------------------------------------

#[test]
fn a_derived_field_shows_its_expression_and_its_names_lead_to_their_fields() {
    let f = fx(PLATFORM);
    let md = f.hover("total: int = nights * rate - discount", "total");
    assert!(md.contains("total: int = nights * rate - discount"), "{md}");
    assert!(md.contains("derived"), "{md}");
    let ctx = "total: int = nights * rate - discount";
    let md = f.hover(ctx, "nights");
    assert!(md.contains("nights: int"), "{md}");
    assert_eq!(f.def_line(ctx, "nights"), f.line_of("nights: int"));
    assert_eq!(f.def_line(ctx, "discount"), f.line_of("discount: int = 0"));
    // A field with a default shows no expression.
    let md = f.hover("discount: int = 0", "discount");
    assert!(!md.contains("derived"), "{md}");
}

// ---- hover and definition: flows and transitions ---------------------------------------------

#[test]
fn a_timed_flow_shows_its_wait_and_its_event() {
    let f = fx(PLATFORM);
    let ctx = "flow held -> expired after hours(24) emits StageExpired";
    let md = f.hover(ctx, "flow");
    assert!(md.contains("waits"), "{md}");
    assert!(md.contains("hours(24)"), "{md}");
    assert!(md.contains("StageExpired"), "{md}");
    assert!(
        md.contains("flow a -> b -> c"),
        "the keyword text stays: {md}"
    );
    let md = f.hover(ctx, "after");
    assert!(md.contains("timed edge"), "{md}");
    let md = f.hover(ctx, "hours");
    assert!(md.contains("hours(n: int) -> duration"), "{md}");
    let md = f.hover(ctx, "emits");
    assert!(md.contains("publishes"), "{md}");
    let md = f.hover(ctx, "StageExpired");
    assert!(md.contains("kind: event"), "{md}");
    assert_eq!(
        f.def_line(ctx, "StageExpired"),
        f.line_of("event StageExpired")
    );
    // The states of the edge are still states.
    let md = f.hover(ctx, "expired");
    assert!(md.contains("A state of `Stage`"), "{md}");
}

#[test]
fn a_flagged_flow_names_its_flag() {
    let f = fx(PLATFORM);
    let md = f.hover("flow open -> closed when flag(\"shortcut\")", "flow");
    assert!(md.contains("`shortcut` is on"), "{md}");
}

#[test]
fn since_names_the_field_where_the_value_entered_its_state() {
    let f = fx(PLATFORM);
    let ctx = "transition guest.stage: held -> expired since guest.heldSince";
    let md = f.hover(ctx, "since");
    assert!(md.contains("entered its state"), "{md}");
    let md = f.hover(ctx, "heldSince");
    assert!(md.contains("heldSince: datetime"), "{md}");
    assert_eq!(
        f.def_line(ctx, "heldSince"),
        f.line_of("heldSince: datetime")
    );
    assert_eq!(
        f.def_line(ctx, "guest"),
        f.line_after("post \"/{id}/expire\"", "fact guest")
    );
}

// ---- hover: flags ----------------------------------------------------------------------------

#[test]
fn a_flag_says_how_many_statements_it_gates() {
    let f = fx(PLATFORM);
    let md = f.hover("flow open -> closed when flag(\"shortcut\")", "shortcut");
    assert!(md.contains("gates 1 statement of the workspace"), "{md}");
    let md = f.hover(
        "message \"no negative total\" when flag(\"strictTotals\")",
        "strictTotals",
    );
    assert!(md.contains("strictTotals"), "{md}");
    let md = f.hover(
        "message \"no negative total\" when flag(\"strictTotals\")",
        "when",
    );
    assert!(md.contains("flag"), "{md}");
    let md = f.hover("when flag(\"frontDesk\")", "flag");
    assert!(md.contains("only while the flag is on"), "{md}");
    let md = f.hover("when flag(\"holdCheck\")", "holdCheck");
    assert!(md.contains("holdCheck"), "{md}");
    let md = f.hover("when flag(\"keepNights\")", "keepNights");
    assert!(md.contains("gates 1 statement"), "{md}");
}

#[test]
fn given_flag_is_a_flag_and_not_a_fact() {
    let f = fx(PLATFORM);
    let md = f.hover("given flag \"shortcut\"\n", "shortcut");
    assert!(md.contains("gates 1 statement"), "{md}");
    assert!(md.contains("given flag"), "{md}");
    let md = f.hover("given flag \"keepNights\" off", "off");
    assert!(md.contains("flag is off"), "{md}");
    let md = f.hover("given flag \"keepNights\" off", "flag");
    assert!(md.contains("only while the flag is on"), "{md}");
}

// ---- hover: events ---------------------------------------------------------------------------

#[test]
fn expect_emitted_and_called_once_have_hover_and_definition() {
    let f = fx(PLATFORM);
    let ctx = "expect emitted StageExpired";
    let md = f.hover(ctx, "emitted");
    assert!(md.contains("published"), "{md}");
    let md = f.hover(ctx, "StageExpired");
    assert!(md.contains("kind: event"), "{md}");
    assert_eq!(
        f.def_line(ctx, "StageExpired"),
        f.line_of("event StageExpired")
    );
    let ctx = "expect Notifier.notify called once";
    let md = f.hover(ctx, "Notifier");
    assert!(md.contains("service Notifier"), "{md}");
    let md = f.hover(ctx, "called");
    assert!(md.contains("handler ran"), "{md}");
    let md = f.hover(ctx, "once");
    assert!(md.contains("exactly once"), "{md}");
    let md = f.hover("given event StageExpired { guestId", "guestId");
    assert!(md.contains("guestId: uuid"), "{md}");
}

// ---- hover and definition: sagas -------------------------------------------------------------

#[test]
fn a_step_shows_its_call_and_its_compensation() {
    let f = fx(PLATFORM);
    let md = f.hover("step hold = Rooms.holdRoom", "hold");
    assert!(md.contains("step 1 of 2"), "{md}");
    assert!(md.contains("Rooms.releaseRoom(id: hold.id)"), "{md}");
    assert!(md.contains("hold: Hold"), "{md}");
    let md = f.hover("step charge = Billing.charge", "charge");
    assert!(md.contains("step 2 of 2"), "{md}");
    assert!(md.contains("the last step"), "{md}");
    // The compensation reads its own step.
    let ctx = "compensate Rooms.releaseRoom(id: hold.id)";
    let md = f.hover(ctx, "hold");
    assert!(md.contains("step 1 of 2"), "{md}");
    assert_eq!(f.def_line(ctx, "hold"), f.line_of("step hold = Rooms"));
    // A later step reads an earlier one.
    let ctx = "Billing.charge(body: { holdId: hold.id";
    assert_eq!(f.def_line(ctx, "hold.id"), f.line_of("step hold = Rooms"));
}

#[test]
fn the_call_of_a_step_leads_to_the_service_the_endpoint_and_the_parameters() {
    let f = fx(PLATFORM);
    let ctx = "Rooms.holdRoom(body: { roomId: body.roomId })";
    let md = f.hover(ctx, "Rooms");
    assert!(md.contains("service Rooms"), "{md}");
    assert_eq!(f.def_line(ctx, "Rooms"), f.line_of("service Rooms"));
    let md = f.hover(ctx, "holdRoom");
    assert!(md.contains("holdRoom"), "{md}");
    assert_eq!(
        f.def_line(ctx, "holdRoom"),
        f.line_of("holdRoom(body: HoldRequest)")
    );
    // The argument names a parameter of the callee; the object names fields of its type.
    assert_eq!(
        f.def_line(ctx, "body"),
        f.line_of("holdRoom(body: HoldRequest)")
    );
    let md = f.hover(ctx, "roomId");
    assert!(md.contains("roomId: uuid"), "{md}");
    // `body` on the right is the parameter of the saga.
    let md = f.hover("roomId: body.roomId", "body");
    assert!(md.contains("body"), "{md}");
    assert_eq!(
        f.def_line("roomId: body.roomId", "body"),
        f.line_of("checkout(body: HoldRequest)")
    );
}

#[test]
fn the_words_of_a_saga_have_hover() {
    let f = fx(PLATFORM);
    let md = f.hover("saga post \"/\" checkout", "saga");
    assert!(md.contains("generated"), "{md}");
    let md = f.hover("step hold = Rooms.holdRoom", "step");
    assert!(md.contains("success value"), "{md}");
    let md = f.hover("compensate Rooms.releaseRoom", "compensate");
    assert!(md.contains("undoes the step"), "{md}");
    let md = f.hover("timeout minutes(5)", "timeout");
    assert!(md.contains("last step"), "{md}");
    let md = f.hover("timeout minutes(5)", "minutes");
    assert!(md.contains("duration"), "{md}");
}

#[test]
fn the_lines_of_a_saga_example_lead_to_the_steps() {
    let f = fx(PLATFORM);
    let ctx = "given step hold = RoomFull { capacity: 2 }";
    let md = f.hover(ctx, "step");
    assert!(md.contains("success value"), "{md}");
    let md = f.hover(ctx, "hold");
    assert!(md.contains("step 1 of 2"), "{md}");
    assert_eq!(f.def_line(ctx, "hold"), f.line_of("step hold = Rooms"));
    let md = f.hover(ctx, "RoomFull");
    assert!(md.contains("RoomFull"), "{md}");
    let md = f.hover("given undo hold = ok", "undo");
    assert!(md.contains("compensation"), "{md}");
    let md = f.hover("given step charge = unavailable", "unavailable");
    assert!(md.contains("cannot be reached"), "{md}");
    let ctx = "expect compensated hold";
    let md = f.hover(ctx, "compensated");
    assert!(md.contains("undid"), "{md}");
    assert_eq!(f.def_line(ctx, "hold"), f.line_of("step hold = Rooms"));
    let md = f.hover("expect stuck", "stuck");
    assert!(md.contains("stopped"), "{md}");
}

// ---- completion: annotations -----------------------------------------------------------------

#[test]
fn annotations_are_offered_where_they_may_stand() {
    let l = at("@§topic(\"guests.stage.v1\")");
    has(
        &l,
        &[
            "retry",
            "deadLetter",
            "ordered",
            "topic",
            "retain",
            "timeout",
            "slo",
            "limit",
            "audited",
        ],
    );
    lacks(&l, &["idempotent", "pii"]);
    let l = at("password: string @§secret");
    has(&l, &["secret", "pii", "visible", "tenant"]);
    lacks(&l, &["retry", "idempotent"]);
    let l = labels(&with(
        "  stampedAt: datetime\n",
        "  stampedAt: datetime @§\n",
    ));
    has(&l, &["pii", "deprecated"]);
    let l = at("  @§limit(10, per: minute");
    has(&l, &["idempotent", "limit", "timeout", "slo", "audited"]);
    lacks(&l, &["retry", "pii"]);
}

#[test]
fn the_arguments_of_an_annotation_before_a_declaration_are_reached() {
    let l = labels(&with("@auth(bearer)", "@auth(§bearer)"));
    has(&l, &["bearer", "basic", "none", "apiKey"]);
}

#[test]
fn retry_slo_limit_retain_and_timeout_offer_their_names_and_values() {
    let l = at("@retry(§max: 5, backoff: exponential)");
    assert_eq!(l, ["max", "backoff"]);
    let l = at("@retry(max: 5, backoff: §exponential)");
    assert_eq!(l, ["exponential", "fixed"]);
    let l = at("@slo(§p95: seconds(1), errors: 1)");
    assert_eq!(l, ["p50", "p90", "p95", "p99", "errors"]);
    let l = at("@slo(p95: §seconds(1), errors: 1)");
    has(&l, &["ms", "seconds", "minutes", "hours", "days"]);
    lacks(&l, &["len", "has"]);
    let l = at("@slo(p95: seconds(1), errors: §1)");
    lacks(&l, &["ms", "seconds"]);
    let l = at("@limit(10, §per: minute, by: user)");
    assert_eq!(l, ["per", "by"]);
    let l = at("@limit(10, per: §minute, by: user)");
    assert_eq!(l, ["second", "minute", "hour", "day"]);
    let l = at("@limit(10, per: minute, by: §user)");
    assert_eq!(l, ["user", "tenant", "ip"]);
    let l = at("@timeout(§seconds(5))");
    has(&l, &["seconds", "ms", "minutes"]);
    lacks(&l, &["len"]);
    let l = at("@retain(§days(30), since: checkedOutAt, then: anonymize)");
    has(&l, &["since", "then"]);
    let l = at("@retain(days(30), since: §checkedOutAt, then: anonymize)");
    assert_eq!(l, ["heldSince", "checkedOutAt"]);
    let l = at("@retain(days(30), since: checkedOutAt, then: §anonymize)");
    assert_eq!(l, ["delete", "anonymize"]);
}

#[test]
fn a_visible_expression_completes_with_the_fields_the_caller_and_now() {
    let l = at("@visible(when: §user.id");
    has(&l, &["ownerId", "nights", "user", "now", "len", "true"]);
    let l = at("@visible(when: user.§id");
    has(&l, &["id", "roles", "tenantId"]);
    lacks(&l, &["ownerId"]);
    let l = at("@visible(§when: user.id");
    assert_eq!(l, ["when"]);
    let l = at("\"support\" in user.§roles");
    has(&l, &["id", "roles"]);
}

// ---- completion: derived fields --------------------------------------------------------------

#[test]
fn a_derived_field_completes_with_the_scope_of_an_invariant() {
    let l = at("total: int = §nights * rate - discount");
    has(&l, &["nights", "rate", "discount", "len", "sum", "true"]);
    lacks(&l, &["now", "user"]);
    let l = at("total: int = nights * §rate - discount");
    has(&l, &["nights", "rate"]);
    // A default keeps its own words.
    let l = at("stage: Stage = §.open");
    has(&l, &[".open", ".closed", "nights"]);
    let l = at("stage: Stage = .§open");
    has(&l, &["open", "held", "expired", "closed"]);
    lacks(&l, &["nights"]);
}

// ---- completion: flows and transitions -------------------------------------------------------

#[test]
fn a_flow_offers_after_emits_and_the_flag() {
    let l = at("flow held -> expired §after hours(24) emits StageExpired");
    assert_eq!(l, ["after", "emits", "when"]);
    let l = at("flow held -> expired after §hours(24)");
    has(&l, &["hours", "days", "minutes"]);
    let l = at("flow held -> expired after hours(24) §emits StageExpired");
    has(&l, &["emits", "when"]);
    let l = at("flow held -> expired after hours(24) emits §StageExpired");
    has(&l, &["StageExpired"]);
    lacks(&l, &["Guest"]);
    let l = labels(&with("emits StageExpired\n", "emits StageExpired §\n"));
    assert_eq!(l, ["when"]);
}

#[test]
fn a_transition_offers_since_and_the_datetime_fields_of_the_fact() {
    let l = at("held -> expired §since guest.heldSince");
    assert_eq!(l, ["since", "when"]);
    let l = at("expired since §guest.heldSince");
    assert_eq!(l, ["guest"]);
    let l = at("expired since guest.§heldSince");
    has(&l, &["heldSince", "checkedOutAt"]);
    lacks(&l, &["nights", "stage", "name"]);
}

// ---- completion: flags -----------------------------------------------------------------------

#[test]
fn the_flag_suffix_is_offered_after_every_statement_that_may_have_it() {
    let l = at("open -> closed §when flag(\"shortcut\")");
    has(&l, &["after", "emits", "when"]);
    let l = at("open -> closed when §flag(\"shortcut\")");
    has(
        &l,
        &["flag", "flag(\"shortcut\")", "flag(\"strictTotals\")"],
    );
    let l = at("when flag(§\"shortcut\")");
    has(&l, &["\"shortcut\"", "\"frontDesk\"", "\"holdCheck\""]);
    let l = at("message \"no negative total\" §when flag(\"strictTotals\")");
    assert_eq!(l, ["when"]);
    let l = at("rule positive: total >= 0 §message");
    has(&l, &["message", "when", "in"]);
    let l =
        at("rule positive: total >= 0 message \"no negative total\" when §flag(\"strictTotals\")");
    has(&l, &["flag(\"keepNights\")"]);
    let l = at("in user.roles §when flag(\"frontDesk\")");
    has(&l, &["when", "message"]);
    let l = at("in user.roles when §flag(\"frontDesk\")");
    has(&l, &["flag(\"frontDesk\")"]);
    let l = at("else NotFound §when flag(\"holdCheck\")");
    has(&l, &["when", "message"]);
    let l = at("else NotFound when §flag(\"holdCheck\")");
    has(&l, &["flag(\"holdCheck\")"]);
    let l = at("old(guest.nights) §when flag(\"keepNights\")");
    has(&l, &["when", "message"]);
}

#[test]
fn flag_names_are_offered_inside_the_quotes() {
    let names = [
        "shortcut",
        "strictTotals",
        "frontDesk",
        "holdCheck",
        "keepNights",
    ];
    let l = at("closed when flag(\"sh§ortcut\")");
    has(&l, &names);
    let l = at("given flag \"§shortcut\"");
    has(&l, &names);
    let l = at("given §flag \"shortcut\"");
    has(&l, &["flag", "step", "undo", "guest"]);
    let l = at("given flag §\"shortcut\"");
    has(&l, &["\"shortcut\"", "\"keepNights\""]);
    let l = at("given flag \"keepNights\" §off");
    assert_eq!(l, ["off"]);
}

// ---- completion: events in examples ----------------------------------------------------------

#[test]
fn the_expect_lines_of_an_example_offer_their_words() {
    let l = at("expect §emitted StageExpired");
    has(
        &l,
        &[
            "emitted",
            "not",
            "compensated",
            "stuck",
            "rejected",
            "Notifier",
        ],
    );
    let l = at("expect emitted §StageExpired");
    has(&l, &["StageExpired"]);
    lacks(&l, &["Guest"]);
    let l = at("expect Notifier.§notify called once");
    assert_eq!(l, ["notify"]);
    let l = at("expect Notifier.notify §called once");
    has(&l, &["called", "not"]);
    let l = at("expect Notifier.notify called §once");
    assert_eq!(l, ["once"]);
}

// ---- completion: sagas -----------------------------------------------------------------------

#[test]
fn a_saga_offers_step_timeout_and_compensate() {
    let l = at("    §step hold = Rooms.holdRoom");
    has(&l, &["step", "timeout"]);
    let l = at("    §step charge = Billing.charge");
    has(&l, &["step", "timeout"]);
    lacks(&l, &["compensate"]);
    let l = at("    §timeout minutes(5)");
    has(&l, &["step", "timeout", "compensate"]);
    let l = at("timeout §minutes(5)");
    has(&l, &["minutes", "hours", "days"]);
    lacks(&l, &["body"]);
}

#[test]
fn a_saga_step_offers_the_services_endpoints_and_parameters_it_may_call() {
    let l = at("step charge = §Billing.charge(");
    has(&l, &["Rooms", "Billing", "Checkout"]);
    let l = at("step hold = Rooms.§holdRoom(body");
    has(&l, &["holdRoom", "releaseRoom"]);
    lacks(&l, &["watch"]);
    let l = items("Billing.§charge(body: {");
    let names: Vec<&str> = l.iter().map(|i| i.label.as_str()).collect();
    assert!(
        names.contains(&"charge") && names.contains(&"loose"),
        "{names:?}"
    );
    let loose = l.iter().find(|i| i.label == "loose").unwrap();
    assert!(loose.detail.as_deref().unwrap().contains("E1202"));
    let charge = l.iter().find(|i| i.label == "charge").unwrap();
    assert!(charge.sort_text < loose.sort_text);
    assert_eq!(charge.insert_text.as_deref(), Some("charge(body: ${1})"));
    let l = at("Rooms.holdRoom(§body: {");
    assert_eq!(l, ["body"]);
    let l = at("compensate §Rooms.releaseRoom");
    has(&l, &["Rooms", "Billing"]);
}

#[test]
fn an_argument_reads_the_parameters_and_the_earlier_steps_only() {
    let l = at("Billing.charge(body: §{ holdId: hold.id");
    has(&l, &["body", "hold", "len"]);
    lacks(&l, &["charge", "now", "user"]);
    // A compensation reads its own step.
    let l = at("Rooms.releaseRoom(id: hold.§id)");
    assert_eq!(l, ["id"]);
    let l = at("Rooms.releaseRoom(id: §hold.id)");
    has(&l, &["hold", "body"]);
}

#[test]
fn a_saga_after_an_endpoint_without_a_block_is_still_a_saga() {
    let src = "model M { id: uuid }\nservice S at \"/s\" {\n  @idempotent\n  post \"/x\" x(id: uuid) -> M\n  saga post \"/\" s(id: uuid) -> M {\n    §step a = S.x(id: id)\n    timeout minutes(1)\n  }\n}\n";
    let l = labels(src);
    has(&l, &["step", "timeout"]);
    lacks(&l, &["get", "post"]);
}

#[test]
fn a_saga_may_call_the_services_of_the_packages_it_consumes() {
    let tmp = tempfile::tempdir().unwrap();
    let app = "model A { id: uuid }\nservice App at \"/app\" {\n  saga post \"/\" s(id: uuid) -> A {\n    step x = §Iam.mk(id: id)\n    timeout minutes(1)\n  }\n}\n";
    for (p, t) in [
        (
            "veld.toml",
            "[workspace]\nname = \"p\"\nmembers = [\"iam\", \"app\", \"other\"]\n",
        ),
        ("iam/veld.toml", "[service]\ncontracts = \".\"\n"),
        ("other/veld.toml", "[service]\ncontracts = \".\"\n"),
        (
            "app/veld.toml",
            "[service]\ncontracts = \".\"\nconsumes = [\"iam\"]\n",
        ),
        (
            "iam/u.veld",
            "model U { id: uuid }\nservice Iam at \"/iam\" {\n  @idempotent\n  post \"/u\" mk(id: uuid) -> U\n}\n",
        ),
        (
            "other/o.veld",
            "model O { id: uuid }\nservice Other at \"/o\" {\n  @idempotent\n  post \"/o\" mk2(id: uuid) -> O\n}\n",
        ),
    ] {
        let path = tmp.path().join(p);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, t).unwrap();
    }
    let at_caret = app.find(CARET).unwrap();
    let path = tmp.path().join("app/app.veld");
    fs::write(&path, app.replace(CARET, "")).unwrap();
    let a = Workspace::new(Some(tmp.path().to_path_buf())).analyze(None);
    let file = a.file_for(&path).unwrap();
    let l: Vec<String> = complete::complete(&a, file, at_caret)
        .into_iter()
        .map(|i| i.label)
        .collect();
    has(&l, &["Iam", "App"]);
    lacks(&l, &["Other"]);
}

// ---- the words of the table ------------------------------------------------------------------

#[test]
fn the_words_the_platform_adds_are_in_the_table_of_words() {
    for name in [
        "after",
        "emits",
        "since",
        "flag",
        "off",
        "saga",
        "step",
        "compensate",
        "timeout",
    ] {
        let w = words::word(name).unwrap();
        assert!(!w.meaning.is_empty() && !w.signature.is_empty(), "{name}");
    }
}

// ---- the outline -----------------------------------------------------------------------------

#[test]
fn the_outline_lists_the_steps_of_a_saga_and_the_expression_of_a_derived_field() {
    let f = fx(PLATFORM);
    let syms = outline::document_symbols(&f.a, f.file);
    let svc = syms.iter().find(|s| s.name == "Checkout").unwrap();
    let saga = &svc.children.as_ref().unwrap()[0];
    assert_eq!(saga.name, "checkout");
    assert!(
        saga.detail.as_deref().unwrap().starts_with("saga "),
        "{saga:?}"
    );
    let kids = saga.children.as_ref().unwrap();
    let names: Vec<&str> = kids.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(names, ["hold", "charge", "timeout"]);
    assert_eq!(
        kids[0].detail.as_deref(),
        Some("Rooms.holdRoom, undone by Rooms.releaseRoom")
    );
    assert_eq!(kids[1].detail.as_deref(), Some("Billing.charge"));
    assert_eq!(kids[2].detail.as_deref(), Some("minutes(5)"));
    assert_eq!(kids[0].kind, SymbolKind::FUNCTION);

    let guest = syms.iter().find(|s| s.name == "Guest").unwrap();
    let total = guest
        .children
        .as_ref()
        .unwrap()
        .iter()
        .find(|k| k.name == "total")
        .unwrap();
    assert_eq!(
        total.detail.as_deref(),
        Some(": int = nights * rate - discount")
    );
    let guests = syms.iter().find(|s| s.name == "Guests").unwrap();
    let expire = guests
        .children
        .as_ref()
        .unwrap()
        .iter()
        .find(|k| k.name == "expire")
        .unwrap();
    let t = &expire.children.as_ref().unwrap()[1];
    assert_eq!(
        t.detail.as_deref(),
        Some("held -> expired since guest.heldSince")
    );
}

// ---- semantic tokens -------------------------------------------------------------------------

#[test]
fn the_platform_words_are_tokens() {
    let f = fx(PLATFORM);
    let toks = absolute(&f.a, f.file);
    let col = |line: u32, word: &str| -> u32 {
        let text = f.text.lines().nth(line as usize).unwrap();
        u32::try_from(text.find(word).unwrap()).unwrap()
    };
    let is_token = |needle: &str, word: &str, ty: u32| {
        let line = f.line_of(needle);
        let c = col(line, word);
        let len = u32::try_from(word.len()).unwrap();
        assert!(
            toks.iter()
                .any(|t| t.0 == line && t.1 == c && t.2 == len && t.3 == ty),
            "`{word}` in `{needle}` is not a token of type {ty}"
        );
    };
    is_token("flow held -> expired after", "after", 9);
    is_token("flow held -> expired after", "emits", 9);
    is_token("flow held -> expired after", "flow", 9);
    is_token("expired since guest.heldSince", "since", 9);
    is_token("saga post \"/\" checkout", "saga", 9);
    is_token("step hold = Rooms.holdRoom", "step", 9);
    is_token("step hold = Rooms.holdRoom", "compensate", 9);
    is_token("timeout minutes(5)", "timeout", 9);
    is_token("expect emitted StageExpired", "emitted", 9);
    is_token("given step charge = unavailable", "unavailable", 9);
    is_token("expect compensated hold", "compensated", 9);
    is_token("step hold = Rooms.holdRoom", "Rooms", 0);
    is_token("total: int = nights * rate - discount", "nights", 3);
    // The name of a step is a variable, written where it is declared.
    let line = f.line_of("step hold = Rooms.holdRoom");
    let c = col(line, "hold");
    assert!(
        toks.iter()
            .any(|t| t.0 == line && t.1 == c && t.3 == 8 && t.4 & 1 == 1),
        "the name of a step is a declared variable"
    );
    let mut prev_end = (0, 0);
    for t in &toks {
        assert!((t.0, t.1) >= prev_end, "tokens overlap at {t:?}");
        prev_end = (t.0, t.1 + t.2);
    }
}
