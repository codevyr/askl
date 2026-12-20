//! What is hidden can be shown again (roadmap unit L2d, decisions 18, 20,
//! 22, 25 and 27, `DECISIONS.md` §2 "Carrying").
//!
//! One test per sentence of the rule:
//!
//! - `context hide(E)` hides what E selects for every statement of the
//!   block; `context unhide(B)` shows what B selects again; `context
//!   unhide` shows again everything hidden outside the block.  Hidings add
//!   up; a different `hide` never replaces one.
//! - On a statement a word acts on that statement only; on a `context` line
//!   it acts on the block: `"Sprintf" unhide` finds a hidden Sprintf there.
//! - Hiding applies before a statement selects or tests anything, so a name
//!   does not find what is hidden, in every read: a named statement, a child
//!   reached from its parent, a parent found from its child, a `where` test,
//!   a label use.  A statement that finds nothing because of hiding is an
//!   ordinary empty match, not a refusal.  `unhide` never selects.
//! - Hiding is local to its statement or block and says nothing about the
//!   drawing.
//! - `context any(type)` cancels a type that reaches a block from outside;
//!   `any(kind)` for the other kinds of setting.
//! - A top-level `context unhide` is accepted (roadmap unit L4b): an
//!   `unhide` with nothing hidden before it gets a notice, never a refusal.
//! - The hidden set is compiled from the record into each statement's filter
//!   as `NOT X OR B`, in the order the words apply (farther out first, then
//!   as written: `hiding_order_test.rs`): two blocks with different hidden
//!   sets never share a predicate, and so never a key.

use crate::parser::parse;
use crate::statement::Statement;
use crate::test_util::{
    run_query, TEST_INPUT_MODULES, TEST_INPUT_REFERENCE_ROLES, TEST_INPUT_TYPE_FILTER,
};
use sha2::{Digest, Sha256};
use std::rc::Rc;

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

/// The statement of `query` whose own words are `words`.
fn statement(query: &str, words: &str) -> Rc<Statement> {
    fn find(scope_of: &Rc<Statement>, words: &str) -> Option<Rc<Statement>> {
        scope_of.scope().statements().find_map(|s| {
            if s.command().own_words().as_deref() == Some(words) {
                Some(s)
            } else {
                find(&s, words)
            }
        })
    }
    let root = parse(query).unwrap_or_else(|e| panic!("`{query}` parses: {e}"));
    find(&root, words).unwrap_or_else(|| panic!("`{query}` has a statement `{words}`"))
}

/// The `n`th statement with no words of its own, depth first.
fn unnamed(query: &str, n: usize) -> Rc<Statement> {
    fn all(scope_of: &Rc<Statement>, out: &mut Vec<Rc<Statement>>) {
        for s in scope_of.scope().statements() {
            if s.command().own_words().is_none() {
                out.push(s.clone());
            }
            all(&s, out);
        }
    }
    let root = parse(query).unwrap_or_else(|e| panic!("`{query}` parses: {e}"));
    let mut out = Vec::new();
    all(&root, &mut out);
    out.into_iter()
        .nth(n)
        .unwrap_or_else(|| panic!("`{query}` has {} unnamed statements", n + 1))
}

/// The canonical hash of a statement's filter conjunction: what the layer
/// keys and the SQL of its reads are made of.
fn conjunction_key(statement: &Statement) -> [u8; 32] {
    let mut h = Sha256::new();
    statement.predicate().conjunction().hash_into(&mut h);
    h.finalize().into()
}

// On the modules fixture: `test.main` (942) calls `test.a` (91) and `test.b`
// (92); `test.a` calls `test.b`; `test.c` (93) calls `test.b`; `test.b` calls
// `test.d` (94); `other.main` (242) calls `other.a` (201), which calls
// `other.b` (202).  `project_only.a` (301) is in `other_project`.

/// `context unhide(B)` shows again, for every statement of its block, what
/// B selects of what is hidden outside the block, by set: `"b"` out of a
/// hidden `package("test")`.
#[test]
fn a_context_unhide_shows_again_what_it_selects_for_its_block() {
    // `test.c` -> `test.b` -> `test.d`.
    assert_eq!(ids(TEST_INPUT_MODULES, r#""c" { { } }"#), vec![92, 93, 94]);
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#"context hide("b"); "c" { { } }"#),
        vec![93]
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide("b"); "c" { context unhide("b"); { } }"#
        ),
        vec![92, 93, 94]
    );
    // By set: `b` out of a hidden package; `a`, of the same package, stays
    // hidden.  The top-level statement shows everything hidden again for
    // itself (`unhide` on a statement).
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide(package("test")); "main" unhide { context unhide("b") }"#
        ),
        vec![92, 201, 242, 942]
    );
}

/// A bare `context unhide` shows again everything hidden outside its block.
#[test]
fn a_bare_context_unhide_shows_again_everything_hidden_outside() {
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide(package("test")); "main" unhide { context unhide }"#
        ),
        vec![91, 92, 201, 242, 942]
    );
    // Outside: two hidings, two blocks out.
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide("b"); "c" { context hide("d"); { context unhide } }"#
        ),
        vec![93]
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#""c" { context hide("b"); { context hide("d"); { context unhide } } }"#
        ),
        vec![93]
    );
}

/// Hidings add up, along the nesting and on one line: a different `hide`
/// never replaces one; and an `unhide` shows again only what its own set
/// selects.
#[test]
fn hidings_add_up_and_an_unhide_takes_out_only_its_own_set() {
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide("d"); "c" { context hide("b"); { } }"#
        ),
        vec![93]
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#""c" { context hide("d") hide("b"); { } }"#
        ),
        vec![93]
    );
    // Showing `d` again leaves `b` hidden, so nothing reaches `d`.
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide("d") hide("b"); "c" { context unhide("d"); { } }"#
        ),
        vec![93]
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide("d") hide("b"); "c" { context unhide("b"); { } }"#
        ),
        vec![92, 93]
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide("d") hide("b"); "c" { context unhide("b" or "d"); { } }"#
        ),
        vec![92, 93, 94]
    );
}

/// An `unhide` shows again what is hidden farther out, and a hiding nearer
/// in hides again: farther-out blocks apply first.
#[test]
fn a_hiding_nearer_in_hides_again() {
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide("b"); "c" { context unhide("b"); { context hide("d") } }"#
        ),
        vec![92, 93]
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#""c" { context hide("b"); { context unhide("b"); { context hide("b") } } }"#
        ),
        vec![93]
    );
}

/// On a statement a word acts on that statement only: `unhide(B)` written
/// on a child shows B again for that child, not for its braces.  "This node
/// and everything below" is a `context` line in its braces.
#[test]
fn unhide_on_a_statement_covers_that_statement_only() {
    // `d` is a grandchild of `c`.
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide("d"); "c" { unhide("d") { } }"#
        ),
        vec![92, 93]
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide("d"); "c" { { unhide("d") } }"#
        ),
        vec![92, 93, 94]
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide("d"); "c" { { context unhide("d") } }"#
        ),
        vec![92, 93, 94]
    );
}

/// `"Sprintf" unhide` finds a hidden Sprintf there, and nowhere else.
#[test]
fn a_bare_unhide_on_a_statement_finds_what_is_hidden() {
    let hidden = r#"context hide(package("test")); "c""#;
    assert_eq!(ids(TEST_INPUT_MODULES, hidden), Vec::<i64>::new());
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide(package("test")); "c" unhide"#
        ),
        vec![93]
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide(package("test")); "c" unhide(package("test"))"#
        ),
        vec![93]
    );
    // Its braces are hidden still.
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide(package("test")); "c" unhide { }"#
        ),
        vec![93]
    );
}

/// HIDING APPLIES BEFORE A STATEMENT SELECTS OR TESTS ANYTHING: a name does
/// not find what is hidden, in each read a statement can be found by.  A
/// statement that finds nothing because of hiding is an ordinary empty
/// match, not a refusal.
#[test]
fn a_name_does_not_find_what_is_hidden_in_any_read() {
    let hide = r#"context hide(package("test"))"#;
    // A named statement: the `a` of every other package.
    assert_eq!(
        ids(TEST_INPUT_MODULES, &format!("{hide}; \"a\"")),
        vec![201, 301]
    );
    // An empty match, not a refusal.
    assert_eq!(
        ids(TEST_INPUT_MODULES, &format!("{hide}; \"d\"")),
        Vec::<i64>::new()
    );
    // A child reached from its parent: the hidden `test.a` is no child of
    // `test.main`, so that `main` has no `a` and is not in the answer.
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#""main" { context hide(package("test")); "a" }"#
        ),
        vec![201, 242]
    );
    // A parent found from its child: the functions that refer to a `b` (`test.b` 92,
    // `other.b` 202), but not `main`.
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#"func { refs "b" }"#),
        vec![91, 92, 93, 201, 202, 942]
    );
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#"func hide("main") { refs "b" }"#),
        vec![91, 92, 93, 201, 202]
    );
    // A `where` test of a source.
    assert_eq!(
        ids(TEST_INPUT_MODULES, &format!("{hide}; all where \"a\"")),
        vec![201, 301]
    );
    // A label use: what the label holds is a source of the statement that
    // uses it, and the statement hides before it selects.
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#"quiet @x "a"; #x"#),
        vec![91, 201, 301]
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"quiet @x "a"; #x hide(package("test"))"#
        ),
        vec![201, 301]
    );
}

/// `unhide` never selects: a statement that writes nothing but `unhide`
/// selects what it would select without it.
#[test]
fn unhide_never_selects() {
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#""c" { unhide("d") }"#),
        ids(TEST_INPUT_MODULES, r#""c" { }"#)
    );
    assert_eq!(ids(TEST_INPUT_MODULES, r#""c" unhide("a")"#), vec![93]);
    // Nothing hidden, nothing shown again: the same answer.
    assert_eq!(
        ids(TEST_INPUT_MODULES, r#""c" { context unhide; { } }"#),
        vec![92, 93, 94]
    );
}

/// HIDING IS LOCAL TO ITS STATEMENT OR BLOCK AND SAYS NOTHING ABOUT THE
/// DRAWING: a symbol one branch hides and another statement selects is in
/// the answer, with the lines the index has between it and every other
/// shown symbol.
#[test]
fn hiding_says_nothing_about_the_drawing() {
    let res = run_query(TEST_INPUT_MODULES, r#""main" { context hide("b") }; "b""#);
    let mut ids: Vec<i64> = res.nodes.as_vec().iter().map(|id| (*id).into()).collect();
    ids.sort();
    // `"b"` is `test.b` (92) and `other.b` (202).
    assert_eq!(ids, vec![91, 92, 201, 202, 242, 942]);
    let edges = crate::test_util::format_edges(res.edges);
    for edge in ["942-92", "91-92"] {
        assert!(
            edges.iter().any(|e| e.contains(edge)),
            "`{edge}` is drawn: {edges:?}"
        );
    }
}

/// `context any(type)` cancels a type that reaches a block from outside;
/// the nearer `context` line replaces the farther one of its kind.
#[test]
fn any_type_cancels_a_type_from_outside() {
    // `file_x` holds the functions `func_a`, `func_b`, `gen_g`; `func_a`
    // holds `data_d` and `macro_m`, `func_b` holds `gen_g` and `data_g`.
    let typed = names(TEST_INPUT_TYPE_FILTER, r#""file_x" { context func; { } }"#);
    assert!(!typed.contains(&"data_d".to_string()), "{typed:?}");
    let any = names(
        TEST_INPUT_TYPE_FILTER,
        r#""file_x" { context func; { context any(type) } }"#,
    );
    assert!(any.contains(&"data_d".to_string()), "{any:?}");
    assert_eq!(
        any,
        names(TEST_INPUT_TYPE_FILTER, r#""file_x" { func { } }"#)
    );
    // On a statement, for that statement only.
    assert_eq!(
        names(
            TEST_INPUT_TYPE_FILTER,
            r#""file_x" { context func; any(type) { } }"#
        ),
        names(TEST_INPUT_TYPE_FILTER, r#""file_x" { { func } }"#)
    );
}

/// `any(project)` and `any(package)` cancel their setting: the statement's
/// predicate is the one it has with no setting of the kind; and
/// `any(relationship)` reaches a block by any of the four.
#[test]
fn any_kind_cancels_the_setting_of_its_kind() {
    for (kind, setting) in [
        ("project", r#"project("p")"#),
        ("package", r#"package("q")"#),
    ] {
        let cancelled =
            format!(r#""x" {{ context {setting}; "y" {{ context any({kind}); "z" }} }}"#);
        let plain = r#""x" { "y" { "z" } }"#;
        assert_eq!(
            conjunction_key(&statement(&cancelled, r#""z""#)),
            conjunction_key(&statement(plain, r#""z""#)),
            "`any({kind})` cancels `{setting}`"
        );
        let on_statement = format!(r#""x" {{ context {setting}; any({kind}) "y" }}"#);
        assert_eq!(
            conjunction_key(&statement(&on_statement, &format!(r#"any({kind}) "y""#))),
            conjunction_key(&statement(plain, r#""y""#)),
        );
        // The record names the line that cancelled it.
        let record = statement(&cancelled, r#""z""#).context().clone();
        let dimension = match kind {
            "project" => crate::verb::Dimension::Project,
            _ => crate::verb::Dimension::Package,
        };
        assert_eq!(
            record.setting(dimension).unwrap().place().as_str().trim(),
            format!("any({kind})")
        );
    }
    assert_eq!(
        names(
            TEST_INPUT_REFERENCE_ROLES,
            r#""caller" { context calls; { context any(relationship) } }"#
        ),
        names(TEST_INPUT_REFERENCE_ROLES, r#""caller" { calls { } }"#)
    );
}

/// What the design text refuses, each refusal saying what to write.
#[test]
fn what_unhide_and_any_refuse() {
    // An `unhide` with nothing hidden before it is never refused, at the top
    // level either (`DECISIONS.md` §4b): it gets a notice.
    accepted(r#"context unhide; "a""#);
    accepted(r#"context unhide(package("fmt")); "a""#);
    // A top-level statement's own `unhide` is no `context` line.
    accepted(r#"context hide(package("fmt")); "Sprintf" unhide"#);
    accepted(r#""a" { context unhide }"#);
    // A source is refused inside, as inside `hide( … )`.
    refused_saying(
        r#""a" unhide(search("abc"))"#,
        "`search` materialises a layer; its emission is not a single predicate query, so \
         it cannot appear in an expression",
    );
    refused_saying(
        r#""a" unhide(calls)"#,
        "`calls` is not shown again: `unhide( … )` takes tests",
    );
    refused_saying(
        r#""a" { "b" or unhide("c") }"#,
        "`unhide( … )` is no part of an expression",
    );
    refused_saying(
        r#""a" { context any(name) }"#,
        "`any(name)`: a name is no setting, and nothing holds one for a block to cancel. \
         `any( … )` cancels the setting of a kind: write `any(type)`, `any(project)`, \
         `any(package)` or `any(relationship)`",
    );
    refused_saying(
        r#""a" { context any(func) }"#,
        "`any(func)`: `any( … )` cancels the setting of a kind: write `any(type)`, \
         `any(project)`, `any(package)` or `any(relationship)`",
    );
    // One expression of a kind: a setting and its cancellation side by side.
    refused_saying(r#""a" { context func any(type) }"#, "type");
    refused_saying(
        r#""a" { context func; context any(type); { } }"#,
        "two `context` lines set the type",
    );
    // `any("x")` is the name of any type, as before.
    accepted(r#"any("x")"#);
}

/// The record holds the hidden list and what is shown again, each with its
/// place; the hidden set it compiles has the depth of every entry, so two
/// blocks with different hidden sets never share a predicate (and so never
/// a layer key or a cached read).
#[test]
fn the_hidden_set_is_compiled_from_the_record_with_its_depth() {
    let q = r#"context hide("b"); "c" { context unhide("b"); { context hide("d") } }"#;
    // The top-level `context` line is a statement of the query too.
    let record = unnamed(q, 2).context().clone();
    let hidden: Vec<_> = record
        .hidden()
        .map(|h| h.place().as_str().trim().to_string())
        .collect();
    let shown: Vec<_> = record
        .shown_again()
        .map(|h| h.place().as_str().trim().to_string())
        .collect();
    assert_eq!(hidden, vec![r#"hide("b")"#, r#"hide("d")"#]);
    assert_eq!(shown, vec![r#"unhide("b")"#]);

    // The same entries at other depths: other predicates.
    let one = r#""c" { context hide("b"); { context unhide("b"); { } } }"#;
    let other = r#""c" { context unhide("b"); { context hide("b"); { } } }"#;
    assert_ne!(
        conjunction_key(&unnamed(one, 1)),
        conjunction_key(&unnamed(other, 1))
    );
    // A hiding shown again by a bare `unhide` is no term at all; one that is
    // not shown again is its `not`, as before.
    let gone = r#""c" { context hide("b"); { context unhide; { } } }"#;
    assert_eq!(
        conjunction_key(&unnamed(gone, 1)),
        conjunction_key(&unnamed(r#""c" { { { } } }"#, 1))
    );
    // Hidden, shown again, hidden again: three different predicates.
    let keys = [
        r#""c" { context hide("b"); { } }"#,
        r#""c" { context hide("b"); { context unhide("b") } }"#,
        r#""c" { context hide("b"); { context unhide("b"); { context hide("b") } } }"#,
    ]
    .map(|q| {
        let root = parse(q).unwrap();
        let mut deepest = root.clone();
        while let Some(next) = deepest.scope().statements().next() {
            deepest = next;
        }
        conjunction_key(&deepest)
    });
    assert_ne!(keys[0], keys[1]);
    assert_ne!(keys[1], keys[2]);
}
