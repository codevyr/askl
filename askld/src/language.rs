//! THE LANGUAGE AS THE EDITOR LOADS IT (`GET /v1/language`).
//!
//! One document: the words of the language, each with its kind, straight
//! from the one word list ([`crate::verb::words`]); and the editor's
//! highlighting grammar, a Monarch definition (Monaco's `IMonarchLanguage`)
//! as JSON: regexes as strings, actions as objects, no functions.
//!
//! The grammar's RULES are a checked-in file, `askld/language/monarch.json`,
//! that spells no word of the language.  The words come in here, ONE ARRAY
//! ATTRIBUTE PER KIND OF WORD, `<kind>Words` (`relationshipWords`,
//! `logicalWords`, …), beside `anyKinds`, the kinds `any( … )` cancels.  A
//! rule names an array by Monarch's own means, a `cases` guard
//! (`"@relationshipWords": "keyword"`); a rule that must also see what
//! follows the word (`calls` is a word in `forced(calls)`, a name in
//! `calls=1`) names it in its regex, `@relationshipWords\b(?!\s*=)`, and
//! since Monarch splices only string attributes into a regex, the document
//! splices the array's alternation in ([`splice`]).
//!
//! A word added to the list is in the document with no other edit; a kind
//! of word added to the language needs a rule that colours it, or the test
//! that every array is named by a rule fails.

use crate::verb::words::{words, WordKind};
use crate::verb::Kind;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// The rules of the highlighting grammar, without the words.
const RULES: &str = include_str!("../language/monarch.json");

/// A JSON value that keeps an object's keys in the order written: Monarch
/// tries the guards of a `cases` object in that order, and starts in the
/// tokenizer's first state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Json {
    Null,
    Bool(bool),
    Number(serde_json::Number),
    String(String),
    Array(Vec<Json>),
    Object(IndexMap<String, Json>),
}

/// One word of the language, as the document serves it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ServedWord {
    pub text: &'static str,
    /// [`WordKind::name`]: `type`, `project`, `package`, `relationship`,
    /// `source`, `hiding`, `statement`, `logical`, `set`, `layerLiteral`.
    pub kind: &'static str,
}

/// The document `GET /v1/language` answers.
#[derive(Clone, Debug, Serialize)]
pub struct Document {
    /// Every word of the language, in the order of the list.
    pub words: Vec<ServedWord>,
    /// The highlighting grammar, its word arrays filled from `words`.
    pub monarch: Json,
}

/// The document, built once.
pub fn document() -> &'static Document {
    static DOCUMENT: LazyLock<Document> = LazyLock::new(build);
    &DOCUMENT
}

/// The name of the array attribute that holds the words of `kind`.
fn attribute(kind: WordKind) -> String {
    format!("{}Words", kind.name())
}

/// The attribute that holds the kinds `any( … )` cancels.
const ANY_KINDS: &str = "anyKinds";

/// The arrays the document fills, by attribute name, in the order of the
/// list: one per kind of word, then [`ANY_KINDS`].
fn filled() -> IndexMap<String, Vec<&'static str>> {
    let mut arrays: IndexMap<String, Vec<&'static str>> = IndexMap::new();
    for word in words() {
        arrays
            .entry(attribute(word.kind()))
            .or_default()
            .push(word.text);
    }
    arrays.insert(
        ANY_KINDS.to_string(),
        Kind::CANCELLED_BY_ANY
            .iter()
            .map(|kind| kind.word())
            .collect(),
    );
    arrays
}

fn build() -> Document {
    let Json::Object(mut monarch) = serde_json::from_str(RULES).expect("monarch.json is JSON")
    else {
        panic!("monarch.json is a JSON object");
    };
    // The arrays go in before the tokenizer, beside the rules' own
    // attributes.
    let at = monarch.get_index_of("tokenizer").unwrap_or(monarch.len());
    for (offset, (name, list)) in filled().into_iter().enumerate() {
        assert!(
            !monarch.contains_key(&name),
            "monarch.json writes `{name}`, which the document fills from the word list"
        );
        let list = list
            .into_iter()
            .map(|text| Json::String(text.to_string()))
            .collect();
        monarch.shift_insert(at + offset, name, Json::Array(list));
    }
    let arrays = string_arrays(&monarch);
    if let Some(Json::Object(states)) = monarch.get_mut("tokenizer") {
        for rules in states.values_mut() {
            let Json::Array(rules) = rules else { continue };
            for rule in rules {
                if let Some(Json::String(regex)) = regex_of(rule) {
                    *regex = splice(regex, &arrays);
                }
            }
        }
    }
    Document {
        words: words()
            .iter()
            .map(|word| ServedWord {
                text: word.text,
                kind: word.kind().name(),
            })
            .collect(),
        monarch: Json::Object(monarch),
    }
}

/// The top-level attributes of `monarch` that are arrays of strings.
fn string_arrays(monarch: &IndexMap<String, Json>) -> IndexMap<String, Vec<String>> {
    monarch
        .iter()
        .filter_map(|(name, value)| {
            let Json::Array(items) = value else {
                return None;
            };
            items
                .iter()
                .map(|item| match item {
                    Json::String(text) => Some(text.clone()),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()
                .map(|list| (name.clone(), list))
        })
        .collect()
}

/// The regex of a tokenizer rule: the first element of `[regex, action,
/// next?]`, or the `regex` of `{ regex, action }`; an `{ include }` has none.
fn regex_of(rule: &mut Json) -> Option<&mut Json> {
    match rule {
        Json::Array(parts) => parts.first_mut(),
        Json::Object(fields) => fields.get_mut("regex"),
        _ => None,
    }
}

/// THE ONE SPLICE: every `@name` in `regex` that names an array attribute
/// becomes the alternation of its elements, `(?:a|b|c)`.  Read as Monarch
/// reads an attribute reference (`@` and the longest run of word
/// characters; `@@` is a literal `@`); a name that is no array is left for
/// Monarch (`@ident`, a string attribute).
pub(crate) fn splice(regex: &str, arrays: &IndexMap<String, Vec<String>>) -> String {
    let mut out = String::with_capacity(regex.len());
    let mut rest = regex;
    while let Some(at) = rest.find('@') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        if let Some(tail) = after.strip_prefix('@') {
            out.push_str("@@");
            rest = tail;
            continue;
        }
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        let name = &after[..end];
        match arrays.get(name) {
            Some(list) if !name.is_empty() => {
                out.push_str("(?:");
                out.push_str(&list.join("|"));
                out.push(')');
            }
            _ => {
                out.push('@');
                out.push_str(name);
            }
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// The document as JSON, as the route answers it.
pub fn document_json() -> String {
    serde_json::to_string(document()).expect("the document serializes")
}

/// The document as the golden file holds it: indented, one trailing newline.
pub fn document_pretty() -> String {
    let mut text = serde_json::to_string_pretty(document()).expect("the document serializes");
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    fn language_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("language")
    }

    fn served() -> serde_json::Value {
        serde_json::from_str(&document_json()).expect("the document is JSON")
    }

    fn monarch() -> IndexMap<String, Json> {
        match &document().monarch {
            Json::Object(fields) => fields.clone(),
            other => panic!("monarch is an object, not {other:?}"),
        }
    }

    fn texts(value: &serde_json::Value) -> Vec<String> {
        value
            .as_array()
            .unwrap_or_else(|| panic!("an array: {value}"))
            .iter()
            .map(|item| item.as_str().expect("a string").to_string())
            .collect()
    }

    /// Every regex of the tokenizer of `monarch`, with its state.
    fn regexes(monarch: &IndexMap<String, Json>) -> Vec<(String, String)> {
        let Some(Json::Object(states)) = monarch.get("tokenizer") else {
            panic!("monarch has a tokenizer");
        };
        let mut out = Vec::new();
        for (state, rules) in states {
            let Json::Array(rules) = rules else {
                panic!("state `{state}` is an array of rules");
            };
            for rule in rules {
                if let Some(Json::String(regex)) = regex_of(&mut rule.clone()) {
                    out.push((state.clone(), regex.clone()));
                }
            }
        }
        out
    }

    /// Every key of a `cases` object in the tokenizer of `monarch`.
    fn case_keys(monarch: &IndexMap<String, Json>) -> Vec<String> {
        fn walk(value: &Json, out: &mut Vec<String>) {
            match value {
                Json::Object(fields) => {
                    for (key, value) in fields {
                        if key == "cases" {
                            if let Json::Object(cases) = value {
                                out.extend(cases.keys().cloned());
                            }
                        }
                        walk(value, out);
                    }
                }
                Json::Array(items) => items.iter().for_each(|item| walk(item, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        walk(monarch.get("tokenizer").expect("a tokenizer"), &mut out);
        out
    }

    /// The `@name` references of `regex`, read as Monarch reads them.
    fn references(regex: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = regex;
        while let Some(at) = rest.find('@') {
            let after = &rest[at + 1..];
            if let Some(tail) = after.strip_prefix('@') {
                rest = tail;
                continue;
            }
            let end = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            if end > 0 {
                out.push(after[..end].to_string());
            }
            rest = &after[end..];
        }
        out
    }

    /// The words of the language a regex spells as literal text: each run
    /// of identifier characters that is no escape (`\b`, `\s`) and no
    /// attribute reference (`@ident`).
    fn spelled_words(regex: &str) -> Vec<String> {
        let language: BTreeSet<&str> = words().iter().map(|word| word.text).collect();
        let mut found = Vec::new();
        let mut run = String::new();
        let mut chars = regex.chars().peekable();
        let mut reference = false;
        let flush = |run: &mut String, reference: bool, found: &mut Vec<String>| {
            if !reference && language.contains(run.as_str()) {
                found.push(run.clone());
            }
            run.clear();
        };
        while let Some(c) = chars.next() {
            if c.is_ascii_alphanumeric() || c == '_' {
                run.push(c);
                continue;
            }
            flush(&mut run, reference, &mut found);
            reference = false;
            match c {
                '\\' => {
                    chars.next();
                }
                '@' => reference = true,
                _ => {}
            }
        }
        flush(&mut run, reference, &mut found);
        found
    }

    #[test]
    fn the_document_is_json_and_its_words_are_the_list_with_their_kinds() {
        let served = served();
        let object = served.as_object().expect("an object");
        assert_eq!(
            object.keys().cloned().collect::<BTreeSet<_>>(),
            BTreeSet::from(["monarch".to_string(), "words".to_string()])
        );
        let got: Vec<(String, String)> = served["words"]
            .as_array()
            .expect("words is an array")
            .iter()
            .map(|word| {
                (
                    word["text"].as_str().expect("text").to_string(),
                    word["kind"].as_str().expect("kind").to_string(),
                )
            })
            .collect();
        let want: Vec<(String, String)> = words()
            .iter()
            .map(|word| (word.text.to_string(), word.kind().name().to_string()))
            .collect();
        assert_eq!(got, want);
        assert_eq!(got.len(), 48, "the list has 48 words today");
    }

    #[test]
    fn each_kind_of_word_is_one_array_filled_from_the_list() {
        let served = served();
        let monarch = &served["monarch"];
        let mut seen = BTreeSet::new();
        let kinds: BTreeSet<&str> = words().iter().map(|word| word.kind().name()).collect();
        for kind in kinds {
            let want: Vec<String> = words()
                .iter()
                .filter(|word| word.kind().name() == kind)
                .map(|word| word.text.to_string())
                .collect();
            let name = format!("{kind}Words");
            assert_eq!(texts(&monarch[&name]), want, "{name}");
            for word in want {
                assert!(seen.insert(word.clone()), "`{word}` in two arrays");
            }
        }
        assert_eq!(seen.len(), words().len(), "every word is in an array");
        assert_eq!(
            texts(&monarch[ANY_KINDS]),
            vec!["type", "project", "package", "relationship"]
        );
    }

    /// Spliced into a regex unescaped and guarded by `\b`: every word is an
    /// identifier.
    #[test]
    fn every_word_is_an_identifier() {
        for word in words() {
            let mut chars = word.text.chars();
            let first = chars.next().expect("a word is not empty");
            assert!(
                (first.is_ascii_alphabetic() || first == '_')
                    && chars.all(|c| c.is_ascii_alphanumeric() || c == '_'),
                "`{}` is no identifier",
                word.text
            );
        }
    }

    /// `any(<kind>)` is accepted for each kind the document serves as
    /// `anyKinds`, and refused for every other kind.
    #[test]
    fn the_kinds_served_are_the_kinds_any_cancels() {
        let all = [
            Kind::Name,
            Kind::Type,
            Kind::Project,
            Kind::Package,
            Kind::Relationship,
        ];
        for kind in all {
            let query = format!(r#""a" {{ context any({}) }}"#, kind.word());
            let parsed = crate::parser::parse(&query);
            if Kind::CANCELLED_BY_ANY.contains(&kind) {
                assert!(parsed.is_ok(), "`{query}` is accepted");
            } else {
                assert!(parsed.is_err(), "`{query}` is refused");
            }
        }
    }

    #[test]
    fn the_rules_file_spells_no_word_of_the_language() {
        let text = std::fs::read_to_string(language_dir().join("monarch.json"))
            .expect("askld/language/monarch.json");
        let Json::Object(rules) = serde_json::from_str(&text).expect("JSON") else {
            panic!("an object");
        };
        for (state, regex) in regexes(&rules) {
            assert_eq!(
                spelled_words(&regex),
                Vec::<String>::new(),
                "monarch.json, state `{state}`, spells a word in `{regex}`: name its array"
            );
        }
        for (name, list) in string_arrays(&rules) {
            for item in list {
                assert!(
                    spelled_words(&item).is_empty(),
                    "monarch.json's `{name}` spells the word `{item}`"
                );
            }
        }
        for name in filled().keys() {
            assert!(
                !rules.contains_key(name),
                "monarch.json writes `{name}`, which the document fills"
            );
        }
        // The check finds a word where one is spelled.
        assert_eq!(
            spelled_words(r"(?:func|calls)\b(?!\s*=)@typeWords"),
            vec!["func", "calls"]
        );
        assert_eq!(spelled_words(r"\bforced"), vec!["forced"]);
        assert_eq!(spelled_words(r"\bxy@ident\s*"), Vec::<String>::new());
    }

    /// What Monaco checks when it compiles the definition, checked here:
    /// every attribute a rule names is there, a string where a regex names
    /// it and an array where a `cases` guard does; and every array the
    /// document fills is named by some rule, so no kind goes uncoloured.
    #[test]
    fn every_attribute_a_rule_names_is_there_and_every_array_is_named() {
        let monarch = monarch();
        let arrays = string_arrays(&monarch);
        let mut named = BTreeSet::new();
        for (state, regex) in regexes(&monarch) {
            for name in references(&regex) {
                assert!(
                    matches!(monarch.get(&name), Some(Json::String(_))),
                    "state `{state}`: `@{name}` in `{regex}` is no string attribute"
                );
            }
        }
        let rules = match serde_json::from_str(RULES).expect("JSON") {
            Json::Object(rules) => rules,
            _ => panic!("an object"),
        };
        for (_, regex) in regexes(&rules) {
            named.extend(
                references(&regex)
                    .into_iter()
                    .filter(|name| arrays.contains_key(name)),
            );
        }
        for key in case_keys(&monarch) {
            if key == "@default" || key == "@eos" {
                continue;
            }
            let name = key
                .strip_prefix('@')
                .unwrap_or_else(|| panic!("the guard `{key}` names an array attribute, `@name`"));
            assert!(arrays.contains_key(name), "the guard `{key}` is no array");
            named.insert(name.to_string());
        }
        for name in filled().keys() {
            assert!(named.contains(name), "no rule names `{name}`");
        }
    }

    #[test]
    fn a_regex_names_an_array_and_gets_its_alternation() {
        let arrays: IndexMap<String, Vec<String>> = [(
            "relationshipWords".to_string(),
            vec!["has".to_string(), "calls".to_string()],
        )]
        .into_iter()
        .collect();
        assert_eq!(
            splice(r"@relationshipWords\b(?!\s*=)", &arrays),
            r"(?:has|calls)\b(?!\s*=)"
        );
        assert_eq!(splice("@ident(?=\\s*=)", &arrays), "@ident(?=\\s*=)");
        assert_eq!(splice("@[a-zA-Z_]\\w*", &arrays), "@[a-zA-Z_]\\w*");
        assert_eq!(
            splice("@@relationshipWords", &arrays),
            "@@relationshipWords"
        );
    }

    /// THE WHOLE DOCUMENT, as `askld/language/language.golden.json` holds it
    /// (the editor's test snapshot is copied from it): a change of a rule or
    /// of the list is seen in review.  Re-recorded with `ASKL_GOLDEN=record`.
    #[test]
    fn the_document_is_the_golden_file() {
        let path = language_dir().join("language.golden.json");
        let text = document_pretty();
        if std::env::var("ASKL_GOLDEN").as_deref() == Ok("record") {
            assert!(
                std::env::var_os("CI").is_none(),
                "ASKL_GOLDEN=record is refused when CI is set"
            );
            std::fs::write(&path, &text).expect("write the golden file");
            return;
        }
        let want = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            want == text,
            "{} differs from the document:\n{text}\nre-record with:\n  \
             ASKL_GOLDEN=record cargo test -p askld --lib language::tests::the_document_is_the_golden_file\n",
            path.display()
        );
    }
}
