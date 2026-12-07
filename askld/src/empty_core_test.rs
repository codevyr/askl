//! THE NOTE OF AN EMPTY CORE OF THREE OR MORE STATEMENTS (unit A5c;
//! `statement::compiled::emptiness_note`).  Each test runs the compiled
//! core, reads the one note it says (or that it says none), and holds the
//! note against the reference evaluator (`reference_answer`) under the
//! reading the note is said by:
//!
//! "`S` matched symbols, but none of them [also] relate to `N`" is TRUE when
//! `S`'s words match rows, `N` as the rest of the query beyond it (away from
//! `S`) narrows it has rows, and no row `S`'s words match relates along the
//! line to one of those.  So, by the evaluator: the query with `S`'s side cut
//! down to `S` alone is empty ([`Truth::cut_to_receiver`]), and the query of
//! `N`'s side alone gives `N` rows ([`Truth::neighbours_side`]).
//!
//! The same is checked by the oracle's own cut of the core at the named
//! line (`reference_answer::note_truth`), which also checks the other
//! reading (OPEN (A5c)): each side of the line, reduced by itself, has rows.
//!
//! The root of the core is moved by the statements' sizes (the smallest
//! statement read whole is the root) and by the probe cap (a statement of
//! more rows than the cap is walked to, not read whole; at cap 0 nothing is
//! read whole and the first statement is the root).

use crate::reference_answer::reference_answer;
use crate::test_util::{run_query_with_executor, run_query_with_walk_budgets, TEST_INPUT_A};

/// What the compiled core said of the query: its notes of an emptied
/// statement, the text of its root, and whether it was cut.
struct Said {
    notes: Vec<String>,
    root: String,
    cut: bool,
    fact_rows: usize,
}

fn is_note(w: &str) -> bool {
    w.contains("matched symbols, but none of them") || w.contains("found nothing that relates to")
}

fn said(query: &str, cap: Option<usize>) -> Said {
    let (res, ctx) = run_query_with_executor(TEST_INPUT_A, query, true, cap);
    assert_eq!(
        ctx.compiled.cores.len(),
        1,
        "`{query}` cap {cap:?}: one compiled core ({:?})",
        ctx.compiled.placements
    );
    let core = &ctx.compiled.cores[0];
    let statements = statements_of(query);
    Said {
        notes: res
            .warnings
            .iter()
            .map(|w| w.to_string())
            .filter(|w| is_note(w))
            .collect(),
        root: statements[core.root - 1].clone(),
        cut: core.kept.iter().any(|k| k.lower_bound),
        fact_rows: core.fact_rows,
    }
}

/// The statements' texts as the answer names them, in pre-order.
fn statements_of(query: &str) -> Vec<String> {
    let ast = crate::parser::parse(query).unwrap();
    let mut out = Vec::new();
    let _ = crate::scope::visit::<_, ()>(ast.scope(), &mut |s| {
        out.push(
            s.command()
                .query_statement_span()
                .as_str()
                .trim()
                .to_string(),
        );
        Ok(true)
    });
    out
}

/// A note held against the evaluator.
struct Truth<'a> {
    /// The query with the receiver's side cut down to the receiver alone:
    /// empty when no row the receiver's words match relates to the
    /// neighbour as the rest beyond it narrows it.
    cut_to_receiver: &'a str,
    /// The query of the neighbour's side alone, and the neighbour's text in
    /// it: the neighbour, narrowed by what lies beyond it, has rows.
    neighbours_side: &'a str,
    neighbour: &'a str,
    /// The receiver's words alone: they match rows.
    receiver_alone: &'a str,
}

impl Truth<'_> {
    fn holds(&self) {
        let cut = reference_answer(TEST_INPUT_A, self.cut_to_receiver).unwrap();
        assert!(
            cut.statements.iter().all(|s| s.instances.is_empty()),
            "`{}` is not empty: {cut:#?}",
            self.cut_to_receiver
        );
        // Two statements can share the span the answer names them by
        // (`{ { } }`): their rows are compared as one.
        let side = reference_answer(TEST_INPUT_A, self.neighbours_side).unwrap();
        assert!(
            side.statements
                .iter()
                .any(|s| s.text.trim() == self.neighbour && !s.instances.is_empty()),
            "`{}` in `{}` has no rows",
            self.neighbour,
            self.neighbours_side
        );
        let own = reference_answer(TEST_INPUT_A, self.receiver_alone).unwrap();
        assert!(
            own.statements.iter().all(|s| !s.instances.is_empty()),
            "`{}` matches nothing",
            self.receiver_alone
        );
    }
}

/// One empty core: the query, the probe cap, the root expected, and the
/// one note expected with what makes it true.
fn check(query: &str, cap: Option<usize>, root: &str, note: &str, truth: Truth<'_>) {
    let s = said(query, cap);
    assert_eq!(s.root, root, "`{query}` cap {cap:?}: the root");
    assert!(!s.cut, "`{query}` cap {cap:?}: not cut");
    assert_eq!(s.notes, vec![note.to_string()], "`{query}` cap {cap:?}");
    assert!(
        s.fact_rows > 0,
        "`{query}` cap {cap:?}: the facts came back"
    );
    truth.holds();
    // And by the oracle's own cut of the core at the line
    // (`reference_answer::note_truth`), under both readings.
    let parts: Vec<&str> = note.split('`').collect();
    let truths =
        crate::reference_answer::note_truth(TEST_INPUT_A, query, parts[1], parts[3]).unwrap();
    assert!(!truths.is_empty(), "`{query}`: no such line");
    for t in truths {
        let literal = if note.contains("found nothing") {
            t.found_nothing
        } else {
            t.literal
        };
        assert!(literal && t.halves, "`{query}`: {note}: {t:?}");
    }
}

/// A CHAIN `X { Y { Z } }`, its inner line empty (`"a"` calls `"b"`, not
/// `"e"`), read from each of its three statements, the lines walked or
/// tested.
#[test]
fn a_chain_emptied_by_its_inner_line_names_it_from_every_root() {
    // From X, every statement read whole: the lines are tests; `"a"` is
    // the statement whose test empties it, and `"e"`, a leaf, has rows.
    let a_e = Truth {
        cut_to_receiver: r#""a" { "e" }"#,
        neighbours_side: r#""e""#,
        neighbour: r#""e""#,
        receiver_alone: r#""a""#,
    };
    for cap in [None, Some(1)] {
        check(
            r#""main" { "a" { "e" } }"#,
            cap,
            r#""main""#,
            r#"`"a"` matched symbols, but none of them also relate to `"e"`"#,
            Truth { ..a_e },
        );
    }
    // From X, every line walked (cap 0): the walk from `"a"` reaches no
    // `"e"`.
    check(
        r#""main" { "a" { "e" } }"#,
        Some(0),
        r#""main""#,
        r#"`"e"` matched symbols, but none of them relate to `"a"`"#,
        Truth {
            cut_to_receiver: r#""main" { "a" { "e" } }"#,
            neighbours_side: r#""main" { "a" }"#,
            neighbour: r#""a""#,
            receiver_alone: r#""e""#,
        },
    );
    // From Y, the middle: its two lines; without the inner one it keeps
    // rows (`"main"` calls `"a"`), so the leaf beyond the inner one is named.
    for cap in [None, Some(1)] {
        check(
            r#""main" or "d" { "a" { "e" or "g" } }"#,
            cap,
            r#""a""#,
            r#"`"e" or "g"` matched symbols, but none of them relate to `"a"`"#,
            Truth {
                cut_to_receiver: r#""main" or "d" { "a" { "e" or "g" } }"#,
                neighbours_side: r#""main" or "d" { "a" }"#,
                neighbour: r#""a""#,
                receiver_alone: r#""e" or "g""#,
            },
        );
    }
    // From Z: read whole, the test of `"e"` against the middle empties it
    // while the middle, narrowed by X, has rows.
    check(
        r#""main" or "d" { "a" or "f" { "e" } }"#,
        None,
        r#""e""#,
        r#"`"e"` matched symbols, but none of them relate to `"a" or "f"`"#,
        Truth {
            cut_to_receiver: r#""main" or "d" { "a" or "f" { "e" } }"#,
            neighbours_side: r#""main" or "d" { "a" or "f" }"#,
            neighbour: r#""a" or "f""#,
            receiver_alone: r#""e""#,
        },
    );
    // From Z, the middle walked to: the walk from `"e"` reaches none of it.
    check(
        r#""main" or "d" { "a" or "f" { "e" } }"#,
        Some(1),
        r#""e""#,
        r#"`"a" or "f"` matched symbols, but none of them also relate to `"e"`"#,
        Truth {
            cut_to_receiver: r#""a" or "f" { "e" }"#,
            neighbours_side: r#""e""#,
            neighbour: r#""e""#,
            receiver_alone: r#""a" or "f""#,
        },
    );
}

/// The same chain, its OUTER line empty (`"d"` does not call `"a"`; `"a"`
/// calls `"b"`), from each root.
#[test]
fn a_chain_emptied_by_its_outer_line_names_it_from_every_root() {
    // From X, read whole: X's test against the middle, which keeps rows
    // (`"a"` calls `"b"`), empties X.
    check(
        r#""d" { "a" { "b" } }"#,
        None,
        r#""d""#,
        r#"`"d"` matched symbols, but none of them also relate to `"a"`"#,
        Truth {
            cut_to_receiver: r#""d" { "a" { "b" } }"#,
            neighbours_side: r#""a" { "b" }"#,
            neighbour: r#""a""#,
            receiver_alone: r#""d""#,
        },
    );
    // From X, walked: the walk from `"d"` reaches no `"a"`.
    check(
        r#""d" { "a" { "b" } }"#,
        Some(0),
        r#""d""#,
        r#"`"a"` matched symbols, but none of them relate to `"d"`"#,
        Truth {
            cut_to_receiver: r#""d" { "a" }"#,
            neighbours_side: r#""d""#,
            neighbour: r#""d""#,
            receiver_alone: r#""a""#,
        },
    );
    // From Y: without the outer line Y keeps rows, so X, a leaf, is named.
    for cap in [None, Some(1)] {
        check(
            r#""d" or "f" { "a" { "b" or "g" } }"#,
            cap,
            r#""a""#,
            r#"`"d" or "f"` matched symbols, but none of them also relate to `"a"`"#,
            Truth {
                cut_to_receiver: r#""d" or "f" { "a" { "b" or "g" } }"#,
                neighbours_side: r#""a" { "b" or "g" }"#,
                neighbour: r#""a""#,
                receiver_alone: r#""d" or "f""#,
            },
        );
    }
    // From Z, read whole: the middle (read whole) is emptied by its test
    // against X, a leaf.
    check(
        r#""d" or "g" { "a" or "main" { "b" } }"#,
        None,
        r#""b""#,
        r#"`"a" or "main"` matched symbols, but none of them relate to `"d" or "g"`"#,
        Truth {
            cut_to_receiver: r#""d" or "g" { "a" or "main" }"#,
            neighbours_side: r#""d" or "g""#,
            neighbour: r#""d" or "g""#,
            receiver_alone: r#""a" or "main""#,
        },
    );
    // From Z, walked: the walk from the middle reaches no X.
    check(
        r#""d" or "g" { "a" or "main" { "b" } }"#,
        Some(1),
        r#""b""#,
        r#"`"d" or "g"` matched symbols, but none of them also relate to `"a" or "main"`"#,
        Truth {
            cut_to_receiver: r#""d" or "g" { "a" or "main" { "b" } }"#,
            neighbours_side: r#""a" or "main" { "b" }"#,
            neighbour: r#""a" or "main""#,
            receiver_alone: r#""d" or "g""#,
        },
    );
}

/// A FAN: one parent, two children.  One child's line empty: that child is
/// named, against the parent as its other child narrows it.
#[test]
fn a_fan_with_one_empty_line_names_that_child() {
    check(
        r#""main" { "a" ; "e" }"#,
        None,
        r#""main""#,
        r#"`"e"` matched symbols, but none of them relate to `"main"`"#,
        Truth {
            cut_to_receiver: r#""main" { "a" ; "e" }"#,
            neighbours_side: r#""main" { "a" }"#,
            neighbour: r#""main""#,
            receiver_alone: r#""e""#,
        },
    );
}

/// A FAN whose lines each pass alone but not together (`"main"` calls `"a"`
/// and `"b"`, `"d"` calls `"e"` and `"f"`): read from the parent, the first
/// child is named against the parent as the other child narrows it; read
/// from a child (`func { "b" ; "e" }`, from `"e"`), the core is a chain and
/// its far leaf is named.
#[test]
fn a_fan_whose_lines_pass_alone_but_not_together_names_a_child() {
    check(
        r#""main" or "d" { "a" or "b" or "c" ; "e" or "f" or "g" }"#,
        None,
        r#""main" or "d""#,
        r#"`"a" or "b" or "c"` matched symbols, but none of them relate to `"main" or "d"`"#,
        Truth {
            cut_to_receiver: r#""main" or "d" { "a" or "b" or "c" ; "e" or "f" or "g" }"#,
            neighbours_side: r#""main" or "d" { "e" or "f" or "g" }"#,
            neighbour: r#""main" or "d""#,
            receiver_alone: r#""a" or "b" or "c""#,
        },
    );
    check(
        r#"func { "b" ; "e" }"#,
        None,
        // Unit E4: read from `"e"`, whose walks are counted cheaper than
        // `"b"`'s (A4e's factor 4 kept `"b"`), so `"b"` is the one named.
        r#""e""#,
        r#"`"b"` matched symbols, but none of them relate to `func`"#,
        Truth {
            cut_to_receiver: r#"func { "b" ; "e" }"#,
            neighbours_side: r#"func { "e" }"#,
            neighbour: "func",
            receiver_alone: r#""b""#,
        },
    );
}

/// A DERIVED MIDDLE (`"a" { { "c" } }`: what `"a"` calls, `"b"`, calls no
/// `"c"`) and a `some` STATEMENT as the middle of a core of three: the leaf
/// is named against the middle as the root narrows it.
#[test]
fn a_derived_middle_and_a_some_middle_name_the_leaf() {
    check(
        r#""a" { { "c" } }"#,
        None,
        r#""a""#,
        r#"`"c"` matched symbols, but none of them relate to `{ "c" }`"#,
        Truth {
            cut_to_receiver: r#""a" { { "c" } }"#,
            neighbours_side: r#""a" { { } }"#,
            neighbour: "{ }",
            receiver_alone: r#""c""#,
        },
    );
    check(
        r#""main" { some func { "e" } }"#,
        None,
        r#""main""#,
        r#"`"e"` matched symbols, but none of them relate to `some func`"#,
        Truth {
            cut_to_receiver: r#""main" { some func { "e" } }"#,
            neighbours_side: r#""main" { some func }"#,
            neighbour: "some func",
            receiver_alone: r#""e""#,
        },
    );
}

/// A CORE OF FOUR, its innermost line empty (`"b"` calls nothing).
#[test]
fn a_core_of_four_names_its_innermost_line() {
    check(
        r#""main" { "a" { "b" { "e" } } }"#,
        None,
        r#""main""#,
        r#"`"b"` matched symbols, but none of them also relate to `"e"`"#,
        Truth {
            cut_to_receiver: r#""b" { "e" }"#,
            neighbours_side: r#""e""#,
            neighbour: r#""e""#,
            receiver_alone: r#""b""#,
        },
    );
    check(
        r#""main" { "a" { "b" { "e" } } }"#,
        Some(0),
        r#""main""#,
        r#"`"e"` matched symbols, but none of them relate to `"b"`"#,
        Truth {
            cut_to_receiver: r#""main" { "a" { "b" { "e" } } }"#,
            neighbours_side: r#""main" { "a" { "b" } }"#,
            neighbour: r#""b""#,
            receiver_alone: r#""e""#,
        },
    );
}

/// A CUT READ of a core that looks empty says "none found … there may be
/// some" and no note:
/// what its walk did not read may relate.  Whole, the same core says its
/// note.
#[test]
fn a_cut_empty_core_of_three_says_no_note() {
    let q = r#""d" { { "b" } }"#;
    let whole = said(q, None);
    assert_eq!(
        whole.notes,
        vec![r#"`"b"` matched symbols, but none of them relate to `{ "b" }`"#.to_string()]
    );
    let (res, ctx) = run_query_with_walk_budgets(TEST_INPUT_A, q, true, (1, 1));
    assert_eq!(ctx.compiled.cores.len(), 1);
    let core = &ctx.compiled.cores[0];
    assert!(
        core.kept.iter().all(|k| k.rows == 0 && k.lower_bound),
        "{:?}",
        core.kept
    );
    let warnings: Vec<String> = res.warnings.iter().map(|w| w.to_string()).collect();
    assert!(warnings.iter().all(|w| !is_note(w)), "{warnings:?}");
    assert!(
        warnings.iter().any(|w| w.starts_with("none found in ")),
        "{warnings:?}"
    );
}

/// A CORE THAT IS NOT EMPTY says no note, and its read returns no fact.
#[test]
fn a_core_that_is_not_empty_returns_no_fact() {
    for cap in [None, Some(0), Some(1)] {
        for q in [
            r#""main" { "a" { "b" } }"#,
            r#""main" or "d" { "a" or "f" { "b" } }"#,
            r#""main" or "d" { "a" or "e" ; "b" or "f" ; "a" or "f" }"#,
        ] {
            let s = said(q, cap);
            assert!(s.notes.is_empty(), "`{q}` cap {cap:?}: {:?}", s.notes);
            assert_eq!(s.fact_rows, 0, "`{q}` cap {cap:?}");
        }
    }
}

/// A `some` LEAF of a core of three whose middle is walked to: the
/// failed-`some` note, on the `some` statement, naming its parent as the root
/// narrows it (`"a"` calls `"b"`, which calls nothing).
#[test]
fn a_failed_some_leaf_of_a_core_of_three_says_why() {
    check(
        r#""a" { { some func } }"#,
        None,
        r#""a""#,
        "`some func` found nothing that relates to `{ some func }`, so `{ some func }` is left out",
        Truth {
            cut_to_receiver: r#""a" { { some func } }"#,
            neighbours_side: r#""a" { { } }"#,
            neighbour: "{ }",
            receiver_alone: "all where func",
        },
    );
}

/// A core with a statement whose words matched nothing says only that
/// ("matched no symbols", the cause), even where another of its lines is
/// empty as well (`"main"` holds no `"a"`): nothing else is said, as the
/// worklist says nothing more.
#[test]
fn a_core_with_a_no_match_says_only_the_no_match() {
    let (res, ctx) =
        run_query_with_executor(TEST_INPUT_A, r#""main" { type "a"; has "a" }"#, true, None);
    assert_eq!(ctx.compiled.cores.len(), 1);
    let warnings: Vec<String> = res.warnings.iter().map(|w| w.to_string()).collect();
    assert_eq!(warnings, vec![r#"`"a"` matched no symbols"#.to_string()]);
}

/// WHERE NO NOTE IS SAID (the shapes the rule leaves silent, each with the
/// worklist's note, true by the oracle): the far end of the empty line is a
/// statement with no words of its own and no `some` (`calls`, between two
/// names), so "matched symbols" cannot be said of it from what is known,
/// and the near end is not read by its own words.
#[test]
fn a_derived_statement_at_the_far_end_of_the_empty_line_is_not_named() {
    let q = r#""via" { calls { calls "plain" } }"#;
    let (res, ctx) =
        run_query_with_executor(crate::test_util::TEST_INPUT_ROLE_WORDS, q, true, None);
    assert_eq!(ctx.compiled.cores.len(), 1);
    assert!(
        res.warnings.iter().all(|w| !is_note(&w.to_string())),
        "{:?}",
        res.warnings
    );
    let (res, _) = run_query_with_executor(crate::test_util::TEST_INPUT_ROLE_WORDS, q, false, None);
    let worklist: Vec<String> = res
        .warnings
        .iter()
        .map(|w| w.to_string())
        .filter(|w| is_note(w))
        .collect();
    assert_eq!(
        worklist,
        vec![r#"`calls` matched symbols, but none of them also relate to `calls "plain"`"#]
    );
    let truth = crate::reference_answer::note_truth(
        crate::test_util::TEST_INPUT_ROLE_WORDS,
        q,
        "calls",
        r#"calls "plain""#,
    )
    .unwrap();
    assert!(truth.iter().all(|t| t.literal && t.halves), "{truth:?}");
}
