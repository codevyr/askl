//! The set words (roadmap unit ST1a; `DECISIONS.md` "The set steps", the
//! owner's texts of 2026-12-24): `minus`, `intersect` beside `union`,
//! `instances( … )` on their right side, `all` in braces left of `minus`,
//! and a filtered source in parentheses as an operand.  Every refusal stands
//! at the words it is about, with the operands as written in place of the
//! examples', and every query a refusal offers parses.  The engine runs
//! `minus` and `intersect` from unit ST1b: until then it refuses them when
//! it runs, at the word.

use crate::parser::parse;
use crate::test_util::{run_query_err, TEST_INPUT_ADVERSARIAL_CASES};

/// Labels the queries below use.
const LABELS: &str = r#"@a "vfs_read"; @b "vfs_write"; "#;

/// The refusal of `query` when it is parsed, and the text it stands at.
fn refusal(query: &str) -> (String, String) {
    let error = parse(query)
        .err()
        .unwrap_or_else(|| panic!("`{query}` must be refused"));
    place_of(query, error)
}

fn place_of(query: &str, error: pest::error::Error<crate::parser::Rule>) -> (String, String) {
    let message = match &error.variant {
        pest::error::ErrorVariant::CustomError { message } => message.clone(),
        other => panic!("`{query}`: not a refusal of the language: {other:?}"),
    };
    let at = match error.location {
        pest::error::InputLocation::Pos(p) => query[p..].to_string(),
        pest::error::InputLocation::Span((from, to)) => query[from..to].to_string(),
    };
    (message, at)
}

/// `LABELS` and `query` are refused with exactly `text`, standing at `at`;
/// and `offered`, put after `LABELS` (`before` the offer, in braces when
/// the refused query was), parses.
fn refused(query: &str, text: &str, at: &str, offered: &str) {
    let query = format!("{LABELS}{query}");
    let (message, place) = refusal(&query);
    assert_eq!(message, text, "`{query}`");
    assert_eq!(place, at, "`{query}`: where the refusal stands");
    let offered = format!("{LABELS}{offered}");
    if let Err(e) = parse(&offered) {
        panic!("the offered `{offered}` must parse: {e}");
    }
}

const INSTANCES: &str = "`instances( )` makes `minus` or `intersect` compare exact instances, and \
                         stands on their right side only: write ";

#[test]
fn instances_stands_on_the_right_of_minus_or_intersect_only() {
    refused(
        "instances(#b)",
        &format!("{INSTANCES}`#a minus instances(#b)`"),
        "instances(#b)",
        "#a minus instances(#b)",
    );
    refused(
        "instances(#a) minus #b",
        &format!("{INSTANCES}`#a minus instances(#b)`"),
        "instances(#a)",
        "#a minus instances(#b)",
    );
    refused(
        "instances(#a) intersect #b",
        &format!("{INSTANCES}`#a intersect instances(#b)`"),
        "instances(#a)",
        "#a intersect instances(#b)",
    );
    refused(
        "#a union instances(#b)",
        &format!("{INSTANCES}`#a minus instances(#b)`"),
        "instances(#b)",
        "#a minus instances(#b)",
    );
    refused(
        "instances",
        &format!("{INSTANCES}`#a minus instances(#b)`"),
        "instances",
        "#a minus instances(#b)",
    );
    for accepted in ["#a minus instances(#b)", "#a intersect instances(#b)"] {
        parse(&format!("{LABELS}{accepted}")).unwrap_or_else(|e| panic!("`{accepted}`: {e}"));
    }
}

#[test]
fn two_different_set_words_meet_and_take_parentheses() {
    refused(
        "#a minus #b union #a",
        "`minus` and `union` meet: write `(#a minus #b) union #a` or `#a minus (#b union #a)`",
        "union",
        "(#a minus #b) union #a",
    );
    refused(
        "#a union #b intersect #a",
        "`union` and `intersect` meet: write `(#a union #b) intersect #a` or `#a union (#b \
         intersect #a)`",
        "intersect",
        "#a union (#b intersect #a)",
    );
    // One word chains; `where` beside a bare expression takes parentheses.
    for accepted in [
        "#a minus #b minus #a",
        "#a union #b union #a",
        "#a intersect #b intersect #a",
        "(#a minus #b) union #a",
    ] {
        parse(&format!("{LABELS}{accepted}")).unwrap_or_else(|e| panic!("`{accepted}`: {e}"));
    }
    refused(
        "#a minus #b where func",
        "`minus` and `where` meet: write `(#a minus #b) where func`",
        "where",
        "(#a minus #b) where func",
    );
}

#[test]
fn minus_with_nothing_on_its_left_offers_all() {
    refused(
        r#""vfs_read" { minus #b }"#,
        "`minus` removes `#b` from what stands on its left, and nothing stands there: write `all \
         minus #b` (what the parent relates to, outside `#b`)",
        "minus",
        r#""vfs_read" { all minus #b }"#,
    );
    // At top level `all` is the whole index.
    refused(
        "minus #b",
        "`minus` removes `#b` from what stands on its left, and nothing stands there: write `all \
         minus #b` (everything outside `#b`)",
        "minus",
        "all minus #b",
    );
    // `union` and `intersect` name no default left side.
    refused(
        r#""vfs_read" { intersect #b }"#,
        "`intersect` stands between two sources, and no source comes before it here: `#a \
         intersect #b`",
        "intersect",
        r#""vfs_read" { #a intersect #b }"#,
    );
}

const ALL: &str = "`all` in braces is what the parent relates to, and is written only left of \
                   `minus`: write its tests alone (`{ func }`)";

#[test]
fn all_in_braces_stands_only_left_of_minus() {
    for query in [
        r#""vfs_read" { all }"#,
        r#""vfs_read" { all where func }"#,
        r#""vfs_read" { #a union all }"#,
        r#""vfs_read" { #a minus all }"#,
        r#""vfs_read" { all intersect #a }"#,
        r#""vfs_read" { #a minus instances(all) }"#,
    ] {
        refused(query, ALL, "all", r#""vfs_read" { func }"#);
    }
    for accepted in [
        r#""vfs_read" { all minus #a }"#,
        r#""vfs_read" { (all minus #a) where func }"#,
        r#""vfs_read" { all minus #a minus #b }"#,
        "all union #a",
    ] {
        parse(&format!("{LABELS}{accepted}")).unwrap_or_else(|e| panic!("`{accepted}`: {e}"));
    }
}

#[test]
fn a_test_is_no_operand() {
    refused(
        "#a minus func",
        "`minus` joins sources, and `func` is a test: write `#a where not func`",
        "func",
        "#a where not func",
    );
    refused(
        r#"#a minus "kfree""#,
        r#"`minus` joins sources, and `"kfree"` is a test: write `#a where not "kfree"`"#,
        r#""kfree""#,
        r#"#a where not "kfree""#,
    );
    refused(
        "#a intersect func",
        "`intersect` joins sources, and `func` is a test: write `#a where func`",
        "func",
        "#a where func",
    );
    refused(
        "func minus #a",
        "`minus` joins sources, and `func` is a test: write `(all where func) minus #a`",
        "func",
        "(all where func) minus #a",
    );
    refused(
        r#""vfs_read" { func minus #a }"#,
        "`minus` joins sources, and `func` is a test: write `(all minus #a) where func`",
        "func",
        r#""vfs_read" { (all minus #a) where func }"#,
    );
    // `union` keeps its text.
    refused(
        "#a union func",
        "`union` joins sources, and `func` is a test: write `#a where func`",
        "#a union func",
        "#a where func",
    );
}

#[test]
fn a_statement_is_no_operand() {
    refused(
        r#"#a minus func { "kfree" }"#,
        r#"`minus` joins sources, and `func { "kfree" }` is a statement: label it (`quiet @k func { "kfree" }`) and write `#a minus #k`"#,
        "func",
        r#"quiet @k func { "kfree" }; #a minus #k"#,
    );
}

/// A STATEMENT IN PARENTHESES IS NO OPERAND EITHER (dev, 2026-12-24: it
/// was a bare parse error, "expected `or`, `and`, …").  The parentheses are
/// read with their braces, so that the refusal is the same as without them,
/// at the parentheses, wherever the operand stands; anywhere but beside a
/// set word, parentheses group words and hold no statement.
#[test]
fn a_statement_in_parentheses_is_no_operand() {
    refused(
        r#"#a minus (func { "kfree" })"#,
        r#"`minus` joins sources, and `func { "kfree" }` is a statement: label it (`quiet @k func { "kfree" }`) and write `#a minus #k`"#,
        r#"(func { "kfree" })"#,
        r#"quiet @k func { "kfree" }; #a minus #k"#,
    );
    refused(
        r#"(func { "kfree" }) minus #a"#,
        r#"`minus` joins sources, and `func { "kfree" }` is a statement: label it (`quiet @k func { "kfree" }`) and write `#k minus #a`"#,
        r#"(func { "kfree" })"#,
        r#"quiet @k func { "kfree" }; #k minus #a"#,
    );
    refused(
        r#"#a intersect (func { "kfree" }) intersect #b"#,
        r#"`intersect` joins sources, and `func { "kfree" }` is a statement: label it (`quiet @k func { "kfree" }`) and write `#a intersect #k intersect #b`"#,
        r#"(func { "kfree" })"#,
        r#"quiet @k func { "kfree" }; #a intersect #k intersect #b"#,
    );
    refused(
        r#"#a union (
            func { "kfree" }
        )"#,
        r#"`union` joins sources, and `func { "kfree" }` is a statement: label it (`quiet @k func { "kfree" }`) and write `#a union #k`"#,
        "(\n            func { \"kfree\" }\n        )",
        r#"quiet @k func { "kfree" }; #a union #k"#,
    );
    for (query, statement, at) in [
        (
            r#""vfs_read" or (func { "kfree" })"#,
            r#"func { "kfree" }"#,
            r#"(func { "kfree" })"#,
        ),
        (
            r#"#a where ("x" or (func { "kfree" }))"#,
            r#"func { "kfree" }"#,
            r#"(func { "kfree" })"#,
        ),
        (
            r#"(#a where func { "kfree" })"#,
            r#"#a where func { "kfree" }"#,
            r#"(#a where func { "kfree" })"#,
        ),
    ] {
        refused(
            query,
            &format!(
                "parentheses group words, and `{statement}` is a statement: write it as a \
                 statement of its own"
            ),
            at,
            statement,
        );
    }
}

#[test]
fn symbol_marks_a_whole_statement() {
    refused(
        "#a symbol union #b",
        "`symbol` marks a whole statement, and `#a symbol` is one side of `union`: write `(#a \
         union #b) symbol`, or label it first (`quiet @s #a symbol`)",
        "symbol",
        "(#a union #b) symbol",
    );
    refused(
        "#a symbol minus #b",
        "`symbol` marks a whole statement, and `#a symbol` is one side of `minus`: write `(#a \
         minus #b) symbol`, or label it first (`quiet @s #a symbol`)",
        "symbol",
        "quiet @s #a symbol; #s minus #b",
    );
    refused(
        "#a union symbol #b",
        "`symbol` marks a whole statement, and `symbol #b` is one side of `union`: write `(#a \
         union #b) symbol`, or label it first (`quiet @s #b symbol`)",
        "symbol",
        "quiet @s #b symbol; #a union #s",
    );
    parse(&format!("{LABELS}(#a minus #b) symbol")).expect("`symbol` on the expression");
}

/// One of the texts in use that offered a refused query (`28-chair.md`):
/// a label is written in front of its statement.
#[test]
fn a_label_is_written_in_front_of_its_statement() {
    refused(
        "#a union @k #b",
        "`union` joins sources, and `@k` labels a statement: write it in front of its statement \
         (`@k #a union #b`)",
        "@k",
        "@k #a union #b",
    );
}

/// The other: `union` with nothing before it offered `"a" union "b"`,
/// which names are refused in (they are tests).
#[test]
fn union_with_nothing_before_it_offers_two_sources() {
    refused(
        r#""vfs_read" { union #a }"#,
        "`union` stands between two sources, and no source comes before it here: `#a union #b`",
        "union",
        r#""vfs_read" { #a union #b }"#,
    );
}

/// THE ENGINE RUNS EVERY SET STEP THE LANGUAGE ACCEPTS (unit ST1b), over
/// the labels of `LABELS`, but for the residue `set_steps_test` pins.
#[test]
fn the_engine_runs_the_set_steps() {
    for query in [
        "#a minus #b",
        "#a minus instances(#b)",
        "#a intersect #b",
        r#""vfs_read" { all minus #a }"#,
        "(#a minus #b) where func",
        "#a union (#b where func)",
        "#a union #b",
    ] {
        let query = format!("{LABELS}{query}");
        parse(&query).unwrap_or_else(|e| panic!("`{query}` parses: {e}"));
        if let Err(e) = run_query_err(TEST_INPUT_ADVERSARIAL_CASES, &query) {
            panic!("`{query}` runs: {e}");
        }
    }
}
