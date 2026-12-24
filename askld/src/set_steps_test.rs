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

/// THE SIGN LAW, a cut RIGHT side of `minus`: at a read cap of 8, `#k`
/// holds 8 of kfree's referrers, so absence from it is unknown.  Every row
/// the step would keep is undecided: none kept, and the answer says it is
/// incomplete, and the undecided are counted.  Uncapped, `#k` is whole and
/// so is the answer.
#[test]
fn a_cut_right_side_of_minus_keeps_nothing_it_could_not_rule_out() {
    let query =
        r#"quiet @k func { "kfree" }; quiet @m func("m2" or "m1" or "mutex_only_1"); #m minus #k"#;
    let (res, ctx) = run_query_with_context(FIXTURE, query, Some(8));
    assert_eq!(instances(&res), Vec::<i64>::new(), "{:?}", said(&res));
    assert!(says_incomplete(&res), "{:?}", said(&res));
    let undecided: Vec<_> = ctx
        .compiled
        .set_values
        .values()
        .filter_map(|v| v.undecided())
        .collect();
    assert_eq!(undecided.len(), 1, "counted: {undecided:?}");
    assert!(undecided[0].0 > 0, "{undecided:?}");
    let whole = run_at(query, None);
    assert!(!symbols(&whole).is_empty());
    assert!(!says_incomplete(&whole), "{:?}", said(&whole));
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
