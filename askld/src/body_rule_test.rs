//! A STATEMENT IS ASKED ONLY OF ITS INSTANCES THAT HAVE A BODY (unit BE;
//! `DECISIONS.md` §4j): a line selects its parent only when what the
//! parent stands for has a body (`content_range IS NOT NULL`; an empty
//! range is a body): unmarked, the instance at its parent end; under
//! `symbol`, the symbol (unit BS), and then every instance of it.
//!
//! The seven cases of the reference evaluator's statement of the rule
//! (`reference_answer/body_rule.rs`), through the engine, on the same
//! fixture, with the same expected instances.  The fixture's /body section:
//! bd.h (file 10081) holds bd_type 40020, the prototypes of bd_fn (40011)
//! and bd_ext (40041), both naming bd_type, bd_inline 40050 (calls
//! bd_callee) and BD_EMPTY 40080 (an empty body, names bd_type); bd.c
//! (10082) holds bd_fn 40010 (names bd_type, calls bd_callee), bd_callee
//! 40030, bd_user 40060 (calls bd_ext), bd_main 40070 (calls bd_fn);
//! unbuilt.c (10083, no body) names bd_type; the directory /body has a
//! place over each: 410081, 410082, 410083.

use crate::statement::ExecutionResult;
use crate::test_util::{run_query, TEST_INPUT_ADVERSARIAL_CASES};
use std::collections::{BTreeMap, BTreeSet};

/// The instances the answer draws for each statement, in the order
/// written, the comments a kept symbol brings left out (they name no
/// statement).  Two statements the answer names by one span (the outer
/// braces of `{ { … } }`) each get the union of that span's rows, and the
/// expected rows are compared the same way.
fn drawn(query: &str, res: &ExecutionResult) -> Vec<((usize, usize), BTreeSet<i64>)> {
    let ast = crate::parser::parse(query).unwrap();
    let mut spans = Vec::new();
    let _ = crate::scope::visit::<_, ()>(ast.scope(), &mut |s| {
        if !s.is_context_line() {
            let place = s.command().place();
            spans.push((place.start(), place.end()));
        }
        Ok(true)
    });
    let mut rows: BTreeMap<(usize, usize), BTreeSet<i64>> = BTreeMap::new();
    for node in res.nodes.0.iter() {
        for stmt in &node.query_statements {
            rows.entry((stmt.start, stmt.end))
                .or_default()
                .insert(node.symbol_instance.id);
        }
    }
    spans
        .into_iter()
        .map(|span| (span, rows.get(&span).cloned().unwrap_or_default()))
        .collect()
}

/// Each statement's instances, in the order written.
fn expect(query: &str, want: &[&[i64]]) {
    let res = run_query(TEST_INPUT_ADVERSARIAL_CASES, query);
    let got = drawn(query, &res);
    assert_eq!(got.len(), want.len(), "{query}: statements");
    // Expected rows by span, unioned where two statements share one.
    let mut by_span: BTreeMap<(usize, usize), BTreeSet<i64>> = BTreeMap::new();
    for ((span, _), ids) in got.iter().zip(want) {
        by_span
            .entry(*span)
            .or_default()
            .extend(ids.iter().copied());
    }
    let want: Vec<BTreeSet<i64>> = got.iter().map(|(span, _)| by_span[span].clone()).collect();
    let got: Vec<BTreeSet<i64>> = got.into_iter().map(|(_, rows)| rows).collect();
    assert_eq!(got, want, "{query}: {:?}", res.warnings);
}

/// A function with a definition and a prototype, its required child found
/// in the definition: kept with the definition only.  The prototype 40011
/// names bd_type too, but has no body, so its line does not count.
#[test]
fn a_function_with_a_prototype_is_kept_with_its_definition_only() {
    expect(r#"func("bd_fn") { "bd_callee" }"#, &[&[40010], &[40030]]);
    expect(r#"func("bd_fn") { "bd_type" }"#, &[&[40010], &[40020]]);
}

/// A function only declared, whose prototype is the only owner of its line
/// to a type of its signature: not kept under a required child.  Listed
/// from, the prototype still lists that type.
#[test]
fn a_prototype_selects_nothing_and_still_lists() {
    expect(r#"func("bd_ext") { "bd_type" }"#, &[&[], &[]]);
    expect(r#""bd_ext" { "bd_type" }"#, &[&[], &[]]);
    expect(r#""bd_ext" { }"#, &[&[40041], &[40020]]);
}

/// A header that holds prototypes lists them all; under a required child
/// only the functions whose instance IN THE HEADER has a body and the line
/// are kept; with `symbol` the definition elsewhere answers.
#[test]
fn a_header_of_prototypes_lists_them_and_answers_only_through_bodies() {
    expect(
        r#"file("/body/inc/bd.h") { has func }"#,
        &[&[10081], &[40011, 40041, 40050]],
    );
    expect(
        r#"file("/body/inc/bd.h") { has func { "bd_callee" } }"#,
        &[&[10081], &[40050], &[40030]],
    );
    expect(
        r#"file("/body/inc/bd.h") { has func { "bd_type" } }"#,
        &[&[], &[], &[]],
    );
    expect(
        r#"file("/body/inc/bd.h") { has func symbol { "bd_callee" } }"#,
        &[&[10081], &[40010, 40050], &[40030]],
    );
    // Under `symbol` the symbol is asked as a whole (unit BS): bd_fn has a
    // body, so its prototype's line to bd_type counts too.
    expect(
        r#"file("/body/inc/bd.h") { has func symbol { "bd_type" } }"#,
        &[&[10081], &[40010, 40011], &[40020]],
    );
}

/// `{ { "bd_type" } }`: both statements above the name are optional and
/// found through their child; each is found only through instances with a
/// body (the reference evaluator's case says why each row is there).
#[test]
fn both_statements_above_a_name_are_found_only_through_bodies() {
    expect(
        r#"{ { "bd_type" } }"#,
        &[
            &[40070, 10081, 10082, 410081, 410082],
            &[40010, 40080, 10081, 10082, 410081, 410082, 410083],
            &[40020],
        ],
    );
}

/// A directory with a file only git lists: the directory's place over it
/// has a body, so `has file(…)` still answers; the file's own row has none,
/// so it selects no parent, though the fixture gives it a line.
#[test]
fn a_file_nothing_read_is_held_and_selects_nothing() {
    expect(
        r#"dir("/body") { has file("/body/unbuilt.c") }"#,
        &[&[410083], &[10083]],
    );
    expect(r#"file("/body/unbuilt.c") { "bd_type" }"#, &[&[], &[]]);
    expect(r#"file { "bd_type" }"#, &[&[10081, 10082], &[40020]]);
}

/// An empty range is a body: BD_EMPTY (40080, content [730,730)) is asked
/// like any other instance.
#[test]
fn an_empty_body_is_a_body() {
    expect(r#""BD_EMPTY" { "bd_type" }"#, &[&[40080], &[40020]]);
}

/// The three decided queries of §4h keep their answers.
#[test]
fn the_decided_queries_of_law_m_keep_their_answers() {
    expect(
        r#"file("/include/fs.h") { has func("vfs_read") { "rw_verify_area" } }"#,
        &[&[], &[], &[]],
    );
    expect(
        r#"file("/include/fs.h") { has func("vfs_read") symbol { "rw_verify_area" } }"#,
        &[&[10002], &[10], &[30]],
    );
    expect(
        r#"file("/drivers/char/c1.c") { func { } }"#,
        &[&[10101], &[80101], &[]],
    );
    expect(
        r#"func("hyperv_cleanup") { "hv_set_msr" ; "__weak" }"#,
        &[&[], &[], &[]],
    );
    expect(
        r#"func("hyperv_cleanup") symbol { "hv_set_msr" ; "__weak" }"#,
        &[&[200, 201], &[210], &[220]],
    );
}

// UNDER `symbol` THE SYMBOL IS ASKED AS A WHOLE (unit BS): the oracle's
// cases of `reference_answer/body_rule.rs` on /body/inc/bs.h and /body/bs.c,
// through the engine, with the same expected instances.

/// The `cgroup_mutex` shape: kept under `symbol` through the `extern`.
#[test]
fn under_symbol_a_declaration_counts_when_the_symbol_has_a_body() {
    expect(r#"data("bs_lock") { "bs_mutex" }"#, &[&[], &[]]);
    expect(
        r#"data("bs_lock") symbol { "bs_mutex" }"#,
        &[&[40131], &[40110]],
    );
    expect(
        r#"data symbol { "bs_mutex" }"#,
        &[&[40131, 40160], &[40110]],
    );
    expect(r#"data { "bs_mutex" }"#, &[&[40160], &[40110]]);
}

/// A symbol only declared everywhere is not asked under `symbol` either.
#[test]
fn under_symbol_a_symbol_only_declared_is_not_asked() {
    expect(r#"func("bd_ext") symbol { "bd_type" }"#, &[&[], &[]]);
}

/// A prototype's line counts under `symbol` when the definition has a
/// body and does not name the child.
#[test]
fn under_symbol_a_prototype_line_counts() {
    expect(r#"func("bs_proto") { "bs_ptype" }"#, &[&[], &[]]);
    expect(
        r#"func("bs_proto") symbol { "bs_ptype" }"#,
        &[&[40151], &[40140]],
    );
}
