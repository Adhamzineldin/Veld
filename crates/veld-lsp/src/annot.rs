//! What each annotation does, in one or two lines, and the words that its arguments take. The
//! targets, the usage and the shape come from the language table (`veld_compiler::language`);
//! this table only adds the meaning, so a name is never listed twice for its places.

/// What an annotation does, for hover. `None` only for a name the language does not have.
#[must_use]
pub fn note(name: &str) -> Option<&'static str> {
    Some(match name {
        "auth" => "How the caller proves who it is. `none` makes the endpoint public.",
        "middleware" => "The middleware that wraps the handler, by name, in order.",
        "deprecated" => {
            "Marks the declaration as deprecated; the message is shown to users of generated code."
        }
        "min" => "The least value (or length) that validation accepts.",
        "max" => "The greatest value (or length) that validation accepts.",
        "length" => "The least and the greatest length of a string or a list.",
        "pattern" => "A regular expression that the whole string must match.",
        "format" => "A well-known format that a string must have.",
        "readonly" => "The field is set by the server: a client does not send it.",
        "wire" => "The name of the field on the wire, when it is not the name in the contract.",
        "example" => "An example value, used in the documentation and in the OpenAPI export.",
        "discriminator" => "The property that tells the arms of a union apart on the wire.",
        "query" => "The parameter is read from the query string.",
        "header" => "The parameter is read from this header.",
        "topic" => "The name of the topic that the channel is published to.",
        "retry" => {
            "How often a consumer retries a failed delivery (`max`), and how long it waits between tries (`backoff`: `fixed` or `exponential`)."
        }
        "deadLetter" => {
            "A delivery that still fails after its retries goes to a dead-letter topic instead of being lost."
        }
        "ordered" => "Events with one key are delivered in the order they were published.",
        "rollout" => "`@rollout(audit)`: the rule is evaluated and reported, but it never rejects.",
        "version" => {
            "The version of the model: a response that is such a model carries `ETag`, and an endpoint whose first fact is one compares `If-Match` with it (`412 PreconditionFailed` when they differ)."
        }
        "idempotent" => {
            "A request with the key in the header (`Idempotency-Key` unless `header:` names another) is answered once: the stored answer is sent again for the same parameters, and `409 Conflict` for other parameters or a request still running. `required: true` makes the header mandatory."
        }
        "timeout" => {
            "The deadline of the endpoint, or of every endpoint of the service: a constant duration, after which the call is answered `504`."
        }
        "slo" => {
            "The service levels the endpoint promises: latency percentiles (`p50` to `p99`, durations) and the share of failures (`errors`, in percent). `veld check` and the metrics read them."
        }
        "pii" => {
            "The field holds personal data. `veld export retention` lists it, and `@retain ... then: anonymize` clears it."
        }
        "secret" => "The field holds a secret: it never appears in a log, an example or an export.",
        "retain" => {
            "How long a model is kept: after `days(n)` from the `since` field the application deletes it or anonymizes its `@pii` fields (`then:`). Veld deletes nothing itself."
        }
        "visible" => {
            "The field is sent to a caller only when the expression is true. It sees the fields of the declaration, the caller under the name of the principal, and `now`. It fails closed: a caller who cannot be told gets no field."
        }
        "tenant" => {
            "The field names the tenant that owns the value: the server filters on it and a caller sees only its own tenant."
        }
        "audited" => {
            "Every call is written to the audit log with the caller, the time and the outcome."
        }
        "agent" => {
            "`@agent(hidden)`: `veld export mcp` leaves the endpoint out of the tools it offers an AI agent. It is no access control: whoever may call the endpoint still may."
        }
        "limit" => {
            "A rate limit: at most `n` calls per `second`, `minute`, `hour` or `day`, counted `by` the user, the tenant or the IP address."
        }
        _ => return None,
    })
}

/// The words after `per:` of `@limit`.
pub const LIMIT_PERIODS: [&str; 4] = ["second", "minute", "hour", "day"];

/// The words after `by:` of `@limit`.
pub const LIMIT_KEYS: [&str; 3] = ["user", "tenant", "ip"];

/// The argument names of `@slo`.
pub const SLO_NAMES: [&str; 5] = ["p50", "p90", "p95", "p99", "errors"];

/// The words after `backoff:` of `@retry`.
pub const BACKOFFS: [&str; 2] = ["exponential", "fixed"];

/// The words after `then:` of `@retain`.
pub const RETAIN_THEN: [&str; 2] = ["delete", "anonymize"];

/// What one argument position of an annotation takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slot {
    /// A name of an argument is expected (`max`, `per`), from the list.
    Names(&'static [&'static str]),
    /// One of these words is the value.
    Words(&'static [&'static str]),
    /// A duration: `seconds(2)`, `ms(300)`.
    Duration,
    /// A datetime or date field of the model that the annotation is on.
    DateField,
    /// A rule expression (`@visible`).
    Expression,
    /// A number or a literal: nothing to offer.
    Nothing,
}

/// What follows `name:` in the argument `arg` of annotation `ann`.
#[must_use]
pub fn value_slot(ann: &str, arg: &str) -> Slot {
    match (ann, arg) {
        ("retry", "backoff") => Slot::Words(&BACKOFFS),
        ("limit", "per") => Slot::Words(&LIMIT_PERIODS),
        ("limit", "by") => Slot::Words(&LIMIT_KEYS),
        ("slo", "errors") | ("retry", "max") => Slot::Nothing,
        ("slo", _) => Slot::Duration,
        ("retain", "since") => Slot::DateField,
        ("retain", "then") => Slot::Words(&RETAIN_THEN),
        ("visible", "when") => Slot::Expression,
        ("idempotent", "required") => Slot::Words(&["true", "false"]),
        _ => Slot::Nothing,
    }
}

/// The argument names that an annotation takes, or what its first argument is.
#[must_use]
pub fn name_slot(ann: &str) -> Slot {
    match ann {
        "retry" => Slot::Names(&["max", "backoff"]),
        "slo" => Slot::Names(&SLO_NAMES),
        "limit" => Slot::Names(&["per", "by"]),
        "retain" => Slot::Names(&["since", "then"]),
        "visible" => Slot::Names(&["when"]),
        "idempotent" => Slot::Names(&["header", "required"]),
        "length" => Slot::Names(&["min", "max"]),
        "timeout" => Slot::Duration,
        _ => Slot::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use veld_compiler::language;

    use super::*;

    #[test]
    fn every_annotation_of_the_language_has_a_note() {
        for a in language::ANNOTATIONS {
            assert!(note(a.name).is_some(), "no note for @{}", a.name);
        }
        assert!(note("nope").is_none());
    }

    #[test]
    fn the_value_of_an_argument_is_known_by_its_name() {
        assert_eq!(value_slot("limit", "per"), Slot::Words(&LIMIT_PERIODS));
        assert_eq!(value_slot("slo", "p99"), Slot::Duration);
        assert_eq!(value_slot("slo", "errors"), Slot::Nothing);
        assert_eq!(value_slot("visible", "when"), Slot::Expression);
        assert_eq!(value_slot("retain", "since"), Slot::DateField);
    }
}
