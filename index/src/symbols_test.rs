use crate::db_diesel::{CompoundNameMixin, EphContext, NodePredicate, ScopeContext, Traversal};
use crate::db_diesel::{FamilyDemands, ReadBound};
use crate::edge::{Edge, RefTest};
use crate::symbols::{package_match, partial_name_match, Symbol, SymbolId};
use diesel::pg::PgConnection;
use diesel::Connection;
use testcontainers::{clients, core::WaitFor, Container, GenericImage};
use tokio::time::{sleep, Duration};

use crate::db_diesel::{Operand, Set, Whole};
use crate::symbols::SymbolInstanceId;

/// Instance ids, as a test writes them.
fn iids(raw: &[i64]) -> Vec<SymbolInstanceId> {
    SymbolInstanceId::all(raw.iter().copied())
}

/// A whole set of instances, in the order written.
/// The probe between neighbours: `driver` walked, `tested` tested.
fn between(
    predicate: &NodePredicate,
    driver: &crate::db_diesel::ProbeNeighbour,
    tested: &[crate::db_diesel::ProbeNeighbour],
    cap: usize,
) -> crate::db_diesel::Drive {
    crate::db_diesel::Drive::between(
        predicate.clone(),
        driver.clone(),
        tested
            .iter()
            .cloned()
            .map(crate::db_diesel::Test::Exists)
            .collect(),
        cap,
    )
}

fn whole(raw: &[i64]) -> Set<SymbolInstanceId, Whole> {
    Set::as_given(iids(raw))
}

/// Instances a read is given, whole, in the order written.
fn op(raw: &[i64]) -> Operand<SymbolInstanceId> {
    Operand::Whole(whole(raw))
}

/// What a derive found, and whether it was cut.
fn derived(derived: Operand<SymbolInstanceId>) -> (Vec<SymbolInstanceId>, bool) {
    (derived.iter().collect(), derived.is_cut())
}

#[test]
fn test_partial_name_matcher() {
    let test_cases = vec![
        // (symbol_name, search_term, should_match)
        ("foo", "foo", true),
        ("bar.foo", "foo", true),
        ("bar.foo", "bar.foo", true),
        ("zar/bar.foo", "bar.foo", true),
        ("foo.bar", "bar.foo", false),
        ("barfoo", "foo", false),
        (
            "(*k8s.io/kubelet/pkg/apis/deviceplugin/v1beta1.devicePluginClient).Allocate",
            "devicePluginClient.Allocate",
            true,
        ),
    ];

    for (symbol_name, search_term, expected_match) in test_cases {
        let id = SymbolId::new(1);
        let sym = Symbol::new(id, symbol_name.to_string());

        let matcher = partial_name_match(search_term);
        let matched_symbol = matcher((&id, &sym));

        assert_eq!(
            matched_symbol.is_some(),
            expected_match,
            "Symbol '{}' with search term '{}' should{} match",
            symbol_name,
            search_term,
            if expected_match { "" } else { " not" }
        );
    }
}

#[test]
fn test_package_matcher_with_multiple_patterns() {
    let symbols = vec![
        Symbol::new(SymbolId::new(1), "foo.bar.Component".to_string()),
        Symbol::new(SymbolId::new(2), "foo.bar.baz.Component".to_string()),
        Symbol::new(SymbolId::new(3), "foo.qux.Utility".to_string()),
        Symbol::new(SymbolId::new(4), "pkg/apis/core/v1.Pod".to_string()),
    ];

    let test_cases: Vec<(&str, Vec<&str>)> = vec![
        (
            "foo.bar",
            vec!["foo.bar.Component", "foo.bar.baz.Component"],
        ),
        ("foo.bar.baz", vec!["foo.bar.baz.Component"]),
        ("foo.qux", vec!["foo.qux.Utility"]),
        ("pkg/apis/core/v1", vec!["pkg/apis/core/v1.Pod"]),
        ("pkg/apis/core", vec!["pkg/apis/core/v1.Pod"]),
    ];

    for (pattern, expected_names) in test_cases {
        let matcher = package_match(pattern);
        let mut matched_names = Vec::new();

        for symbol in &symbols {
            if let Some(matched) = matcher((&symbol.id, symbol)) {
                matched_names.push(matched.name.clone());
            }
        }

        let expected: Vec<String> = expected_names.iter().map(|name| name.to_string()).collect();

        assert_eq!(
            matched_names, expected,
            "Pattern '{}' should match symbols {:?}",
            pattern, expected_names
        );
    }
}

/// An instance is identified by its DFS position, not by its symbol and byte
/// range.
///
/// Two expansions of one macro at ONE extent are a real thing -- a header with
/// no include guard, included twice under different macro definitions, expands
/// one source line into two different functions.  Under the old key
/// (symbol, object_id, offset_range, layer) that pair was UNSTORABLE, so the
/// clang indexer deleted one of them to fit, after its references had already
/// been numbered against it.
///
/// The replacement still has to reject a genuine collision: two rows claiming
/// one position would make "descendant of" ambiguous, which is the whole reason
/// `validate_object_tree` requires dfs_enter to be unique within an object.
#[tokio::test(flavor = "current_thread")]
async fn instance_identity_is_the_dfs_position() -> anyhow::Result<()> {
    use crate::db_diesel::Index;
    use diesel::RunQueryDsl;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let _index = Index::connect_with_test_input(&url, Index::TEST_INPUT_SEARCH).await?;

    let conn = &mut PgConnection::establish(&url)?;
    const COLS: &str = "INSERT INTO index.symbol_instances \
        (id, symbol, object_id, offset_range, instance_type, layer, \
         nesting_level, dfs_enter, dfs_exit) VALUES ";

    // Same symbol, same object, same extent, two positions.  Numbers well past
    // anything the fixture derivation assigns, so this tests the constraint
    // rather than colliding with existing rows.
    let both = diesel::sql_query(format!(
        "{COLS} (9001, 10, 1, int4range(0, 16), 1, 1000001, 1, 90112, 91136), \
                (9002, 10, 1, int4range(0, 16), 1, 1000001, 1, 92160, 93184)"
    ))
    .execute(conn);
    assert!(
        both.is_ok(),
        "two expansions of one macro at one extent must both be storable: {both:?}"
    );

    // A second row at an occupied position is still a violation.
    let collision = diesel::sql_query(format!(
        "{COLS} (9003, 11, 1, int4range(0, 99), 1, 1000001, 1, 90112, 91136)"
    ))
    .execute(conn);
    assert!(
        collision.is_err(),
        "two instances at one DFS position must be rejected"
    );

    // And the exemption is only for rows that were never numbered.  dfs_exit = 0
    // is the marker the 2026-09-20 migration left on every pre-containment row,
    // and the index is partial on it so it could be built at all.
    let unnumbered = diesel::sql_query(format!(
        "{COLS} (9004, 11, 1, int4range(0, 99), 1, 1000001, 0, 0, 0), \
                (9005, 12, 1, int4range(0, 99), 1, 1000001, 0, 0, 0)"
    ))
    .execute(conn);
    assert!(
        unnumbered.is_ok(),
        "never-numbered rows are exempt, or the index could not have been \
         created on existing data: {unnumbered:?}"
    );

    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn test_find_symbol_by_name() -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);

    wait_for_postgres(&url).await?;

    let mut index = Index::connect(&url).await?;

    // Test with empty database first
    let empty_filter = NodePredicate::leaf(CompoundNameMixin::new("nonexistent"));
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let empty_selection = index
        .find_symbol(
            &empty_filter,
            ScopeContext::Absent,
            ScopeContext::Absent,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    assert!(empty_selection.nodes.is_empty());
    assert!(empty_selection.parents.is_empty());
    assert!(empty_selection.children.is_empty());

    // Load test data
    index.load_test_input(Index::TEST_INPUT_A).await?;

    // Test searching for symbols - use "a" which we know exists
    let a_filter = NodePredicate::leaf(CompoundNameMixin::new("a"));
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let selection = index
        .find_symbol(
            &a_filter,
            ScopeContext::Absent,
            ScopeContext::Absent,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    assert!(
        !selection.nodes.is_empty(),
        "Should find symbols with 'a' in the name"
    );

    // Test searching for symbols - use "main" which we know exists
    let main_filter = NodePredicate::leaf(CompoundNameMixin::new("main"));
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let selection = index
        .find_symbol(
            &main_filter,
            ScopeContext::Absent,
            ScopeContext::Absent,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    assert!(
        !selection.nodes.is_empty(),
        "Should find symbols with 'main' in the name"
    );

    // Verify that SymbolInstanceFull is properly populated
    for s in &selection.nodes {
        assert!(!s.symbol.name.is_empty(), "Symbol name should not be empty");
        // The object field should be properly populated
        assert!(
            !s.object.filesystem_path.is_empty(),
            "Object path should not be empty"
        );
    }

    // Test compound name search
    let compound_filter = NodePredicate::leaf(CompoundNameMixin::new("mai.n"));
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let compound_selection = index
        .find_symbol(
            &compound_filter,
            ScopeContext::Absent,
            ScopeContext::Absent,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    assert!(
        compound_selection.nodes.is_empty(),
        "Should find no symbols with compound name search"
    );

    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn test_find_symbol_by_name_token_ordering() -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);

    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_SYMBOL_TOKENS)
        .await?;

    let long_name = format!("kubelet.{}.run", "a".repeat(11));
    let filter1 = NodePredicate::leaf(CompoundNameMixin::new("kubelet.run"));
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let selection = index
        .find_symbol(
            &filter1,
            ScopeContext::Absent,
            ScopeContext::Absent,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    let mut found_names: Vec<String> = selection
        .nodes
        .iter()
        .map(|node| node.symbol.name.clone())
        .collect();
    found_names.sort();

    assert_eq!(
        found_names,
        vec![long_name.clone()],
        "Expected only exact-token ordered match"
    );

    let kubelet_run = "(*k8s.io/kubernetes/pkg/kubelet.Kubelet).Run".to_string();
    let filter2 = NodePredicate::leaf(CompoundNameMixin::new("kubelet"));
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let selection = index
        .find_symbol(
            &filter2,
            ScopeContext::Absent,
            ScopeContext::Absent,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    let mut found_names: Vec<String> = selection
        .nodes
        .iter()
        .map(|node| node.symbol.name.clone())
        .collect();
    found_names.sort();

    assert_eq!(
        found_names,
        vec![kubelet_run, long_name.clone()],
        "Expected only exact-token ordered match"
    );

    let filter3 = NodePredicate::leaf(CompoundNameMixin::new("run.kubelet"));
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let reverse_selection = index
        .find_symbol(
            &filter3,
            ScopeContext::Absent,
            ScopeContext::Absent,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    assert!(
        reverse_selection.nodes.is_empty(),
        "Expected token order mismatch to return no results"
    );

    Ok(())
}

pub(crate) fn start_postgres(docker: &clients::Cli) -> (Container<'_, GenericImage>, String) {
    let image = GenericImage::new("postgres", "15-alpine")
        .with_env_var("POSTGRES_PASSWORD", "postgres")
        .with_env_var("POSTGRES_USER", "postgres")
        .with_env_var("POSTGRES_DB", "askl")
        .with_wait_for(WaitFor::message_on_stdout(
            "database system is ready to accept connections",
        ));
    let node = docker.run(image);
    let port = node.get_host_port_ipv4(5432);
    let url = format!("postgres://postgres:postgres@127.0.0.1:{}/askl", port);
    (node, url)
}

pub(crate) async fn wait_for_postgres(url: &str) -> anyhow::Result<()> {
    let mut delay = Duration::from_millis(50);
    for attempt in 1..=10 {
        match PgConnection::establish(url) {
            Ok(_) => return Ok(()),
            Err(err) => {
                if attempt == 10 {
                    return Err(anyhow::anyhow!(
                        "Postgres not ready after {} attempts: {}",
                        attempt,
                        err
                    ));
                }
            }
        }
        sleep(delay).await;
        delay = std::cmp::min(delay * 2, Duration::from_secs(1));
    }
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn test_probe_instance_ids() -> anyhow::Result<()> {
    use crate::db_diesel::{EphContext, Index, ProbeOutcome, ProbeRole};

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;

    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_A).await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);

    // Fixture: function instances 91..97 + 942(main), file instance 1001
    // and directory instance 1003 both spanning [0,10000) on object 1,
    // directory self-instance 1002 on object 2 — 11 instances total.
    // Calls: main(942) -> {a(91), b(92)}; a -> b (two call sites).

    // Selective predicate, below cap: the probe IS the exact result.
    let name_a = NodePredicate::leaf(CompoundNameMixin::new("a"));
    let outcome = index.probe_instance_ids(&name_a, vec![], 10, &eph).await?;
    assert_eq!(outcome, ProbeOutcome::Resolved(whole(&[91])));

    // Unconstrained predicate: exact cap boundary.  11 rows exist.
    let unconstrained = NodePredicate::and(vec![]);
    let outcome = index
        .probe_instance_ids(&unconstrained, vec![], 11, &eph)
        .await?;
    match &outcome {
        ProbeOutcome::Resolved(ids) => assert_eq!(ids.len(), 11, "all 11 instances"),
        other => panic!("expected Resolved at cap=11, got {:?}", other),
    }
    let outcome = index
        .probe_instance_ids(&unconstrained, vec![], 10, &eph)
        .await?;
    assert_eq!(
        outcome,
        ProbeOutcome::Capped,
        "cap=10 must detect an 11th row"
    );

    // RefsParentsOf: enclosing decls of b(92)'s call sites — a(91) and
    // main(942), plus the file/directory instances whose ranges cover the
    // sites (the same containment rule the engine's parents query uses).
    let outcome = index
        .probe_instance_ids(
            &unconstrained,
            vec![ProbeRole::RefsParentsOf(whole(&[92]), RefTest::EVERY)],
            100,
            &eph,
        )
        .await?;
    // Instance-level: the directory's instance in this file (1003) encloses
    // the sites; its other instance (1002) encloses none and is not a
    // caller, as narrowing agrees (`constrain_by_child`).
    assert_eq!(
        outcome,
        ProbeOutcome::Resolved(whole(&[91, 942, 1001, 1003]))
    );

    // RefsChildrenOf: callees referenced from within main(942).
    let outcome = index
        .probe_instance_ids(
            &unconstrained,
            vec![ProbeRole::RefsChildrenOf(whole(&[942]), RefTest::EVERY)],
            100,
            &eph,
        )
        .await?;
    assert_eq!(outcome, ProbeOutcome::Resolved(whole(&[91, 92])));

    // HasParentsOf: containers of a(91) — file 1001 (level 3 >= 2) and
    // directory 1003 (level 5 >= 2).  Instance-level: the directory's other
    // instance (1002) holds something else and is not one of them, unlike
    // under RefsParentsOf above.
    let outcome = index
        .probe_instance_ids(
            &unconstrained,
            vec![ProbeRole::HasParentsOf(whole(&[91]))],
            100,
            &eph,
        )
        .await?;
    assert_eq!(outcome, ProbeOutcome::Resolved(whole(&[1001, 1003])));

    // HasChildrenOf: rows contained in file 1001 — the eight function
    // instances (directory 1003 is excluded by the level rule).
    let outcome = index
        .probe_instance_ids(
            &unconstrained,
            vec![ProbeRole::HasChildrenOf(whole(&[1001]))],
            100,
            &eph,
        )
        .await?;
    assert_eq!(
        outcome,
        ProbeOutcome::Resolved(whole(&[91, 92, 93, 94, 95, 96, 97, 942]))
    );

    // Predicate ∧ containment role compose.
    let outcome = index
        .probe_instance_ids(
            &name_a,
            vec![ProbeRole::HasChildrenOf(whole(&[1001]))],
            100,
            &eph,
        )
        .await?;
    assert_eq!(outcome, ProbeOutcome::Resolved(whole(&[91])));

    // Repeat probe: identical result through the cache path.
    let again = index
        .probe_instance_ids(
            &name_a,
            vec![ProbeRole::HasChildrenOf(whole(&[1001]))],
            100,
            &eph,
        )
        .await?;
    assert_eq!(again, ProbeOutcome::Resolved(whole(&[91])));

    Ok(())
}

/// "A probe that cannot answer within its budget answers Capped."
///
/// A probe exists to say "small, and here it is" or "too big".  Its roles used
/// to be computed in full before the outer LIMIT could stop anything, so "too
/// big" was the most expensive answer it had: on the kernel
/// `{ "task_struct" }` spent 16.5 s enumerating 980,880 (reference, container)
/// rows to learn that the statement has more than 1000 instances.
#[tokio::test(flavor = "current_thread")]
async fn a_probe_role_past_its_budget_is_capped() -> anyhow::Result<()> {
    use crate::db_diesel::{EphContext, Index, ProbeOutcome, ProbeRole, PROBE_ROLE_ROWS_PER_CAP};

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;

    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_HIDDEN_CHILDREN)
        .await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);

    // `genmod` (instance 10) contains 42 instances; one of them is `wide`.
    let wide = NodePredicate::leaf(CompoundNameMixin::new("wide"));
    let inside_genmod = || vec![ProbeRole::HasChildrenOf(whole(&[10]))];
    let within = 42usize.div_ceil(PROBE_ROLE_ROWS_PER_CAP);

    // The role fits the budget: the answer is exact.
    assert_eq!(
        index
            .probe_instance_ids(&wide, inside_genmod(), within, &eph)
            .await?,
        ProbeOutcome::Resolved(whole(&[40]))
    );
    // It does not: the probe stops there.  One instance matches, and the
    // answer is still Capped -- the probe did not look far enough to know.
    assert_eq!(
        index
            .probe_instance_ids(&wide, inside_genmod(), within - 1, &eph)
            .await?,
        ProbeOutcome::Capped
    );

    // The same for references: `wide` (instance 40) refers to twelve symbols.
    let vis_1 = NodePredicate::leaf(CompoundNameMixin::new("vis_1"));
    let called_by_wide = || vec![ProbeRole::RefsChildrenOf(whole(&[40]), RefTest::EVERY)];
    let within = 12usize.div_ceil(PROBE_ROLE_ROWS_PER_CAP);
    assert_eq!(
        index
            .probe_instance_ids(&vis_1, called_by_wide(), within, &eph)
            .await?,
        ProbeOutcome::Resolved(whole(&[2001]))
    );
    if within > 1 {
        assert_eq!(
            index
                .probe_instance_ids(&vis_1, called_by_wide(), within - 1, &eph)
                .await?,
            ProbeOutcome::Capped
        );
    }

    Ok(())
}

/// What refers is an instance, too.
///
/// `main` has an instance in /a.c (10) and one in /b.c (20); the reference to
/// `print_version` (30) is written inside 10.  The role "what refers to
/// these" handed over the SYMBOLS around the references and the probe
/// returned every instance of each, so the `main` of /b.c came out as a
/// caller of something it never mentions.  Kernel: one of the 359 instances
/// of `struct device` holds a `spinlock_t`, so all 359 counted, and
/// `mod("amdgpu") { { "spinlock_t" } }` had 1,495 candidates where 134 refer.
#[tokio::test(flavor = "current_thread")]
async fn a_reference_role_binds_the_instances_that_refer() -> anyhow::Result<()> {
    use crate::db_diesel::{EphContext, Index, ProbeOutcome, ProbeRole};

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;

    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_ONE_NAME_TWO_PROGRAMS)
        .await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);

    let main = NodePredicate::leaf(CompoundNameMixin::new("main"));
    assert_eq!(
        index
            .probe_instance_ids(
                &main,
                vec![ProbeRole::RefsParentsOf(whole(&[30]), RefTest::EVERY)],
                10,
                &eph
            )
            .await?,
        ProbeOutcome::Resolved(whole(&[10])),
        "the main that calls print_version"
    );
    assert_eq!(
        index
            .probe_instance_ids(
                &main,
                vec![ProbeRole::RefsParentsOf(whole(&[40]), RefTest::EVERY)],
                10,
                &eph
            )
            .await?,
        ProbeOutcome::Resolved(whole(&[20])),
        "the main that calls helper"
    );

    // Everything around the reference refers: the function and its file.
    let anything = NodePredicate::and(vec![]);
    assert_eq!(
        index
            .probe_instance_ids(
                &anything,
                vec![ProbeRole::RefsParentsOf(whole(&[30]), RefTest::EVERY)],
                10,
                &eph
            )
            .await?,
        ProbeOutcome::Resolved(whole(&[10, 1001]))
    );

    // What is referred to stays a symbol: both mains reach their callees.
    assert_eq!(
        index
            .probe_instance_ids(
                &anything,
                vec![ProbeRole::RefsChildrenOf(whole(&[10, 20]), RefTest::EVERY)],
                10,
                &eph
            )
            .await?,
        ProbeOutcome::Resolved(whole(&[30, 40]))
    );

    Ok(())
}

/// What a container holds is instances, not symbols.
///
/// `init_module` is one symbol with an instance in each of twelve files.  A
/// probe for the name inside ONE file has one answer.  The role used to hand
/// over the SYMBOLS found in the container, and the probe then returned every
/// instance of each -- so the file narrowed nothing, the probe answered
/// `Capped`, and on the kernel `file("…/bt-bmc.c") { has func("init_module") }`
/// (9,714 instances, one in that file) said "incomplete" with no result.
#[tokio::test(flavor = "current_thread")]
async fn a_containment_role_binds_the_instances_that_are_contained() -> anyhow::Result<()> {
    use crate::db_diesel::{EphContext, Index, ProbeOutcome, ProbeRole};

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;

    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_ONE_NAME_MANY_FILES)
        .await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);

    // The name alone: twelve instances, more than the cap of five.
    let init_module = NodePredicate::leaf(CompoundNameMixin::new("init_module"));
    assert_eq!(
        index
            .probe_instance_ids(&init_module, vec![], 5, &eph)
            .await?,
        ProbeOutcome::Capped
    );
    // Inside `/drv_3.c` (instance 103): the one written there.
    assert_eq!(
        index
            .probe_instance_ids(
                &init_module,
                vec![ProbeRole::HasChildrenOf(whole(&[103]))],
                5,
                &eph
            )
            .await?,
        ProbeOutcome::Resolved(whole(&[203]))
    );

    // The mirror.  The module `drivers` has an instance in every file; the
    // one that holds `probe_3` (instance 303) is the one in `/drv_3.c`.
    let drivers = NodePredicate::leaf(CompoundNameMixin::new("drivers"));
    assert_eq!(
        index.probe_instance_ids(&drivers, vec![], 5, &eph).await?,
        ProbeOutcome::Capped
    );
    assert_eq!(
        index
            .probe_instance_ids(
                &drivers,
                vec![ProbeRole::HasParentsOf(whole(&[303]))],
                5,
                &eph
            )
            .await?,
        ProbeOutcome::Resolved(whole(&[503]))
    );

    Ok(())
}

/// A symbol with several instances is ONE thing referred to: each reference
/// to it is one role row, not one per instance.  `struct task_struct` has 60
/// instances on the kernel, and its callers-role counted every reference 60
/// times -- 312,180 loop iterations for 5,203 references.
#[tokio::test(flavor = "current_thread")]
async fn a_reference_is_one_role_row_however_many_instances_its_target_has() -> anyhow::Result<()> {
    use crate::db_diesel::{EphContext, Index, ProbeOutcome, ProbeRole, PROBE_ROLE_ROWS_PER_CAP};

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;

    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_A).await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);

    // TEST_INPUT_A: three call sites name b(92) -- one in main, two in a --
    // and each sits in its function, the file and the directory: 9 role rows.
    // Give `b` many more instances; the role must not grow with them.
    {
        use diesel::connection::SimpleConnection;
        let mut connection = <diesel::PgConnection as diesel::Connection>::establish(&url)?;
        connection.batch_execute(
            "INSERT INTO index.symbol_instances \
                 (id, symbol, object_id, offset_range, instance_type, layer) \
             SELECT 50000 + i, (SELECT symbol FROM index.symbol_instances WHERE id = 92), 2, \
                    int4range(100000 + i * 10, 100005 + i * 10), 2, 1000001 \
             FROM generate_series(1, 40) AS i",
        )?;
    }
    let mut all_b: Vec<i64> = vec![92];
    all_b.extend(50001..=50040);

    let unconstrained = NodePredicate::and(vec![]);
    let cap = 9usize.div_ceil(PROBE_ROLE_ROWS_PER_CAP).max(6);
    let outcome = index
        .probe_instance_ids(
            &unconstrained,
            vec![ProbeRole::RefsParentsOf(whole(&all_b), RefTest::EVERY)],
            cap,
            &eph,
        )
        .await?;
    assert_eq!(
        outcome,
        ProbeOutcome::Resolved(whole(&[91, 942, 1001, 1003])),
        "41 instances of the target, {} role rows allowed",
        cap * PROBE_ROLE_ROWS_PER_CAP
    );
    Ok(())
}

/// A reference is one row of the family that holds it, however many instances
/// its target has, and it ends on one of them.
///
/// `user` refers five times: four to `twin` (three instances) and one to
/// `solo`.  Its children family used to hold thirteen rows, one per reference
/// AND per instance of the target, so a cap of five called `user` itself
/// incomplete.  Kernel: `file("…/bt-bmc.c") { }` said "too many results in
/// `file(…)`" for a file of 331 references.
#[tokio::test(flavor = "current_thread")]
async fn a_family_holds_a_reference_once() -> anyhow::Result<()> {
    use crate::db_diesel::{EphContext, FamilyDemands, Index};

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;

    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_MANY_REFS_ONE_TARGET)
        .await?;
    let mut eph = EphContext::rooted(index.load_root_layers().await?);
    eph.set_read_cap(5);
    let user = NodePredicate::leaf(CompoundNameMixin::new("user"));
    let ends = |selection: &crate::db_diesel::Selection| -> Vec<(i64, i64)> {
        let mut ends: Vec<(i64, i64)> = selection
            .children
            .iter()
            .map(|c| (c.symbol.id, c.symbol_instance.id))
            .collect();
        ends.sort_unstable();
        ends
    };

    // No neighbour to choose among: each reference ends on the target's
    // first instance (all three twins are definitions, so the lowest id).
    let alone = index
        .find_symbol(
            &user,
            ScopeContext::Unscoped,
            ScopeContext::Unscoped,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    assert_eq!(
        ends(&alone),
        vec![(2, 20), (2, 20), (2, 20), (2, 20), (3, 30)],
        "five references, five rows"
    );
    assert!(!alone.capped, "five references fit a cap of five");

    // A neighbour that holds two of the twins: the references to `twin` end
    // on one of ITS instances, the lower.
    let scoped = index
        .find_symbol(
            &user,
            ScopeContext::Unscoped,
            ScopeContext::Scope {
                ids: iids(&[21, 22, 30]),
                filter: None,
                whole_side: false,
            },
            FamilyDemands::default(),
            ReadBound::of(&eph, false),
            &eph,
        )
        .await?
        .into_inner();
    assert_eq!(
        ends(&scoped),
        vec![(2, 21), (2, 21), (2, 21), (2, 21), (3, 30)]
    );
    assert!(!scoped.capped);

    // A neighbour that holds no `solo`: its reference is not in the family.
    let twins_only = index
        .find_symbol(
            &user,
            ScopeContext::Unscoped,
            ScopeContext::Scope {
                ids: iids(&[22]),
                filter: None,
                whole_side: false,
            },
            FamilyDemands::default(),
            ReadBound::of(&eph, false),
            &eph,
        )
        .await?
        .into_inner();
    assert_eq!(ends(&twins_only), vec![(2, 22), (2, 22), (2, 22), (2, 22)]);

    Ok(())
}

/// When the lists cannot prove an absence, the engine asks which rows relate.
///
/// The four questions [`Index::which_relate`] answers, each against what the
/// side reads say when nothing cuts them: the parents that refer to a child,
/// the parents that hold one, the children referred to, the children held.
#[tokio::test(flavor = "current_thread")]
async fn asking_which_rows_relate_agrees_with_the_whole_lists() -> anyhow::Result<()> {
    use crate::db_diesel::{AskSide, EphContext, FamilyDemands, Index, SymbolInstanceIdMixin};
    use crate::symbols::SymbolInstanceId;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;

    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_MANY_OCCURRENCES_FEW_PAIRS)
        .await?;
    let mut eph = EphContext::rooted(index.load_root_layers().await?);
    eph.set_read_cap(0);

    // The file and four functions, over every variable (one of them folded,
    // one nothing refers to).
    let parents: Vec<i64> = vec![510, 10, 20, 30, 40];
    let children: Vec<i64> = vec![110, 120, 130, 140, 150];

    // The oracle: the parents' two children families, read whole and within
    // the children.
    let ids = |v: &[i64]| -> Vec<SymbolInstanceId> {
        v.iter().copied().map(SymbolInstanceId::new).collect()
    };
    let whole = index
        .find_symbol(
            &NodePredicate::leaf(SymbolInstanceIdMixin::new(&ids(&parents))),
            ScopeContext::Unscoped,
            ScopeContext::Scope {
                ids: iids(&children),
                filter: None,
                whole_side: true,
            },
            FamilyDemands::default(),
            ReadBound::of(&eph, false),
            &eph,
        )
        .await?
        .into_inner();
    let sorted = |mut v: Vec<i64>| {
        v.sort_unstable();
        v.dedup();
        v
    };
    let referring = sorted(whole.children.iter().map(|c| c.from_instance.id).collect());
    let referred_symbols: std::collections::HashSet<i64> =
        whole.children.iter().map(|c| c.symbol.id).collect();
    let holding = sorted(
        whole
            .has_children
            .iter()
            .map(|h| h.parent_instance.id)
            .collect(),
    );
    let held = sorted(
        whole
            .has_children
            .iter()
            .map(|h| h.child_instance.id)
            .collect(),
    );
    assert_eq!(referring, vec![10, 20, 30, 40, 510], "premise: all refer");
    assert_eq!(holding, vec![510], "premise: only the file holds");

    let ask = |want: AskSide, edge: Edge| {
        let (index, eph, parents, children) = (&index, &eph, &parents, &children);
        async move {
            index
                .which_relate(&op(parents), &op(children), want, edge, eph)
                .await
        }
    };

    // a: the parents that refer to a child.
    let a = ask(AskSide::Parents, Edge::EVERY_REFERENCE).await?;
    assert!(a.whole);
    assert_eq!(a.ids, iids(&referring));
    // b: the parents that hold one.
    let b = ask(AskSide::Parents, Edge::HAS).await?;
    assert!(b.whole);
    assert_eq!(b.ids, iids(&holding));
    // c: the children a parent refers to -- every instance of a symbol referred
    // to, the folded one included: what an optional statement leaves out is
    // decided by the rows it is asked about, not by the ask.
    let c = ask(AskSide::Children, Edge::EVERY_REFERENCE).await?;
    assert!(c.whole);
    assert_eq!(
        c.ids,
        iids(&[110, 120, 140, 150]),
        "nothing refers to spare"
    );
    let expected: Vec<i64> = sorted(
        whole
            .children
            .iter()
            .filter(|c| referred_symbols.contains(&c.symbol.id))
            .map(|c| c.symbol_instance.id)
            .collect(),
    );
    assert_eq!(c.ids, iids(&expected));
    // d: the children a parent holds.
    let d = ask(AskSide::Children, Edge::HAS).await?;
    assert!(d.whole);
    assert_eq!(d.ids, iids(&held));

    // Only the rows asked about count: `quiet` refers to `knob` and `only_q`,
    // and to neither `dial` nor `spare`.
    let narrow = index
        .which_relate(
            &op(&[10, 20]),
            &op(&[120, 130]),
            AskSide::Parents,
            Edge::ALL,
            &eph,
        )
        .await?;
    assert_eq!(
        narrow.ids,
        iids(&[10]),
        "flood refers to dial; quiet does not"
    );
    assert!(narrow.whole);

    Ok(())
}

/// An ask reads the references on one side of its question, and no more than
/// its budget of them.  When neither side fits, it does not know, and says
/// so; what it did find is still true.
#[tokio::test(flavor = "current_thread")]
async fn an_ask_that_runs_out_of_references_does_not_know() -> anyhow::Result<()> {
    use crate::db_diesel::{AskSide, EphContext, Index, ASK_REFERENCES_PER_CAP};

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;

    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_MANY_OCCURRENCES_FEW_PAIRS)
        .await?;
    let mut eph = EphContext::rooted(index.load_root_layers().await?);

    // A cap of one: the ask may read ASK_REFERENCES_PER_CAP references.
    eph.set_read_cap(1);
    assert!(ASK_REFERENCES_PER_CAP < 250, "premise: flood alone is over");

    // `brook` (1,700 references, none to knob) against `knob` (1,951
    // references to it): neither side fits.
    let unknown = index
        .which_relate(
            &op(&[40]),
            &op(&[110]),
            AskSide::Parents,
            Edge::EVERY_REFERENCE,
            &eph,
        )
        .await?;
    assert!(!unknown.whole, "neither side could be read");
    assert!(unknown.ids.is_empty());

    // `quiet` makes two references: read from its side, the answer is whole
    // although the references to `knob` are not.
    let from_parent = index
        .which_relate(
            &op(&[20]),
            &op(&[110]),
            AskSide::Parents,
            Edge::EVERY_REFERENCE,
            &eph,
        )
        .await?;
    assert!(from_parent.whole);
    assert_eq!(from_parent.ids, iids(&[20]));

    // `only_q` has one reference to it: read from its side, whole although
    // `brook` is not.
    let from_child = index
        .which_relate(
            &op(&[40]),
            &op(&[140]),
            AskSide::Parents,
            Edge::EVERY_REFERENCE,
            &eph,
        )
        .await?;
    assert!(from_child.whole);
    assert!(from_child.ids.is_empty(), "brook does not refer to only_q");

    // Containment needs no reading of references and is always whole.
    let held = index
        .which_relate(
            &op(&[510]),
            &op(&[110, 130]),
            AskSide::Children,
            Edge::HAS,
            &eph,
        )
        .await?;
    assert!(held.whole);
    assert_eq!(held.ids, iids(&[110, 130]));

    Ok(())
}

/// What a statement derives from its parents is INSTANCES, and its limit
/// counts them.
///
/// `user` refers to `twin` four times and to `solo` once; `twin` has three
/// instances.  The children of `user` are four instances.  The read joined
/// each reference to every instance of its target, so it saw thirteen rows,
/// and the limit counted rows: under a cap of five the four instances were
/// "too many".  Kernel: `file("…/bt-bmc.c") { }` refers 331 times to symbols
/// with 812 instances between them, read as 2,373 rows against a cap of 1,000.
#[tokio::test(flavor = "current_thread")]
async fn a_derive_read_counts_the_instances_it_finds() -> anyhow::Result<()> {
    use crate::db_diesel::{EphContext, Index};

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;

    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_MANY_REFS_ONE_TARGET)
        .await?;
    let mut eph = EphContext::rooted(index.load_root_layers().await?);
    let any = NodePredicate::and(vec![]);
    let ids = |found: Vec<crate::symbols::SymbolInstanceId>| -> Vec<i64> {
        found.into_iter().map(|i| i.into()).collect()
    };

    // Four instances, a cap of five: all of them, and nothing was cut.
    eph.set_read_cap(5);
    let (found, capped) = index
        .find_child_instance_ids(
            &op(&[10]),
            Edge::EVERY_REFERENCE,
            &Traversal::default().into(),
            &any,
            None,
            &eph,
        )
        .await
        .map(derived)?;
    assert_eq!(ids(found), vec![20, 21, 22, 30]);
    assert!(!capped, "four instances fit a cap of five");

    // A cap of four still holds them.
    eph.set_read_cap(4);
    let (found, capped) = index
        .find_child_instance_ids(
            &op(&[10]),
            Edge::EVERY_REFERENCE,
            &Traversal::default().into(),
            &any,
            None,
            &eph,
        )
        .await
        .map(derived)?;
    assert_eq!(ids(found), vec![20, 21, 22, 30]);
    assert!(!capped, "four instances fit a cap of four");

    // A cap of three does not, and the read says so.
    eph.set_read_cap(3);
    let (_, capped) = index
        .find_child_instance_ids(
            &op(&[10]),
            Edge::EVERY_REFERENCE,
            &Traversal::default().into(),
            &any,
            None,
            &eph,
        )
        .await
        .map(derived)?;
    assert!(capped, "four instances do not fit a cap of three");

    // The statement's own predicate is applied before anything is counted.
    let solo = NodePredicate::leaf(crate::db_diesel::ExactNameMixin::new("solo"));
    let (found, capped) = index
        .find_child_instance_ids(
            &op(&[10]),
            Edge::EVERY_REFERENCE,
            &Traversal::default().into(),
            &solo,
            None,
            &eph,
        )
        .await
        .map(derived)?;
    assert_eq!(ids(found), vec![30]);
    assert!(!capped);

    Ok(())
}

/// `find_edges_between` prunes the target side to two rows per symbol; this
/// is the case that proves two is the floor, not one.
///
/// The fixture's `rec` is defined in both objects (instance 10 in /b.c, 20 in
/// /a.c) and calls itself from inside instance 10.  Instance 10 is therefore
/// BOTH the reference's enclosing declaration and the lowest-id instance of
/// the symbol referred to, so `from_inst.id != to_inst.id` eliminates exactly
/// the row `ORDER BY ..., to_inst.id` would have picked.  The edge must fall
/// through to instance 20 rather than disappear.
#[tokio::test(flavor = "current_thread")]
async fn recursive_edge_survives_when_the_lowest_target_is_the_caller() -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_RECURSIVE_MULTI_INSTANCE)
        .await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);

    let edges = index.find_edges_between(&iids(&[10, 20]), &eph).await?.0;

    assert_eq!(
        edges.len(),
        1,
        "the self-call must produce exactly one edge, got {:?}",
        edges
            .iter()
            .map(|e| (e.from_instance_id, e.to_instance_id))
            .collect::<Vec<_>>()
    );
    assert_eq!(edges[0].from_instance_id, 10, "caller is instance 10");
    assert_eq!(
        edges[0].to_instance_id, 20,
        "instance 10 is excluded as its own target, so the edge resolves to 20"
    );
    Ok(())
}

/// A family the relationship cannot read is not fetched either.
///
/// `constrain_by_*` consults the REFS families only when the relationship
/// carries REFS and the containment families only when it carries HAS, so
/// `mod("x") { has func }` never looks at a REFS family.  On the real index
/// that family was 10.9 s and 70,202 rows for
/// `mod("amdgpu") { has func }`, every row discarded.
///
/// Both directions are asserted so neither half can pass vacuously: the
/// fixture's module both refers to things and contains them.
#[tokio::test(flavor = "current_thread")]
async fn a_family_the_relationship_cannot_read_is_not_fetched() -> anyhow::Result<()> {
    use crate::db_diesel::{FamilyDemand, Index};

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_CONTAINMENT).await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let module = NodePredicate::leaf(CompoundNameMixin::new("testmodule"));

    let demands = |edge: Edge| FamilyDemands {
        parent: FamilyDemand::of(edge),
        children: FamilyDemand::of(edge),
    };

    let both = index
        .find_symbol(
            &module,
            ScopeContext::Unscoped,
            ScopeContext::Unscoped,
            demands(Edge::ALL),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    assert!(
        !both.children.is_empty() && !both.has_children.is_empty(),
        "premise: the module both refers to things and contains them"
    );

    let has_only = index
        .find_symbol(
            &module,
            ScopeContext::Unscoped,
            ScopeContext::Unscoped,
            demands(Edge::HAS),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    assert!(
        has_only.children.is_empty(),
        "a HAS-only relationship cannot read a REFS family; got {} rows",
        has_only.children.len()
    );
    assert!(
        !has_only.has_children.is_empty(),
        "...but the containment family it CAN read must still be fetched"
    );

    let refs_only = index
        .find_symbol(
            &module,
            ScopeContext::Unscoped,
            ScopeContext::Unscoped,
            demands(Edge::EVERY_REFERENCE),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    assert!(
        refs_only.has_children.is_empty(),
        "a REFS-only relationship cannot read a containment family; got {} rows",
        refs_only.has_children.len()
    );
    assert!(
        !refs_only.children.is_empty(),
        "...but the REFS family it CAN read must still be fetched"
    );

    assert_eq!(
        both.nodes.len(),
        has_only.nodes.len(),
        "gating a family must not change which symbols are selected"
    );
    Ok(())
}

/// Deriving a statement and constraining it must compute the SAME relation.
///
/// Once a capped statement can RE-derive as its neighbours settle, the order
/// notifications arrive in stops being cosmetic: if `derive(N)` and the edge
/// evidence `constrain` narrows by disagreed, the fixpoint a query reaches
/// would depend on which neighbour spoke first. That is an intermittent wrong
/// answer, and the cheapest defence is that both go through one query builder
/// rather than two implementations that happen to match.
///
/// They do today — `find_child_instance_ids` and the `children`/`has_children`
/// families both call `build_children_query` and `build_has_children_query`.
/// This pins it, because nothing else would notice a fork.
#[tokio::test(flavor = "current_thread")]
async fn deriving_and_constraining_agree_on_the_same_relation() -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_CONTAINMENT).await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let identity = NodePredicate::and(vec![]);

    // The module: it both refers to things and contains them, so neither half
    // of the relation is vacuous here.
    let module = index
        .find_symbol(
            &NodePredicate::leaf(CompoundNameMixin::new("testmodule")),
            ScopeContext::Unscoped,
            ScopeContext::Unscoped,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    let source_ids: Vec<i64> = module.nodes.iter().map(|n| n.symbol_instance.id).collect();
    assert!(!source_ids.is_empty(), "premise: the module was selected");

    // What CONSTRAIN would narrow by: the child instances named in the families.
    let mut from_families: Vec<i64> = module
        .children
        .iter()
        .map(|c| c.symbol_instance.id)
        .chain(module.has_children.iter().map(|h| h.child_instance.id))
        .collect();
    from_families.sort_unstable();
    from_families.dedup();
    assert!(
        !from_families.is_empty(),
        "premise: the families are non-empty, or this compares two empty sets"
    );

    // What DERIVE would produce from the same sources.
    let (derived_ids, _capped) = index
        .find_child_instance_ids(
            &op(&source_ids),
            Edge::ALL,
            &Traversal::default().into(),
            &identity,
            None,
            &eph,
        )
        .await
        .map(derived)?;
    let mut from_derive: Vec<i64> = derived_ids.into_iter().map(Into::into).collect();
    from_derive.sort_unstable();
    from_derive.dedup();

    assert_eq!(
        from_derive, from_families,
        "derive and constrain must see the same children, or the fixpoint \
         depends on notification order"
    );
    Ok(())
}

/// The safety cap bounds a family read to `read_cap + 1`, always.
///
/// P1: no SQL read returns too much data, at any level. The escalation fixture
/// gives `lock` ten callers; with `read_cap = 3` the derive read of "parents of
/// lock" must come back with at most four rows — the cap plus the one sentinel
/// row that tells the caller it was truncated. Without the cap it returns all
/// ten. On the real index the same missing bound was a 1,100,906-row read.
#[tokio::test(flavor = "current_thread")]
async fn a_family_read_is_bounded_by_the_safety_cap() -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_ESCALATION).await?;
    let mut eph = EphContext::rooted(index.load_root_layers().await?);
    let identity = NodePredicate::and(vec![]);

    // `lock` (symbol 2) is defined at instance 3000 and has ten callers.
    let (uncapped, uncapped_flag) = index
        .find_parent_instance_ids(
            &op(&[3000]),
            Edge::EVERY_REFERENCE,
            &Traversal::default(),
            &identity,
            None,
            &eph,
        )
        .await
        .map(derived)?;
    assert!(
        uncapped.len() >= 10,
        "premise: lock has >= 10 callers uncapped, got {}",
        uncapped.len()
    );
    assert!(
        !uncapped_flag,
        "an unbounded read (read_cap defaults to 1000 here) saw every caller,          so it must not report truncation"
    );

    eph.set_read_cap(3);
    let (capped, capped_flag) = index
        .find_parent_instance_ids(
            &op(&[3000]),
            Edge::EVERY_REFERENCE,
            &Traversal::default(),
            &identity,
            None,
            &eph,
        )
        .await
        .map(derived)?;
    assert!(
        capped.len() <= 4,
        "read_cap = 3 must bound the read to cap + 1 = 4 rows, got {}",
        capped.len()
    );
    assert!(
        capped_flag,
        "the read hit the cap (ten callers, limit four), so it must report          truncation — this is the signal the derive path carries so a filtered          re-read cannot launder the incompleteness"
    );
    Ok(())
}

/// A probe walks from one neighbour and tests the others.
///
/// `mod("modx") { { refs "lock" } }`, the middle statement: one function is
/// inside modx AND calls lock.  Bound in as roles, neither neighbour fits a
/// cap of one: what encloses a reference to `lock` is eleven rows (ten callers
/// and the module around one of them) against a budget of ten, and modx holds
/// ten functions.  Every role had to fit alone, so the probe answered "too
/// many".  Walking from `lock` reads its ten references (the budget counts
/// the POINTS walked, before they fan out into what encloses them), and each
/// declaration reached is tested against modx: one passes.
#[tokio::test(flavor = "current_thread")]
async fn a_probe_walks_from_one_neighbour_and_tests_the_others() -> anyhow::Result<()> {
    use crate::db_diesel::{Index, ProbeNeighbour, ProbeOutcome, ProbeRole};

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_ESCALATION).await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let any = NodePredicate::and(vec![]);

    let lock_refs = ProbeNeighbour::child(whole(&[3000]), Edge::EVERY_REFERENCE);
    let modx_holds = ProbeNeighbour::parent(whole(&[10]), Edge::HAS);

    // Premise: as roles, at a cap of one, each neighbour alone is too many
    // and so are the two together.
    for roles in [
        vec![ProbeRole::RefsParentsOf(whole(&[3000]), RefTest::EVERY)],
        vec![ProbeRole::HasChildrenOf(whole(&[10]))],
        vec![
            ProbeRole::RefsParentsOf(whole(&[3000]), RefTest::EVERY),
            ProbeRole::HasChildrenOf(whole(&[10])),
        ],
    ] {
        assert_eq!(
            index.probe_instance_ids(&any, roles, 1, &eph).await?,
            ProbeOutcome::Capped
        );
    }

    // Walk from lock, test against modx.
    assert_eq!(
        index
            .drive(&between(&any, &lock_refs, &[modx_holds.clone()], 1), &eph)
            .await?,
        ProbeOutcome::Resolved(whole(&[1001]))
    );

    // The walk is what is budgeted.  `lock`, `hot` and `t_1` are referred to
    // 21 times between them, past the budget of ten: "too many", although
    // one row would pass the test, and never a partial set.
    let three_targets = ProbeNeighbour::child(whole(&[3000, 3001, 4101]), Edge::EVERY_REFERENCE);
    assert_eq!(
        index
            .drive(
                &between(&any, &three_targets, &[modx_holds.clone()], 1),
                &eph
            )
            .await?,
        ProbeOutcome::Capped
    );
    // With room for them, the same walk resolves.
    assert_eq!(
        index
            .drive(
                &between(&any, &three_targets, &[modx_holds.clone()], 3),
                &eph
            )
            .await?,
        ProbeOutcome::Resolved(whole(&[1001]))
    );

    // A result past the cap is "too many" as well: modx holds ten functions
    // and nothing narrows them.
    assert_eq!(
        index
            .drive(&between(&any, &modx_holds, &[], 5), &eph)
            .await?,
        ProbeOutcome::Capped
    );
    Ok(())
}

/// Walking from a neighbour and testing against it are one relation.
///
/// Each neighbour has two spellings in a probe: it is enumerated when it
/// drives, and tested row by row when another one drives.  If the two
/// disagreed, the answer would depend on which neighbour happened to be the
/// smaller.  For every pair here, either order gives the rows both
/// enumerations share.
#[tokio::test(flavor = "current_thread")]
async fn walking_from_a_neighbour_and_testing_against_it_agree() -> anyhow::Result<()> {
    use crate::db_diesel::{Index, ProbeNeighbour, ProbeOutcome};

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_ESCALATION).await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let any = NodePredicate::and(vec![]);

    let neighbours = [
        (
            "what refers to lock",
            ProbeNeighbour::child(whole(&[3000]), Edge::EVERY_REFERENCE),
        ),
        (
            "what holds in_1",
            ProbeNeighbour::child(whole(&[1001]), Edge::HAS),
        ),
        (
            "what refers to or holds in_1",
            ProbeNeighbour::child(whole(&[1001]), Edge::ALL),
        ),
        (
            "what modx holds",
            ProbeNeighbour::parent(whole(&[10]), Edge::HAS),
        ),
        (
            "what modx refers to",
            ProbeNeighbour::parent(whole(&[10]), Edge::EVERY_REFERENCE),
        ),
        (
            "what modx holds or refers to",
            ProbeNeighbour::parent(whole(&[10]), Edge::ALL),
        ),
        (
            "what hub and in_1 refer to",
            ProbeNeighbour::parent(whole(&[4001, 1001]), Edge::EVERY_REFERENCE),
        ),
        (
            "what refers to t_1",
            ProbeNeighbour::child(whole(&[4101]), Edge::EVERY_REFERENCE),
        ),
    ];

    let mut alone: Vec<Vec<i64>> = Vec::new();
    for (what, neighbour) in &neighbours {
        match index
            .drive(&between(&any, neighbour, &[], 1000), &eph)
            .await?
        {
            ProbeOutcome::Resolved(ids) => {
                alone.push(ids.iter().map(SymbolInstanceId::get).collect())
            }
            ProbeOutcome::Capped => panic!("premise: {what} fits"),
        }
    }
    assert_eq!(
        alone[0],
        vec![10, 1001, 2001, 2002, 2003, 2004, 2005, 2006, 2007, 2008, 2009]
    );
    assert_eq!(alone[1], vec![10], "modx is the one thing around in_1");
    assert_eq!(alone[3], (1001..=1010).collect::<Vec<i64>>());
    assert_eq!(alone[4], vec![3000], "modx refers to lock through in_1");
    assert_eq!(alone[7], vec![4001, 4002, 5001, 5002, 6001]);

    let mut some_shared = 0;
    for (i, (what_i, a)) in neighbours.iter().enumerate() {
        for (j, (what_j, b)) in neighbours.iter().enumerate() {
            if i == j {
                continue;
            }
            let shared: Vec<i64> = alone[i]
                .iter()
                .copied()
                .filter(|id| alone[j].contains(id))
                .collect();
            some_shared += shared.len();
            assert_eq!(
                index
                    .drive(&between(&any, a, std::slice::from_ref(b), 1000), &eph)
                    .await?,
                ProbeOutcome::Resolved(whole(&shared)),
                "walking from {what_i}, tested against {what_j}"
            );
        }
    }
    assert!(some_shared > 0, "premise: some pair shares a row");
    Ok(())
}

/// A derive within what a probe found reads only that.
///
/// `lock` has ten callers and `modx` holds ten functions; at a read cap of
/// three either derive overflows.  A probe that resolved the statement to
/// `in_1` (instance 1001) already knows every instance it can have, so the
/// derive asks "which of THESE", and one row answers it: nothing is cut.
#[tokio::test(flavor = "current_thread")]
async fn a_derive_within_what_the_probe_found_reads_only_that() -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_ESCALATION).await?;
    let mut eph = EphContext::rooted(index.load_root_layers().await?);
    eph.set_read_cap(3);
    let identity = NodePredicate::and(vec![]);
    let ids = |found: Vec<crate::symbols::SymbolInstanceId>| -> Vec<i64> {
        found.into_iter().map(|i| i.into()).collect()
    };

    // Callers of `lock` (instance 3000), by reference.
    let (found, cut) = index
        .find_parent_instance_ids(
            &op(&[3000]),
            Edge::EVERY_REFERENCE,
            &Traversal::default(),
            &identity,
            Some(&whole(&[1001])),
            &eph,
        )
        .await
        .map(derived)?;
    assert_eq!(ids(found), vec![1001]);
    assert!(!cut, "one caller among the one instance asked about");

    // What `modx` (instance 10) holds, by containment.
    let (found, cut) = index
        .find_child_instance_ids(
            &op(&[10]),
            Edge::HAS,
            &Traversal::default().into(),
            &identity,
            Some(&whole(&[1001, 1002])),
            &eph,
        )
        .await
        .map(derived)?;
    assert_eq!(ids(found), vec![1001, 1002]);
    assert!(!cut);

    // What `in_1` (instance 1001) refers to, among `lock` and a stranger.
    let (found, cut) = index
        .find_child_instance_ids(
            &op(&[1001]),
            Edge::EVERY_REFERENCE,
            &Traversal::default().into(),
            &identity,
            Some(&whole(&[3000, 2001])),
            &eph,
        )
        .await
        .map(derived)?;
    assert_eq!(ids(found), vec![3000], "in_1 calls lock, not out_1");
    assert!(!cut);

    // An instance the neighbour does not relate to is not found.
    let (found, _) = index
        .find_parent_instance_ids(
            &op(&[3000]),
            Edge::EVERY_REFERENCE,
            &Traversal::default(),
            &identity,
            Some(&whole(&[1002])),
            &eph,
        )
        .await
        .map(derived)?;
    assert!(ids(found).is_empty(), "in_2 does not call lock");
    Ok(())
}

/// A containment family with no neighbour statement to consume it is not
/// fetched at all.
///
/// `Absent` says there is no statement on that side, so nothing can read the
/// family: `constrain_by_*` needs a neighbour to constrain against, and the
/// graph's containment now comes from `find_has_edges_between` over the
/// answer's own nodes.  On the real index this was 2.5 s and 178,807 rows for
/// bare `mod("amdgpu")`, all of it discarded.
///
/// The same query under `Unscoped` still returns the rows, so this pins the
/// gate rather than the absence of containment in the fixture.
#[tokio::test(flavor = "current_thread")]
async fn containment_family_is_not_fetched_without_a_neighbour() -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_CONTAINMENT).await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let module = NodePredicate::leaf(CompoundNameMixin::new("testmodule"));

    let unscoped = index
        .find_symbol(
            &module,
            ScopeContext::Unscoped,
            ScopeContext::Unscoped,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    assert!(
        !unscoped.has_children.is_empty(),
        "premise: the module does contain things, so `Unscoped` must fetch them"
    );

    let absent = index
        .find_symbol(
            &module,
            ScopeContext::Absent,
            ScopeContext::Absent,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    assert_eq!(
        absent.nodes.len(),
        unscoped.nodes.len(),
        "gating a family must not change which symbols are selected"
    );
    assert!(
        absent.has_children.is_empty(),
        "no neighbour statement on the children side, so the family has no \
         reader and must not be fetched; got {} rows",
        absent.has_children.len()
    );
    assert!(
        absent.has_parents.is_empty(),
        "likewise on the parents side; got {} rows",
        absent.has_parents.len()
    );
    Ok(())
}

/// The target-side pruning must keep the LOWEST ids, because that is the
/// winner `ORDER BY ..., to_inst.id` picks.
///
/// `rec` has three instances (10, 20, 30) and `caller` — which is not a `rec`
/// — refers to it, so nothing is removed by the self-exclusion and the edge
/// must resolve to instance 10.  Pruning that kept the two HIGHEST instead
/// would answer 20 and still look plausible; with only two instances of the
/// target symbol the order is unobservable, which is why the fixture has
/// three.  This is the second leg of the `rn <= 2` argument (the first,
/// self-exclusion, is `recursive_edge_survives_when_the_lowest_target_is_the_caller`).
#[tokio::test(flavor = "current_thread")]
async fn target_pruning_keeps_the_lowest_instances() -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_RECURSIVE_MULTI_INSTANCE)
        .await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);

    let edges = index
        .find_edges_between(&iids(&[10, 20, 30, 40]), &eph)
        .await?
        .0;

    let from_caller: Vec<i64> = edges
        .iter()
        .filter(|e| e.from_instance_id == 40)
        .map(|e| e.to_instance_id)
        .collect();
    assert_eq!(
        from_caller,
        vec![10],
        "caller is not a `rec`, so nothing is excluded and the edge takes the          lowest instance; got {:?}",
        edges
            .iter()
            .map(|e| (e.from_instance_id, e.to_instance_id))
            .collect::<Vec<_>>()
    );

    // The self-call still resolves past its own instance, now with a third
    // candidate present.
    let from_rec: Vec<i64> = edges
        .iter()
        .filter(|e| e.from_instance_id == 10)
        .map(|e| e.to_instance_id)
        .collect();
    assert_eq!(
        from_rec,
        vec![20],
        "instance 10 is excluded as its own target, so the next lowest wins"
    );
    Ok(())
}

/// The parents family carries one row per *(reference site, enclosing
/// declaration)* — never one per instance of the referenced symbol.
///
/// `test.f` in the modules fixture is defined twice (instance 86 in /bar.c,
/// 96 in /main.c) and referenced twice, so the old query — which joined the
/// referenced symbol's instances to obtain a candidate `to_instance` —
/// returned two rows for every (site, enclosing) pair.  On the real index the
/// same fan-out turned 508 pairs into 2540 rows for `i915_ggtt`, enough to
/// fill the result budget's row limit with duplicates.
#[tokio::test(flavor = "current_thread")]
async fn multi_instance_edges_do_not_fan_out() -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_MODULES).await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);

    let selection = index
        .find_symbol(
            &NodePredicate::leaf(CompoundNameMixin::new("test.f")),
            ScopeContext::Unscoped,
            ScopeContext::Absent,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();

    // Both definitions are selected...
    let mut instances: Vec<i64> = selection
        .nodes
        .iter()
        .map(|n| n.symbol_instance.id)
        .collect();
    instances.sort_unstable();
    assert_eq!(instances, vec![86, 96], "test.f is defined twice");

    // ...but each (reference, enclosing declaration) appears exactly once.
    let mut pairs: Vec<(i64, i64)> = selection
        .parents
        .iter()
        .map(|p| (p.symbol_ref.id, p.from_instance.id))
        .collect();
    let total = pairs.len();
    pairs.sort_unstable();
    pairs.dedup();
    assert_eq!(
        pairs.len(),
        total,
        "a (reference, enclosing declaration) pair must not repeat per target instance"
    );

    // And every row resolves to the same, deliberately chosen instance.
    let targets: std::collections::HashSet<i64> =
        selection.parents.iter().map(|p| p.to_instance.id).collect();
    assert_eq!(
        targets,
        std::collections::HashSet::from([86]),
        "the target instance is chosen once (definition, then lowest id), not per row"
    );

    Ok(())
}

/// The token containment `CompoundNameMixin` emits beside its lquery is a
/// *pre-filter*: it must narrow the candidate set without ever removing a
/// match.  Soundness rests on one implication -- an ordered-subset match on
/// labels `a..b` means both are labels of the path, so
/// `{a,b} subset labels(path)` -- and that in turn rests on the query's
/// tokens appearing literally in `symbol_path`.
///
/// This test is the guard for exactly that.  It compares the engine's answer
/// against the bare lquery run directly, so it fails if
/// `index.symbol_name_to_ltree`'s normalization ever diverges from
/// `normalize_symbol_tokens` -- which is what would silently start dropping
/// matches.  `(*k8s.io/kubernetes/pkg/kubelet.Kubelet).Run` in the fixture is
/// the case that matters: its labels are *not* substrings of its `name`, so a
/// `name`-based pre-filter would fail here.
#[tokio::test(flavor = "current_thread")]
async fn test_compound_name_prefilter_never_drops_a_match() -> anyhow::Result<()> {
    use crate::db_diesel::Index;
    use crate::symbols::build_lquery;
    use diesel::RunQueryDsl;

    #[derive(diesel::QueryableByName)]
    struct NameRow {
        #[diesel(sql_type = diesel::sql_types::Text)]
        name: String,
    }

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_SYMBOL_TOKENS)
        .await?;

    let conn = &mut <PgConnection as Connection>::establish(&url)
        .map_err(|e| anyhow::anyhow!("connect: {e}"))?;

    // Deep paths, shared prefixes, near-misses, and a name whose labels are
    // not substrings of it.  Single tokens included: CompoundNameMixin is
    // constructed with them too, and containment on one label is still sound.
    let patterns = [
        "kubelet.run",
        "kubelet",
        "run",
        "kubernetes.run",
        "kubelet.Kubelet.Run",
        "k8s.kubelet.Run",
        "pkg.run",
        "kubelet.aaaaaaaaaaa.run",
        "kubeleter.run",
        "nosuchtoken.run",
    ];

    for pattern in patterns {
        let filter = NodePredicate::leaf(CompoundNameMixin::new(pattern));
        let eph = EphContext::rooted(index.load_root_layers().await?);
        let mut engine: Vec<String> = index
            .find_symbol(
                &filter,
                ScopeContext::Absent,
                ScopeContext::Absent,
                FamilyDemands::default(),
                ReadBound::of(&eph, true),
                &eph,
            )
            .await?
            .into_inner()
            .nodes
            .iter()
            .map(|n| n.symbol.name.clone())
            .collect();
        engine.sort();
        engine.dedup();

        // Reference: the lquery alone, no pre-filter, joined to instances the
        // way the engine's current-query is.
        let lquery = build_lquery(pattern, false, true)
            .unwrap_or_else(|| panic!("{pattern:?} produced no lquery"));
        let mut reference: Vec<String> = diesel::sql_query(format!(
            "SELECT DISTINCT s.name FROM index.symbols s \
             JOIN index.symbol_instances si ON si.symbol = s.id \
             WHERE s.symbol_path ~ '{lquery}'::lquery"
        ))
        .load::<NameRow>(conn)
        .map_err(|e| anyhow::anyhow!("reference query for {pattern:?}: {e}"))?
        .into_iter()
        .map(|r| r.name)
        .collect();
        reference.sort();
        reference.dedup();

        assert_eq!(
            engine, reference,
            "pre-filtered result set diverged from the bare lquery for {pattern:?}"
        );
    }

    Ok(())
}

/// E1: the per-node out-edge cap bounds each source node's edge list to
/// `edge_cap`, records the truncated node, and is deterministic — assembly
/// capping, so it never touches soundness.  `hub` (4001) references four
/// targets, `spoke` (4002) one.
#[tokio::test(flavor = "current_thread")]
async fn a_per_node_edge_cap_bounds_out_edges_and_records_truncation() -> anyhow::Result<()> {
    use crate::db_diesel::ImplicitEdge;
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_ESCALATION).await?;
    let mut eph = EphContext::rooted(index.load_root_layers().await?);

    let candidates = [4001i64, 4002, 4101, 4102, 4103, 4104];
    let out_edges = |edges: &[ImplicitEdge], from: i64| -> usize {
        edges.iter().filter(|e| e.from_instance_id == from).count()
    };

    // Disabled (the default): hub keeps all four out-edges, spoke its one,
    // nothing truncated.
    let (full, trunc_off) = index.find_edges_between(&iids(&candidates), &eph).await?;
    assert_eq!(out_edges(&full, 4001), 4, "hub has four out-edges uncapped");
    assert_eq!(out_edges(&full, 4002), 1, "spoke has one");
    assert!(trunc_off.is_empty(), "cap disabled => nothing truncated");

    // Cap at two: hub keeps exactly two and is recorded truncated; spoke is
    // under the cap and is not.
    eph.set_edge_cap(2);
    let (capped, mut trunc) = index.find_edges_between(&iids(&candidates), &eph).await?;
    assert_eq!(out_edges(&capped, 4001), 2, "hub bounded to edge_cap = 2");
    assert_eq!(out_edges(&capped, 4002), 1, "spoke kept (under the cap)");
    trunc.sort_unstable();
    assert_eq!(trunc, iids(&[4001]), "only hub hit the cap");

    // Deterministic: the same two edges survive on a second run (ORDER BY
    // ref_id under the window), so pagination is stable.
    let (capped2, _) = index.find_edges_between(&iids(&candidates), &eph).await?;
    let kept = |edges: &[ImplicitEdge], from: i64| -> Vec<i64> {
        let mut v: Vec<i64> = edges
            .iter()
            .filter(|e| e.from_instance_id == from)
            .map(|e| e.ref_id)
            .collect();
        v.sort_unstable();
        v
    };
    assert_eq!(
        kept(&capped, 4001),
        kept(&capped2, 4001),
        "the surviving edge set is deterministic across runs"
    );
    Ok(())
}

/// F2: the per-symbol references listing pages deterministically with a
/// keyset cursor, mirrors the engine's (from_instance, ref) row unit, and
/// includes references made from EXPANSION instances (macro sites are
/// ordinary instances).  `hub` (symbol 5) references t_1..t_4 from one
/// instance; `mac` (symbol 8) references t_1 from a definition AND an
/// expansion instance.
#[tokio::test(flavor = "current_thread")]
async fn symbol_references_page_with_a_cursor_and_cover_expansions() -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_ESCALATION).await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);

    // Page 1 of hub's references: two rows, more remain.
    let (p1, more1) = index.find_symbol_references(5, None, 2, &eph).await?;
    assert_eq!(p1.len(), 2, "limit bounds the page");
    assert!(more1, "hub has four references, so page one reports more");

    // Page 2 via the cursor: the remaining two, disjoint from page 1, done.
    let last = p1.last().unwrap();
    let cursor = Some((last.from_instance_id, last.ref_id));
    let (p2, more2) = index.find_symbol_references(5, cursor, 2, &eph).await?;
    assert_eq!(p2.len(), 2, "second page holds the rest");
    assert!(!more2, "four references, two pages, nothing after");
    let ids1: Vec<i64> = p1.iter().map(|r| r.ref_id).collect();
    let ids2: Vec<i64> = p2.iter().map(|r| r.ref_id).collect();
    assert!(
        ids1.iter().all(|id| !ids2.contains(id)),
        "pages must be disjoint; got {:?} then {:?}",
        ids1,
        ids2
    );
    let mut targets: Vec<i64> = p1.iter().chain(&p2).map(|r| r.to_symbol).collect();
    targets.sort_unstable();
    assert_eq!(
        targets,
        vec![501, 502, 503, 504],
        "all four targets, once each"
    );
    assert!(
        p1[0].path == "/hub.c" && p1[0].to_symbol_name.starts_with("t_"),
        "rows carry the call-site path and the target's name for rendering"
    );

    // Expansion coverage: mac's two references come from two different
    // instances (definition 5001 and expansion 5002) of the same symbol.
    let (mac, mac_more) = index.find_symbol_references(8, None, 10, &eph).await?;
    assert!(!mac_more);
    let mut from: Vec<i64> = mac.iter().map(|r| r.from_instance_id).collect();
    from.sort_unstable();
    assert_eq!(
        from,
        vec![5001, 5002],
        "one reference from the definition, one from the EXPANSION instance"
    );

    // Capped count: exact under the cap, `cap+` above it.
    assert_eq!(
        index.count_symbol_references(5, 10, &eph).await?,
        (4, false),
        "hub's four references, exactly"
    );
    assert_eq!(
        index.count_symbol_references(5, 2, &eph).await?,
        (2, true),
        "capped at two means '2+', not a total"
    );
    Ok(())
}

/// A REFERENCE IS WHAT IT NAMES, THE TOKEN THAT NAMES IT, AND WHERE IT SITS.
///
/// `FAMILY(gen, target)` generates `gen_a` and `gen_b` on one extent, and
/// each calls `target` on the one token the caller typed: two reference rows
/// with the same target, object and range, differing only in `dfs_enter`.
/// The fixture cannot even be loaded unless the unique index admits them.
///
/// Each function has its edge.  From the container that holds both, the token
/// is ONE place in the text: listed once, counted once, one call site of the
/// edge -- and a page boundary does not bring its second reference back.
#[tokio::test(flavor = "current_thread")]
async fn one_token_read_in_two_declarations_is_an_edge_from_each_and_one_occurrence(
) -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_REF_IDENTITY)
        .await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);
    const FAM: i64 = 1;
    const GEN_A: i64 = 2;
    const GEN_B: i64 = 3;
    const TARGET: i64 = 4;
    const OTHER: i64 = 5;

    // Each generated function calls `target`.
    for (from, expect) in [(GEN_A, vec![TARGET]), (GEN_B, vec![TARGET, OTHER])] {
        let (rows, more) = index.find_symbol_references(from, None, 10, &eph).await?;
        assert!(!more);
        let mut to: Vec<i64> = rows.iter().map(|r| r.to_symbol).collect();
        to.sort_unstable();
        assert_eq!(to, expect, "references out of symbol {}", from);
        let (occ, _) = index
            .find_edge_occurrences(from, TARGET, None, 10, &eph)
            .await?;
        assert_eq!(occ.len(), 1, "symbol {} calls target at one place", from);
    }

    // From the container: two places in the text, not three rows.
    let (rows, more) = index.find_symbol_references(FAM, None, 10, &eph).await?;
    assert!(!more);
    let mut to: Vec<i64> = rows.iter().map(|r| r.to_symbol).collect();
    to.sort_unstable();
    assert_eq!(to, vec![TARGET, OTHER], "one row per occurrence");
    assert_eq!(
        index.count_symbol_references(FAM, 10, &eph).await?,
        (2, false),
        "two occurrences, counted once each"
    );
    let (occ, more) = index
        .find_edge_occurrences(FAM, TARGET, None, 10, &eph)
        .await?;
    assert!(!more);
    assert_eq!(occ.len(), 1, "fam names target at one place in the text");

    // Paging one row at a time walks the two occurrences and stops: the
    // second reference on the `target` token must not come back as a third.
    let (p1, more1) = index.find_symbol_references(FAM, None, 1, &eph).await?;
    assert_eq!(p1.len(), 1);
    assert!(more1);
    let cursor = Some((p1[0].from_instance_id, p1[0].ref_id));
    let (p2, more2) = index.find_symbol_references(FAM, cursor, 1, &eph).await?;
    assert_eq!(p2.len(), 1);
    assert!(!more2, "two occurrences, two pages, nothing after");
    assert_ne!(p1[0].to_symbol, p2[0].to_symbol, "the pages are disjoint");

    let (o1, omore) = index
        .find_edge_occurrences(FAM, TARGET, None, 1, &eph)
        .await?;
    assert_eq!(o1.len(), 1);
    assert!(!omore, "one call site: the first page is the last");
    Ok(())
}

/// A relation belongs to its source only, in every read that attributes a
/// reference to a declaration.
///
/// Fixture: directory 500 and file 510 over /ops.h; struct `ops` 10 holding
/// field `slot` 20; `my_read` 30, `plain` 40; macro `DEFINE_X` 60 and `lock`
/// 70.  `slot` HOLDS my_read (a relation row on its declaration) and names
/// `plain` in the ordinary way; `DEFINE_X` DECLARES lock and names `plain`.
#[tokio::test(flavor = "current_thread")]
async fn a_relation_row_is_attributed_to_the_declaration_it_sits_in() -> anyhow::Result<()> {
    use crate::db_diesel::{
        AskSide, EphContext, FamilyDemands, Index, ProbeNeighbour, ProbeOutcome, ProbeRole,
    };

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_RELATION_ROWS)
        .await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let any = NodePredicate::and(vec![]);
    const OPS: i64 = 1;
    const SLOT: i64 = 2;
    const MY_READ: i64 = 3;
    const PLAIN: i64 = 4;
    const LOCK: i64 = 6;

    // The edges among a set of instances.
    let (edges, _) = index
        .find_edges_between(&iids(&[500, 510, 10, 20, 30, 40, 60, 70]), &eph)
        .await?;
    let from = |to: i64| -> Vec<i64> {
        let mut from: Vec<i64> = edges
            .iter()
            .filter(|e| e.to_symbol == to)
            .map(|e| e.from_instance_id)
            .collect();
        from.sort_unstable();
        from.dedup();
        from
    };
    assert_eq!(from(MY_READ), vec![20], "held by the slot alone");
    assert_eq!(from(LOCK), vec![60], "declared by the macro alone");
    assert_eq!(
        from(PLAIN),
        vec![10, 20, 60, 500, 510],
        "a reference belongs to everything around it"
    );

    // The families of a statement, both directions.
    let named = |name: &'static str| NodePredicate::leaf(CompoundNameMixin::new(name));
    let ops = index
        .find_symbol(
            &named("ops"),
            ScopeContext::Unscoped,
            ScopeContext::Unscoped,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    let mut referred: Vec<i64> = ops.children.iter().map(|c| c.symbol.id).collect();
    referred.sort_unstable();
    assert_eq!(referred, vec![PLAIN], "the struct does not hold my_read");
    let my_read = index
        .find_symbol(
            &named("my_read"),
            ScopeContext::Unscoped,
            ScopeContext::Unscoped,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    let mut referring: Vec<i64> = my_read.parents.iter().map(|p| p.from_instance.id).collect();
    referring.sort_unstable();
    assert_eq!(referring, vec![20]);

    // The derive reads.
    let (children, _) = index
        .find_child_instance_ids(
            &op(&[10]),
            Edge::EVERY_REFERENCE,
            &Traversal::default().into(),
            &any,
            None,
            &eph,
        )
        .await
        .map(derived)?;
    let children: Vec<i64> = children.into_iter().map(Into::into).collect();
    assert_eq!(children, vec![40], "what ops refers to");
    let (parents, _) = index
        .find_parent_instance_ids(
            &op(&[30]),
            Edge::EVERY_REFERENCE,
            &Traversal::default(),
            &any,
            None,
            &eph,
        )
        .await
        .map(derived)?;
    let mut parents: Vec<i64> = parents.into_iter().map(Into::into).collect();
    parents.sort_unstable();
    assert_eq!(parents, vec![20], "who refers to my_read");

    // The probe's roles.
    assert_eq!(
        index
            .probe_instance_ids(
                &any,
                vec![ProbeRole::RefsParentsOf(whole(&[30]), RefTest::EVERY)],
                100,
                &eph
            )
            .await?,
        ProbeOutcome::Resolved(whole(&[20]))
    );
    assert_eq!(
        index
            .probe_instance_ids(
                &any,
                vec![ProbeRole::RefsChildrenOf(whole(&[10]), RefTest::EVERY)],
                100,
                &eph
            )
            .await?,
        ProbeOutcome::Resolved(whole(&[40]))
    );

    // The probe that walks from one neighbour and tests another: what refers
    // to my_read (walked) and is held by the file (tested) ...
    let walk_my_read = ProbeNeighbour::child(whole(&[30]), Edge::EVERY_REFERENCE);
    let in_file = ProbeNeighbour::parent(whole(&[510]), Edge::HAS);
    assert_eq!(
        index
            .drive(&between(&any, &walk_my_read, &[in_file.clone()], 100), &eph)
            .await?,
        ProbeOutcome::Resolved(whole(&[20]))
    );
    // ... and with the reference as the TEST: what the file holds (walked)
    // that refers to my_read, and what it holds that ops refers to.
    let refers_to_my_read = ProbeNeighbour::child(whole(&[30]), Edge::EVERY_REFERENCE);
    assert_eq!(
        index
            .drive(&between(&any, &in_file, &[refers_to_my_read], 100), &eph)
            .await?,
        ProbeOutcome::Resolved(whole(&[20]))
    );
    let ops_refers = ProbeNeighbour::parent(whole(&[10]), Edge::EVERY_REFERENCE);
    assert_eq!(
        index
            .drive(&between(&any, &in_file, &[ops_refers], 100), &eph)
            .await?,
        ProbeOutcome::Resolved(whole(&[40]))
    );

    // The ask: of ops and slot, which refers to my_read; of my_read and
    // plain, which ops refers to.
    let asked = index
        .which_relate(
            &op(&[10, 20]),
            &op(&[30]),
            AskSide::Parents,
            Edge::EVERY_REFERENCE,
            &eph,
        )
        .await?;
    assert_eq!((asked.ids, asked.whole), (iids(&[20]), true));
    let asked = index
        .which_relate(
            &op(&[10]),
            &op(&[30, 40]),
            AskSide::Children,
            Edge::EVERY_REFERENCE,
            &eph,
        )
        .await?;
    assert_eq!((asked.ids, asked.whole), (iids(&[40]), true));

    // The listings: everything ops refers to, how many, and the occurrences
    // of one pair.
    let (listed, _) = index.find_symbol_references(OPS, None, 10, &eph).await?;
    assert_eq!(
        listed.iter().map(|r| r.to_symbol).collect::<Vec<_>>(),
        vec![PLAIN]
    );
    assert_eq!(
        index.count_symbol_references(OPS, 10, &eph).await?,
        (1, false)
    );
    let (held_by_ops, _) = index
        .find_edge_occurrences(OPS, MY_READ, None, 10, &eph)
        .await?;
    assert!(held_by_ops.is_empty(), "ops -> my_read has no occurrence");
    let (held_by_slot, _) = index
        .find_edge_occurrences(SLOT, MY_READ, None, 10, &eph)
        .await?;
    assert_eq!(held_by_slot.len(), 1);

    Ok(())
}

/// A RELATION SAYS WHERE IT HAPPENED.  The occurrence of a relation row keeps
/// its own place, the declaration of its source, which says who is related;
/// and carries the witness, one place in the code that made it so, resolved
/// through the id the upload gave the witness's object.
#[tokio::test(flavor = "current_thread")]
async fn a_relation_says_where_it_happened() -> anyhow::Result<()> {
    use crate::db_diesel::{EphContext, Index, Witness};

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_WITNESS).await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);
    const CALLER: i64 = 1;
    const SLOT: i64 = 3;
    const MY_READ: i64 = 4;
    const SHARED_READ: i64 = 5;
    const BARE: i64 = 6;
    const LATE: i64 = 7;
    const GHOST: i64 = 8;
    const DEFINE_X: i64 = 9;
    const LOCK: i64 = 10;
    const OPS_H: i32 = 1;
    const DRV_C: i32 = 2;
    const OTHER_C: i32 = 3;

    // The one occurrence of a pair, with where the row itself sits.
    let one = |from: i64, to: i64| {
        let index = &index;
        let eph = &eph;
        async move {
            let (rows, more) = index
                .find_edge_occurrences(from, to, None, 10, eph)
                .await
                .unwrap();
            assert!(!more);
            assert_eq!(rows.len(), 1, "{from} -> {to}");
            rows.into_iter().next().unwrap()
        }
    };
    let at = |object: i32, path: &str, start_offset: i32, end_offset: i32, sites: i32| Witness {
        object,
        path: path.to_string(),
        start_offset,
        end_offset,
        sites,
    };

    // The slot holds my_read.  The row is on the field's declaration in the
    // header, as before; the witness is the assignment in /drv.c.
    let held = one(SLOT, MY_READ).await;
    assert_eq!((held.from_object, held.path.as_str()), (OPS_H, "/ops.h"));
    assert_eq!(held.start_offset(), 712);
    assert_eq!(held.relation, 2);
    assert_eq!(held.witness(), Some(at(DRV_C, "/drv.c", 1000, 1015, 1)));

    // The first of three places says so.
    assert_eq!(
        one(SLOT, SHARED_READ).await.witness(),
        Some(at(DRV_C, "/drv.c", 1020, 1039, 3))
    );
    // Each pair has its own witness, in its own object, though every row of
    // the slot sits on the same line of the header.
    assert_eq!(
        one(SLOT, LATE).await.witness(),
        Some(at(OTHER_C, "/other.c", 300, 312, 1))
    );
    // What a macro declared, the same.
    let declared = one(DEFINE_X, LOCK).await;
    assert_eq!((declared.from_object, declared.relation), (OPS_H, 1));
    assert_eq!(declared.witness(), Some(at(DRV_C, "/drv.c", 890, 904, 1)));

    // A relation with no place to name has none, and is listed as before.
    let bare = one(SLOT, BARE).await;
    assert_eq!((bare.relation, bare.witness()), (2, None));
    // A reference's own span is where it happened.
    let called = one(CALLER, MY_READ).await;
    assert_eq!((called.from_object, called.roles), (DRV_C, 1));
    assert_eq!(called.witness(), None);
    assert_eq!(
        (
            called.witness_object,
            called.witness_range,
            called.witness_sites
        ),
        (None, None, None)
    );

    // A witness whose object the project does not have (its chunk has not
    // arrived) is not shown, and the occurrence is: nothing is lost with it.
    let ghost = one(SLOT, GHOST).await;
    assert_eq!(ghost.relation, 2);
    assert_eq!(ghost.witness(), None);
    assert_eq!(ghost.witness_sites, Some(1), "it is stored");

    // The witness's object is found by the id the UPLOAD gave it (11, 12,
    // 13), never by `objects.id` (1, 2, 3): no witness names 1, 2 or 3, and
    // every one above resolved.

    Ok(())
}

/// A reference keeps what it says about its target through every read that
/// carries it to an answer: the edges among a set of instances, the family of
/// a statement, and the occurrences of one edge.
///
/// `caller` refers to `hook` three times (it calls it, takes its value, and
/// increments it) and to `plain` with nothing stated; `slot` HOLDS `my_read`,
/// which is a relation and not something a token says.
#[tokio::test(flavor = "current_thread")]
async fn a_reference_keeps_what_it_says() -> anyhow::Result<()> {
    use crate::db_diesel::{EphContext, FamilyDemands, Index};
    use crate::roles::{RefKind, Stated};
    use crate::symbols::SymbolType;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_REFERENCE_ROLES)
        .await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);
    const CALLER: i64 = 1;
    const HOOK: i64 = 2;
    const SLOT: i64 = 3;
    const MY_READ: i64 = 4;
    const PLAIN: i64 = 5;
    let said = |rows: Vec<(i16, i16)>| -> Vec<(i16, i16)> {
        let mut rows = rows;
        rows.sort_unstable();
        rows
    };

    // The edges among the answer's instances.
    let (edges, _) = index
        .find_edges_between(&iids(&[10, 20, 30, 40, 50]), &eph)
        .await?;
    let between = |from: i64, to: i64| -> Vec<(i16, i16)> {
        said(
            edges
                .iter()
                .filter(|e| e.from_instance_id == from && e.to_symbol == to)
                .map(|e| (e.roles, e.relation))
                .collect(),
        )
    };
    assert_eq!(between(10, HOOK), vec![(1, 0), (4, 0), (6, 0)]);
    assert_eq!(between(10, PLAIN), vec![(0, 0)], "nothing stated");
    assert_eq!(between(30, MY_READ), vec![(0, 2)], "the slot holds it");

    // The family of a statement.
    let caller = index
        .find_symbol(
            &NodePredicate::leaf(CompoundNameMixin::new("caller")),
            ScopeContext::Unscoped,
            ScopeContext::Unscoped,
            FamilyDemands::default(),
            ReadBound::of(&eph, true),
            &eph,
        )
        .await?
        .into_inner();
    assert_eq!(
        said(
            caller
                .children
                .iter()
                .filter(|c| c.symbol.id == HOOK)
                .map(|c| (c.symbol_ref.roles, c.symbol_ref.relation))
                .collect()
        ),
        vec![(1, 0), (4, 0), (6, 0)]
    );

    // The occurrences of one edge, each with what it says, and enough to
    // print it: the target's type.
    let (occurrences, more) = index
        .find_edge_occurrences(CALLER, HOOK, None, 10, &eph)
        .await?;
    assert!(!more);
    let kinds: Vec<Vec<RefKind>> = occurrences
        .iter()
        .map(|o| Stated::of(o.roles, o.relation).kinds(SymbolType::from(o.to_symbol_type)))
        .collect();
    assert_eq!(
        kinds,
        vec![
            vec![RefKind::Calls],
            vec![RefKind::Reads],
            vec![RefKind::Writes, RefKind::Reads],
        ],
        "in the order they are written; `hook` is data, so a value taken reads"
    );
    let (held, _) = index
        .find_edge_occurrences(SLOT, MY_READ, None, 10, &eph)
        .await?;
    assert_eq!(held.len(), 1);
    assert_eq!(
        Stated::of(held[0].roles, held[0].relation).kinds(SymbolType::from(held[0].to_symbol_type)),
        vec![RefKind::Holds]
    );

    // The listing of everything one symbol refers to says the same of each
    // row, in the order they are written.
    let (listed, more) = index.find_symbol_references(CALLER, None, 10, &eph).await?;
    assert!(!more);
    let listed: Vec<(i64, Vec<RefKind>)> = listed
        .iter()
        .map(|r| {
            (
                r.to_symbol,
                Stated::of(r.roles, r.relation).kinds(SymbolType::from(r.to_symbol_type)),
            )
        })
        .collect();
    assert_eq!(
        listed,
        vec![
            (HOOK, vec![RefKind::Calls]),
            (HOOK, vec![RefKind::Reads]),
            (HOOK, vec![RefKind::Writes, RefKind::Reads]),
            (PLAIN, vec![]),
        ]
    );
    let (listed, _) = index.find_symbol_references(SLOT, None, 10, &eph).await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(
        Stated::of(listed[0].roles, listed[0].relation)
            .kinds(SymbolType::from(listed[0].to_symbol_type)),
        vec![RefKind::Holds]
    );
    Ok(())
}

/// F2 has-kind: the contained-instances listing pages the same way.  `modx`
/// (symbol 1) contains the ten in_* function instances.
#[tokio::test(flavor = "current_thread")]
async fn symbol_contained_pages_with_a_cursor() -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_ESCALATION).await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);

    let (p1, more1) = index.find_symbol_contained(1, None, 6, &eph).await?;
    assert_eq!(p1.len(), 6);
    assert!(more1, "modx contains ten instances");
    let last = p1.last().unwrap();
    let (p2, more2) = index
        .find_symbol_contained(
            1,
            Some((last.parent_instance_id, last.child_instance_id)),
            6,
            &eph,
        )
        .await?;
    assert_eq!(p2.len(), 4, "the remaining four");
    assert!(!more2);
    let mut children: Vec<i64> = p1.iter().chain(&p2).map(|r| r.child_instance_id).collect();
    children.sort_unstable();
    children.dedup();
    assert_eq!(
        children.len(),
        10,
        "ten distinct contained instances, no repeats"
    );
    assert!(
        p2[0].child_symbol_name.starts_with("in_"),
        "rows carry the contained symbol's name"
    );
    Ok(())
}

/// A self-reference must not lie to pagination.  `selfy`'s first reference is
/// to itself — no other instance exists, so the row carries no target and is
/// excluded from any rendering — but it still occupies a scan position: with
/// `limit = 1` the first page must say more remains, and the cursor must walk
/// through to the real reference.  (Production bug: the target lookup was an
/// inner join, the self-ref row vanished BEFORE the `limit + 1` sentinel was
/// counted, and a page boundary landing on one reported `has_more = false`
/// with a thousand rows remaining.)
#[tokio::test(flavor = "current_thread")]
async fn a_self_reference_keeps_its_scan_position_in_pagination() -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_ESCALATION).await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);

    // Page 1 (limit 1) lands on the self-ref: target-less, but has_more MUST
    // be true — the real reference is still ahead.
    let (p1, more1) = index.find_symbol_references(9, None, 1, &eph).await?;
    assert_eq!(p1.len(), 1);
    assert_eq!(
        p1[0].to_symbol, 9,
        "first scan position is the self-reference"
    );
    assert_eq!(
        p1[0].to_instance_id, None,
        "a self-reference has no other target instance"
    );
    assert!(
        more1,
        "the real reference is behind the self-ref — has_more must say so"
    );

    // The cursor from the RAW row walks past it to the real reference.
    let cursor = Some((p1[0].from_instance_id, p1[0].ref_id));
    let (p2, more2) = index.find_symbol_references(9, cursor, 1, &eph).await?;
    assert_eq!(p2.len(), 1);
    assert_eq!(p2[0].to_symbol, 501, "page two reaches t_1");
    assert!(p2[0].to_instance_id.is_some());
    assert!(!more2);
    Ok(())
}

/// F3: the per-symbol instance listing pages by instance-id keyset and the
/// count is EXACT (a per-symbol count is bounded by that symbol's own size —
/// unlike edge counts, which must stay capped).  `mac` has two instances
/// (definition 5001, expansion 5002).
#[tokio::test(flavor = "current_thread")]
async fn symbol_instances_page_with_a_cursor_and_count_exactly() -> anyhow::Result<()> {
    use crate::db_diesel::Index;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index.load_test_input(Index::TEST_INPUT_ESCALATION).await?;
    let eph = EphContext::rooted(index.load_root_layers().await?);

    // Display order = (object_id, start_offset, id). Both mac instances are in
    // object 5 at offsets 0 (def) and 200 (expansion), so the definition pages
    // first and the cursor walks by that keyset, not the global id.
    let (p1, more1) = index.list_symbol_instances(8, None, 1, &eph).await?;
    assert_eq!(p1.len(), 1);
    assert_eq!(
        p1[0].instance_id, 5001,
        "display order: the definition first"
    );
    assert_eq!(p1[0].start_offset(), 0);
    assert!(more1, "the expansion instance is still ahead");
    assert_eq!(p1[0].path, "/mac.c", "rows carry the path for rendering");
    assert_eq!(
        p1[0].project_id.as_deref(),
        Some("1"),
        "project_id is the project's id (what the file tree is keyed by), not its name"
    );

    let cursor = Some((p1[0].object_id, p1[0].start_offset(), p1[0].instance_id));
    let (p2, more2) = index.list_symbol_instances(8, cursor, 1, &eph).await?;
    assert_eq!(p2.len(), 1);
    assert_eq!(p2[0].instance_id, 5002);
    assert_eq!(p2[0].instance_type, 3, "the expansion instance, typed");
    assert!(!more2);

    assert_eq!(index.count_symbol_instances(8, &eph).await?, 2);
    // A symbol with no instances counts zero, pages empty.
    let (empty, more) = index.list_symbol_instances(999_999, None, 5, &eph).await?;
    assert!(empty.is_empty() && !more);
    assert_eq!(index.count_symbol_instances(999_999, &eph).await?, 0);
    Ok(())
}

/// A PLAN IS MADE FOR THE VALUES IT IS GIVEN: every session a pool opens
/// plans each execution anew.  Left to Postgres, a statement's sixth run on a
/// connection reuses one plan costed for ten-element arrays, and
/// `find_edges_between` over 1,571 instances took 2,090 ms where it takes 239.
#[tokio::test(flavor = "current_thread")]
async fn a_pooled_session_plans_for_the_values_it_is_given() -> anyhow::Result<()> {
    use crate::db_diesel::{eph_pool_manager_config, POOL_PLAN_CACHE_MODE};
    use diesel_async::pooled_connection::{bb8::Pool, AsyncDieselConnectionManager};
    use diesel_async::{AsyncPgConnection, RunQueryDsl};

    #[derive(diesel::QueryableByName)]
    struct Setting {
        #[diesel(sql_type = diesel::sql_types::Text)]
        value: String,
    }

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;

    let manager = AsyncDieselConnectionManager::<AsyncPgConnection>::new_with_config(
        &url,
        eph_pool_manager_config(),
    );
    let pool = Pool::builder().max_size(1).build(manager).await?;
    let mut conn = pool.get().await?;

    let plan: Setting = diesel::sql_query("SELECT current_setting('plan_cache_mode') AS value")
        .get_result(&mut conn)
        .await?;
    assert_eq!(plan.value, POOL_PLAN_CACHE_MODE);

    // The setting it shares a round trip with is still made.
    let idle: Setting =
        diesel::sql_query("SELECT current_setting('idle_in_transaction_session_timeout') AS value")
            .get_result(&mut conn)
            .await?;
    assert_eq!(idle.value, "1min");
    Ok(())
}

/// THE ENGINE READS WITHOUT JIT: every session a pool opens has `jit` off.
/// Postgres compiles a plan whose estimated cost passes the JIT thresholds
/// and never caches the code; a bounded read estimated at its `LIMIT` paid
/// 996 of 1,018 ms for it (kubernetes, `"Run" { func { "Errorf" } }`).
#[tokio::test(flavor = "current_thread")]
async fn a_pooled_session_reads_without_jit() -> anyhow::Result<()> {
    use crate::db_diesel::{eph_pool_manager_config, POOL_JIT};
    use diesel_async::pooled_connection::{bb8::Pool, AsyncDieselConnectionManager};
    use diesel_async::{AsyncPgConnection, RunQueryDsl};

    #[derive(diesel::QueryableByName)]
    struct Setting {
        #[diesel(sql_type = diesel::sql_types::Text)]
        value: String,
    }

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;

    // The server's default, so the assertion below is the pool's doing.
    let mut plain = <AsyncPgConnection as diesel_async::AsyncConnection>::establish(&url).await?;
    let default: Setting = diesel::sql_query("SELECT current_setting('jit') AS value")
        .get_result(&mut plain)
        .await?;
    assert_eq!(default.value, "on");

    let manager = AsyncDieselConnectionManager::<AsyncPgConnection>::new_with_config(
        &url,
        eph_pool_manager_config(),
    );
    let pool = Pool::builder().max_size(1).build(manager).await?;
    let mut conn = pool.get().await?;
    let jit: Setting = diesel::sql_query("SELECT current_setting('jit') AS value")
        .get_result(&mut conn)
        .await?;
    assert_eq!(jit.value, POOL_JIT);
    assert_eq!(jit.value, "off");
    Ok(())
}

/// The SQL rendering of a reference test and its in-memory reading are one
/// test: over every reference row of a fixture, `reference_test::passes`
/// (the reads) and `RefTest::admits` (narrowing) say the same.
#[cfg(test)]
fn assert_the_sql_test_agrees_with_admits(url: &str) -> anyhow::Result<()> {
    use crate::db_diesel::reference_test::passes;
    use crate::roles::{Relation, Roles};
    use diesel::RunQueryDsl;

    #[derive(diesel::QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::SmallInt)]
        roles: i16,
        #[diesel(sql_type = diesel::sql_types::SmallInt)]
        relation: i16,
        #[diesel(sql_type = diesel::sql_types::Bool)]
        passes: bool,
    }

    let stating = |roles| RefTest::stating(roles).unwrap();
    let tests = [
        RefTest::ORDINARY,
        stating(Roles::CALL),
        stating(Roles::WRITE),
        stating(Roles::TAKE),
        stating(Roles::CALL | Roles::TAKE),
        RefTest::relation(Relation::Declares),
        RefTest::relation(Relation::Holds),
        stating(Roles::CALL).or(RefTest::relation(Relation::Holds)),
        RefTest::ORDINARY.or(RefTest::relation(Relation::Declares)),
    ];
    let conn = &mut PgConnection::establish(url)?;
    for test in tests {
        let condition = passes("sr", test).expect("a narrower test is a condition");
        let rows: Vec<Row> = diesel::sql_query(format!(
            "SELECT sr.roles AS roles, sr.relation AS relation, {condition} AS passes \
             FROM index.symbol_refs sr"
        ))
        .load(conn)?;
        assert!(!rows.is_empty(), "premise: the fixture has references");
        for row in rows {
            assert_eq!(
                row.passes,
                test.admits(row.roles, row.relation),
                "{test:?} on (roles {}, relation {}): {condition}",
                row.roles,
                row.relation
            );
        }
    }
    Ok(())
}

/// A READ OF REFERENCES READS THE ROWS ITS TEST ADMITS: the two reference
/// families, the derive reads and the probe's roles, each under a role test,
/// a relation test and the ordinary references.  A read for any reference
/// (`RefTest::EVERY`) is every other test in this file.
///
/// The fixture: `caller` refers to `hook` three times (CALL, TAKE,
/// WRITE|TAKE) and to `plain` saying nothing; `slot` HOLDS `my_read`.
#[tokio::test(flavor = "current_thread")]
async fn a_read_under_a_test_reads_the_references_it_admits() -> anyhow::Result<()> {
    use crate::db_diesel::{
        EphContext, FamilyDemand, Index, ProbeOutcome, ProbeRole, SymbolInstanceIdMixin,
    };
    use crate::roles::{Relation, Roles};
    use crate::symbols::SymbolInstanceId;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_REFERENCE_ROLES)
        .await?;
    assert_the_sql_test_agrees_with_admits(&url)?;
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let any = NodePredicate::and(vec![]);
    // Instances.
    const CALLER: i64 = 10;
    const HOOK: i64 = 20;
    const SLOT: i64 = 30;
    const MY_READ: i64 = 40;
    const PLAIN: i64 = 50;
    const OPS: i64 = 60;

    let calls = RefTest::stating(Roles::CALL).unwrap();
    let writes = RefTest::stating(Roles::WRITE).unwrap();
    let takes = RefTest::stating(Roles::TAKE).unwrap();
    let holds = RefTest::relation(Relation::Holds);
    let declares = RefTest::relation(Relation::Declares);
    let sorted = |mut v: Vec<i64>| {
        v.sort_unstable();
        v
    };

    // The two families of a statement, read for one test.
    let read = |instance: i64, test: RefTest| {
        let (index, eph) = (&index, &eph);
        async move {
            let demand = FamilyDemand {
                refs: Some(test),
                has: false,
                listing: None,
            };
            index
                .find_symbol(
                    &NodePredicate::leaf(SymbolInstanceIdMixin::new(&[SymbolInstanceId::new(
                        instance,
                    )])),
                    ScopeContext::Unscoped,
                    ScopeContext::Unscoped,
                    FamilyDemands {
                        parent: demand,
                        children: demand,
                    },
                    ReadBound::of(eph, true),
                    eph,
                )
                .await
                .map(|checked| checked.into_inner())
        }
    };
    // What `caller` refers to: (target instance, roles) per reference.
    for (test, expected) in [
        (
            RefTest::EVERY,
            vec![(HOOK, 1), (HOOK, 4), (HOOK, 6), (PLAIN, 0)],
        ),
        (
            RefTest::ORDINARY,
            vec![(HOOK, 1), (HOOK, 4), (HOOK, 6), (PLAIN, 0)],
        ),
        (calls, vec![(HOOK, 1)]),
        (writes, vec![(HOOK, 6)]),
        (takes, vec![(HOOK, 4), (HOOK, 6)]),
        (calls.or(writes), vec![(HOOK, 1), (HOOK, 6)]),
        (holds, vec![]),
        (declares, vec![]),
    ] {
        let caller = read(CALLER, test).await?;
        let mut rows: Vec<(i64, i16)> = caller
            .children
            .iter()
            .map(|c| (c.symbol_instance.id, c.symbol_ref.roles))
            .collect();
        rows.sort_unstable();
        assert_eq!(rows, expected, "what caller refers to under {test:?}");
        // The read says what it was read for, and is whole for that.
        assert_eq!(caller.families.children.test(), test);
        assert!(caller
            .families
            .children
            .proves_absence_for(&iids(&[HOOK]), test));
        assert_eq!(
            caller
                .families
                .children
                .proves_absence_for(&iids(&[HOOK]), RefTest::EVERY),
            test == RefTest::EVERY,
            "a read under {test:?} is whole for every reference only if it read them all"
        );
    }
    // The other direction: what refers to `hook`, to `my_read`, to `plain`.
    for (target, test, expected) in [
        (
            HOOK,
            RefTest::EVERY,
            vec![(CALLER, 1), (CALLER, 4), (CALLER, 6)],
        ),
        (HOOK, calls, vec![(CALLER, 1)]),
        (HOOK, takes, vec![(CALLER, 4), (CALLER, 6)]),
        (HOOK, holds, vec![]),
        (MY_READ, RefTest::EVERY, vec![(SLOT, 0)]),
        (MY_READ, holds, vec![(SLOT, 0)]),
        (MY_READ, RefTest::ORDINARY, vec![]),
        (MY_READ, calls, vec![]),
        (PLAIN, RefTest::ORDINARY, vec![(CALLER, 0)]),
        (PLAIN, calls, vec![]),
    ] {
        let selection = read(target, test).await?;
        let mut rows: Vec<(i64, i16)> = selection
            .parents
            .iter()
            .map(|p| (p.from_instance.id, p.symbol_ref.roles))
            .collect();
        rows.sort_unstable();
        assert_eq!(rows, expected, "what refers to {target} under {test:?}");
        assert_eq!(selection.families.parents.test(), test);
    }

    // The derive reads, along an edge.
    let ids = |found: Vec<SymbolInstanceId>| -> Vec<i64> {
        let mut ids: Vec<i64> = found.into_iter().map(Into::into).collect();
        ids.sort_unstable();
        ids
    };
    for (from, edge, expected) in [
        (CALLER, Edge::references(calls), vec![HOOK]),
        (
            CALLER,
            Edge::references(RefTest::ORDINARY),
            vec![HOOK, PLAIN],
        ),
        (CALLER, Edge::references(holds), vec![]),
        (SLOT, Edge::references(holds), vec![MY_READ]),
        (SLOT, Edge::references(RefTest::ORDINARY), vec![]),
        // Containment is asked for or not, whatever the test: ops holds slot.
        (OPS, Edge::references(calls) | Edge::HAS, vec![SLOT]),
    ] {
        let (found, cut) = index
            .find_child_instance_ids(
                &op(&[from]),
                edge,
                &Traversal::default().into(),
                &any,
                None,
                &eph,
            )
            .await
            .map(derived)?;
        assert_eq!(ids(found), expected, "children of {from} along {edge:?}");
        assert!(!cut);
    }
    for (to, edge, expected) in [
        (HOOK, Edge::references(writes), vec![CALLER]),
        (MY_READ, Edge::references(holds), vec![SLOT]),
        (MY_READ, Edge::references(RefTest::ORDINARY), vec![]),
        (PLAIN, Edge::references(calls), vec![]),
        (PLAIN, Edge::references(RefTest::ORDINARY), vec![CALLER]),
    ] {
        let (found, cut) = index
            .find_parent_instance_ids(&op(&[to]), edge, &Traversal::default(), &any, None, &eph)
            .await
            .map(derived)?;
        assert_eq!(ids(found), expected, "parents of {to} along {edge:?}");
        assert!(!cut);
    }

    // The probe's roles.
    for (role, expected) in [
        (
            ProbeRole::RefsChildrenOf(whole(&[CALLER]), calls),
            vec![HOOK],
        ),
        (
            ProbeRole::RefsChildrenOf(whole(&[CALLER]), RefTest::ORDINARY),
            vec![HOOK, PLAIN],
        ),
        (ProbeRole::RefsChildrenOf(whole(&[CALLER]), holds), vec![]),
        (
            ProbeRole::RefsChildrenOf(whole(&[SLOT]), holds),
            vec![MY_READ],
        ),
        (
            ProbeRole::RefsParentsOf(whole(&[MY_READ]), holds),
            vec![SLOT],
        ),
        (
            ProbeRole::RefsParentsOf(whole(&[MY_READ]), RefTest::ORDINARY),
            vec![],
        ),
        (ProbeRole::RefsParentsOf(whole(&[PLAIN]), calls), vec![]),
        (
            ProbeRole::RefsParentsOf(whole(&[HOOK]), calls),
            vec![CALLER],
        ),
    ] {
        assert_eq!(
            index
                .probe_instance_ids(&any, vec![role.clone()], 100, &eph)
                .await?,
            ProbeOutcome::Resolved(whole(&sorted(expected))),
            "{role:?}"
        );
    }
    Ok(())
}

/// The probe that walks from one neighbour and tests another, and the ask,
/// under a test: each reads the references the edge to that neighbour admits.
///
/// The fixture: `slot` (in `ops`, in the file) HOLDS `my_read` and names
/// `plain`; `DEFINE_X` DECLARES `lock` and names `plain`.
#[tokio::test(flavor = "current_thread")]
async fn a_walk_a_test_and_an_ask_read_under_the_edges_test() -> anyhow::Result<()> {
    use crate::db_diesel::{AskSide, EphContext, Index, ProbeNeighbour, ProbeOutcome};
    use crate::roles::Relation;

    let docker = clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;
    let mut index = Index::connect(&url).await?;
    index
        .load_test_input(Index::TEST_INPUT_RELATION_ROWS)
        .await?;
    assert_the_sql_test_agrees_with_admits(&url)?;
    let eph = EphContext::rooted(index.load_root_layers().await?);
    let any = NodePredicate::and(vec![]);
    // Instances.
    const FILE: i64 = 510;
    const OPS: i64 = 10;
    const SLOT: i64 = 20;
    const MY_READ: i64 = 30;
    const PLAIN: i64 = 40;
    const DEFINE_X: i64 = 60;
    const LOCK: i64 = 70;

    let holds = Edge::references(RefTest::relation(Relation::Holds));
    let declares = Edge::references(RefTest::relation(Relation::Declares));
    let ordinary = Edge::references(RefTest::ORDINARY);
    let in_file = ProbeNeighbour::parent(whole(&[FILE]), Edge::HAS);

    // Walking from a child: what refers to it, by the edge's test, among
    // what the file holds.
    for (target, edge, expected) in [
        (MY_READ, holds, vec![SLOT]),
        (MY_READ, ordinary, vec![]),
        (MY_READ, declares, vec![]),
        (PLAIN, ordinary, vec![OPS, SLOT, DEFINE_X]),
        (PLAIN, holds, vec![]),
        (LOCK, declares, vec![DEFINE_X]),
    ] {
        let walked = ProbeNeighbour::child(whole(&[target]), edge);
        assert_eq!(
            index
                .drive(&between(&any, &walked, &[in_file.clone()], 100), &eph)
                .await?,
            ProbeOutcome::Resolved(whole(&expected)),
            "walking from {target} along {edge:?}"
        );
        // Testing against the same neighbour is the same relation.
        assert_eq!(
            index
                .drive(&between(&any, &in_file, &[walked], 100), &eph)
                .await?,
            ProbeOutcome::Resolved(whole(&expected)),
            "testing against {target} along {edge:?}"
        );
    }
    // Walking from a parent: what it refers to, by the edge's test.
    for (source, edge, expected) in [
        (SLOT, holds, vec![MY_READ]),
        (SLOT, ordinary, vec![PLAIN]),
        (OPS, holds, vec![]),
        (DEFINE_X, declares, vec![LOCK]),
        (DEFINE_X, ordinary, vec![PLAIN]),
        (DEFINE_X, holds, vec![]),
    ] {
        let walked = ProbeNeighbour::parent(whole(&[source]), edge);
        assert_eq!(
            index
                .drive(&between(&any, &walked, &[in_file.clone()], 100), &eph)
                .await?,
            ProbeOutcome::Resolved(whole(&expected)),
            "walking from {source} along {edge:?}"
        );
        assert_eq!(
            index
                .drive(&between(&any, &in_file, &[walked], 100), &eph)
                .await?,
            ProbeOutcome::Resolved(whole(&expected)),
            "testing against {source} along {edge:?}"
        );
    }

    // The ask, read from the children's side (fewer children) and from the
    // parents' (fewer parents).
    let sources = [OPS, SLOT, DEFINE_X];
    let targets = [MY_READ, PLAIN, LOCK];
    for (parents, children, want, edge, expected) in [
        (
            &sources[..],
            &targets[..],
            AskSide::Parents,
            holds,
            vec![SLOT],
        ),
        (
            &sources[..],
            &targets[..],
            AskSide::Parents,
            declares,
            vec![DEFINE_X],
        ),
        (
            &sources[..],
            &targets[..],
            AskSide::Parents,
            ordinary,
            vec![OPS, SLOT, DEFINE_X],
        ),
        (
            &sources[..],
            &targets[..],
            AskSide::Children,
            holds,
            vec![MY_READ],
        ),
        (
            &sources[..],
            &targets[..],
            AskSide::Children,
            declares,
            vec![LOCK],
        ),
        (
            &sources[..],
            &targets[..],
            AskSide::Children,
            ordinary,
            vec![PLAIN],
        ),
        (
            &[SLOT][..],
            &targets[..],
            AskSide::Children,
            holds,
            vec![MY_READ],
        ),
        (
            &[SLOT][..],
            &targets[..],
            AskSide::Children,
            ordinary,
            vec![PLAIN],
        ),
        (&[OPS][..], &targets[..], AskSide::Children, holds, vec![]),
        (
            &[OPS][..],
            &targets[..],
            AskSide::Parents,
            ordinary,
            vec![OPS],
        ),
        // Containment is asked for or not, whatever the test: ops holds the
        // slot and does not hold (in the slot's sense) my_read.
        (
            &[OPS][..],
            &[SLOT, MY_READ][..],
            AskSide::Children,
            holds | Edge::HAS,
            vec![SLOT],
        ),
    ] {
        let asked = index
            .which_relate(&op(parents), &op(children), want, edge, &eph)
            .await?;
        assert_eq!(
            (asked.ids, asked.whole),
            (iids(&expected), true),
            "{parents:?} / {children:?}, {want:?}, along {edge:?}"
        );
    }
    Ok(())
}
