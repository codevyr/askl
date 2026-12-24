//! The oracle's set steps (point 10; unit ST1a): the answers of the
//! roadmap's table for adversarial cases 23, 24 and 25 (whole halves),
//! lens D's examples transposed to the fixture, and the laws the steps keep
//! (`28-lens-u.md` §3, "Two spellings that mean the same").  The engine
//! runs `minus` and `intersect` from unit ST1b; these hold the oracle it
//! will be held to.

use super::{reference_answer, Part, ReferenceAnswer};
use crate::test_util::TEST_INPUT_ADVERSARIAL_CASES;
use std::collections::BTreeSet;

fn adversarial(query: &str) -> ReferenceAnswer {
    reference_answer(TEST_INPUT_ADVERSARIAL_CASES, query).unwrap_or_else(|e| panic!("{query}: {e}"))
}

/// The instances the statement written `text` keeps in `query`.
fn rows(query: &str, text: &str) -> BTreeSet<i64> {
    adversarial(query).of(text).instances.clone()
}

fn ids(ids: &[i64]) -> BTreeSet<i64> {
    ids.iter().copied().collect()
}

const HYPERV: &str = r#"quiet @x func("hyperv_cleanup") { "hv_set_msr" }; quiet @y func("hyperv_cleanup") { "__weak" }; "#;

/// Case 23 (roadmap, "changes"): x is the x86 override (201), y the __weak
/// default (200), one symbol.  By symbol `minus` removes it: EMPTY; by
/// instance only the default goes: 201.
#[test]
fn case_23_minus_compares_symbols_and_instances_compares_rows() {
    let q = format!("{HYPERV}#x minus #y");
    assert_eq!(rows(&q, "#x minus #y"), ids(&[]));
    let q = format!("{HYPERV}#x minus instances(#y)");
    assert_eq!(rows(&q, "#x minus instances(#y)"), ids(&[201]));
}

/// `intersect` holds the rows of both sides whose symbol is in both (the
/// owner's decision over lens D's L1), so it commutes; with `instances( )`
/// the rows in both: none here.
#[test]
fn intersect_holds_the_rows_of_both_sides_and_commutes() {
    let q = format!("{HYPERV}#x intersect #y");
    assert_eq!(rows(&q, "#x intersect #y"), ids(&[200, 201]));
    let q = format!("{HYPERV}#y intersect #x");
    assert_eq!(rows(&q, "#y intersect #x"), ids(&[200, 201]));
    let q = format!("{HYPERV}#x intersect instances(#y)");
    assert_eq!(rows(&q, "#x intersect instances(#y)"), ids(&[]));
    let q = format!("{HYPERV}#x intersect instances(#x)");
    assert_eq!(rows(&q, "#x intersect instances(#x)"), ids(&[201]));
}

const MAINS: &str =
    r#"quiet @x project("linux") func("main"); quiet @y project("ucx") func("main"); "#;

/// Case 24 (as written): a symbol belongs to one project, so `minus` leaves
/// x whole and `intersect` keeps nothing, by instance too.
#[test]
fn case_24_two_projects_share_no_symbol() {
    let x = adversarial(&format!("{MAINS}#x")).of("#x").clone();
    assert!(!x.instances.is_empty());
    let a = adversarial(&format!("{MAINS}#x minus #y"));
    assert_eq!(a.of("#x minus #y").instances, x.instances);
    assert_eq!(a.of("#x minus #y").symbols, ids(&[700]));
    assert_eq!(
        rows(
            &format!("{MAINS}#x minus instances(#y)"),
            "#x minus instances(#y)"
        ),
        x.instances
    );
    assert_eq!(
        rows(&format!("{MAINS}#x intersect #y"), "#x intersect #y"),
        ids(&[])
    );
}

const INIT_MODULE: &str = r#"quiet @m func("init_module"); quiet file(g"/drivers/char/*") { has @n func("init_module") }; "#;

/// Case 25, its whole half (roadmap, "changes"): init_module is one symbol,
/// so `#m minus #n` is EMPTY; by instance, the declarations outside
/// /drivers/char, 80104..80110.
#[test]
fn case_25_one_symbol_leaves_nothing_and_instances_leave_the_other_declarations() {
    assert_eq!(
        rows(&format!("{INIT_MODULE}#m minus #n"), "#m minus #n"),
        ids(&[])
    );
    let a = adversarial(&format!("{INIT_MODULE}#m minus instances(#n)"));
    let kept = &a.of("#m minus instances(#n)").instances;
    assert!(!kept.is_empty());
    assert!(
        kept.iter().all(|i| (80104..=80110).contains(i)),
        "only declarations outside /drivers/char: {kept:?}"
    );
    let m = &a.of(r#"quiet @m func("init_module")"#).instances;
    let n = &a.of(r#"has @n func("init_module")"#).instances;
    assert_eq!(*kept, m.difference(n).copied().collect());
}

/// Lens D point 3, transposed (the fixture states no roles, so the bare
/// line): what vfs_read relates to that vfs_write does not, a listing
/// (`all` in braces holds no start): the rows of `{ }` whose symbol is not
/// among w's.
#[test]
fn all_minus_a_label_in_braces_lists_what_the_parent_relates_to_outside_it() {
    let w = r#"quiet "vfs_write" { @w func }; "#;
    let a = adversarial(&format!(r#"{w}"vfs_read" {{ all minus #w }}"#));
    let listed = a.of("all minus #w");
    assert_eq!(listed.part, Part::Optional);
    let all = adversarial(&format!(r#"{w}"vfs_read" {{ }}"#));
    let removed = &all.of("@w func").symbols;
    assert!(!removed.is_empty());
    let callees = all.of("{ }");
    let want: BTreeSet<i64> = callees
        .instances
        .iter()
        .copied()
        .filter(|&i| !removed.contains(&symbol_of(i)))
        .collect();
    assert!(want.len() < callees.instances.len(), "w removes something");
    assert_eq!(listed.instances, want);
    // A listing keeps its parent.
    assert!(!a.of(r#""vfs_read""#).instances.is_empty());
}

/// The symbol of instance `i` of the fixture.
fn symbol_of(i: i64) -> i64 {
    super::fixture_data(TEST_INPUT_ADVERSARIAL_CASES)
        .instances
        .iter()
        .find(|x| x.id == i)
        .map(|x| x.symbol)
        .expect("an instance of the fixture")
}

/// A set expression as a child is a statement like any other: required
/// exactly when it holds a start (`minus` by its left side), so its parent
/// is kept only when the child keeps a row.
#[test]
fn a_set_expression_in_braces_is_required_when_it_holds_a_start() {
    let w = r#"quiet "vfs_write" { @w func }; "#;
    let a = adversarial(&format!(r#"{w}"vfs_read" {{ #w minus #w }}"#));
    assert_eq!(a.of("#w minus #w").part, Part::Required);
    assert_eq!(a.of("#w minus #w").instances, ids(&[]));
    assert_eq!(a.of(r#""vfs_read""#).instances, ids(&[]), "the parent goes");
    // vfs_read relates to something vfs_write relates to: required, and kept.
    let a = adversarial(&format!(r#"{w}"vfs_read" {{ #w intersect #w }}"#));
    assert_eq!(a.of("#w intersect #w").part, Part::Required);
    assert!(!a.of(r#""vfs_read""#).instances.is_empty());
    assert_eq!(
        a.of("#w intersect #w").instances,
        adversarial(&format!(r#"{w}"vfs_read" {{ #w }}"#))
            .of("#w")
            .instances
    );
}

/// `symbol` on the expression widens its result to every instance of its
/// symbols: `(#x minus instances(#y)) symbol` is every hyperv_cleanup.
#[test]
fn symbol_on_the_expression_widens_the_result() {
    let q = format!("{HYPERV}(#x minus instances(#y)) symbol");
    let widened = rows(&q, "(#x minus instances(#y)) symbol");
    let every = rows(
        r#"func("hyperv_cleanup") symbol"#,
        r#"func("hyperv_cleanup") symbol"#,
    );
    assert!(widened.len() > 1);
    assert_eq!(widened, every);
}

/// A chain of one word: `minus` left to right (`#a minus #b minus #c` is
/// `#a minus (#b union #c)`); `union` and `intersect` give one result under
/// either grouping.
#[test]
fn a_chain_of_one_word() {
    let labels =
        r#"quiet @a func(g"vfs_*"); quiet @b func("vfs_read"); quiet @c func("vfs_write"); "#;
    let chain = rows(
        &format!("{labels}#a minus #b minus #c"),
        "#a minus #b minus #c",
    );
    let grouped = rows(
        &format!("{labels}#a minus (#b union #c)"),
        "#a minus (#b union #c)",
    );
    assert!(!chain.is_empty());
    assert_eq!(chain, grouped);
    let a = rows(&format!("{labels}#a"), "#a");
    assert!(chain.len() < a.len());
    for (left, right) in [
        ("#a union #b union #c", "#a union (#b union #c)"),
        (
            "#a intersect #b intersect #a",
            "#a intersect (#b intersect #a)",
        ),
    ] {
        assert_eq!(
            rows(&format!("{labels}{left}"), left),
            rows(&format!("{labels}{right}"), right),
            "`{left}`"
        );
    }
    let union = rows(&format!("{labels}#b union #c"), "#b union #c");
    let b = rows(&format!("{labels}#b"), "#b");
    let c = rows(&format!("{labels}#c"), "#c");
    assert_eq!(union, b.union(&c).copied().collect());
}

/// Two spellings that mean the same (`28-lens-u.md` §3): a filtered
/// operand is the operand's own filter; `where` on the whole is the same on
/// the left side.
#[test]
fn a_filtered_operand_and_where_on_the_whole() {
    let labels = r#"quiet @a "vfs_read" or "vfs_write" or "kfree"; quiet @b "vfs_write"; "#;
    for (left, right) in [
        ("#a minus (all where func)", "#a where not func"),
        ("#a intersect (all where func)", "#a where func"),
        ("(#a minus #b) where func", "(#a where func) minus #b"),
        ("#a union (#b where func)", "#a union #b"),
    ] {
        assert_eq!(
            rows(&format!("{labels}{left}"), left),
            rows(&format!("{labels}{right}"), right),
            "`{left}` and `{right}`"
        );
    }
}
