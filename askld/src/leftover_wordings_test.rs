//! THE LEFTOVER WORDINGS (unit N12): a message a user reads names what the
//! query wrote in the words of the language -- statements, words, names,
//! terms -- never "verb", "selector" or "modifier"; a statement is named by
//! its words and a message about it stands at them.

use crate::diagnostic::Cut;
use crate::parser::{parse, Rule};
use crate::test_util::{
    run_query_err, run_query_with_context, run_query_with_read_cap, TEST_INPUT_A,
    TEST_INPUT_ESCALATION, TEST_INPUT_SEARCH,
};

/// The message of the parser's refusal of `query`.
fn refusal(query: &str) -> String {
    match parse(query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => e.variant.message().to_string(),
    }
}

/// The refusal of `query` on `fixture`, run: its message and the text it
/// stands at.
fn run_refusal(fixture: &str, query: &str) -> (String, String) {
    let err = match run_query_err(fixture, query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => e,
    };
    let pest = err
        .downcast_ref::<pest::error::Error<Rule>>()
        .unwrap_or_else(|| panic!("`{query}`: not a refusal of the query: {err}"));
    let at = match pest.location {
        pest::error::InputLocation::Span((start, end)) => query[start..end].to_string(),
        pest::error::InputLocation::Pos(at) => query[at..].to_string(),
    };
    (pest.variant.message().to_string(), at)
}

// ---- Item 1: no "verb" in a refusal. ----

/// A label in an expression is named as written, and is told where it goes.
#[test]
fn a_label_in_an_expression_is_refused_in_the_words_of_the_language() {
    assert_eq!(
        refusal(r#"@l or "a""#),
        "`@l` labels its statement and cannot appear in an expression: \
         write it beside the expression"
    );
    assert_eq!(
        refusal(r#"label("l") or "a""#),
        "`label(\"l\")` labels its statement and cannot appear in an expression: \
         write it beside the expression"
    );
}

/// `limits` in an expression is a word of its statement, as `quiet`, `some`
/// and `symbol` are.
#[test]
fn limits_in_an_expression_is_a_word_of_its_statement() {
    assert_eq!(
        refusal(r#""a" (limits(symbols=3) or "b")"#),
        "`limits` is a word of its statement and cannot appear in an expression: \
         write it beside the expression"
    );
}

/// A term in a `layer { }` block that is none of its literals: one sentence,
/// however the term is spelled.
#[test]
fn a_term_in_a_layer_block_is_refused_with_one_sentence() {
    let says = |written: &str| {
        format!(
            "`{written}` cannot stand in a `layer {{ }}` block, which holds only its literals: \
             `ephemeral_symbol`, `ephemeral_instance` or `ephemeral_ref`"
        )
    };
    assert_eq!(refusal("layer { func }"), says("func"));
    assert_eq!(refusal(r#"layer { hide("b") }"#), says(r#"hide("b")"#));
    assert_eq!(refusal("layer { @l }"), says("@l"));
    assert_eq!(refusal("layer { forced }"), says("forced"));
}

/// A `layer { }` block that holds none of its literals.
#[test]
fn an_empty_layer_block_names_its_literals() {
    let err = match run_query_err(TEST_INPUT_A, "layer { }") {
        Ok(_) => panic!("`layer {{ }}` must be refused"),
        Err(e) => format!("{e}"),
    };
    assert!(
        err.contains(
            "a `layer { }` block holds at least one of its literals: `ephemeral_symbol`, \
             `ephemeral_instance` or `ephemeral_ref`"
        ),
        "{err}"
    );
}

/// A label used and defined by no statement: one sentence for `#x`,
/// `use("x")` and a `@x` inside a `layer { }` block.
#[test]
fn a_label_no_statement_defines_is_refused_with_one_sentence() {
    let says = "label `nolabel` is not defined: define it with `@nolabel` on an earlier \
                statement, separated by `;`";
    for query in [r#""a" { #nolabel }"#, r#"use("nolabel")"#] {
        assert_eq!(run_refusal(TEST_INPUT_A, query).0, says, "`{query}`");
    }
    let layer = r#"layer { ephemeral_ref(to_symbol="@nolabel", from_object=1, start=1, end=2) }"#;
    assert_eq!(run_refusal(TEST_INPUT_SEARCH, layer).0, says);
}

/// A name and a relationship word joined by `and` are a name and a
/// relationship.
#[test]
fn a_name_beside_a_relationship_word_is_a_name() {
    assert_eq!(
        refusal(r#"{ "y" and calls "x" }"#),
        "`\"y\"` is a name, `calls` a relationship: write them side by side: `calls \"y\"`"
    );
}

// ---- Item 3: the advice of a cut `search` is one that runs. ----

/// A lone `search` cut by the read cap is narrowed by its own words: a name
/// or a type beside it is refused, and it has no hops.  What it offers runs.
#[test]
fn a_cut_search_is_told_to_narrow_with_its_own_words() {
    let res = run_query_with_read_cap(TEST_INPUT_SEARCH, r#"search("foo")"#, 1);
    let cut: Vec<&String> = res
        .warnings
        .iter()
        .filter(|w| w.cut.is_some())
        .map(|w| &w.message)
        .collect();
    assert_eq!(cut.len(), 1, "{cut:?}");
    assert!(
        cut[0].ends_with(
            "Narrow it with more specific text, `whole_word=true`, or `where project(\"name\")`"
        ),
        "{cut:?}"
    );
    for offered in [
        r#"search("foo", whole_word=true)"#,
        r#"search("foo") where project("search_proj_1")"#,
    ] {
        if let Err(e) = run_query_err(TEST_INPUT_SEARCH, offered) {
            panic!("`{offered}` must run: {e}");
        }
    }
}

// ---- Item 5: a cut statement is named by its words. ----

/// `all where func` cut by the read cap is named by its words, at them.
#[test]
fn a_cut_statement_with_where_is_named_by_its_words() {
    let query = "all where func";
    let (res, _) = run_query_with_context(TEST_INPUT_ESCALATION, query, Some(2));
    let at_least: Vec<(String, String)> = res
        .warnings
        .iter()
        .filter(|w| matches!(w.cut, Some(Cut::AtLeast(_))))
        .map(|w| (w.span.as_str().to_string(), w.message.clone()))
        .collect();
    assert_eq!(at_least.len(), 1, "{at_least:?}");
    assert_eq!(at_least[0].0, query, "{at_least:?}");
    assert!(
        at_least[0]
            .1
            .contains("symbols in `all where func`: the read"),
        "{at_least:?}"
    );
}

// ---- Item 6: a statement written with `symbol` stands for symbols. ----

#[test]
fn explain_prints_a_symbol_statement_as_a_set_of_symbols() {
    let query = r#""g" { has func symbol }"#;
    let root = parse(query).expect("the query parses");
    let ir = crate::explain::IrPart::of_query(query, &root)
        .expect("an IR")
        .render();
    let statements: Vec<&str> = ir.lines().filter(|l| l.contains(" = statement ")).collect();
    assert_eq!(statements.len(), 2, "{ir}");
    assert!(statements[0].ends_with(": Set<Instance>"), "{ir}");
    assert!(
        statements[1].contains("statement `has func symbol`")
            && statements[1].ends_with(": Set<Symbol>"),
        "{ir}"
    );
}

// ---- Item 9: pest's lists and the operators where a term stands. ----

/// What the grammar expected, in the words of the language.
#[test]
fn what_the_grammar_expected_is_said_in_words() {
    for query in [r#""a" not"#, r#""a" (not)"#] {
        assert_eq!(
            refusal(query),
            "expected a word or a name, `not`, or a group (`( … )`)",
            "`{query}`"
        );
    }
    assert_eq!(
        refusal("search()"),
        "expected a word, a positional argument, a word or a name, `not`, or a group (`( … )`)"
    );
}

/// An operator where a term stands is told so; one that begins a line, why.
#[test]
fn an_operator_where_a_term_stands() {
    for (query, op) in [
        ("(or)", "or"),
        (r#""a" func or or"#, "or"),
        (r#""a" and and "b""#, "and"),
    ] {
        assert_eq!(
            refusal(query),
            format!(
                "`{op}` stands between two terms, and no term comes before it here: \
                 `\"a\" {op} \"b\"`"
            ),
            "`{query}`"
        );
    }
    assert_eq!(
        refusal("\"a\"\nor \"b\""),
        "`or` starts this line, but an expression continues across lines only from a \
         trailing operator — move `or` to the end of the previous line"
    );
}

// ---- Item 10: the legend has a line for every relationship word printed. ----

/// The legend of an explanation lists the relationship words its IR printed,
/// in the group `word`, and no other.
#[test]
fn the_legend_names_the_relationship_words_printed() {
    let legend = |query: &str| {
        let root = parse(query).expect("the query parses");
        let ir = crate::explain::IrPart::of_query(query, &root).expect("an IR");
        let (_, printed) = crate::explain::vocab::collect(|| ir.render());
        printed
            .into_iter()
            .filter(|t| t.group == crate::explain::vocab::Group::Word)
            .map(|t| t.text)
            .collect::<Vec<_>>()
    };
    let words = legend(r#""g" { calls "x" }"#);
    assert!(words.contains(&"calls".to_string()), "{words:?}");
    assert!(!words.contains(&"has".to_string()), "{words:?}");
    let bare = legend(r#""g" { "x" }"#);
    for word in ["has", "refs", "declares", "holds", "bare"] {
        assert!(bare.contains(&word.to_string()), "{word}: {bare:?}");
    }
    assert!(!bare.contains(&"calls".to_string()), "{bare:?}");
    let none = legend(r#""g""#);
    for word in crate::relationship::Word::ALL {
        assert!(!none.contains(&word.text().to_string()), "{none:?}");
    }
}

/// Every relationship word has its entry in the full legend, in the group
/// `word`.
#[test]
fn the_full_legend_has_every_relationship_word() {
    let legend = crate::explain::full_legend();
    for word in crate::relationship::Word::ALL {
        let entry = format!(
            "     word  {:<20} the relationship word {}",
            word.text(),
            word.text()
        );
        assert!(legend.contains(&entry), "`{}`: {legend}", word.text());
    }
}

// ---- Item 11: a layer's label refusals stand at the words that use the
// label: the literal (unit "positions"). ----

#[test]
fn a_layer_label_refusal_stands_at_the_words() {
    let literal = r#"ephemeral_ref(to_symbol="@nolabel", from_object=1, start=1, end=2)"#;
    let query = format!("layer {{ {literal} }}");
    let (_, at) = run_refusal(TEST_INPUT_SEARCH, &query);
    assert_eq!(at, literal, "`{query}`");
    let literal = r#"ephemeral_ref(to_symbol="@c", from_object=1, start=1, end=2)"#;
    let query = format!(r#"layer {{ {literal} }}; @c search("foo")"#);
    let (message, at) = run_refusal(TEST_INPUT_SEARCH, &query);
    assert!(
        message.contains("label `c` is defined by a later statement"),
        "{message}"
    );
    assert_eq!(at, literal, "`{query}`");
}

// ==== THE LEFTOVER WORDINGS, SECOND UNIT. ====

/// The parser's refusal of `query`: its message and the text it stands at.
fn refusal_at(query: &str) -> (String, String) {
    let e = match parse(query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => e,
    };
    let at = match e.location {
        pest::error::InputLocation::Span((start, end)) => query[start..end].to_string(),
        pest::error::InputLocation::Pos(at) => query[at..].to_string(),
    };
    (e.variant.message().to_string(), at)
}

// ---- Item 3: an expression in a `layer { }` block is a term of it. ----

/// An expression in a `layer { }` block is refused by the one law of the
/// block (it holds only its literals), at the expression, naming it: a
/// logical expression and a set expression alike.
#[test]
fn an_expression_in_a_layer_block_is_refused_as_any_term_is() {
    for written in [
        r#"ephemeral_symbol(name="a") or ephemeral_symbol(name="b")"#,
        r#"search("a") union search("b")"#,
        r#"func and "a""#,
    ] {
        let query = format!("layer {{ {written} }}");
        let (message, at) = refusal_at(&query);
        assert_eq!(
            message,
            crate::verb::words::not_in_a_layer(&crate::diagnostic::Diagnostic::quote(written)),
            "`{query}`"
        );
        assert_eq!(at, written, "`{query}`");
    }
}

// ---- Item 4: a literal's materialisation failure stands at the literal. ----

/// A literal of a `layer { }` block whose rows cannot be made -- a project
/// no root shows, an object that does not exist, an ephemeral id with no
/// ephemeral context -- is refused at that literal, not at `layer`.
#[test]
fn a_literal_that_cannot_be_made_is_refused_at_the_literal() {
    let symbol = r#"ephemeral_symbol(name="ghost", project_id=424242, symbol_type=1)"#;
    let object =
        r#"ephemeral_instance(symbol_id=1, object_id=99999, start=0, end=10, instance_type=1)"#;
    let negative =
        r#"ephemeral_instance(symbol_id=-5, object_id=1, start=76000, end=76100, instance_type=1)"#;
    let fine = r#"ephemeral_symbol(name="fine", project_id=1, symbol_type=1)"#;
    for (query, literal, says) in [
        (
            format!("layer {{ {symbol} }}"),
            symbol,
            "does not match any visible project",
        ),
        (
            format!("layer {{ {fine}; {object} }}"),
            object,
            "unknown object_id 99999",
        ),
        (
            format!("layer {{ {negative}; {fine} }}"),
            negative,
            "no ephemeral context",
        ),
    ] {
        let (message, at) = run_refusal(crate::test_util::VERB_TEST, &query);
        assert!(message.contains(says), "`{query}`: {message}");
        assert_eq!(at, literal, "`{query}`");
    }
}

// ==== THE LEFTOVER WORDINGS, THIRD UNIT. ====

// ---- Item 1: the result budget offers the ways left to narrow. ----

/// The result budget's sentence of the one statement it cut in `query`, at
/// a symbol cap of one.
fn budget_sentence(query: &str) -> String {
    let res = crate::test_util::run_query_with_caps_unrecorded(TEST_INPUT_ESCALATION, query, 1, 0);
    let said: Vec<&String> = res
        .warnings
        .iter()
        .filter(|w| w.kind == crate::diagnostic::DiagnosticKind::Budget)
        .map(|w| &w.message)
        .collect();
    assert_eq!(said.len(), 1, "`{query}`: {:#?}", res.warnings);
    said[0].clone()
}

/// The sentence offers a way to narrow only where it can still narrow the
/// statement: a kind of word the statement holds no setting of yet (a type
/// word, `hide(...)`, `project(...)`, its own or a `context` line's), and
/// fewer hops where a hop reaches it.  One law for every way: a statement
/// that already says `type` is not told to write a type word.
#[test]
fn the_budget_offers_only_the_ways_left_to_narrow() {
    let shown = |name: &str| format!("1 of 4 symbols in `{name}` are shown");
    for (query, name, ways) in [
        (
            r#"g"t_*""#,
            r#"g"t_*""#,
            " — narrow with a type word (`func`), `hide(...)`, or `project(...)`",
        ),
        (
            r#"type g"t_*""#,
            r#"type g"t_*""#,
            " — narrow with `hide(...)` or `project(...)`",
        ),
        (
            r#"context type; g"t_*""#,
            r#"g"t_*""#,
            " — narrow with `hide(...)` or `project(...)`",
        ),
        (
            r#"project("test_project") hide("hub") g"t_*""#,
            r#"project("test_project") hide("hub") g"t_*""#,
            " — narrow with a type word (`func`)",
        ),
        (
            r#"project("test_project") hide("hub") type g"t_*""#,
            r#"project("test_project") hide("hub") type g"t_*""#,
            "",
        ),
        (
            r#""hub" { g"t_*" }"#,
            r#"g"t_*""#,
            " — narrow with a type word (`func`), `hide(...)`, `project(...)`, or fewer hops",
        ),
        (
            r#""hub" { context type; g"t_*" }"#,
            r#"g"t_*""#,
            " — narrow with `hide(...)`, `project(...)`, or fewer hops",
        ),
    ] {
        assert_eq!(
            budget_sentence(query),
            format!("{}{ways}", shown(name)),
            "`{query}`"
        );
    }
}

// ---- Item 2: no "filter" in what the engine prints. ----

/// How a cut read says to narrow it: in the words of the language.
#[test]
fn a_cut_read_is_told_to_narrow_with_a_type_word() {
    assert_eq!(
        crate::diagnostic::Diagnostic::NARROW,
        "a name or glob, a type word, `hide(...)`, `project(...)`, or fewer hops"
    );
}

/// A test beside a relationship word is a test, not a "filter".  (A word
/// of a statement in an expression is refused in the words of the language
/// by the first unit's tests above.)
#[test]
fn a_test_beside_a_relationship_word_is_a_test() {
    assert_eq!(
        refusal(r#"{ project("p") and calls "x" }"#),
        "`project(\"p\")` is a test, `calls` a relationship: write them side by side: \
         `calls project(\"p\")`"
    );
}

/// A test after a source's `where` was ended is refused naming `where`.
#[test]
fn one_where_per_source() {
    assert_eq!(
        refusal(r#"@x "a"; (#x where func) where data"#),
        "one `where` per statement: write `#x where func data`"
    );
}
