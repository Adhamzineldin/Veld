//! Message catalogs (`spec/platform.md` section 22): which language an answer is written in, and
//! the text of one message in it. The language is chosen from `Accept-Language` as
//! `veld_rules::messages::choose_language` does (the goldens of `tests/wire/messages` hold both);
//! a message is written in the catalog's text when the chosen catalog has its key, and in the
//! contract's text otherwise.

#![allow(dead_code)]

// @if messages_server
use serde_json::Value;
// @end

/// The catalogs of one member and the keys of its rules, as the generated code embeds them.
#[derive(Debug, Clone, Copy)]
pub struct Catalogs {
    /// The catalogs: language tag as the file is named, then message key and text, sorted.
    pub languages: &'static [(&'static str, &'static [(&'static str, &'static str)])],
    /// The `messageKey` of every rule of the member, by rule id, sorted by id.
    pub keys: &'static [(&'static str, &'static str)],
    /// The key of each `forbid` that has a message: the policy id, the number of the `forbid`
    /// (counting every `forbid` of the policy from 1), the key; sorted.
    pub denials: &'static [(&'static str, usize, &'static str)],
    /// The four fixed keys: `veld/transition`, `veld/transition-not-due`, `veld/version`,
    /// `veld/not-permitted`.
    pub fixed: [&'static str; 4],
}

impl Catalogs {
    /// The language tags of the catalogs.
    #[must_use]
    pub fn tags(&self) -> Vec<&'static str> {
        self.languages.iter().map(|(tag, _)| *tag).collect()
    }

    /// The text of `key` in the catalog `language`; `None` for a catalog without the key.
    #[must_use]
    pub fn text(&self, language: &str, key: &str) -> Option<&'static str> {
        let (_, entries) = self.languages.iter().find(|(tag, _)| *tag == language)?;
        entries.iter().find(|(k, _)| *k == key).map(|(_, text)| *text)
    }

    /// The `messageKey` of a violation of `rule`: the key of its rule id; `None` for a rule of another
    /// member. A denial and a move that is not due carry their key from where they are made (see
    /// [`Catalogs::denial_key`]): the key is never recovered from a message.
    #[must_use]
    pub fn key_of(&self, rule: &str) -> Option<&'static str> {
        self.keys.binary_search_by(|(id, _)| (*id).cmp(rule)).ok().map(|i| self.keys[i].1)
    }

    /// The key of a denial by the policy `policy`: that of the `forbid` number `forbid` (from 1) when
    /// the denial came from a `forbid` with a message, else `veld/not-permitted`.
    #[must_use]
    pub fn denial_key(&self, policy: &str, forbid: Option<usize>) -> &'static str {
        forbid
            .and_then(|n| self.denials.iter().find(|(id, k, _)| *id == policy && *k == n))
            .map_or(self.fixed[3], |(_, _, key)| *key)
    }
}

/// The language tags of an `Accept-Language` value, lower case, best first: `*`, a quality of `0`
/// or one that is not a number from 0 to 1, and a tag that is not a language range are dropped
/// (`veld_rules::messages::accepted_languages`).
#[must_use]
pub fn accepted_languages(header: &str) -> Vec<String> {
    let mut entries: Vec<(f64, String)> = Vec::new();
    for item in header.split(',') {
        let mut parts = item.split(';');
        let tag = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
        let Some(quality) = quality(parts) else {
            continue;
        };
        if quality > 0.0 && is_range(&tag) {
            entries.push((quality, tag));
        }
    }
    entries.sort_by(|a, b| b.0.total_cmp(&a.0));
    entries.into_iter().map(|(_, tag)| tag).collect()
}

fn quality<'a>(params: impl Iterator<Item = &'a str>) -> Option<f64> {
    for p in params {
        let p = p.trim();
        let Some((name, value)) = p.split_once('=') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("q") {
            let q: f64 = value.trim().parse().ok()?;
            return (0.0..=1.0).contains(&q).then_some(q);
        }
    }
    Some(1.0)
}

fn is_range(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let primary = parts.next().is_some_and(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_lowercase()));
    primary && parts.all(|s| (1..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

/// The first language of `header`, in order of preference, for which `available` has a catalog. A tag
/// matches a catalog of the same tag, and then one of its primary language (`pt-br` matches `pt-br`,
/// then `pt`); `pt` does **not** match a catalog `pt-br`. `None` for no header, a header with nothing
/// usable and a header that matches nothing: the contract's text is used.
#[must_use]
pub fn choose_language(header: Option<&str>, available: &[&str]) -> Option<String> {
    let wanted = accepted_languages(header?);
    wanted.iter().find_map(|tag| {
        let primary = tag.split('-').next().unwrap_or(tag);
        [tag.as_str(), primary].into_iter().find(|t| available.contains(t)).map(str::to_owned)
    })
}

/// The text of `key` for `language`: the catalog's, or `default` (and no language) when there is no
/// language or the catalog lacks the key.
#[must_use]
pub fn catalog_text(catalogs: &Catalogs, language: Option<&str>, key: &str, default: &str) -> (String, Option<String>) {
    match language.and_then(|l| catalogs.text(l, key).map(|t| (l, t))) {
        Some((l, text)) => (text.to_string(), Some(l.to_string())),
        None => (default.to_string(), None),
    }
}
// @if messages_server

/// Writes the violations of a problem document in the language of `accept`: each gets its
/// `messageKey`, and its `message` is the catalog's text when the chosen catalog has the key (an
/// evaluation error keeps its text and gets only the key). The issues of a `422` that follow their
/// violations and the `message` of a `Forbidden` say the same. `None` when the document has no
/// violations (it is left as it is); else the language of the catalog that a message came from, if
/// one did.
pub fn localize(catalogs: &Catalogs, accept: Option<&str>, doc: &mut Value) -> Option<Option<String>> {
    let language = choose_language(accept, &catalogs.tags());
    let violations = doc.get_mut("violations")?.as_array_mut()?;
    let mut changed: Vec<(String, String)> = Vec::new();
    let mut texts: Vec<Option<String>> = Vec::new();
    let mut used = None;
    for v in violations.iter_mut() {
        let Some(obj) = v.as_object_mut() else {
            texts.push(None);
            continue;
        };
        let rule = obj.get("rule").and_then(Value::as_str).unwrap_or_default().to_string();
        let message = obj.get("message").and_then(Value::as_str).unwrap_or_default().to_string();
        // A violation that was made with its key (a denial, a move that is not due) keeps it.
        let made = obj.get("messageKey").and_then(Value::as_str).map(str::to_string);
        let Some(key) = made.or_else(|| catalogs.key_of(&rule).map(str::to_string)) else {
            texts.push(None);
            continue;
        };
        let key = key.as_str();
        obj.insert("messageKey".to_string(), Value::from(key));
        let translated = if obj.contains_key("error") { None } else { language.as_deref().and_then(|l| catalogs.text(l, key)) };
        if let Some(text) = translated {
            obj.insert("message".to_string(), Value::from(text));
            changed.push((message, text.to_string()));
            used = language.clone();
        }
        texts.push(translated.map(str::to_string));
    }
    let data = doc.get_mut("data").and_then(Value::as_object_mut);
    if let Some(data) = data {
        if let Some(issues) = data.get_mut("issues").and_then(Value::as_array_mut) {
            if issues.len() == texts.len() {
                for (issue, text) in issues.iter_mut().zip(&texts) {
                    if let (Some(text), Some(obj)) = (text, issue.as_object_mut()) {
                        obj.insert("message".to_string(), Value::from(text.as_str()));
                    }
                }
            }
        }
        let said = data.get("message").and_then(Value::as_str).map(str::to_string);
        if let Some((_, new)) = said.and_then(|said| changed.iter().find(|(old, _)| *old == said)) {
            data.insert("message".to_string(), Value::from(new.as_str()));
        }
    }
    Some(used)
}
// @end
