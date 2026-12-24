//! THE ENGINE HAS ONE LIST OF ITS WORDS (unit N9), and a word that is not
//! in it is refused with the words of the list that are close to it.
//!
//! - every word of the list is a word in some query: accepted, or refused
//!   with a message that is not "not a word of the language";
//! - the keywords the grammar spells (`askl.pest`, the `*_kw` rules) are the
//!   list's keywords, rule for rule;
//! - a word close to words of the list is offered them, the nearest first.

use crate::parser::parse;

/// The message of the refusal of `query`.
fn refusal(query: &str) -> String {
    match parse(query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => e.variant.message().to_string(),
    }
}

fn offered(query: &str, expected: &str) {
    assert_eq!(refusal(query), expected, "`{query}`");
}

/// A typo of a type word.
#[test]
fn a_typo_of_a_type_word_is_offered_the_type_word() {
    offered(
        r#""a" { dta }"#,
        "`dta` is not a word of the language; did you mean `data`?",
    );
    offered(
        r#"fnuc("a")"#,
        "`fnuc` is not a word of the language; did you mean `func`?",
    );
}

/// Two letters swapped are one step.
#[test]
fn a_transposition_is_one_step() {
    offered(
        r#""a" { fucn }"#,
        "`fucn` is not a word of the language; did you mean `func`?",
    );
    offered(
        r#""a" { calsl }"#,
        "`calsl` is not a word of the language; did you mean `calls`?",
    );
}

/// A typo of a relationship word.
#[test]
fn a_typo_of_a_relationship_word_is_offered_the_relationship_word() {
    offered(
        r#""a" { cals func }"#,
        "`cals` is not a word of the language; did you mean `calls`?",
    );
    offered(
        r#""a" { declare }"#,
        "`declare` is not a word of the language; did you mean `declares`?",
    );
}

/// A typo of `context`.
#[test]
fn a_typo_of_context_is_offered_context() {
    offered(
        r#"contxt func; "a""#,
        "`contxt` is not a word of the language; did you mean `context`?",
    );
}

/// A typo of `symbol`.
#[test]
fn a_typo_of_symbol_is_offered_symbol() {
    offered(
        r#""a" symbl"#,
        "`symbl` is not a word of the language; did you mean `symbol`?",
    );
}

/// A word far from every word is refused as it was.
#[test]
fn a_word_far_from_every_word_is_offered_nothing() {
    for (query, word) in [
        (r#""ucp_init" { frobnicate }"#, "frobnicate"),
        (r#""a" { x }"#, "x"),
        // One step from `mod`, and a step is too much for a word of two.
        (r#""a" { mo }"#, "mo"),
        (r#"inherit("a")"#, "inherit"),
    ] {
        offered(query, &format!("`{word}` is not a word of the language"));
    }
}

/// Words equally near are offered together, in the list's order.
#[test]
fn a_tie_offers_the_words_in_the_lists_order() {
    // `file` by a transposition, `field` by one letter more.
    offered(
        r#""a" { fiel }"#,
        "`fiel` is not a word of the language; did you mean `file` or `field`?",
    );
}

/// An argument name a word does not take is offered the close one it does.
#[test]
fn a_typo_of_an_argument_name_is_offered_the_argument() {
    offered(
        r#"func("a", mtch="contains")"#,
        "func: unknown argument 'mtch' (allowed: match); did you mean `match`?",
    );
    offered(
        r#"func("a", frobnicate="contains")"#,
        "func: unknown argument 'frobnicate' (allowed: match)",
    );
}

/// Where a word can stand: each word of the list is written in each.
const PLACES: [&str; 10] = [
    "W",
    "\"a\" { W }",
    "\"a\" W",
    "W(\"a\")",
    "\"a\" { W \"b\" }",
    "\"a\" (W)",
    "layer { W } { }",
    "\"a\" func or W",
    "\"a\" not W",
    "\"a\" {\nW func }",
];

/// A query each of these words is accepted in, for the words that no place
/// of [`PLACES`] accepts (they take arguments of their own, or operands).
const ACCEPTED: [(&str, &str); 13] = [
    ("search", r#"search("abc")"#),
    ("loc", r#"loc("a.c", 1)"#),
    ("limits", r#"func limits(symbols=200)"#),
    ("or", r#""a" or "b""#),
    ("and", r#"func and "a""#),
    ("union", r#"@x "e"; @y "a"; #x union #y"#),
    ("minus", r#"@x "e"; @y "a"; #x minus #y"#),
    ("intersect", r#"@x "e"; @y "a"; #x intersect #y"#),
    ("instances", r#"@x "e"; @y "a"; #x minus instances(#y)"#),
    ("where", r#"all where func"#),
    (
        "ephemeral_symbol",
        r#"layer { ephemeral_symbol(name="ghost", project_id=424242, symbol_type=1) }"#,
    ),
    (
        "ephemeral_instance",
        r#"layer { ephemeral_instance(symbol_id=50, object_id=2, start=1, end=2, instance_type=4) }"#,
    ),
    (
        "ephemeral_ref",
        r#"layer { ephemeral_ref(to_symbol=4, from_object=1, start=915, end=916) }; "foo" { "tar" }"#,
    ),
];

/// EVERY WORD OF THE LIST IS A WORD: written in every place, it is never
/// told it is not one; and some query accepts it.  A word added to the list
/// and not to the verb table (or the grammar) fails here.
#[test]
fn every_word_of_the_list_is_a_word() {
    let mut wrong: Vec<String> = Vec::new();
    for word in crate::verb::words() {
        let mut accepted = false;
        let queries = PLACES
            .iter()
            .map(|place| place.replace('W', word.text))
            .chain(
                ACCEPTED
                    .iter()
                    .filter(|(text, _)| *text == word.text)
                    .map(|(_, query)| query.to_string()),
            );
        for query in queries {
            match parse(&query) {
                Ok(_) => accepted = true,
                Err(e) if e.variant.message().contains("not a word of the language") => {
                    wrong.push(format!("`{query}`: {}", e.variant.message()))
                }
                Err(_) => {}
            }
        }
        if !accepted {
            wrong.push(format!("`{}` is accepted in no query", word.text));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    for (text, _) in ACCEPTED {
        assert!(
            crate::verb::words().iter().any(|word| word.text == text),
            "`{text}` is no word of the list"
        );
    }
}

/// A word not in the list is refused as one, wherever a word stands, and
/// so is every word of the list changed by a letter.
#[test]
fn a_word_not_in_the_list_is_not_a_word() {
    let known = |text: &str| crate::verb::words().iter().any(|word| word.text == text);
    for word in crate::verb::words() {
        let invented = format!("{}q", word.text);
        assert!(!known(&invented));
        for place in ["W(\"a\")", "\"a\" { W }"] {
            let message = refusal(&place.replace('W', &invented));
            assert!(
                message.starts_with(&format!("`{invented}` is not a word of the language")),
                "`{invented}`: {message}"
            );
        }
    }
    // Neither is a value, nor the argument of `any( … )`.
    for word in ["true", "false", "relationship", "name", "filter", "scope"] {
        assert!(!known(word), "`{word}`");
        assert!(
            refusal(&format!("\"a\" {{ {word} }}"))
                .starts_with(&format!("`{word}` is not a word of the language")),
            "`{word}`"
        );
    }
}

/// THE GRAMMAR'S KEYWORDS ARE THE LIST'S: every `*_kw` rule of `askl.pest`
/// spells one word, and that word stands in the list naming that rule; no
/// word of the list names a rule the grammar does not spell so.  The grammar
/// is read as text: pest reads no constants.
#[test]
fn the_grammars_keywords_are_the_lists() {
    let grammar = include_str!("askl.pest");
    let mut spelled: Vec<(String, String)> = Vec::new();
    for line in grammar.lines() {
        let Some((rule, body)) = line.split_once('=') else {
            continue;
        };
        let rule = rule.trim();
        if !rule.ends_with("_kw") {
            continue;
        }
        // `name_kw = @{ "word" ~ !XID_CONTINUE }`
        let literal: Vec<&str> = body.split('"').collect();
        assert_eq!(literal.len(), 3, "`{rule}` spells one word: {line}");
        spelled.push((rule.to_string(), literal[1].to_string()));
    }
    spelled.sort();
    let mut listed: Vec<(String, String)> = crate::verb::words()
        .iter()
        .filter_map(|word| {
            let rule = word.means.keyword_rule()?;
            Some((format!("{rule:?}"), word.text.to_string()))
        })
        .collect();
    listed.sort();
    assert_eq!(spelled, listed);
}

/// Every word has a kind of the engine's, and the tests are of the kinds a
/// statement holds one of (`verb/kind.rs`).
#[test]
fn the_kinds_of_the_words() {
    use crate::verb::Kind;
    use crate::verb::WordKind;
    let of = |kind: WordKind| -> Vec<&str> {
        crate::verb::words()
            .iter()
            .filter(|word| word.kind() == kind)
            .map(|word| word.text)
            .collect()
    };
    assert_eq!(
        of(WordKind::Test(Kind::Type)),
        ["func", "file", "mod", "dir", "type", "data", "macro", "field", "method", "any"]
    );
    assert_eq!(of(WordKind::Test(Kind::Project)), ["project"]);
    assert_eq!(of(WordKind::Test(Kind::Package)), ["package"]);
    assert_eq!(
        of(WordKind::Test(Kind::Relationship)),
        ["has", "refs", "declares", "holds", "calls", "writes", "takes", "reads"]
    );
    assert_eq!(of(WordKind::Test(Kind::Name)), Vec::<&str>::new());
    assert_eq!(
        of(WordKind::Source),
        ["all", "search", "loc", "layer", "use"]
    );
    assert_eq!(of(WordKind::Hiding), ["hide", "unhide"]);
    assert_eq!(
        of(WordKind::Statement),
        [
            "label", "context", "limits", "nested", "unnest", "forced", "quiet", "some", "no",
            "symbol"
        ]
    );
    assert_eq!(of(WordKind::Logical), ["or", "and", "not"]);
    assert_eq!(
        of(WordKind::SetWord),
        ["union", "minus", "intersect", "instances", "where"]
    );
    assert_eq!(
        of(WordKind::LayerLiteral),
        ["ephemeral_symbol", "ephemeral_instance", "ephemeral_ref"]
    );
}
