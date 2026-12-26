//! `and` / `not` between relationship words in the engine (units PA1, PA2,
//! TT1; `DECISIONS.md` "The pair test"): a row test runs as today, a group
//! expression (`calls and writes`, `refs and not calls`) runs as the grouped
//! read, and a two-table expression (`has and not refs`, `calls and has`, a
//! bare `not calls`) as the two-table read.  The reference evaluator's answers are `reference_answer/pair_cases.rs`;
//! the agreement test holds the engine to them (`reference_answer::corpus::PAIR`).

use crate::diagnostic::DiagnosticKind;
use crate::test_util::{
    run_query, run_query_with_read_cap, run_query_with_walk_budgets, TEST_INPUT_ADVERSARIAL_CASES,
    TEST_INPUT_ROLE_WORDS,
};

fn messages(fixture: &str, query: &str) -> Vec<String> {
    run_query(fixture, query)
        .warnings
        .iter()
        .map(|w| w.message.clone())
        .collect()
}

fn symbols(fixture: &str, query: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = run_query(fixture, query)
        .nodes
        .0
        .iter()
        .map(|n| n.symbol.id.into())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

fn instances(fixture: &str, query: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = run_query(fixture, query)
        .nodes
        .as_vec()
        .into_iter()
        .map(Into::into)
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// A TWO-TABLE EXPRESSION RUNS (unit TT1): every expression the parser
/// accepts runs.  `has and not refs func` over `read_write.c` is what the
/// file holds and nothing in it refers to (case 16: vfs_write, ksys_read and
/// the file); a bare `not calls` over a function is what it relates to and
/// never calls, read from both tables.
#[test]
fn a_two_table_expression_runs() {
    assert_eq!(
        symbols(
            TEST_INPUT_ADVERSARIAL_CASES,
            r#"file("/fs/read_write.c") { has and not refs func }"#
        ),
        vec![4, 6, 10001]
    );
    // `caller` writes and takes `counter`, calls `hook` and `shared`: what
    // it relates to and never calls is `counter` (the undecided are said).
    assert_eq!(
        symbols(TEST_INPUT_ROLE_WORDS, r#""caller" { not calls func }"#),
        symbols(
            TEST_INPUT_ROLE_WORDS,
            r#""caller" { refs and not calls func }"#
        ),
    );
}

/// THE EQUIVALENCES WITH THE SET STEPS (`29-lens-u.md` questions 3 and 10;
/// the MCP `syntax.md`): over ONE parent `has and not refs func` is `has
/// (all minus #r) where func` with `#r` what it refers to, and `not calls
/// func` is `(all minus #c) where func` with `#c` what it calls.  Each is a
/// second spelling there; the docs say where they differ (several parents,
/// a role a line does not state).
#[test]
fn over_one_parent_the_set_steps_say_the_same() {
    let f = r#"file("/fs/read_write.c")"#;
    let pair = symbols(
        TEST_INPUT_ADVERSARIAL_CASES,
        &format!("{f} {{ has and not refs func }}"),
    );
    let steps = symbols(
        TEST_INPUT_ADVERSARIAL_CASES,
        &format!("quiet {f} {{ @r refs func }}; {f} {{ has (all minus #r) where func }}"),
    );
    assert_eq!(pair, steps);
    // `not calls func` is `(all minus #c) where func` but for the targets
    // whose lines state no role: `caller` names `plain` (9) without one.
    let p = r#""caller""#;
    let pair = symbols(TEST_INPUT_ROLE_WORDS, &format!("{p} {{ not calls func }}"));
    let steps = symbols(
        TEST_INPUT_ROLE_WORDS,
        &format!("quiet {p} {{ @c calls func }}; {p} {{ (all minus #c) where func }}"),
    );
    assert_eq!((pair, steps), (vec![1], vec![1, 9]));
    // Where they differ: `minus` asks nothing, so on an index that states no
    // roles `#c` is empty and every function the file names is listed; the
    // pair test shows only what is known (vfs_write, ksys_read) and says
    // what it passed over.
    let pair = run_query(
        TEST_INPUT_ADVERSARIAL_CASES,
        &format!("{f} {{ not calls func }}"),
    );
    let steps = symbols(
        TEST_INPUT_ADVERSARIAL_CASES,
        &format!("quiet {f} {{ @c calls func }}; {f} {{ (all minus #c) where func }}"),
    );
    let mut shown: Vec<i64> = pair.nodes.0.iter().map(|n| n.symbol.id.into()).collect();
    shown.sort();
    shown.dedup();
    assert_eq!(shown, vec![4, 6, 10001]);
    assert_eq!(steps, vec![1, 3, 4, 5, 6, 7, 13, 10001]);
    assert!(
        pair.warnings
            .iter()
            .any(|w| w.message.starts_with("`not calls` passed over 5 symbols")),
        "{:?}",
        pair.warnings
    );
}

/// WHAT A TRUE PAIR SHOWS WITH `has` IN ITS CONJUNCTION (PA1's decision 5):
/// the instances the parent holds.  `fs.h` holds the prototype of
/// `vfs_read` (11), whose definition (10) is in `read_write.c`; nothing in
/// `fs.h` refers to it, so the pair is true and shows the prototype alone,
/// not the definition elsewhere; `refs and not has` from `read_write.c`'s
/// functions shows every row of a symbol.
#[test]
fn a_true_pair_with_has_shows_the_held_instances() {
    let shown = instances(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"file("/include/fs.h") { has and not refs func }"#,
    );
    assert!(shown.contains(&11) && shown.contains(&41), "{shown:?}");
    assert!(!shown.contains(&10) && !shown.contains(&40), "{shown:?}");
}

/// A GROUP EXPRESSION RUNS (unit PA2): in a core's line, from either side,
/// it is the sibling lines when its child names one symbol (`DECISIONS.md`
/// "The pair test": `refs and not calls "x"` is `{ refs "x" ; no calls "x"
/// }`), and in a listing it shows the pairs known true.  The agreement test
/// holds every such query to the oracle; these are the laws in the engine.
#[test]
fn a_group_expression_runs_as_the_grouped_read() {
    for name in ["counter", "hook", "plain", "my_read", "direct"] {
        let pair = symbols(
            TEST_INPUT_ROLE_WORDS,
            &format!(r#"func {{ refs and not calls "{name}" }}"#),
        );
        let lines = symbols(
            TEST_INPUT_ROLE_WORDS,
            &format!(r#"func {{ refs "{name}" ; no calls "{name}" }}"#),
        );
        assert_eq!(pair, lines, "`{name}`");
    }
    // `caller` writes and takes `counter`, calls `hook` and `shared`.
    assert_eq!(
        symbols(TEST_INPUT_ROLE_WORDS, r#""caller" { refs and not calls }"#),
        vec![1, 11]
    );
    // Fixture R, case 13: t3 alone; t2 states no role.
    assert_eq!(
        symbols(
            TEST_INPUT_ADVERSARIAL_CASES,
            r#""x" { refs and not calls }"#
        ),
        vec![2001, 2013]
    );
}

/// THE UNDECIDED SENTENCE OF A LISTING (the owner's text of 12-24): the
/// expression in place of the word, and the way out with a type word when
/// the statement wrote nothing beside its words and some symbol passed over
/// is of a kind whose references state no role (here `T`, a type, and `M`,
/// a macro).
#[test]
fn a_listing_says_what_its_pairs_left_undecided() {
    assert_eq!(
        messages(TEST_INPUT_ROLE_WORDS, r#""caller" { refs and not calls }"#),
        vec![
            "`refs and not calls` passed over 4 symbols that `\"caller\"` names without stating \
             a role: `M`, `T`, `maybe` and 1 more. Whether they are what `refs and not calls` \
             asks for is not known; `refs` in its place lists them, and a type word (`refs and \
             not calls func`) asks only what states a role"
        ]
    );
    // Every symbol passed over is a function: a type word would leave as
    // many undecided, so the way out is not offered.
    assert_eq!(
        messages(
            TEST_INPUT_ADVERSARIAL_CASES,
            r#""x" { refs and not calls }"#
        ),
        vec![
            "`refs and not calls` passed over 1 symbol that `\"x\"` names without stating a \
             role: `t2`. Whether it is what `refs and not calls` asks for is not known; `refs` \
             in its place lists it"
        ]
    );
    // The statement names a type already: no way out to offer.
    let said = messages(
        TEST_INPUT_ROLE_WORDS,
        r#""caller" { refs and not calls func }"#,
    );
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(!said[0].contains("a type word"), "{said:?}");
    // Every pair decided: nothing said.
    assert_eq!(
        messages(TEST_INPUT_ROLE_WORDS, r#""via" { refs and not takes }"#),
        Vec::<String>::new()
    );
}

/// THE UNDECIDED SENTENCE OF A REQUIRED LINE (parents left out): unit NO3's
/// form for an unstated role, the expression in place of the word.
#[test]
fn a_required_line_says_which_parents_it_could_not_decide() {
    assert_eq!(
        messages(
            TEST_INPUT_ROLE_WORDS,
            r#"func { refs and not calls "plain" }"#
        ),
        vec![
            "1 symbol in `func` is left out: it refers to `\"plain\"` without stating a role, so \
             `refs and not calls` could not be decided for it. `refs \"plain\"` in its place \
             lists it."
        ]
    );
}

/// UNDER `no`, UNKNOWN IS NEVER A YES: the parent is left out, and NO3's
/// sentence names the whole expression.
#[test]
fn under_no_an_undecided_pair_leaves_its_parent_out_and_says_so() {
    let res = run_query(
        TEST_INPUT_ROLE_WORDS,
        r#""caller" { no refs and not calls func }"#,
    );
    assert!(res.nodes.0.is_empty());
    let said: Vec<&str> = res.warnings.iter().map(|w| w.message.as_str()).collect();
    assert_eq!(
        said,
        vec![
            "1 symbol in `\"caller\"` is left out: it refers to `func` without stating a role, \
             so `no refs and not calls` could not be decided for it. `no refs func` asks for no \
             reference at all."
        ]
    );
    // Every pair known: `via` calls each function it names.
    assert_eq!(
        symbols(
            TEST_INPUT_ROLE_WORDS,
            r#""via" { no refs and not calls func }"#
        ),
        vec![3]
    );
    assert_eq!(
        messages(
            TEST_INPUT_ROLE_WORDS,
            r#""via" { no refs and not calls func }"#
        ),
        Vec::<String>::new()
    );
}

/// DECISION 9: an expression that negates nothing and asks a stated role
/// cannot be true in an index that states no roles: the answer is empty,
/// with the sentence in use, the expression in place of the word.  An
/// expression with `not` is not folded: its pairs are undecided.
#[test]
fn an_index_without_roles_is_said_once_for_a_positive_expression() {
    assert_eq!(
        messages(
            TEST_INPUT_ROLE_WORDS,
            r#""old_caller" { calls and writes }"#
        ),
        vec![
            "the `silent` index states no roles; `calls and writes` cannot match there. `refs` \
             in place of `calls and writes` lists its references"
        ]
    );
    let said = messages(
        TEST_INPUT_ROLE_WORDS,
        r#""old_caller" { refs and not calls }"#,
    );
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("`refs and not calls` passed over 2 symbols"),
        "{said:?}"
    );
}

/// AN EMPTY `and` (the owner's text of 12-24): only on an empty answer, and
/// only when the `or` of the same words finds something.
#[test]
fn an_empty_and_offers_the_or_form_when_it_finds_something() {
    assert_eq!(
        messages(TEST_INPUT_ROLE_WORDS, r#""via" { calls and writes }"#),
        vec![
            "nothing `\"via\"` relates to is both `calls` and `writes`, so `calls and writes` \
             keeps none: `calls or writes` lists either"
        ]
    );
    // The `or` form finds nothing either: `via` writes and takes nothing
    // (the answer says it found nothing, unit N5).
    let said = messages(TEST_INPUT_ROLE_WORDS, r#""via" { writes and takes }"#);
    assert!(said.iter().all(|m| !m.contains("lists either")), "{said:?}");
    // Not empty: nothing about `or`.
    let said = messages(TEST_INPUT_ROLE_WORDS, r#""caller" { calls and takes }"#);
    assert!(said.iter().all(|m| !m.contains("lists either")), "{said:?}");
}

/// A WALK CUT AT ITS BUDGET (decisions 11, 12): a pair whose lines were not
/// all read is undecided, never kept, where more lines could make it false
/// (`not`); the answer says it is cut ("none found … within the read's
/// limit").  An expression with no `not` keeps what it found true: a lower
/// bound.  Every row shown is a row of the whole answer.
#[test]
fn a_cut_walk_decides_a_pair_only_where_more_lines_cannot_undo_it() {
    for query in [
        r#""caller" { refs and not calls "counter" or "hook" }"#,
        r#""caller" { calls and takes "counter" or "hook" }"#,
    ] {
        let whole = symbols(TEST_INPUT_ROLE_WORDS, query);
        assert!(!whole.is_empty(), "{query}");
        let (res, ctx) = run_query_with_walk_budgets(TEST_INPUT_ROLE_WORDS, query, (1, 1));
        let mut cut: Vec<i64> = res.nodes.0.iter().map(|n| n.symbol.id.into()).collect();
        cut.sort();
        cut.dedup();
        assert!(
            cut.iter().all(|s| whole.contains(s)),
            "{query}: {cut:?} {whole:?}"
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == DiagnosticKind::Truncation),
            "{query}: {:?}",
            res.warnings
        );
        // The walk stopped at its budget.  The grouped read judged what it
        // read where what is known true cannot change (`calls and takes`);
        // with a `not` a cut walk decides nothing, and its pairs are not
        // grouped at all (the gate stands before the grouping, unit TT1).
        let core = ctx.compiled.cores.first().expect("a compiled core");
        assert!(core.walked.iter().any(|w| w.stopped()), "{query}");
        assert_eq!(
            !core.pairs.is_empty(),
            !query.contains("not"),
            "{query}: {:?}",
            core.pairs
        );
    }
}

/// THE READ CAP COUNTS SYMBOLS (§4g): a listing decided on the pair keeps
/// the rows of at most `cap` symbols and says it is cut past them.
#[test]
fn a_listing_decided_on_the_pair_is_kept_to_the_cap_in_symbols() {
    // `multi` calls six slots, `helper` and `fp`, and takes none of them.
    let whole = symbols(TEST_INPUT_ROLE_WORDS, r#""multi" { calls and not takes }"#);
    assert!(whole.len() > 3, "{whole:?}");
    let res = run_query_with_read_cap(
        TEST_INPUT_ROLE_WORDS,
        r#""multi" { calls and not takes }"#,
        1,
    );
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == DiagnosticKind::Truncation),
        "{:?}",
        res.warnings
    );
}

/// AN EXPRESSION THAT IS A TEST OF ONE ROW RUNS AS TODAY: `calls and refs`
/// is `calls` (a role is stated on a reference).
#[test]
fn a_row_test_written_with_and_runs_as_its_row_test() {
    let nodes = |q: &str| {
        let mut ids: Vec<i64> = run_query(TEST_INPUT_ROLE_WORDS, q)
            .nodes
            .as_vec()
            .into_iter()
            .map(Into::into)
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(
        nodes(r#""caller" { calls and refs }"#),
        nodes(r#""caller" { calls }"#)
    );
    assert_eq!(
        nodes(r#""caller" { refs and takes }"#),
        nodes(r#""caller" { takes }"#)
    );
}

/// THE PAIR IS READ FROM ITS PARENT WHERE THE PARENT'S ROWS ARE IN HAND
/// (unit PA2): every line of a pair starts inside its parent, so a hot target
/// (`maybe`, named twelve times) costs nothing past the parent's own
/// references.  Under a target walk budget below its references the answer
/// is still exact: the walk from the target is never made.
#[test]
fn a_hot_target_under_a_small_parent_is_decided_from_the_parent() {
    for query in [
        r#""caller" { refs and not calls "maybe" or "counter" }"#,
        r#""noisy" { refs and not calls "maybe" }"#,
    ] {
        let whole = run_query(TEST_INPUT_ROLE_WORDS, query);
        let (cut, _) = run_query_with_walk_budgets(TEST_INPUT_ROLE_WORDS, query, (2, 1000));
        let ids = |r: &crate::statement::ExecutionResult| {
            let mut v: Vec<i64> = r.nodes.0.iter().map(|n| n.symbol.id.into()).collect();
            v.sort();
            v
        };
        assert_eq!(ids(&cut), ids(&whole), "{query}");
        assert!(
            cut.warnings
                .iter()
                .all(|w| w.kind != DiagnosticKind::Truncation),
            "{query}: {:?}",
            cut.warnings
        );
    }
}

/// THE DRIVER RULE (unit PA2): parents found from the child are the
/// candidates a positive word of the expression reaches (`takes`); only
/// their pairs are judged.  `maybe` is named twelve times and taken nowhere:
/// `takes and not calls "maybe"` is decided empty, whole, where reading
/// every line to `maybe` would run past a small budget.  The same in a core
/// (the parent required by two children) under a small target walk budget.
#[test]
fn a_parent_found_from_the_child_is_driven_by_a_positive_word() {
    let res = run_query_with_read_cap(
        TEST_INPUT_ROLE_WORDS,
        r#"func { takes and not calls "maybe" }"#,
        1,
    );
    assert!(
        res.nodes.0.iter().all(|n| i64::from(n.symbol.id) == 10),
        "{:?}",
        res.nodes.0.len()
    );
    assert!(
        res.warnings
            .iter()
            .all(|w| w.kind != DiagnosticKind::Truncation),
        "{:?}",
        res.warnings
    );
    let query = r#"func { takes and not calls "counter" ; refs "maybe" }"#;
    let whole = symbols(TEST_INPUT_ROLE_WORDS, query);
    let (cut, _) = run_query_with_walk_budgets(TEST_INPUT_ROLE_WORDS, query, (2, 1000));
    let mut got: Vec<i64> = cut.nodes.0.iter().map(|n| n.symbol.id.into()).collect();
    got.sort();
    got.dedup();
    assert_eq!(got, whole, "{:?}", cut.warnings);
}

/// AN EMPTY `and` OVER TWO TABLES (the owner's own example, 12-24): nothing
/// `caller` relates to is both called and held, so `calls and has` keeps
/// none, and the sentence points at `or`, which lists either.
#[test]
fn an_empty_and_over_two_tables_offers_the_or_form() {
    let res = run_query(TEST_INPUT_ROLE_WORDS, r#""caller" { calls and has }"#);
    let shown: Vec<i64> = res.nodes.0.iter().map(|n| n.symbol.id.into()).collect();
    assert!(shown.iter().all(|s| *s == 1), "{shown:?}");
    assert_eq!(
        messages(TEST_INPUT_ROLE_WORDS, r#""caller" { calls and has }"#),
        vec![
            "nothing `\"caller\"` relates to is both `calls` and `has`, so `calls and has` \
              keeps none: `calls or has` lists either"
        ]
    );
}

/// UNDER `no`, A PAIR LEFT UNDECIDED IS SAID IN ITS GENERAL SHAPE: a `no`
/// child that names nothing (or a type word, a glob) leaves out the parents
/// whose pairs it could not decide, and says so, counted (NO3's sentence,
/// without a name to quote), never silence.
#[test]
fn under_no_an_undecided_pair_without_a_name_is_said() {
    // `other` names `hook`, `shared` and `stored` and states nothing.
    let said = messages(
        TEST_INPUT_ROLE_WORDS,
        r#""other" { no refs and not calls }"#,
    );
    assert_eq!(
        said,
        vec![
            "1 symbol in `\"other\"` is left out: it refers to a symbol without stating a \
             role, so `no refs and not calls` could not be decided for it. `no refs` asks for \
             no reference at all."
        ]
    );
}

/// THE EMPTY-`and` SENTENCE ONLY WHERE THE `or` FORM FINDS SOMETHING: no
/// function both calls and writes `plain`, and none calls or writes it
/// (every line to it states no role), so nothing points at `or`.
#[test]
fn an_empty_and_whose_or_finds_nothing_offers_nothing() {
    let said = messages(
        TEST_INPUT_ROLE_WORDS,
        r#"func { calls and writes "plain" }"#,
    );
    assert!(said.iter().all(|m| !m.contains("lists either")), "{said:?}");
}

/// A NARROW CHILD UNDER A LARGE PARENT IS DECIDED (unit TT1): the pair rows
/// are the lines to the child's symbols, read by target from the parent's
/// places, so the pair is decided whatever else the parent relates to.
/// `read_write.c` holds `vfs_read` and refers to it (`ksys_read` calls it):
/// `has and not refs` is false of the pair, the answer is empty, and says
/// so in the family of the empty `and`; the group form alike.
#[test]
fn a_narrow_child_is_decided_and_a_false_pair_says_so() {
    let f = r#"file("/fs/read_write.c")"#;
    for (query, sentence) in [
        (
            format!(r#"{f} {{ has and not refs "vfs_read" }}"#),
            "nothing `file(\"/fs/read_write.c\")` relates to is `has and not refs`, so `has and \
             not refs` keeps none: `\"vfs_read\"` alone lists what it relates to",
        ),
        (
            format!(r#"{f} {{ refs and not has "vfs_read" }}"#),
            "nothing `file(\"/fs/read_write.c\")` relates to is `refs and not has`, so `refs and \
             not has` keeps none: `\"vfs_read\"` alone lists what it relates to",
        ),
    ] {
        let res = run_query(TEST_INPUT_ADVERSARIAL_CASES, &query);
        assert!(res.nodes.0.is_empty(), "{query}");
        let said: Vec<String> = res.warnings.iter().map(|w| w.message.clone()).collect();
        // The reason alone (the owner, 12-25): the note "matched symbols,
        // but none of them also relate to …" is not said beside it.
        assert_eq!(said, vec![sentence.to_string()], "{query}");
    }
}

/// The bodies of the steps of one statement (`name AS [MATERIALIZED] (…)`),
/// by matching parentheses: what each step reads.
fn step_bodies(sql: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = sql.as_bytes();
    let mut at = 0;
    while let Some(found) = sql[at..].find(" AS MATERIALIZED (") {
        let open = at + found + " AS MATERIALIZED (".len() - 1;
        let name_start = sql[..at + found].rfind([' ', ',']).map_or(0, |i| i + 1);
        let name = sql[name_start..at + found].to_string();
        let mut depth = 0i32;
        let mut end = open;
        for (i, b) in bytes.iter().enumerate().skip(open) {
            match b {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i;
                        break;
                    }
                }
                _ => {}
            }
        }
        out.push((name, sql[open + 1..end].to_string()));
        at = open + 1;
    }
    out
}

/// THE GATE'S FORM (unit TT1): whether the rows of a grouped read were read
/// whole is one one-row step of its own (`pair_whole`), read only by the step
/// that keeps the pairs.  No step that joins tables compares a count of
/// rows: a scalar count gate inside the seven-table join of a derive cost
/// the planner 150 ms on dev.  Every statement a pair line sends, for
/// listings, parents found from the child, cores and `no`.
#[test]
fn a_grouped_read_is_gated_by_one_step_and_no_join_compares_a_count() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    let queries = [
        (
            TEST_INPUT_ADVERSARIAL_CASES,
            r#"file("/fs/read_write.c") { has and not refs func }"#,
        ),
        (TEST_INPUT_ADVERSARIAL_CASES, r#""vfs_read" { not calls }"#),
        (
            TEST_INPUT_ADVERSARIAL_CASES,
            r#""vfs_read" { calls and has }"#,
        ),
        (
            TEST_INPUT_ADVERSARIAL_CASES,
            r#"file { has and not refs "vfs_write" }"#,
        ),
        (
            TEST_INPUT_ADVERSARIAL_CASES,
            r#"file(g"/fs/*.c") { no has and not refs func }"#,
        ),
        (
            TEST_INPUT_ADVERSARIAL_CASES,
            r#"dir("/drivers") { has file { has and not refs func } }"#,
        ),
        (TEST_INPUT_ROLE_WORDS, r#""caller" { refs and not calls }"#),
        (
            TEST_INPUT_ROLE_WORDS,
            r#"func { takes and not calls "maybe" }"#,
        ),
    ];
    // The check sees the form it forbids (the shape of the first build).
    let bad = "WITH pair_rows AS MATERIALIZED (SELECT 1) , derived AS MATERIALIZED (SELECT x FROM \
               index.symbols JOIN index.symbol_instances ON TRUE WHERE (SELECT count(*) FROM \
               pair_rows) <= 10000) SELECT 1";
    let steps = step_bodies(bad);
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert!(steps[1].1.contains(" JOIN ") && steps[1].1.contains("(SELECT count(*) FROM"));
    let mut grouped = 0;
    for (fixture, query) in queries {
        let trace = local.block_on(&rt, async {
            let cache =
                index::db_diesel::SqlResultCache::new(index::db_diesel::DEFAULT_SQL_CACHE_BYTES);
            let index = crate::test_util::get_wiretapped_index(fixture, cache).await;
            crate::test_util::run_query_sql_traced_on(index, query)
                .await
                .unwrap()
                .1
        });
        for record in trace.records() {
            let sql = &record.sql;
            if !sql.contains("pair_rows") && !sql.contains("pair_verdicts") {
                continue;
            }
            grouped += 1;
            for (name, body) in step_bodies(sql) {
                let joins = body.contains(" JOIN ");
                for (i, _) in body.match_indices("(SELECT count(*) FROM ") {
                    let after = &body[i..];
                    let close = after.find(')').unwrap_or(after.len());
                    let rest = after[close + 1..].trim_start();
                    let compared = rest.starts_with("<=")
                        || rest.starts_with(">=")
                        || rest.starts_with('<')
                        || rest.starts_with('>');
                    assert!(
                        !(joins && compared),
                        "{query}: step `{name}` compares a count inside a join: {body}"
                    );
                }
            }
        }
    }
    assert!(grouped > 10, "grouped statements seen: {grouped}");
}

/// AN EXPRESSION WITHOUT A ROLE WORD LEAVES NO PAIR UNKNOWN: a cut read of
/// `has and not refs` says "at least" by the existing sentences, never that
/// references "without stating a role" were passed over.
#[test]
fn an_expression_without_a_role_says_nothing_of_roles() {
    let res = run_query_with_read_cap(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"dir("/drivers") { has and not refs func }"#,
        1,
    );
    assert!(
        res.warnings
            .iter()
            .all(|w| !w.message.contains("without stating a role")),
        "{:?}",
        res.warnings
    );
}

/// THE REASON ALONE (the owner, 2026-12-25, "Reason only"): where the engine
/// says why a pair expression kept nothing (false of every pair, or an
/// `and` no pair satisfies), the note of the same line, "`S` matched
/// symbols, but none of them [also] relate to `N`", is not said beside it:
/// whichever end the note would have stood on, and with statements around
/// the line.
#[test]
fn the_reason_of_an_empty_pair_expression_is_said_alone() {
    // The note would stand on the parent ("… none of them also relate to
    // `has and not refs "vfs_read"`"), here below another statement.
    assert_eq!(
        messages(
            TEST_INPUT_ADVERSARIAL_CASES,
            r#"dir { file("/fs/read_write.c") { has and not refs "vfs_read" } }"#,
        ),
        vec![
            "nothing `file(\"/fs/read_write.c\")` relates to is `has and not refs`, so `has and \
             not refs` keeps none: `\"vfs_read\"` alone lists what it relates to"
        ]
    );
    // The note would stand on the child ("`calls and has "hook"` matched
    // symbols, but none of them relate to `"caller"`").
    assert_eq!(
        messages(
            TEST_INPUT_ROLE_WORDS,
            r#""caller" { calls and has "hook" }"#
        ),
        vec![
            "nothing `\"caller\"` relates to is both `calls` and `has`, so `calls and has` \
             keeps none: `calls or has \"hook\"` lists either"
        ]
    );
}

/// WITHOUT A REASON THE NOTE OF THE LINE STANDS: `old_caller` has no line to
/// `hook` at all, so nothing is said of pairs, and where a pair is left
/// undecided the note stands beside what was passed over.
#[test]
fn without_a_reason_the_note_of_the_line_stands() {
    assert_eq!(
        messages(
            TEST_INPUT_ROLE_WORDS,
            r#""old_caller" { calls and writes "hook" }"#
        ),
        vec!["`calls and writes \"hook\"` matched symbols, but none of them relate to `\"old_caller\"`"]
    );
    let said = messages(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#""ksys_read" { refs and not calls "vfs_read" }"#,
    );
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(
        said[0],
        "`refs and not calls \"vfs_read\"` matched symbols, but none of them relate to \
         `\"ksys_read\"`"
    );
    assert!(
        said[1].starts_with("`refs and not calls` passed over 1 symbol"),
        "{said:?}"
    );
}
