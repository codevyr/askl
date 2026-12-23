//! A DERIVE SAYS WHAT IS MISSING (unit D1).
//!
//! A read that keeps a statement's rows has two cut outcomes: symbols
//! missing ("at least N symbols … there may be more"), or every symbol
//! found and the row budget run out ("all N symbols in `X` are here, but
//! not every instance of them was read").  A statement read alone and a
//! compiled core told them apart since unit U2b; the derives an optional
//! statement is read from had one mark and said the first for both.  A
//! derive now says the second when its read has established that no symbol
//! lies past what it read, and the first otherwise.
//!
//! On `sql/test_input_derive_outcomes.sql` (its header has the map), at a
//! read cap of 1 (a budget of ten rows): `hook`, one symbol with twelve
//! instances (the kernel's merged name), `REG`, a macro defined eleven
//! times in one header, and `/k`, a directory with a place in each of its
//! fourteen files.

use crate::diagnostic::DiagnosticKind;
use crate::statement::ExecutionResult;
use crate::test_util::{run_query, run_query_with_read_cap, TEST_INPUT_DERIVE_OUTCOMES};

const FIXTURE: &str = TEST_INPUT_DERIVE_OUTCOMES;

fn run_at_one(q: &str) -> ExecutionResult {
    run_query_with_read_cap(FIXTURE, q, 1)
}

fn messages(res: &ExecutionResult) -> Vec<&str> {
    res.warnings.iter().map(|w| w.message.as_str()).collect()
}

/// Whether the answer says a lower bound ("at least N", "none found") of
/// the statement or term written `text`: the typed fact, not the words.
fn says_a_lower_bound_of(res: &ExecutionResult, text: &str) -> bool {
    res.warnings.iter().any(|w| {
        matches!(w.cut, Some(crate::diagnostic::Cut::AtLeast(_))) && w.span.as_str().trim() == text
    })
}

/// The lower bound a statement alone says when its read keeps the
/// answer's symbols ([`crate::diagnostic::Diagnostic::at_least`]).
fn at_least_of_the_answer(res: &ExecutionResult, statement: &str) -> String {
    let symbols = res
        .nodes
        .0
        .iter()
        .map(|n| n.symbol.id)
        .collect::<std::collections::HashSet<_>>()
        .len();
    crate::diagnostic::Diagnostic::at_least(
        crate::span::Span::synthetic(statement),
        statement,
        symbols,
    )
    .message
}

/// Whether some warning of the answer says `text`.
fn says(res: &ExecutionResult, text: &str) -> bool {
    res.warnings.iter().any(|w| w.message.contains(text))
}

/// The words of the second outcome for the statement `text` with one
/// symbol.
fn one_symbol_here(text: &str) -> String {
    format!("the 1 symbol in `{text}` is here, but not every instance of it was read")
}

/// 1. An optional child marked `symbol` whose symbols fit the cap and whose
///    rows pass the row budget: hook.h declares hook, one symbol of twelve
///    rows.  Every held symbol was read whole (one), so the rows past the
///    budget are rows of hook: not every instance read.  What is read from part of
///    hook's rows is a lower bound: `{ }` says there may be more.
#[test]
fn an_optional_marked_child_past_the_row_budget_is_shown_in_part() {
    let res = run_at_one(r#"file("/k/hook.h") { has func symbol { } }"#);
    assert!(
        says(&res, &one_symbol_here("has func symbol")),
        "{:?}",
        messages(&res)
    );
    assert!(
        !says(&res, "symbol in `has func symbol`: the read that found"),
        "{:?}",
        messages(&res)
    );
    assert!(
        says(&res, "in `{ }`") && says(&res, "there may be"),
        "{:?}",
        messages(&res)
    );
    assert!(
        !says_a_lower_bound_of(&res, "has func symbol { }"),
        "{:?}",
        messages(&res)
    );
}

/// 2. The same with more symbols than the cap: d1.c defines hook and
///    d1_fn, two symbols at a cap of one, as today.  (The rows kept may be
///    hook's alone: the look for a held symbol not kept finds d1_fn.)
#[test]
fn an_optional_marked_child_past_the_cap_says_at_least() {
    let res = run_at_one(r#"file("/k/d1.c") { has func symbol { } }"#);
    assert!(
        says(
            &res,
            "in `has func symbol`: the read that found them stopped"
        ) || says(&res, "in `has func symbol`: the read that found it stopped"),
        "{:?}",
        messages(&res)
    );
    assert!(!says(&res, "is here"), "{:?}", messages(&res));
}

/// 3. An unmarked optional child cut by rows: regs.h defines REG eleven
///    times.  The child stands for the instances held; the walk from the
///    file read ten pairs and stopped, and the look past it for a held
///    instance of another symbol found none: not every instance read.  Marked with
///    braces, the held SYMBOLS are read first and that step counts pairs:
///    it ran past its budget, so another symbol may be held, and the read
///    says "at least".
#[test]
fn an_unmarked_optional_child_cut_by_rows_is_shown_in_part() {
    let res = run_at_one(r#"file("/k/regs.h") { has macro }"#);
    assert!(
        says(&res, &one_symbol_here("has macro")),
        "{:?}",
        messages(&res)
    );
    let res = run_at_one(r#"file("/k/regs.h") { has macro symbol { } }"#);
    assert!(
        says(&res, "in `has macro symbol`") && says(&res, "there may be"),
        "{:?}",
        messages(&res)
    );
    assert!(!says(&res, "is here"), "{:?}", messages(&res));
}

/// 4. An optional parent through references: eleven definitions of hook
///    refer to helper.  The parents are those eleven rows of one symbol,
///    past the budget; the look for a declaration of another symbol around
///    a reference to helper finds none: not every instance read.  Through a marked
///    child with many instances (hook, twelve): the instances of the
///    child's symbol ran past their budget before any container was read,
///    and the read says "at least".
#[test]
fn an_optional_parent_past_the_row_budget_says_what_is_missing() {
    let res = run_at_one(r#"func { "helper" }"#);
    assert!(says(&res, &one_symbol_here("func")), "{:?}", messages(&res));
    let res = run_at_one(r#"file { has func("hook") symbol }"#);
    assert!(
        says(&res, "in `file`") && says(&res, "there may be"),
        "{:?}",
        messages(&res)
    );
    assert!(!says(&res, "in `file` is here"), "{:?}", messages(&res));
}

/// An optional child along references: helper refers to hook, one symbol
/// of twelve rows.  Every symbol referred to was read; the rows past the
/// budget are hook's: not every instance read.
#[test]
fn an_optional_child_along_references_past_the_row_budget_is_shown_in_part() {
    let res = run_at_one(r#""helper" { }"#);
    assert!(says(&res, &one_symbol_here("{ }")), "{:?}", messages(&res));
}

/// 5. A driver expansion that runs out: `dir` keeps the one place of /k
///    that holds helper, and a container is one thing: `has macro { }` is
///    read from every place of /k, fourteen, past the budget of ten.  The
///    places not read may hold other symbols: "at least" (or "none found
///    … there may be some").
#[test]
fn a_derive_from_a_driver_expansion_past_its_budget_says_at_least() {
    let res = run_at_one(r#"dir { has func("helper") ; has macro { } }"#);
    assert!(
        says(&res, "in `has macro`") && says(&res, "there may be"),
        "{:?}",
        messages(&res)
    );
    assert!(!says(&res, "is here"), "{:?}", messages(&res));
}

/// 6. A derive that is whole says nothing: the same reads at the default
///    cap.
#[test]
fn a_whole_derive_says_nothing() {
    for q in [
        r#"file("/k/hook.h") { has func symbol { } }"#,
        r#"file("/k/regs.h") { has macro }"#,
        r#"func { "helper" }"#,
        r#""helper" { }"#,
    ] {
        let res = run_query(FIXTURE, q);
        assert!(
            res.warnings
                .iter()
                .all(|w| w.kind != DiagnosticKind::Truncation),
            "`{q}`: {:?}",
            messages(&res)
        );
    }
}

/// 6 (cost). A whole derive issues no statement more than before unit D1:
/// the look past the budget is part of the derive's own statement, and is
/// read only when the budget ran out (the counts were taken before it).
#[test]
fn a_whole_derive_issues_no_extra_statement() {
    let counts: Vec<usize> = [
        r#"file("/k/hook.h") { has func symbol { } }"#,
        r#"file("/k/regs.h") { has macro }"#,
        r#"func { "helper" }"#,
        r#""helper" { }"#,
    ]
    .into_iter()
    .map(|q| {
        // Less the statements the notices of what a statement's lines did
        // not ask issue for it (unit BN): what this counts is the derive's.
        crate::test_util::run_query_with_records(FIXTURE, q)
            .2
            .iter()
            .filter(|r| {
                !r.issuer.is_some_and(|i| {
                    i.step == index::db_diesel::sql_trace::Step::Notices && i.statement.is_some()
                })
            })
            .count()
    })
    .collect();
    // Each answer is not empty: one statement more since unit BC, the read
    // of its symbols' comments.
    assert_eq!(counts, vec![16 + 1, 9 + 1, 13 + 1, 12 + 1]);
}

/// EVERY LOOK PAST A BUDGET HAS A BUDGET OF ITS OWN (unit H1).  On /h (the
/// fixture's header): BULK, one macro of twenty-five rows.  Each read below
/// runs past its row budget with every symbol found, and a look past the
/// budget settles whether a symbol lies beyond it: the lone read's look at
/// its own rows, the walk of an unmarked child, the declarations around a
/// reference.  Nothing earlier bounds these looks, so each reads at most
/// twice the row budget: at a read cap of 1 (ten rows) it stops at twenty,
/// before BULK's last rows, and has settled nothing, so the read says the
/// coarse sentence that is always true ("at least N", "none found"),
/// never "is here".  At a read cap of 2 (twenty rows) the look reads all
/// twenty-five and says "the 1 symbol … is here", as without a budget.
/// `(query, the statement the sentence is of)`.
const LOOKS: [(&str, &str); 3] = [
    (r#"macro("BULK")"#, r#"macro("BULK")"#),
    (r#"file("/h/bulk.h") { has macro }"#, "has macro"),
    (r#"macro { "bulk_target" }"#, "macro"),
];

/// A look an earlier step bounds settles at any budget (unit H1): the
/// instances of the symbols bulk_user refers to are read past the budget
/// (BULK's twenty-five), and the look for a symbol referred to and not
/// kept is driven from the references read, one probe per such symbol,
/// not from the instances: it finds none, and the read has not read every instance.
#[test]
fn a_look_bounded_by_the_references_read_settles_at_any_budget() {
    for cap in [1, 2] {
        let res = run_query_with_read_cap(FIXTURE, r#""bulk_user" { }"#, cap);
        assert!(says(&res, &one_symbol_here("{ }")), "{:?}", messages(&res));
    }
}

#[test]
fn a_look_that_runs_out_of_its_budget_says_the_coarse_sentence() {
    for (q, statement) in LOOKS {
        let res = run_at_one(q);
        assert!(
            !says(&res, "is here") && !says(&res, "are here"),
            "`{q}`: {:?}",
            messages(&res)
        );
        assert!(
            says_a_lower_bound_of(&res, statement)
                && says(&res, &format!("in `{statement}`"))
                && says(&res, "there may be"),
            "`{q}`: {:?}",
            messages(&res)
        );
        // The rows are the read's whatever the look found: BULK is shown.
        assert!(
            res.nodes.0.iter().any(|n| n.symbol.name == "BULK"),
            "`{q}`: {:?}",
            res.nodes
                .0
                .iter()
                .map(|n| &n.symbol.name)
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn a_look_within_its_budget_still_settles() {
    for (q, statement) in LOOKS {
        let res = run_query_with_read_cap(FIXTURE, q, 2);
        assert!(
            says(&res, &one_symbol_here(statement)),
            "`{q}`: {:?}",
            messages(&res)
        );
    }
}

/// One derive read on the fixture at read cap `cap`, as an optional
/// statement reads it (no probe ids): the instances it kept, and what it
/// says is missing.
mod steps {
    use super::FIXTURE;
    use crate::test_util::get_shared_index;
    use index::db_diesel::{
        CapOutcome, ChildKeeps, Derived, Drivers, EphContext, NodePredicate, Operand,
        SymbolTypeMixin, Traversal,
    };
    use index::edge::Edge;
    use index::symbols::SymbolInstanceId;

    /// Which derive, from which ids.
    enum Read {
        /// The children of `ids`, along containment.
        Held(ChildKeeps, Drivers),
        /// The containers of `ids`, `by_symbol` when they say `symbol`, of
        /// the symbol type given when one is.
        Holders(bool, Option<i32>),
    }

    fn read(read: Read, ids: &[i64], cap: usize) -> (Vec<i64>, CapOutcome) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let index = get_shared_index(FIXTURE).await;
            let mut eph = EphContext::rooted(index.load_root_layers().await.unwrap());
            eph.set_read_cap(cap);
            let from = Operand::canonical(ids.iter().map(|&i| SymbolInstanceId::from(i)), false);
            let any = NodePredicate::and(vec![]);
            let derived: Derived = match read {
                Read::Held(keeps, drivers) => {
                    index
                        .find_child_instance_ids(
                            &from,
                            Edge::HAS,
                            &Traversal::default().into(),
                            &any,
                            keeps,
                            drivers,
                            None,
                            &eph,
                        )
                        .await
                }
                Read::Holders(by_symbol, of_type) => {
                    let filter = match of_type {
                        Some(of_type) => NodePredicate::leaf(SymbolTypeMixin::new(of_type)),
                        None => NodePredicate::and(vec![]),
                    };
                    index
                        .find_parent_instance_ids(
                            &from,
                            by_symbol,
                            false,
                            Edge::HAS,
                            &Traversal::default(),
                            &filter,
                            None,
                            &eph,
                        )
                        .await
                }
            }
            .unwrap();
            assert_eq!(derived.ids.is_cut(), derived.outcome.is_cut());
            let ids = derived.ids.iter().map(|i| i.into()).collect();
            (ids, derived.outcome)
        })
    }

    const HOOK_H: i64 = 10001;
    const HOOK_DECLARATION: i64 = 2001;
    const REGS_H: i64 = 10014;
    const REG: std::ops::RangeInclusive<i64> = 5001..=5011;
    const DIRECTORY: i32 = index::db_diesel::SYMBOL_TYPE_DIRECTORY;
    const UNMARKED: Drivers = Drivers::Things { by_symbol: false };

    /// The children of a given row, marked with braces (`ChildKeeps::
    /// Symbols`): the held symbols, then every row of each.  hook.h holds
    /// hook, twelve rows: past the budget of ten, every held symbol kept,
    /// in part.  At a cap of 2 (twenty rows), whole.
    #[test]
    fn held_symbols_read_whole_then_their_rows_past_the_budget_are_in_part() {
        let (ids, outcome) = read(Read::Held(ChildKeeps::Symbols, UNMARKED), &[HOOK_H], 1);
        assert_eq!((ids.len(), outcome), (11, CapOutcome::InPart), "{ids:?}");
        let (ids, outcome) = read(Read::Held(ChildKeeps::Symbols, UNMARKED), &[HOOK_H], 2);
        assert_eq!((ids.len(), outcome), (12, CapOutcome::Whole), "{ids:?}");
    }

    /// The held SYMBOLS step counts (place, held instance) pairs: regs.h
    /// holds eleven instances of REG, past its budget of ten, so another
    /// symbol may be held: cut.  Unmarked (`Witnesses`), the walk is the
    /// last step, and the look past it finds no other symbol: in part.
    #[test]
    fn a_held_step_past_its_budget_is_cut_and_a_walk_past_it_in_part() {
        let (_, outcome) = read(Read::Held(ChildKeeps::Symbols, UNMARKED), &[REGS_H], 1);
        assert_eq!(outcome, CapOutcome::Cut);
        let (ids, outcome) = read(Read::Held(ChildKeeps::Witnesses, UNMARKED), &[REGS_H], 1);
        assert_eq!((ids.len(), outcome), (11, CapOutcome::InPart), "{ids:?}");
    }

    /// THE LOOK HAS A BUDGET (unit H1): bulk.h holds BULK twenty-five
    /// times.  The walk runs past its budget with one symbol; the look past
    /// it reads at most twice the budget.  At a cap of 1 (twenty) it stops
    /// before the walk's end and settles nothing: cut, with the rows the
    /// read kept.  At a cap of 2 (forty) it reads the walk to its end and
    /// finds no other symbol: in part.
    #[test]
    fn a_walk_whose_look_runs_out_is_cut_and_keeps_its_rows() {
        const BULK_H: i64 = 10030;
        let (ids, outcome) = read(Read::Held(ChildKeeps::Witnesses, UNMARKED), &[BULK_H], 1);
        assert_eq!(outcome, CapOutcome::Cut, "{ids:?}");
        assert!(
            ids.len() >= 10 && ids.iter().all(|id| (8001..=8025).contains(id)),
            "{ids:?}"
        );
        let (ids, outcome) = read(Read::Held(ChildKeeps::Witnesses, UNMARKED), &[BULK_H], 2);
        assert_eq!(outcome, CapOutcome::InPart, "{ids:?}");
        assert!(ids.iter().all(|id| (8001..=8025).contains(id)), "{ids:?}");
    }

    /// 5. A marked driver with more instances than the budget: hook's
    ///    declaration stands for its twelve instances, past the drivers'
    ///    budget of ten; the instances not read may hold other symbols:
    ///    cut.  Unmarked, the declaration is itself, and holds nothing.
    #[test]
    fn a_marked_driver_past_its_budget_is_cut() {
        let marked = Drivers::Things { by_symbol: true };
        let (_, outcome) = read(
            Read::Held(ChildKeeps::Witnesses, marked),
            &[HOOK_DECLARATION],
            1,
        );
        assert_eq!(outcome, CapOutcome::Cut);
        let (ids, outcome) = read(
            Read::Held(ChildKeeps::Witnesses, UNMARKED),
            &[HOOK_DECLARATION],
            1,
        );
        assert_eq!((ids, outcome), (vec![], CapOutcome::Whole));
    }

    /// 4. Parents through a marked child with many instances: hook's
    ///    declaration stands for its twelve instances, past the budget of
    ///    ten before any container is read: cut, though the directories
    ///    that hold them are one symbol, /k.  Unmarked, its one directory
    ///    place: whole.
    #[test]
    fn parents_of_a_marked_child_past_its_budget_are_cut() {
        let (_, outcome) = read(Read::Holders(true, Some(DIRECTORY)), &[HOOK_DECLARATION], 1);
        assert_eq!(outcome, CapOutcome::Cut);
        let (ids, outcome) = read(
            Read::Holders(false, Some(DIRECTORY)),
            &[HOOK_DECLARATION],
            1,
        );
        assert_eq!((ids, outcome), (vec![900001], CapOutcome::Whole));
    }

    /// The containers of the eleven REG rows: regs.h and the place of /k
    /// there, two symbols, a row each per REG, twenty-two rows past the
    /// budget of twenty (a cap of 2).  The rows given were all read, so the
    /// look for a container of another symbol decides: none, in part.
    #[test]
    fn containers_past_the_budget_of_rows_read_whole_are_in_part() {
        let regs: Vec<i64> = REG.collect();
        let (ids, outcome) = read(Read::Holders(false, None), &regs, 2);
        assert_eq!((ids, outcome), (vec![REGS_H, 900014], CapOutcome::InPart));
    }
}

/// A READ THAT SAYS EVERY SYMBOL IS HERE KEEPS A ROW OF EVERY SYMBOL (unit
/// D2).  On /c (the fixture's header): tiny_X, one row, and BIG_X,
/// twenty-five rows, whose rows alone fill the budget of twenty at a read
/// cap of 2.  For each statement of `query` at that cap that says the
/// second outcome ("… is here" / "… are here, but not every instance …"),
/// the symbols it shows a row of are all the symbols it has uncapped.
/// Returns how many statements said it.
fn every_symbol_said_to_be_here_has_a_row(query: &str) -> usize {
    every_symbol_said_to_be_here_has_a_row_at(query, 2)
}

/// [`every_symbol_said_to_be_here_has_a_row`] at read cap `cap`.
fn every_symbol_said_to_be_here_has_a_row_at(query: &str, cap: usize) -> usize {
    use std::collections::{BTreeMap, BTreeSet};
    let symbols_by_span = |res: &ExecutionResult| {
        let mut by: BTreeMap<(usize, usize), BTreeSet<String>> = BTreeMap::new();
        for node in res.nodes.0.iter() {
            for s in &node.query_statements {
                by.entry((s.start, s.end))
                    .or_default()
                    .insert(node.symbol.name.clone());
            }
        }
        by
    };
    let capped = run_query_with_read_cap(FIXTURE, query, cap);
    let whole = run_query(FIXTURE, query);
    // Uncapped, the answer is whole: nothing is said of it but that an
    // optional statement found nothing (unit N5, a note of a whole answer).
    assert!(
        whole
            .warnings
            .iter()
            .all(|w| w.kind == crate::diagnostic::DiagnosticKind::Note
                && w.cut.is_none()
                && w.message.contains(" found nothing that relates to ")),
        "`{query}` uncapped: {:?}",
        messages(&whole)
    );
    let (shown, all) = (symbols_by_span(&capped), symbols_by_span(&whole));
    let mut said = 0;
    for w in &capped.warnings {
        if !w.message.contains("but not every instance") {
            continue;
        }
        said += 1;
        let span = (w.span.start(), w.span.end());
        assert_eq!(shown.get(&span), all.get(&span), "`{query}`: {}", w.message);
    }
    said
}

/// The compiled core: `has macro(g"*_x")` is cut by rows in a core of two
/// statements.  Its rows were the first twenty of BIG_X's, and the core said
/// "the 1 symbol … is here" with tiny_X left out.  It keeps a row of each
/// symbol it counted, and says both.
#[test]
fn a_core_statement_shown_in_part_keeps_a_row_of_every_symbol() {
    let q = r#"file(g"/c/*") { has macro(g"*_x") }"#;
    assert_eq!(every_symbol_said_to_be_here_has_a_row(q), 1);
    let res = run_query_with_read_cap(FIXTURE, q, 2);
    assert!(
        says(&res, r#"all 2 symbols in `has macro(g"*_x")` are here"#),
        "{:?}",
        messages(&res)
    );
}

/// A statement read alone: its rows are the rows it counted its symbols
/// over (it did not lose tiny_X on this fixture before unit D2 either: its
/// two statements happened to read the same rows first).
#[test]
fn a_lone_statement_shown_in_part_keeps_a_row_of_every_symbol() {
    let q = r#"macro(g"*_x")"#;
    assert_eq!(every_symbol_said_to_be_here_has_a_row(q), 1);
    let res = run_query_with_read_cap(FIXTURE, q, 2);
    assert!(
        says(&res, r#"all 2 symbols in `macro(g"*_x")` are here"#),
        "{:?}",
        messages(&res)
    );
}

/// A derive keeps every row it counted its symbols over, so it cannot lose
/// one; when its rows stopped before tiny_X, the look past them finds it and
/// the derive says "at least" (unit D1), never the second outcome.
#[test]
fn a_derive_never_says_a_symbol_is_here_without_a_row_of_it() {
    for q in [
        r#"file(g"/c/*") { has macro }"#,
        r#"file(g"/c/*") { has macro symbol { } }"#,
    ] {
        every_symbol_said_to_be_here_has_a_row(q);
    }
}

/// A DERIVE WHOSE SYMBOLS WERE READ WHOLE KEEPS A ROW OF EACH, WHATEVER THE
/// ORDER OF ITS ROWS (unit D2).  On /m (the fixture's header), at a read
/// cap of 3: BIG_M has forty-three rows, written first, and each mix*.h
/// holds BIG_M and one tiny macro.  The marked child's held symbols are read
/// whole first (`held`); its rows, every row of each held symbol, pass the
/// budget.  Which held symbol the rows step reaches first is the
/// executor's: of mix1.h and mix3.h BIG_M came first and its rows filled
/// the budget, the tiny macro had no row, and the derive said "at least 1
/// symbol".  It keeps a row of each held symbol first, and says both.
#[test]
fn a_marked_child_keeps_a_row_of_every_held_symbol_in_any_order() {
    for file in ["/m/mix1.h", "/m/mix2.h", "/m/mix3.h"] {
        let q = format!(r#"file("{file}") {{ has macro symbol {{ }} }}"#);
        assert_eq!(every_symbol_said_to_be_here_has_a_row_at(&q, 3), 1, "{q}");
        let res = run_query_with_read_cap(FIXTURE, &q, 3);
        assert!(
            says(&res, "all 2 symbols in `has macro symbol` are here"),
            "{q}: {:?}",
            messages(&res)
        );
    }
}

/// The same along references: uses_m refers to BIG_M, tiny_a and tiny_b,
/// whose rows are read in the order written, BIG_M's first.  The symbols
/// referred to are read whole first (`referenced`); a row of each is kept.
#[test]
fn a_child_along_references_keeps_a_row_of_every_symbol_referred_to() {
    for q in [
        r#""uses_m" { }"#,
        r#"file("/m/uses.c") { macro symbol { } }"#,
    ] {
        assert_eq!(every_symbol_said_to_be_here_has_a_row_at(q, 3), 1, "{q}");
        let res = run_query_with_read_cap(FIXTURE, q, 3);
        assert!(
            says(&res, "all 3 symbols in `"),
            "{q}: {:?}",
            messages(&res)
        );
    }
}

/// The compiled core in the same order: `has macro(g"*i*")` holds BIG_M's
/// forty-three rows, written first, and the three tiny macros, four symbols
/// at a read cap of 4 (a budget of forty).  Its symbols are counted over
/// every survivor, so a row of each is kept first whatever the order.
#[test]
fn a_core_statement_keeps_a_row_of_every_symbol_in_any_order() {
    let q = r#"file(g"/m/*") { has macro(g"*i*") }"#;
    assert_eq!(every_symbol_said_to_be_here_has_a_row_at(q, 4), 1, "{q}");
    let res = run_query_with_read_cap(FIXTURE, q, 4);
    assert!(
        says(&res, r#"all 4 symbols in `has macro(g"*i*")` are here"#),
        "{:?}",
        messages(&res)
    );
}

/// A statement read alone counts its symbols over the rows it read to the
/// budget, and no step before knows its symbols: when BIG_M's rows come
/// first and fill the budget, the look past them finds the tiny macros and
/// the statement is cut ("at least N"), never with not every instance read without
/// a row of each symbol.
#[test]
fn a_lone_statement_never_says_a_symbol_is_here_without_a_row_of_it() {
    let q = r#"macro(g"*i*")"#;
    every_symbol_said_to_be_here_has_a_row_at(q, 4);
    let res = run_query_with_read_cap(FIXTURE, q, 4);
    assert_eq!(messages(&res), vec![at_least_of_the_answer(&res, q)],);
}
