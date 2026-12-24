//! THE SET STEPS RUN (unit ST1b; `DECISIONS.md` "The set steps"): `minus`,
//! `intersect` and a filtered operand over whole operands, the sign law for
//! a cut operand, and the two sentences about an answer, with the cases that
//! pin their silence.  What each query keeps is compared with the oracle by
//! the agreement test (`reference_answer::corpus::SET`); here, what only the
//! engine says.

use crate::diagnostic::DiagnosticKind;
use crate::statement::ExecutionResult;
use crate::test_util::{run_query, run_query_with_context, TEST_INPUT_ADVERSARIAL_CASES};

const FIXTURE: &str = TEST_INPUT_ADVERSARIAL_CASES;

/// Case 23's labels: one symbol, `hyperv_cleanup`; x its hv_init.c body
/// (201), y its hv_common.c body (200).
const HYPERV: &str = r#"quiet @x func("hyperv_cleanup") { "hv_set_msr" }; quiet @y func("hyperv_cleanup") { "__weak" }; "#;

/// Case 24's labels: `main` of linux and of ucx, two symbols.
const MAINS: &str =
    r#"quiet @x project("linux") func("main"); quiet @y project("ucx") func("main"); "#;

fn run_at(query: &str, cap: Option<usize>) -> ExecutionResult {
    run_query_with_context(FIXTURE, query, cap).0
}

fn instances(res: &ExecutionResult) -> Vec<i64> {
    res.nodes.as_vec().into_iter().map(Into::into).collect()
}

fn symbols(res: &ExecutionResult) -> Vec<i64> {
    let mut ids: Vec<i64> = res.nodes.0.iter().map(|n| n.symbol.id.into()).collect();
    ids.sort();
    ids.dedup();
    ids
}

fn said(res: &ExecutionResult) -> Vec<&str> {
    res.warnings.iter().map(|w| w.message.as_str()).collect()
}

fn says_incomplete(res: &ExecutionResult) -> bool {
    res.warnings
        .iter()
        .any(|w| w.kind == DiagnosticKind::Truncation)
}

/// Whether a statement written at or after byte `from` of the query says it
/// is incomplete: the step's own answer, not the `quiet` labels before it
/// (a label's own notice stays in the answer).
fn incomplete_from(res: &ExecutionResult, from: usize) -> bool {
    res.warnings
        .iter()
        .any(|w| w.kind == DiagnosticKind::Truncation && w.span.start() >= from)
}

/// Where the last statement of `query` starts.
fn last(query: &str) -> usize {
    query.rfind("; ").map_or(0, |at| at + 2)
}

/// What the step's word says: the notes standing at `word`.
fn said_at<'r>(res: &'r ExecutionResult, word: &str) -> Vec<&'r str> {
    res.warnings
        .iter()
        .filter(|w| w.kind == DiagnosticKind::Note && w.span.as_str().trim() == word)
        .map(|w| w.message.as_str())
        .collect()
}

// ------------------------------------------- operands that share no symbol

const TWO_PROJECTS_INTERSECT: &str = "`#x` and `#y` come from different projects (`linux`, `ucx`) \
                                      and share no symbol, so `intersect` keeps none";
const TWO_PROJECTS_MINUS: &str = "`#x` and `#y` come from different projects (`linux`, `ucx`) \
                                  and share no symbol, so `minus` removed nothing";

/// Two whole labels of two projects: answered, with the sentence, at the
/// word.
#[test]
fn labels_of_two_projects_say_they_share_no_symbol() {
    let res = run_query(FIXTURE, &format!("{MAINS}#x intersect #y"));
    assert_eq!(symbols(&res), Vec::<i64>::new());
    assert_eq!(said_at(&res, "intersect"), vec![TWO_PROJECTS_INTERSECT]);
    let res = run_query(FIXTURE, &format!("{MAINS}#x minus #y"));
    assert!(!symbols(&res).is_empty());
    assert_eq!(said_at(&res, "minus"), vec![TWO_PROJECTS_MINUS]);
}

/// Silent where the two sides share a project (no symbol in common is
/// ordinary there), or share a symbol, or one is empty.
#[test]
fn sides_of_one_project_say_nothing() {
    let labels = r#"quiet @r func("vfs_read"); quiet @w func("vfs_write"); "#;
    for query in [
        format!("{labels}#r intersect #w"),
        format!("{labels}#r minus #w"),
        format!("{MAINS}#x intersect #x"),
        format!(r#"{MAINS}quiet @n func("no_such_function"); #x intersect #n"#),
    ] {
        let res = run_query(FIXTURE, &query);
        let notes: Vec<&str> = said(&res)
            .into_iter()
            .filter(|m| m.contains("share no symbol"))
            .collect();
        assert!(notes.is_empty(), "`{query}`: {notes:?}");
    }
}

// --------------------------------------------- an empty `minus` by symbol

const EMPTY_MINUS: &str = "every symbol in `#x` is also in `#y`, so `minus` keeps none. `#y` \
                           holds other instances of them: write `#x minus instances(#y)` to \
                           remove only the same instances.";

/// Case 23: `#x minus #y` is empty (one symbol on both sides), and the
/// exact form leaves instance 201: the sentence offers it, and the offered
/// query runs and keeps 201.
#[test]
fn an_empty_minus_offers_the_exact_form_that_leaves_rows() {
    let res = run_query(FIXTURE, &format!("{HYPERV}#x minus #y"));
    assert_eq!(instances(&res), Vec::<i64>::new());
    assert_eq!(said_at(&res, "minus"), vec![EMPTY_MINUS]);
    let offered = format!("{HYPERV}#x minus instances(#y)");
    crate::parser::parse(&offered).expect("the offered query parses");
    let res = run_query(FIXTURE, &offered);
    assert_eq!(instances(&res), vec![201]);
    assert!(said_at(&res, "minus").is_empty(), "{:?}", said(&res));
}

/// Silent where the exact form is empty too, and on an answer that is not
/// empty; no mirror sentence for `intersect`.
#[test]
fn an_empty_minus_whose_exact_form_is_empty_says_nothing() {
    for query in [
        format!("{HYPERV}#x minus #x"),
        format!("{HYPERV}#x minus (#x union #y)"),
        format!("{HYPERV}#x intersect instances(#y)"),
    ] {
        let res = run_query(FIXTURE, &query);
        assert_eq!(instances(&res), Vec::<i64>::new(), "`{query}`");
        assert!(
            said(&res).iter().all(|m| !m.contains("instances(")),
            "`{query}`: {:?}",
            said(&res)
        );
    }
}

// ------------------------------------------------------- partial operands

/// THE SIGN LAW, a cut RIGHT side of `minus`, DECIDED PER ROW (unit ST2):
/// at a read cap of 8, `#k` holds 8 of kfree's referrers, so absence from it
/// is unknown; each row of `#m` in hand is asked of `#k`'s statement.  The
/// answer is the uncapped one and says nothing is missing; the step counts
/// what it asked and found.
#[test]
fn a_cut_right_side_of_minus_is_tested_per_row() {
    let query =
        r#"quiet @k func { "kfree" }; quiet @m func("m2" or "m1" or "mutex_only_1"); #m minus #k"#;
    let (res, ctx) = run_query_with_context(FIXTURE, query, Some(8));
    let whole = run_at(query, None);
    assert!(!symbols(&whole).is_empty());
    assert!(!says_incomplete(&whole), "{:?}", said(&whole));
    assert_eq!(instances(&res), instances(&whole), "{:?}", said(&res));
    assert!(!incomplete_from(&res, last(query)), "{:?}", said(&res));
    let tested: Vec<_> = ctx
        .compiled
        .set_values
        .values()
        .flat_map(|v| v.steps.iter().filter_map(|s| s.tested))
        .collect();
    assert_eq!(tested.len(), 1, "{tested:?}");
    let t = tested[0];
    assert_eq!(t.asked, t.found + t.not_found, "{t:?}");
    assert_eq!((t.undecided, t.at_least), (0, false), "{t:?}");
    assert_eq!(t.not_found, symbols(&whole).len(), "{t:?}");
}

/// The membership test is the label's whole statement, whatever it is:
/// two children, a `no` child, `symbol`, a set expression, a label that
/// uses another label.  Each at a cap that cuts the label equals the
/// uncapped answer, and says nothing is missing.
#[test]
fn the_test_is_the_labels_own_statement() {
    let m = r#"quiet @m func("m2" or "m1" or "mutex_only_1" or "vfs_read" or "vfs_write" or "both_1"); "#;
    for labels in [
        r#"quiet @k func { "kfree" ; "mutex_lock" }; "#,
        r#"quiet @k func { "kfree" ; no "mutex_lock" }; "#,
        r#"quiet @k func symbol { "kfree" }; "#,
        r#"quiet @j func { "kfree" }; quiet @k #j where func; "#,
        r#"quiet @j func { "kfree" }; quiet @n func("m3"); quiet @k #j minus #n; "#,
    ] {
        for step in ["#m minus #k", "#m minus instances(#k)", "#m intersect #k"] {
            let query = format!("{labels}{m}{step}");
            let whole = run_at(&query, None);
            assert!(
                !says_incomplete(&whole),
                "`{query}` uncapped: {:?}",
                said(&whole)
            );
            let cut = run_at(&query, Some(8));
            assert_eq!(
                instances(&cut),
                instances(&whole),
                "`{query}` at 8: {:?}",
                said(&cut)
            );
            assert!(
                !incomplete_from(&cut, last(&query)),
                "`{query}` at 8: {:?}",
                said(&cut)
            );
        }
    }
}

/// A cut operand of `intersect` beside a whole one: the cut side's rows
/// among the whole side's symbols are asked of its statement, so the step
/// is whole.  Both cut: a lower bound of true rows, "at least".
#[test]
fn a_cut_operand_of_intersect_is_tested_per_row() {
    let query = r#"quiet @k func { "kfree" }; quiet @m func("m1" or "m2" or "vfs_read" or "vfs_write"); #m intersect #k"#;
    let whole = run_at(query, None);
    assert!(!instances(&whole).is_empty());
    let cut = run_at(query, Some(8));
    assert_eq!(instances(&cut), instances(&whole), "{:?}", said(&cut));
    assert!(!incomplete_from(&cut, last(query)), "{:?}", said(&cut));
    let query = r#"quiet @a func { "kfree" }; quiet @b func { "mutex_lock" }; #a intersect #b"#;
    let whole = instances(&run_at(query, None));
    let cut = run_at(query, Some(8));
    assert!(incomplete_from(&cut, last(query)), "{:?}", said(&cut));
    let got = instances(&cut);
    assert!(!got.is_empty());
    assert!(
        got.iter().all(|i| whole.contains(i)),
        "{got:?} within {whole:?}"
    );
}

/// A cut label under `no` is read as its label's statement in the parent's
/// read (unit ST2): `{ no #k }` keeps what `{ no func { "kfree" } }` keeps,
/// and says nothing is missing.
#[test]
fn a_cut_label_under_no_is_its_statement() {
    let parents =
        r#"func("m2" or "m1" or "mutex_only_1" or "vfs_read" or "vfs_write" or "both_1")"#;
    let written = run_at(
        &format!(r#"{parents} {{ no func {{ "kfree" }} }}"#),
        Some(8),
    );
    let query = format!(r#"quiet @k func {{ "kfree" }}; {parents} {{ no #k }}"#);
    let res = run_at(&query, Some(8));
    let labelled = instances(&res);
    assert_eq!(labelled, instances(&written), "{:?}", said(&res));
    assert!(!incomplete_from(&res, last(&query)), "{:?}", said(&res));
    // The read that asked the label's statement changed none of its rows:
    // a use after it still holds them.
    let after = run_at(&format!(r#"{query}; #k"#), Some(8));
    let uncapped = instances(&run_at(r#"func { "kfree" }"#, None));
    let held = instances(&after);
    assert!(held.len() > labelled.len(), "{held:?}");
    assert!(held
        .iter()
        .all(|i| uncapped.contains(i) || labelled.contains(i)));
}

/// A cut LEFT side of `minus` is a lower bound: what it keeps is true, and
/// the answer says "at least".
#[test]
fn a_cut_left_side_of_minus_is_a_lower_bound() {
    let query = r#"quiet @k func { "kfree" }; quiet @m func("m3"); #k minus #m"#;
    let cut = run_at(query, Some(8));
    let whole = run_at(query, None);
    assert!(says_incomplete(&cut), "{:?}", said(&cut));
    assert!(!says_incomplete(&whole), "{:?}", said(&whole));
    let (cut, whole) = (instances(&cut), instances(&whole));
    assert!(!cut.is_empty());
    assert!(
        cut.iter().all(|i| whole.contains(i)),
        "{cut:?} within {whole:?}"
    );
}

// ---------------------------------------------------- the residue refused

/// What the engine does not run yet, at the words it is about.
#[test]
fn what_the_engine_does_not_run_yet_is_refused_with_what_to_write() {
    let refused = |query: &str| match crate::test_util::run_query_err(FIXTURE, query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => e.to_string(),
    };
    let said = refused(r#"search("vfs") minus search("kfree")"#);
    assert!(
        said.contains("compares two materialised sources") && said.contains("quiet @s"),
        "{said}"
    );
    let said = refused(
        r#"quiet @a func("vfs_write"); quiet @b func("kfree"); "vfs_read" { #a intersect (all minus #b) }"#,
    );
    assert!(said.contains("what the parent relates to"), "{said}");
}

/// A `search` match is a symbol of its own: beside a label of the same
/// project it shares no symbol, and the step says so in the same shape.
/// Unrecorded: the golden names an ephemeral symbol by what the shared
/// database holds of it, which differs between a run alone and the suite.
#[test]
fn a_search_match_says_it_is_a_symbol_of_its_own() {
    let fixture = crate::test_util::TEST_INPUT_SEARCH;
    let res = run_query_with_context(
        fixture,
        r#"quiet @f func("fn_basic"); #f intersect search("world")"#,
        None,
    )
    .0;
    assert_eq!(symbols(&res), Vec::<i64>::new());
    assert_eq!(
        said_at(&res, "intersect"),
        vec![
            "`search(\"world\")` holds its matches as a symbol of their own, so it shares no \
             symbol with `#f`, and `intersect` keeps none"
        ]
    );
    let res = run_query_with_context(
        fixture,
        r#"quiet @f func("fn_basic"); #f minus search("world")"#,
        None,
    )
    .0;
    assert!(!symbols(&res).is_empty());
    assert_eq!(
        said_at(&res, "minus"),
        vec![
            "`search(\"world\")` holds its matches as a symbol of their own, so it shares no \
             symbol with `#f`, and `minus` removed nothing"
        ]
    );
}

/// A STEP THAT DECIDED EVERY ROW IT HOLDS IS WHOLE, AND SO IS ITS COUNT:
/// beside a cut label (whose own notice stays), the symbol cap's sentence
/// of the step's statement says how many there are, not "at least"; a cut
/// left side still says "at least".
#[test]
fn a_decided_step_counts_its_symbols_exactly() {
    let budget = |res: &ExecutionResult| -> Vec<String> {
        res.warnings
            .iter()
            .filter(|w| w.kind == DiagnosticKind::Budget)
            .map(|w| w.message.clone())
            .collect()
    };
    let query = r#"quiet @all func(g"vfs_*"); quiet @k func { "kfree" }; #all minus #k"#;
    let res = crate::test_util::run_query_with_read_and_symbol_caps(FIXTURE, query, 8, 2);
    let said = budget(&res);
    assert_eq!(said.len(), 1, "{:?}", self::said(&res));
    assert!(
        said[0].starts_with("2 of 3 symbols in `#all minus #k`"),
        "{said:?}"
    );
    let query = r#"quiet @k func { "kfree" }; quiet @m func("m3"); #k minus #m"#;
    let res = crate::test_util::run_query_with_read_and_symbol_caps(FIXTURE, query, 8, 2);
    let said = budget(&res);
    assert!(said.iter().any(|m| m.contains("of at least")), "{said:?}");
}

/// `no` OVER A CUT LABEL ANSWERS AS OVER THE WHOLE LABEL: a label holds what
/// its statement found, so a callee that is only declared (bd_ext, no body
/// anywhere) is not in `#k`, and its caller bd_user is kept, at a cap that
/// cuts `#k` as uncapped.  Nothing is said to be left out as unknown.
#[test]
fn no_over_a_cut_label_keeps_what_it_keeps_over_the_whole_label() {
    let query = r#"quiet @k func { "kfree" }; func("bd_user" or "bd_main") { no #k }"#;
    let whole = run_at(query, None);
    let cut = run_at(query, Some(8));
    assert!(
        instances(&whole).contains(&40060),
        "{:?}",
        instances(&whole)
    );
    assert_eq!(instances(&cut), instances(&whole), "{:?}", said(&cut));
    for res in [&cut, &whole] {
        assert!(
            said(res).iter().all(|m| !m.contains("only declared")),
            "{:?}",
            said(res)
        );
    }
}

/// WHAT `no` SAYS OVER A LABEL OR A SET EXPRESSION, whole and cut: the
/// sentences of `no` stand at the label's text, and none says a label row
/// is "only declared" (a `no` statement without braces asks nothing of its
/// rows).  The empty answer and the unstated role read as of any child.
#[test]
fn what_no_says_over_a_label_is_true_of_a_label() {
    for cap in [Some(8), None] {
        let res = run_at(
            r#"quiet @k func("kfree" or "rw_verify_area"); func("vfs_write") { no #k }"#,
            cap,
        );
        assert_eq!(
            said(&res),
            vec!["every `func(\"vfs_write\")` relates to `#k`, so `no #k` keeps none"]
        );
        let res = run_at(
            r#"quiet @k func("kfree"); func(g"vfs_*") { no calls #k }"#,
            cap,
        );
        assert_eq!(
            said(&res),
            vec![
                "1 symbol in `func(g\"vfs_*\")` is left out: it refers to `#k` without stating \
                 a role, so `no calls` could not be decided for it. `no refs #k` asks for no \
                 reference at all."
            ]
        );
        for query in [
            r#"quiet @k func { "kfree" }; func("bd_user" or "bd_main") { no #k }"#,
            r#"quiet @k func { "kfree" }; quiet @m func(g"bd_*"); func("bd_user" or "bd_main" or "vfs_write") { no (#m minus #k) }"#,
        ] {
            let res = run_at(query, cap);
            let notes: Vec<&str> = said(&res)
                .into_iter()
                .filter(|m| !m.contains("quiet @k"))
                .collect();
            assert!(notes.is_empty(), "`{query}` {cap:?}: {notes:?}");
        }
    }
}

/// THE READ OF A DECIDED RESULT NAMES ITS SYMBOLS ONCE (unit ST2, dev: a
/// second list of the same symbols in one predicate made the planner scan
/// linux's 5.3 million symbols, 4.8 s, where one list reads in 32 ms): a
/// step's value that names its symbols, at most the read cap of them, says
/// how many, and its statement's read makes no symbols step of its own.
#[test]
fn a_decided_result_names_its_symbols_once() {
    for (query, by) in [
        (
            r#"quiet @m func { "mutex_lock" }; quiet @k func { "kfree" }; #m minus #k"#,
            "minus",
        ),
        (
            r#"quiet @m func { "mutex_lock" }; quiet @k func { "kfree" }; #m minus instances(#k)"#,
            "minus instances",
        ),
        (
            r#"quiet @m func { "mutex_lock" }; quiet @k func { "kfree" }; (#m minus #k) where func"#,
            "where",
        ),
    ] {
        let (_, ctx) = run_query_with_context(FIXTURE, query, Some(8));
        let pins: Vec<Option<usize>> = ctx.compiled.set_values.values().map(|v| v.pinned).collect();
        assert_eq!(pins.len(), 1, "{by}");
        assert!(pins[0].is_some_and(|n| n <= 8), "{by}: {pins:?}");
    }
}

// ------------------------------------------------- loose ends (2026-12-24)

/// A STATEMENT THAT BEGINS WITH A PARENTHESIS IS NAMED AS WRITTEN (dev: the
/// name lost its `(`, "`all minus #w) where func` passed over 1 slot").  A
/// message names a statement by the words it wrote; the parentheses of its
/// set expression are part of them, though no source or test stands on
/// them.  The offer in the same sentence parses and runs.
#[test]
fn a_statement_that_begins_with_a_parenthesis_is_named_as_written() {
    let fixture = crate::test_util::TEST_INPUT_ROLE_WORDS;
    let labels = r#"quiet @w func("stored"); "#;
    for (written, offer) in [(
        "(all minus #w) where func",
        r#""via" { calls field { holds (all minus #w) where func } }"#,
    )] {
        let query = format!(r#"{labels}"via" {{ {written} }}"#);
        let res = run_query(fixture, &query);
        let slots: Vec<&str> = said(&res)
            .into_iter()
            .filter(|m| m.contains("calls through"))
            .collect();
        assert_eq!(
            slots,
            vec![format!(
                "`{written}` passed over 1 slot that `\"via\"` calls through: `slot`; follow \
                 it: `{offer}`"
            )],
            "{query}"
        );
        let offered = run_query(fixture, &format!("{labels}{offer}"));
        assert!(
            !offered.nodes.as_vec().is_empty(),
            "the offer runs: {offer}"
        );
    }
    // Every other message names it the same way.
    let res = run_query(
        fixture,
        &format!(r#"{labels}"via" {{ (all minus #w) where data }}"#),
    );
    assert_eq!(
        said(&res),
        vec!["`(all minus #w) where data` found nothing that relates to `\"via\"`"]
    );
}

/// `SYMBOL` ON A SET EXPRESSION IN BRACES THAT LISTS (dev: `"vfs_read" {
/// (all minus #y) symbol }` showed `vfs_read` alone and said "none found …
/// there may be some", where `all minus #y` lists).  `all` in braces is what
/// the parent relates to: the value has no symbols before the statement's
/// own read, which finds its rows among what the parent relates to and
/// applies `symbol` as it does to any statement in braces.  Its symbols were
/// read instead over the whole index, kept to the probe cap, and none of
/// those related.  The answers are held to the oracle by `corpus::SET`;
/// here, that the listing says nothing of a limit when it is whole.
#[test]
fn symbol_on_a_listing_in_braces_answers() {
    let labels = r#"quiet "vfs_write" { @y }; "#;
    for (plain, marked) in [
        ("all minus #y", "(all minus #y) symbol"),
        ("all minus #y", "all minus #y symbol"),
        ("all minus instances(#y)", "all minus instances(#y) symbol"),
        ("(all minus #y) union #y", "(all minus #y) union #y symbol"),
    ] {
        let plain = run_at(&format!(r#"{labels}"vfs_read" {{ {plain} }}"#), None);
        let (res, marked) = (
            run_at(&format!(r#"{labels}"vfs_read" {{ {marked} }}"#), None),
            marked,
        );
        let (marked, res) = (res, marked);
        assert_eq!(instances(&marked), instances(&plain), "{res}");
        assert!(instances(&marked).len() > 2, "{res}: it lists");
        assert!(said(&marked).is_empty(), "{res}: {:?}", said(&marked));
    }
}
