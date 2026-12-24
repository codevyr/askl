//! `context` lines at the top level (roadmap unit L2a, decision 27,
//! `DECISIONS.md` §2 "Carrying"); inside braces, `nothing_carries_test`.
//!
//! **A `context` line holds words a statement could write for itself, and
//! they hold for every statement of the query, at any depth.**  Several kinds
//! may stand on one line (`context project("kueue") hide(package("fmt"))`);
//! one setting of each kind is in force, and a statement's own word of the
//! kind replaces it for that statement.  `hide(E)` leaves out what `E`
//! selects; hidings add up.  Position decides nothing: every `context` line
//! is installed before any statement is built, so a line after the
//! statements it governs acts as one before them.
//!
//! What this repairs, one test each: a term written before the word was
//! silently lost; the word reached only the statements after it; and a later
//! line overwrote an earlier one of its kind.

use crate::parser::parse;
use crate::test_util::{run_query, TEST_INPUT_MODULES};

fn refusal(query: &str) -> String {
    match parse(query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => format!("{e}"),
    }
}

fn refused_saying(query: &str, said: &str) {
    let err = refusal(query);
    assert!(err.contains(said), "`{query}`: expected {said:?} in: {err}");
}

fn accepted(query: &str) {
    if let Err(e) = parse(query) {
        panic!("`{query}` must be accepted: {e}");
    }
}

/// The instances of the answer on the modules fixture: `a` is 91 and 201 in
/// `test_project` (packages `test` and `other`), and 301 in `other_project`.
fn ids(query: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = run_query(TEST_INPUT_MODULES, query)
        .nodes
        .as_vec()
        .iter()
        .map(|id| (*id).into())
        .collect();
    ids.sort();
    ids
}

/// The first defect: the line reached only the statements after it.  A
/// `context` line after the statements acts as one before them.
#[test]
fn a_context_line_holds_for_the_statements_before_it() {
    assert_eq!(ids(r#""a""#), vec![91, 201, 301]);
    let before = ids("context project(\"other_project\")\n\"a\"");
    assert_eq!(before, vec![301]);
    assert_eq!(ids("\"a\"\ncontext project(\"other_project\")"), before);
    assert_eq!(ids(r#""a"; context project("other_project")"#), before);
    // At every depth, the braces of a statement before the line included.
    let nested = ids("context project(\"test_project\")\n\"a\" { }");
    assert_eq!(nested, vec![91, 92, 201, 202]);
    assert_eq!(ids("\"a\" { }\ncontext project(\"test_project\")"), nested);
    // Between two statements, it holds for both.
    assert_eq!(
        ids("\"a\" { }\ncontext project(\"test_project\")\n\"a\""),
        nested
    );
    // A hiding too.
    assert_eq!(
        ids("\"a\"\ncontext hide(package(\"test\"))"),
        vec![201, 301]
    );
}

/// The second defect: a term written before the word was silently lost.  The
/// word begins its line, and a term before it is refused.
#[test]
fn a_word_before_context_is_refused() {
    let said = "`context` begins its line";
    refused_saying(r#"project("other_project") context; "a""#, said);
    refused_saying(r#"hide(package("test")) context; "a""#, said);
    refused_saying(r#""a" context project("other_project")"#, said);
    // The whole message.
    refused_saying(
        r#"project("other_project") context"#,
        "`context` begins its line: write the words it holds after it \
         (`context project(\"kueue\") hide(package(\"fmt\"))`)",
    );
}

/// The third defect: a later line overwrote an earlier one of its kind.  One
/// setting of a kind holds for the whole query, so two `context` lines of one
/// kind are refused, whatever their order.
#[test]
fn two_context_lines_of_one_kind_are_refused() {
    let query = "context project(\"other_project\")\ncontext project(\"test_project\")\n\"a\"";
    refused_saying(
        query,
        "two `context` lines set the project: `project(\"other_project\")` on line 1 and \
         `project(\"test_project\")` on line 2. One setting of a kind holds for the whole \
         query, wherever its line stands: keep one, or join them on one line: `context \
         project(\"other_project\") or project(\"test_project\")`",
    );
    refused_saying(
        "context project(\"test_project\")\n\"a\"\ncontext project(\"other_project\")",
        "two `context` lines set the project",
    );
    // A type, a relationship, a package.
    refused_saying("context func\ncontext data\n\"a\"", "set the type");
    refused_saying(
        "context calls\ncontext refs\n\"a\" { }",
        "set the relationship",
    );
    refused_saying(
        "context package(\"test\")\ncontext package(\"other\")\n\"a\"",
        "set the package",
    );
    // Lines of `;`-separated statements count as lines.
    refused_saying(
        r#"context project("test_project"); context project("other_project"); "a""#,
        "two `context` lines set the project",
    );
    // A limit, and nesting: one in force, so one line.
    refused_saying(
        "context limits(symbols=3)\ncontext limits(listing=2)\n\"a\"",
        "two `context` lines set the limits",
    );
    // An `or` of one kind is one setting.
    assert_eq!(
        ids(r#"context project("test_project") or project("other_project"); "a""#),
        vec![91, 201, 301]
    );
    // Two of a kind on one line are two expressions side by side.
    refused_saying(
        r#"context project("test_project") project("other_project"); "a""#,
        "two project expressions side by side",
    );
}

/// Different kinds compose, on one line or on several; hidings add up, and a
/// second `hide` is no second setting of a kind.
#[test]
fn kinds_compose_and_hidings_add_up() {
    let one_line = ids(r#"context project("test_project") hide(package("test")); "a""#);
    assert_eq!(one_line, vec![201]);
    assert_eq!(
        ids("context project(\"test_project\")\ncontext hide(package(\"test\"))\n\"a\""),
        one_line
    );
    assert_eq!(
        ids("context hide(package(\"test\"))\n\"a\"\ncontext project(\"test_project\")"),
        one_line
    );
    let both = ids("context hide(package(\"test\"))\ncontext hide(package(\"other\"))\n\"a\"");
    assert_eq!(both, vec![301]);
    assert_eq!(
        ids(r#"context hide(package("test")) hide(package("other")); "a""#),
        both
    );
    assert_eq!(
        ids(r#"context hide(package("test") or package("other")); "a""#),
        both
    );
    // A context line that holds nothing configures nothing.
    assert_eq!(ids("context\n\"a\""), vec![91, 201, 301]);
}

/// A statement's own word of a kind replaces the setting for that statement.
#[test]
fn a_statements_own_word_replaces_the_setting() {
    assert_eq!(
        ids("context project(\"other_project\")\nproject(\"test_project\") \"a\""),
        vec![91, 201]
    );
    assert_eq!(
        ids("context project(\"other_project\")\nproject(\"test_project\") \"a\"; \"a\""),
        vec![91, 201, 301]
    );
}

/// What a `context` line cannot hold, each refusal saying what to write.
#[test]
fn what_a_context_line_cannot_hold_is_refused() {
    // Braces.
    let braces = "a `context` line has no braces";
    refused_saying(r#"context { project("test_project") }; "a""#, braces);
    refused_saying(r#"context project("test_project") { "a" }"#, braces);
    // A name, a source, a label.
    refused_saying(r#"context "a""#, "a name cannot be put in a context");
    refused_saying(r#"context func("a")"#, "a name cannot be put in a context");
    refused_saying(r#"context "a" or "b""#, "a name cannot be put in a context");
    refused_saying(
        r#"context search("abc")"#,
        "a source cannot be put in a context",
    );
    refused_saying(r#"context all"#, "a source cannot be put in a context");
    refused_saying(
        r#""a" @x; context #x"#,
        "a source cannot be put in a context",
    );
    refused_saying(r#"context @x; "a""#, "a label");
    // `not E` offers `hide(E)`.
    refused_saying(
        r#"context not package("test"); "a""#,
        "`not` on a `context` line: to leave out what `package(\"test\")` selects in \
         every statement, write `hide(package(\"test\"))`",
    );
    refused_saying(
        r#"context func and not "len"; "a""#,
        "write `hide(\"len\")`",
    );
    // `ignore` is no word.
    refused_saying(
        r#"context ignore("b"); "a""#,
        "`ignore` is not a word of the language",
    );
    // Statement words.
    refused_saying(
        r#"context quiet; "a""#,
        "a `context` line is not a statement",
    );
    refused_saying(
        r#"context forced "x"; "a""#,
        "a `context` line is not a statement",
    );
    // The word once.
    refused_saying(r#"context context func; "a""#, "`context` is written twice");
}

/// `hide( … )` stands on a `context` line or on a statement, and takes tests.
#[test]
fn hide_takes_tests() {
    accepted(r#""a" hide(package("test"))"#);
    refused_saying(r#"context hide; "a""#, "`hide` takes what it hides");
    refused_saying(r#"context hide(#x); "a""#, "cannot appear in an expression");
    refused_saying(r#"context hide(calls); "a""#, "takes tests");
    accepted(r#"context hide("a" or func or project("p") or package("q")); "a""#);
}

/// `preamble` is no word of the language.
#[test]
fn preamble_is_an_unknown_word() {
    refused_saying(
        r#"preamble project("test_project"); "a""#,
        "`preamble` is not a word of the language",
    );
    refused_saying(
        r#"preamble { project("test_project") }; "a""#,
        "`preamble` is not a word of the language",
    );
}

/// A relationship on a `context` line reaches every statement in braces,
/// wherever the line stands; a top-level statement is reached from nothing.
#[test]
fn a_relationship_on_a_context_line_reaches_every_statement_in_braces() {
    let names = |query: &str| -> Vec<String> {
        let mut names: Vec<String> = run_query(crate::test_util::TEST_INPUT_REFERENCE_ROLES, query)
            .nodes
            .0
            .iter()
            .map(|node| node.symbol.name.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    };
    let before = names(r#"context calls; "caller" { }"#);
    assert_eq!(before, vec!["caller".to_string(), "hook".to_string()]);
    assert_eq!(names(r#""caller" { }; context calls"#), before);
    // `not` before a relationship is a relationship expression, allowed on
    // a `context` line (unit PA1); the engine refuses it when the query runs,
    // until its read exists.
    accepted(r#"context not calls; "caller" { }"#);
    match crate::test_util::run_query_err(
        crate::test_util::TEST_INPUT_REFERENCE_ROLES,
        r#"context not calls; "caller" { }"#,
    ) {
        Ok(_) => panic!("`context not calls` must be refused when it runs"),
        Err(e) => assert!(
            e.to_string()
                .contains("`not calls` is not supported yet: the engine cannot run it"),
            "{e}"
        ),
    }
}
