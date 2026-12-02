//! Nothing carries by itself (roadmap unit L2b, decisions 22 and 27,
//! `DECISIONS.md` §2 "Carrying").
//!
//! **A word written on a statement acts on that statement only; what holds
//! for a block is written on a `context` line inside it.**  A `context` line
//! in braces holds for every statement of those braces at any depth, and not
//! for the statement that owns them.  One setting of a kind is in force: a
//! nearer `context` line, or a statement's own word, replaces a farther one;
//! two lines of one kind in one block are refused, wherever they stand.
//! `context hide(E)` hides for the block, and hidings add up along the
//! nesting; `hide(E)` on a statement covers that statement alone.  Braces
//! that hold only `context` lines are empty braces.
//!
//! The words that carried by themselves are gone, with no rewrite message:
//! `inherit(type)`, `inherit(relationship)`, `limits(inherit=)`,
//! `label(inherit=)`, `@@x`, `filter(…, inherit=)` and `ignore`.

use crate::parser::parse;
use crate::test_util::{run_query, TEST_INPUT_MODULES, TEST_INPUT_REFERENCE_ROLES};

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

/// The instances of the answer, sorted.
fn ids(fixture: &str, query: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = run_query(fixture, query)
        .nodes
        .as_vec()
        .iter()
        .map(|id| (*id).into())
        .collect();
    ids.sort();
    ids
}

/// The names of the answer, sorted, each once.
fn names(fixture: &str, query: &str) -> Vec<String> {
    let mut names: Vec<String> = run_query(fixture, query)
        .nodes
        .0
        .iter()
        .map(|node| node.symbol.name.clone())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// On the modules fixture `test.c` (93) calls `test.b` (92), which calls
/// `test.d` (94).  A `not "d"` on the child of `c` tests that child alone:
/// `d` is a grandchild of `c` all the same.
#[test]
fn not_on_a_statement_tests_that_statement_only() {
    assert_eq!(ids(TEST_INPUT_MODULES, r#""c" { { } }"#), vec![92, 93, 94]);
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#""c" { not "d" { } }"#),
        vec![92, 93, 94]
    );
}

/// `hide(E)` on a statement covers that statement alone; `context hide(E)`
/// in its braces covers every statement of them, at any depth.  Braces that
/// hold only `context` lines are one level of unnamed children.
#[test]
fn hide_on_a_statement_covers_it_and_a_context_line_its_block() {
    // `test.main` (942) calls `a` (91) and `b` (92); `other.main` (242) calls
    // `other.a` (201).
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#""main" { }"#),
        vec![91, 92, 201, 242, 942]
    );
    // On the statement: `main` is no `b`, so nothing changes.
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#""main" hide("b") { }"#),
        vec![91, 92, 201, 242, 942]
    );
    // On a `context` line of the braces: the children.
    let hidden = ids(TEST_INPUT_MODULES, r#""main" { context hide("b") }"#);
    assert_eq!(hidden, vec![91, 201, 242, 942]);
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#""main" { context hide("b"); { } }"#),
        hidden
    );
    // At any depth: `c` -> `b` -> `d`.
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#""c" { context hide("d"); { } }"#),
        vec![92, 93]
    );
    // A statement's own `hide` hides what its name would find.
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#""a" hide(package("test"))"#),
        vec![201, 301]
    );
}

/// A `context` line in braces holds for the statements of the braces, not for
/// their owner; a nearer line replaces a farther one of its kind for its
/// block; a statement's own word replaces it for that statement only.
#[test]
fn a_context_line_in_braces_holds_for_its_block_and_not_its_owner() {
    // `a` is 91 and 201 in `test_project` (packages `test` and `other`), and
    // 301 in `other_project`; the callee of 91 is 92, of 201 is 202.
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#""a" { context package("test") }"#),
        vec![91, 92, 201, 301]
    );
    // The top-level line holds for `a` and its braces; the nearer one
    // replaces it in the braces.
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            "context package(\"test\")\n\"a\" { context package(\"other\") }"
        ),
        vec![91]
    );
    // A statement's own word replaces it for that statement only.
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#""a" { context package("test"); package("other") { } }"#
        ),
        vec![91, 201, 202, 301]
    );
    // A statement's own word reaches none of its braces.
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#"package("test") "a" { }"#),
        vec![91, 92]
    );
}

/// `"main" { context calls; { } }` is two levels of calls: the line holds
/// for every statement of the braces at any depth.
#[test]
fn a_relationship_on_a_context_line_holds_at_every_depth_of_its_block() {
    let bare = names(TEST_INPUT_REFERENCE_ROLES, r#""caller" { { } }"#);
    let calls = names(
        TEST_INPUT_REFERENCE_ROLES,
        r#""caller" { context calls; { } }"#,
    );
    assert_eq!(
        calls,
        names(
            TEST_INPUT_REFERENCE_ROLES,
            r#""caller" { calls { calls } }"#
        )
    );
    assert_ne!(calls, bare);
    // A statement's own word replaces the line's for that statement only.
    assert_eq!(
        names(
            TEST_INPUT_REFERENCE_ROLES,
            r#""caller" { context calls; refs { } }"#
        ),
        names(TEST_INPUT_REFERENCE_ROLES, r#""caller" { refs { calls } }"#)
    );
}

/// What a `context` line in braces cannot hold, each refusal saying what to
/// write; the refusals of a top-level line hold inside braces too.
#[test]
fn what_a_context_line_in_braces_cannot_hold_is_refused() {
    refused_saying(
        r#""a" { context not "b"; { } }"#,
        "`not` on a `context` line: to leave out what `\"b\"` selects in every statement, \
         write `hide(\"b\")`",
    );
    refused_saying(
        r#""a" { context "b"; { } }"#,
        "`\"b\"` names a symbol, and a name cannot be put in a context: a `context` line \
         holds words a statement could write for itself, for every statement of its block \
         (a type, a project, a package, a relationship, a limit, nesting).  Write the name \
         on a statement of its own",
    );
    refused_saying(
        r#""a" { context search("abc") }"#,
        "`search(\"abc\")` is a source, and a source cannot be put in a context: a `context` \
         line holds words a statement could write for itself, for every statement of its \
         block.  Write the source on a statement of its own",
    );
    refused_saying(
        r#""a" { context @x }"#,
        "`@x` is a label, and a `context` line is not a statement: a label names one \
         statement's result set.  Write it on the statement it names",
    );
    refused_saying(
        r#""a" { context func { } }"#,
        "a `context` line has no braces: its words hold for every statement of its \
         block; write them after `context` on one line, and the statements as statements \
         of their own",
    );
    refused_saying(
        r#""a" { context _ }"#,
        "`_` is no setting: a `context` line holds words a statement could write for \
         itself, for every statement of its block (a type, a project, a package, a \
         relationship, a limit, nesting)",
    );
    refused_saying(r#"context _; "a""#, "`_` is no setting");
}

/// Two `context` lines of one kind in one pair of braces are refused,
/// wherever they stand; a line in nested braces is nearer, and replaces.
#[test]
fn two_context_lines_of_one_kind_in_one_block_are_refused() {
    refused_saying(
        "\"a\" {\n  context project(\"x\")\n  { }\n  context project(\"y\")\n}",
        "two `context` lines set the project: `project(\"x\")` on line 2 and \
         `project(\"y\")` on line 4. One setting of a kind holds for every statement of \
         its braces, wherever its line stands: keep one, or join them on one line: \
         `context project(\"x\") or project(\"y\")`",
    );
    refused_saying(
        r#""a" { context calls; context refs; { } }"#,
        "two `context` lines set the relationship",
    );
    // Hidings add up: no kind.
    accepted(r#""a" { context hide("x"); context hide("y"); { } }"#);
    // One in the query, one in braces; one in braces, one nested deeper.
    accepted(r#"context project("x"); "a" { context project("y"); { } }"#);
    accepted(r#""a" { context project("x"); { context project("y"); { } } }"#);
    // Sibling braces are separate blocks.
    accepted(r#""a" { context project("x") }; "b" { context project("y") }"#);
}

/// The words that carried by themselves are no words of the language.
#[test]
fn the_carrying_words_are_gone() {
    refused_saying(r#"func inherit(type) "a" { }"#, "unknown verb");
    refused_saying(r#""a" { calls inherit(relationship) { } }"#, "unknown verb");
    refused_saying(r#""a" inherit { }"#, "unknown verb");
    refused_saying(r#""a" @@x { }"#, "expected");
    refused_saying(
        r#""a" label("x", inherit=true) { }"#,
        "label: takes no named arguments, found 'inherit'",
    );
    refused_saying(
        r#""a" limits(symbols=5, inherit=false) { }"#,
        "unknown argument 'inherit'",
    );
    refused_saying(
        r#"filter("type", "func", inherit=true) "a""#,
        "filter: takes no named arguments, found 'inherit'",
    );
    refused_saying(r#""a" ignore("b") { }"#, "unknown verb");
    refused_saying(r#"ignore(package="p") "a""#, "unknown verb");
}

/// A `limits(…)` on a statement limits that statement; a `context` line holds
/// it for the block, and not for the owner of the braces.
#[test]
fn a_limit_on_a_statement_is_its_own() {
    // The symbols limit of the top-level statement and of its child.
    let limits = |query: &str| {
        let root = parse(query).unwrap();
        let top = root
            .scope()
            .statements()
            .find(|s| s.command().own_words().as_deref() == Some("\"main\""))
            .unwrap();
        let child = top.scope().statements().next().unwrap();
        (
            top.command().limits().symbols,
            child.command().limits().symbols,
        )
    };
    assert_eq!(limits(r#""main" limits(symbols=1) { }"#), (Some(1), None));
    assert_eq!(
        limits(r#""main" { context limits(symbols=1) }"#),
        (None, Some(1))
    );
    assert_eq!(
        limits(r#""main" { context limits(symbols=1); limits(symbols=2) { } }"#),
        (None, Some(2))
    );
    assert_eq!(
        limits(r#"context limits(symbols=1); "main" { }"#),
        (Some(1), Some(1))
    );
}

/// A nesting mode on a `context` line holds for its block, and not for the
/// owner of the braces; on a statement it is that statement's alone.
#[test]
fn nesting_on_a_context_line_holds_for_its_block() {
    use index::db_diesel::TraversalMode;
    let modes = |query: &str| {
        let root = parse(query).unwrap();
        let a = root
            .scope()
            .statements()
            .find(|s| s.command().own_words().as_deref() == Some("\"a\""))
            .unwrap();
        let b = a.scope().statements().next().unwrap();
        (a.command().traversal_mode(), b.command().traversal_mode())
    };
    assert_eq!(
        modes(r#""a" { context nested; "b" }"#),
        (TraversalMode::Unfolded, TraversalMode::Nested)
    );
    assert_eq!(
        modes(r#"context nested; "a" { "b" }"#),
        (TraversalMode::Nested, TraversalMode::Nested)
    );
    assert_eq!(
        modes(r#""a" nested { "b" }"#),
        (TraversalMode::Nested, TraversalMode::Unfolded)
    );
}
