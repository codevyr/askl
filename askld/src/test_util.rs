use crate::cfg::EdgeList;
use crate::execution_context::{ExecutionContext, TieBreak, TieOrder};
use crate::statement::ExecutionResult;
use crate::test_support::{postgres_test_image, postgres_url, wait_for_postgres};
use crate::{cfg::ControlFlowGraph, parser::parse};
use anyhow::Result;
use diesel_async::pooled_connection::bb8::Pool as AsyncPool;
use diesel_async::pooled_connection::{AsyncDieselConnectionManager, ManagerConfig};
use diesel_async::{AsyncConnection, AsyncPgConnection};
use futures::FutureExt;
use index::db_diesel::Index;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, Once, OnceLock};
use testcontainers::{clients, Container, GenericImage};
use tokio::{runtime::Runtime, task};

pub const TEST_INPUT_A: &'static str = index::db_diesel::Index::TEST_INPUT_A;
pub const TEST_INPUT_B: &'static str = index::db_diesel::Index::TEST_INPUT_B;
pub const TEST_INPUT_MODULES: &'static str = index::db_diesel::Index::TEST_INPUT_MODULES;
pub const TEST_INPUT_CONTAINMENT: &'static str = index::db_diesel::Index::TEST_INPUT_CONTAINMENT;
pub const TEST_INPUT_ESCALATION: &'static str = index::db_diesel::Index::TEST_INPUT_ESCALATION;
pub const TEST_INPUT_TREE_BROWSER: &'static str = index::db_diesel::Index::TEST_INPUT_TREE_BROWSER;
pub const TEST_INPUT_NESTED_FUNC: &'static str = index::db_diesel::Index::TEST_INPUT_NESTED_FUNC;
pub const TEST_INPUT_TYPE_FILTER: &'static str = index::db_diesel::Index::TEST_INPUT_TYPE_FILTER;
pub const TEST_INPUT_REFERENCE_ROLES: &'static str =
    index::db_diesel::Index::TEST_INPUT_REFERENCE_ROLES;
pub const TEST_INPUT_RELATION_ROWS: &'static str =
    index::db_diesel::Index::TEST_INPUT_RELATION_ROWS;
pub const TEST_INPUT_ROLE_WORDS: &'static str = index::db_diesel::Index::TEST_INPUT_ROLE_WORDS;
pub const TEST_INPUT_STRUCT_FIELDS: &'static str =
    index::db_diesel::Index::TEST_INPUT_STRUCT_FIELDS;
pub const TEST_INPUT_NAME_IN_MANY_STRUCTS: &'static str =
    index::db_diesel::Index::TEST_INPUT_NAME_IN_MANY_STRUCTS;
pub const TEST_INPUT_MANY_OCCURRENCES_FEW_PAIRS: &'static str =
    index::db_diesel::Index::TEST_INPUT_MANY_OCCURRENCES_FEW_PAIRS;
pub const VERB_TEST: &'static str = index::db_diesel::Index::VERB_TEST;
pub const TEST_INPUT_HIDDEN_CHILDREN: &'static str =
    index::db_diesel::Index::TEST_INPUT_HIDDEN_CHILDREN;
pub const TEST_INPUT_ONE_NAME_MANY_FILES: &'static str =
    index::db_diesel::Index::TEST_INPUT_ONE_NAME_MANY_FILES;
pub const TEST_INPUT_SEARCH: &'static str = index::db_diesel::Index::TEST_INPUT_SEARCH;
pub const TEST_INPUT_ONE_NAME_TWO_PROGRAMS: &'static str =
    index::db_diesel::Index::TEST_INPUT_ONE_NAME_TWO_PROGRAMS;
pub const TEST_INPUT_MANY_REFS_ONE_TARGET: &'static str =
    index::db_diesel::Index::TEST_INPUT_MANY_REFS_ONE_TARGET;
pub const TEST_INPUT_ADVERSARIAL_CASES: &'static str =
    index::db_diesel::Index::TEST_INPUT_ADVERSARIAL_CASES;
pub const TEST_INPUT_EXCLUSIONS: &'static str = index::db_diesel::Index::TEST_INPUT_EXCLUSIONS;
pub const TEST_INPUT_SLOT_CHAIN: &str = index::db_diesel::Index::TEST_INPUT_SLOT_CHAIN;
pub const TEST_INPUT_RECURSIVE_MULTI_INSTANCE: &'static str =
    index::db_diesel::Index::TEST_INPUT_RECURSIVE_MULTI_INSTANCE;

pub fn format_edges(edges: EdgeList) -> Vec<String> {
    edges
        .as_vec()
        .into_iter()
        .map(|(f, t, _)| format!("{}-{}", f.instance_id, t.instance_id))
        .collect()
}

// --- Shared fixture infrastructure ---

struct SharedFixture {
    _container: Container<'static, GenericImage>,
    url: String,
}

// Safety: The Cli is leaked to 'static, so Container<'static, GenericImage> holds no
// dangling borrow. After OnceLock initialization, only shared & references are used.
unsafe impl Send for SharedFixture {}
unsafe impl Sync for SharedFixture {}

static DOCKER: OnceLock<&'static clients::Cli> = OnceLock::new();

fn get_docker() -> &'static clients::Cli {
    DOCKER.get_or_init(|| Box::leak(Box::new(clients::Cli::default())))
}

// --- atexit cleanup: remove Docker containers when the test process exits ---

static CONTAINER_IDS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static CLEANUP_REGISTERED: Once = Once::new();

pub(crate) extern "C" fn cleanup_containers() {
    let ids = CONTAINER_IDS.lock().unwrap_or_else(|e| e.into_inner());
    if !ids.is_empty() {
        let _ = std::process::Command::new("docker")
            .arg("rm")
            .arg("-f")
            .args(ids.iter().map(|s| s.as_str()))
            .output();
    }
}

fn register_container(id: String) {
    CLEANUP_REGISTERED.call_once(|| {
        extern "C" {
            fn atexit(f: extern "C" fn()) -> std::os::raw::c_int;
        }
        unsafe {
            atexit(cleanup_containers);
        }
    });
    CONTAINER_IDS.lock().unwrap().push(id);
}

// ---

const ALL_FIXTURES: &[&str] = &[
    TEST_INPUT_A,
    TEST_INPUT_B,
    TEST_INPUT_MODULES,
    TEST_INPUT_CONTAINMENT,
    TEST_INPUT_ESCALATION,
    TEST_INPUT_TREE_BROWSER,
    TEST_INPUT_NESTED_FUNC,
    TEST_INPUT_TYPE_FILTER,
    TEST_INPUT_REFERENCE_ROLES,
    TEST_INPUT_RELATION_ROWS,
    TEST_INPUT_ROLE_WORDS,
    TEST_INPUT_STRUCT_FIELDS,
    TEST_INPUT_NAME_IN_MANY_STRUCTS,
    TEST_INPUT_MANY_OCCURRENCES_FEW_PAIRS,
    VERB_TEST,
    TEST_INPUT_SEARCH,
    TEST_INPUT_ONE_NAME_TWO_PROGRAMS,
    TEST_INPUT_MANY_REFS_ONE_TARGET,
    TEST_INPUT_HIDDEN_CHILDREN,
    TEST_INPUT_ONE_NAME_MANY_FILES,
    TEST_INPUT_ADVERSARIAL_CASES,
    TEST_INPUT_EXCLUSIONS,
    TEST_INPUT_RECURSIVE_MULTI_INSTANCE,
    TEST_INPUT_SLOT_CHAIN,
];

static FIXTURES: LazyLock<HashMap<&'static str, OnceLock<SharedFixture>>> = LazyLock::new(|| {
    ALL_FIXTURES
        .iter()
        .map(|&name| (name, OnceLock::new()))
        .collect()
});

fn create_fixture(fixture: &str) -> SharedFixture {
    // Run in a dedicated thread to avoid "nested runtime" panics when called
    // from within an existing tokio runtime.
    let fixture = fixture.to_owned();
    std::thread::spawn(move || {
        let docker = get_docker();
        let container = docker.run(postgres_test_image());
        register_container(container.id().to_string());
        let port = container.get_host_port_ipv4(5432);
        let url = postgres_url(port);

        let rt = Runtime::new().unwrap();
        rt.block_on(async {
            wait_for_postgres(&url).await.unwrap();
            // Use connect_with_test_input to load DDL + data via sync connection.
            // The pool created here will be discarded; each test creates its own.
            Index::connect_with_test_input(&url, &fixture)
                .await
                .unwrap();
        });

        SharedFixture {
            _container: container,
            url,
        }
    })
    .join()
    .expect("fixture creation thread panicked")
}

/// A private, throwaway database for tests that run DESTRUCTIVE GLOBAL
/// operations — `purge_eph_cache`, `delete_project`, or anything else that
/// would contaminate the shared per-fixture DBs that all other tests race
/// on (see the isolation note on `eph_gc_purges_old_layers`).  The postgres
/// container lives as long as the returned value; each call boots a fresh
/// instance (~seconds), so reserve this for tests that genuinely need it.
pub struct IsolatedFixture(SharedFixture);

impl IsolatedFixture {
    pub fn url(&self) -> &str {
        &self.0.url
    }
}

pub fn create_isolated_fixture(fixture: &str) -> IsolatedFixture {
    IsolatedFixture(create_fixture(fixture))
}

/// Build an `(IndexStore, Index)` pair sharing ONE `SqlResultCache`,
/// mirroring the server wiring — mutation-side clears (finalize/delete
/// project) invalidate the cache the query side reads.  Use for tests that
/// interleave uploads/deletions with queries.
pub async fn store_and_index_with_shared_cache(
    url: &str,
) -> (crate::index_store::IndexStore, Index) {
    use diesel_async::pooled_connection::bb8::Pool;
    use diesel_async::pooled_connection::AsyncDieselConnectionManager;

    let index = Index::connect(url)
        .await
        .expect("index connect")
        .with_sql_cache(index::db_diesel::SqlResultCache::new(
            index::db_diesel::DEFAULT_SQL_CACHE_BYTES,
        ));
    let config = AsyncDieselConnectionManager::<AsyncPgConnection>::new(url);
    let pool = Pool::builder().build(config).await.expect("store pool");
    let store =
        crate::index_store::IndexStore::from_pool_with_cache(pool, index.sql_cache().clone());
    (store, index)
}

fn get_shared_fixture(fixture: &str) -> &'static SharedFixture {
    let lock = FIXTURES
        .get(fixture)
        .unwrap_or_else(|| panic!("Unknown fixture: {}", fixture));
    lock.get_or_init(|| create_fixture(fixture))
}

pub async fn get_shared_index(fixture: &str) -> Index {
    let url = &get_shared_fixture(fixture).url;
    // Cache-ON: the whole suite doubles as the partition-union regression
    // harness.  Plain constructors default the cache OFF (see
    // DEFAULT_SQL_CACHE_BYTES docs), so tests enable it explicitly.
    Index::connect(url)
        .await
        .unwrap()
        .with_sql_cache(index::db_diesel::SqlResultCache::new(
            index::db_diesel::DEFAULT_SQL_CACHE_BYTES,
        ))
}

pub fn get_shared_db_url(fixture: &str) -> &'static str {
    &get_shared_fixture(fixture).url
}

// --- The funnel: every `run_query*` executes here ---

/// The settings a funnel puts on the execution context before it runs.
#[derive(Default, Clone, Copy)]
struct Knobs {
    /// Request result budget (the API layer's symbol cap).
    budget: Option<usize>,
    /// Read (safety) cap; also the probe cap, as the API sets them.
    read_cap: Option<usize>,
    /// Per-node out-edge cap.
    edge_cap: Option<usize>,
    /// Cardinality-probe cap alone.
    probe_cap: Option<usize>,
    /// The order equally ready items are taken in; unset, the suite's
    /// ([`suite_tie_order`]).  Left out of the golden `funnel:` line: a
    /// query whose golden answer differs under another tie order is what
    /// the setting is there to find.
    tie_order: Option<TieOrder>,
    /// The executor of the cores, chosen by the test: `Some(true)` the
    /// compiled core (`ExecutionContext::compile_core`), `Some(false)` the
    /// worklist (a test pinned to the worklist goes with it, unit A7).  A
    /// query run with an executor chosen is not checked against its golden
    /// answer, which records the default (unit A4c).
    compile_core: Option<bool>,
    /// The plan's walk budgets (target, extent) in place of the defaults
    /// (`ExecutionContext::budgets`); a run with them chooses its executor
    /// and is not checked against its golden answer.
    walk_budgets: Option<(u64, u64)>,
    /// K and D, the tests and the levels one read holds (`Budgets::tests`,
    /// `Budgets::depth`), in place of the defaults: small ones read a core
    /// in stages on a tiny fixture.  A run with them chooses its executor
    /// and is not checked against its golden answer.
    tests_and_depth: Option<(usize, usize)>,
}

/// The tie order the suite runs under: `ASKL_TIE_ORDER` (`as-written`,
/// `reverse`, `shuffle:<seed>`), the engine's default when unset.  Read
/// here, in test support, never by the engine.
fn suite_tie_order() -> TieOrder {
    static ORDER: LazyLock<TieOrder> =
        LazyLock::new(|| match std::env::var("ASKL_TIE_ORDER").as_deref() {
            Err(_) | Ok("") => TieOrder::default(),
            Ok(name) => name
                .parse()
                .unwrap_or_else(|e| panic!("ASKL_TIE_ORDER: {e}")),
        });
    *ORDER
}

/// Whether the suite runs with the switch of unit A4 on
/// (`ExecutionContext::compile_core`), as the engine does by default since
/// unit A6.  `ASKL_SUITE_COMPILE_CORE=off` runs the whole suite under the
/// worklist instead (read here, in test support, never by the engine; goes
/// away with the worklist, unit A7).  Under it the golden answers are not
/// compared: they record the compiled core, and what a run under the
/// worklist is for is the tests' own assertions.  With `ASKL_GOLDEN_DIR`
/// set they are, against that directory (unit A5: `ASKL_GOLDEN=record`
/// into a copy of `askld/golden`, then a diff of the two).
pub(crate) fn suite_compile_core() -> bool {
    static ON: LazyLock<bool> =
        LazyLock::new(
            || match std::env::var("ASKL_SUITE_COMPILE_CORE").as_deref() {
                Err(_) | Ok("") | Ok("on") | Ok("1") | Ok("true") => true,
                Ok("off") | Ok("0") | Ok("false") => false,
                Ok(other) => panic!("ASKL_SUITE_COMPILE_CORE: `on` or `off`, not `{other}`"),
            },
        );
    *ON
}

impl Knobs {
    fn apply(&self, ctx: &mut ExecutionContext) {
        if let Some(cap) = self.budget {
            ctx.eph
                .set_result_budget(index::db_diesel::ResultBudget::symbols(cap));
        }
        if let Some(cap) = self.read_cap {
            ctx.probe_cap = cap;
            ctx.eph.set_read_cap(cap);
        }
        if let Some(cap) = self.edge_cap {
            ctx.eph.set_edge_cap(cap);
        }
        if let Some(cap) = self.probe_cap {
            ctx.probe_cap = cap;
        }
        ctx.tie_break = TieBreak::new(self.tie_order.unwrap_or_else(suite_tie_order));
        ctx.compile_core = suite_compile_core();
        if let Some(on) = self.compile_core {
            ctx.compile_core = on;
        }
        if let Some((target, extent)) = self.walk_budgets {
            ctx.budgets.target_walk = target;
            ctx.budgets.extent_walk = extent;
        }
        if let Some((tests, depth)) = self.tests_and_depth {
            ctx.budgets.tests = tests;
            ctx.budgets.depth = depth;
        }
    }

    fn describe(&self, roots: Option<&[index::db_diesel::RootLayer]>) -> String {
        let mut out = match roots {
            None => "roots=all".to_string(),
            Some(roots) => format!("roots={:?}", roots.iter().map(|r| r.id).collect::<Vec<_>>()),
        };
        for (name, value) in [
            ("budget", self.budget),
            ("read_cap", self.read_cap),
            ("edge_cap", self.edge_cap),
            ("probe_cap", self.probe_cap),
        ] {
            if let Some(v) = value {
                out.push_str(&format!(" {name}={v}"));
            }
        }
        out
    }
}

/// What [`execute_in_funnel`] gives back: the outcome, and the context the
/// query ran in, unless it failed before it had one.
type Funnelled = (Result<ExecutionResult>, Option<ExecutionContext>);

/// The one place every `run_query*` funnel runs a query: root resolution
/// (unless `roots` is given), parse and execution, all under `trace`; then
/// the query is checked against its golden answer ([`crate::golden`]).
///
/// Boxed here, where it is made, as [`crate::statement::Statement::execute`]
/// is: each `run_query*` wrapper above would otherwise carry the whole
/// funnel's state in the frame of each of its polls, in a debug build.
fn execute_in_funnel<'a>(
    index: Index,
    roots: Option<Vec<index::db_diesel::RootLayer>>,
    askl_query: &'a str,
    knobs: Knobs,
    trace: index::db_diesel::sql_trace::SqlTrace,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Funnelled> + 'a>> {
    Box::pin(funnel(index, roots, askl_query, knobs, trace))
}

async fn funnel(
    index: Index,
    roots: Option<Vec<index::db_diesel::RootLayer>>,
    askl_query: &str,
    knobs: Knobs,
    trace: index::db_diesel::sql_trace::SqlTrace,
) -> Funnelled {
    let golden_index = index.clone();
    let funnel = knobs.describe(roots.as_deref());
    let (outcome, ctx) = trace
        .scope(async {
            let roots = match roots {
                Some(roots) => roots,
                // Same per-request root resolution as the API entry point.
                None => match index.load_root_layers().await {
                    Ok(roots) => roots,
                    Err(e) => return (Err(e), None),
                },
            };
            let cfg = ControlFlowGraph::from_symbols(index);
            let ast = match parse(askl_query) {
                Ok(ast) => ast,
                Err(e) => return (Err(anyhow::Error::from(e)), None),
            };
            println!("{:#?}", ast);
            let mut ctx = ExecutionContext::new(roots);
            knobs.apply(&mut ctx);
            let res = ast
                .execute(&mut ctx, &cfg)
                .await
                .map_err(anyhow::Error::from);
            (res, Some(ctx))
        })
        .await;
    let error = outcome.as_ref().err().map(|e| e.to_string());
    // Every statement of a query that ran to its answer was sent through
    // its slot's clock (`sql_trace::TraceSlot::time`): a site that records
    // and does not time is found by any test that reaches it.  (A failed
    // query may drop futures in flight, which then say nothing.)
    if outcome.is_ok() {
        let untimed: Vec<String> = trace
            .records()
            .iter()
            .filter(|r| r.took_us.is_none())
            .map(|r| format!("{} {}", r.path.word(), r.sql))
            .collect();
        assert!(
            untimed.is_empty(),
            "{askl_query}: statements without a time: {untimed:#?}"
        );
    }
    // With the suite under the worklist the golden answers are compared only
    // against another directory (`ASKL_GOLDEN_DIR`): the repository's record
    // the compiled core.
    if (!suite_compile_core() && std::env::var_os("ASKL_GOLDEN_DIR").is_none())
        || knobs.compile_core.is_some()
    {
        return (outcome, ctx);
    }
    crate::golden::observe(
        &golden_index,
        crate::golden::Observation {
            funnel,
            query: askl_query,
            outcome: match &outcome {
                Ok(res) => Ok(res),
                Err(_) => Err(error.unwrap_or_default()),
            },
            layers: ctx.as_ref().map_or(&[], |c| &c.layer_activations[..]),
            probes: ctx.as_ref().map_or(&[], |c| c.probes.activations()),
            records: trace.records(),
        },
    )
    .await;
    (outcome, ctx)
}

/// [`execute_in_funnel`] on a shared fixture, on a runtime of its own;
/// panics on error.
fn run_on_fixture(
    askl_input: &str,
    askl_query: &str,
    knobs: Knobs,
) -> (ExecutionResult, ExecutionContext) {
    let mut rt = Runtime::new().unwrap();
    let local = task::LocalSet::new();
    local.block_on(&mut rt, async {
        let index = get_shared_index(askl_input).await;
        let (res, ctx) = execute_in_funnel(
            index,
            None,
            askl_query,
            knobs,
            index::db_diesel::sql_trace::SqlTrace::new(),
        )
        .await;
        (res.unwrap(), ctx.unwrap())
    })
}

pub async fn run_query_async_err(askl_input: &str, askl_query: &str) -> Result<ExecutionResult> {
    let (res, _activations) = run_query_traced_async_err(askl_input, askl_query).await?;
    Ok(res)
}

/// Like [`run_query_async_err`] but also returns the eph-layer activations
/// recorded during execution, so tests can assert cache behaviour (layer
/// freshly populated vs served from cache) directly.
pub async fn run_query_traced_async_err(
    askl_input: &str,
    askl_query: &str,
) -> Result<(ExecutionResult, Vec<crate::command::LayerActivation>)> {
    let index = get_shared_index(askl_input).await;
    run_query_traced_on(index, askl_query).await
}

/// Like [`run_query_traced_async_err`], but against a caller-supplied
/// `Index` — for tests running on an [`IsolatedFixture`] instead of the
/// shared per-fixture databases.
pub async fn run_query_traced_on(
    index: Index,
    askl_query: &str,
) -> Result<(ExecutionResult, Vec<crate::command::LayerActivation>)> {
    let trace = index::db_diesel::sql_trace::SqlTrace::new();
    let (res, ctx) = execute_in_funnel(index, None, askl_query, Knobs::default(), trace).await;
    Ok((res?, ctx.map(|c| c.layer_activations).unwrap_or_default()))
}

/// Like [`run_query_traced_on`], but with an explicit visible root set —
/// the hook for per-root cache-reuse tests: request-level root narrowing
/// (multitenancy, versioning) does not exist yet, so tests construct the
/// narrowed set directly, exactly as a narrowing entry point would.
pub async fn run_query_traced_with_roots(
    index: Index,
    roots: Vec<index::db_diesel::RootLayer>,
    askl_query: &str,
) -> Result<(ExecutionResult, Vec<crate::command::LayerActivation>)> {
    let trace = index::db_diesel::sql_trace::SqlTrace::new();
    let (res, ctx) =
        execute_in_funnel(index, Some(roots), askl_query, Knobs::default(), trace).await;
    Ok((res?, ctx.map(|c| c.layer_activations).unwrap_or_default()))
}

pub async fn run_query_async(askl_input: &str, askl_query: &str) -> ExecutionResult {
    run_query_async_err(askl_input, askl_query).await.unwrap()
}

pub fn run_query_err(askl_input: &str, askl_query: &str) -> Result<ExecutionResult> {
    let mut rt = Runtime::new().unwrap();
    let local = task::LocalSet::new();
    local.block_on(&mut rt, async {
        run_query_async_err(askl_input, askl_query).await
    })
}

/// Sync wrapper around [`run_query_traced_async_err`]; panics on error.
pub fn run_query_traced(
    askl_input: &str,
    askl_query: &str,
) -> (ExecutionResult, Vec<crate::command::LayerActivation>) {
    let (res, ctx) = run_on_fixture(askl_input, askl_query, Knobs::default());
    (res, ctx.layer_activations)
}

pub fn run_query(askl_input: &str, askl_query: &str) -> ExecutionResult {
    let mut rt = Runtime::new().unwrap();
    let local = task::LocalSet::new();
    local.block_on(&mut rt, async {
        run_query_async(askl_input, askl_query).await
    })
}

/// Like [`run_query`], but with a request result budget (the API layer's
/// symbol cap) applied — for tests asserting budget-truncation behaviour.
pub fn run_query_with_budget(askl_input: &str, askl_query: &str, cap: usize) -> ExecutionResult {
    let knobs = Knobs {
        budget: Some(cap),
        ..Knobs::default()
    };
    run_on_fixture(askl_input, askl_query, knobs).0
}

/// Run with the executor of the cores chosen (`compile_core`: the compiled
/// core when true, the worklist when false) and, when given, a read cap;
/// not checked against a golden answer (see `Knobs::compile_core`).
pub fn run_query_with_executor(
    askl_input: &str,
    askl_query: &str,
    compile_core: bool,
    read_cap: Option<usize>,
) -> (ExecutionResult, ExecutionContext) {
    let knobs = Knobs {
        read_cap,
        compile_core: Some(compile_core),
        ..Knobs::default()
    };
    run_on_fixture(askl_input, askl_query, knobs)
}

/// [`run_query_with_executor`] under the walk budgets (target, extent) given
/// in place of the plan's defaults: a small budget cuts a compiled core's
/// walks on a tiny fixture.
pub fn run_query_with_walk_budgets(
    askl_input: &str,
    askl_query: &str,
    compile_core: bool,
    walk_budgets: (u64, u64),
) -> (ExecutionResult, ExecutionContext) {
    let knobs = Knobs {
        compile_core: Some(compile_core),
        walk_budgets: Some(walk_budgets),
        ..Knobs::default()
    };
    run_on_fixture(askl_input, askl_query, knobs)
}

/// [`run_query_with_executor`] with K and D (the tests and the levels one
/// read holds) in place of the plan's defaults when given, under a trace it
/// gives back:
/// at one test and one level a core of two or more statements is read in
/// stages (unit G1a).
pub fn run_query_with_tests_and_depth_traced(
    askl_input: &str,
    askl_query: &str,
    compile_core: bool,
    tests_and_depth: Option<(usize, usize)>,
    read_cap: Option<usize>,
) -> (
    ExecutionResult,
    ExecutionContext,
    index::db_diesel::sql_trace::SqlTrace,
) {
    let knobs = Knobs {
        read_cap,
        compile_core: Some(compile_core),
        tests_and_depth,
        ..Knobs::default()
    };
    let rt = Runtime::new().unwrap();
    let local = task::LocalSet::new();
    local.block_on(&rt, async {
        let index = get_shared_index(askl_input).await;
        let trace = index::db_diesel::sql_trace::SqlTrace::new();
        let (res, ctx) = execute_in_funnel(index, None, askl_query, knobs, trace.clone()).await;
        (res.unwrap(), ctx.unwrap(), trace)
    })
}

/// Run with an explicit read (safety) cap, so a small cap can force the capped
/// state on a tiny fixture without a huge corpus.
pub fn run_query_with_read_cap(
    askl_input: &str,
    askl_query: &str,
    read_cap: usize,
) -> ExecutionResult {
    let knobs = Knobs {
        read_cap: Some(read_cap),
        ..Knobs::default()
    };
    run_on_fixture(askl_input, askl_query, knobs).0
}

/// Run with an explicit per-node out-edge cap (E1 assembly capping).  Read
/// cap stays at the default so discovery is unaffected — the pair under test
/// is (edges bounded) x (nodes and warnings untouched).
pub fn run_query_with_edge_cap(
    askl_input: &str,
    askl_query: &str,
    edge_cap: usize,
) -> ExecutionResult {
    let knobs = Knobs {
        edge_cap: Some(edge_cap),
        ..Knobs::default()
    };
    run_on_fixture(askl_input, askl_query, knobs).0
}

/// Like [`run_query`], but with an explicit cardinality-probe cap,
/// returning the probe activations recorded during execution — the hook
/// for probe-phase tests (which statements probed, resolved vs capped).
pub fn run_query_probe_traced(
    askl_input: &str,
    askl_query: &str,
    probe_cap: usize,
) -> (
    ExecutionResult,
    Vec<crate::execution_context::ProbeActivation>,
) {
    let knobs = Knobs {
        probe_cap: Some(probe_cap),
        ..Knobs::default()
    };
    let (res, ctx) = run_on_fixture(askl_input, askl_query, knobs);
    (res, ctx.probes.into_activations())
}

/// [`run_query_probe_traced`] with the executor of the cores chosen
/// (`compile_core`; see `Knobs::compile_core`): not checked against a golden
/// answer.  A test that reads the worklist's refinement probes pins the
/// worklist with it (and goes with the worklist, unit A7).
pub fn run_query_probe_traced_with_executor(
    askl_input: &str,
    askl_query: &str,
    probe_cap: usize,
    compile_core: bool,
) -> (
    ExecutionResult,
    Vec<crate::execution_context::ProbeActivation>,
) {
    let knobs = Knobs {
        probe_cap: Some(probe_cap),
        compile_core: Some(compile_core),
        ..Knobs::default()
    };
    let (res, ctx) = run_on_fixture(askl_input, askl_query, knobs);
    (res, ctx.probes.into_activations())
}

pub async fn create_index_with_timeout(url: &str, timeout_ms: u64) -> Index {
    let mut config = ManagerConfig::<AsyncPgConnection>::default();
    config.custom_setup = Box::new(move |url| {
        async move {
            let mut conn = AsyncPgConnection::establish(url).await?;
            diesel_async::RunQueryDsl::<AsyncPgConnection>::execute(
                diesel::sql_query(&format!("SET statement_timeout = {}", timeout_ms)),
                &mut conn,
            )
            .await
            .map_err(diesel::ConnectionError::CouldntSetupConfiguration)?;
            Ok(conn)
        }
        .boxed()
    });
    let manager = AsyncDieselConnectionManager::new_with_config(url, config);
    let pool: AsyncPool<AsyncPgConnection> = AsyncPool::builder()
        .build(manager)
        .await
        .expect("Failed to build timeout pool");
    Index::from_pool(pool)
}

// --- The SQL trace ---

/// An `Index` on a shared fixture whose connections carry a
/// [`index::db_diesel::sql_trace::WireTap`]: every statement a connection
/// starts is reported to the SQL trace in scope, beside what the engine
/// recorded itself.  The pool is otherwise the one `Index::connect` builds.
pub async fn get_wiretapped_index(
    fixture: &str,
    sql_cache: std::sync::Arc<index::db_diesel::SqlResultCache>,
) -> Index {
    let mut config = index::db_diesel::eph_pool_manager_config();
    config.custom_setup = Box::new(|url| {
        async move {
            let mut conn = AsyncPgConnection::establish(url).await?;
            index::db_diesel::setup_pool_session(&mut conn).await?;
            conn.set_instrumentation(index::db_diesel::sql_trace::WireTap);
            Ok(conn)
        }
        .boxed()
    });
    let manager = AsyncDieselConnectionManager::new_with_config(get_shared_db_url(fixture), config);
    let pool: AsyncPool<AsyncPgConnection> = AsyncPool::builder()
        .test_on_check_out(false)
        .build(manager)
        .await
        .expect("Failed to build wiretapped pool");
    Index::from_pool_with_cache(pool, sql_cache)
}

/// Run one query as [`run_query_traced_on`] does, root resolution included,
/// under a fresh SQL trace, and hand the trace back.
pub async fn run_query_sql_traced_on(
    index: Index,
    askl_query: &str,
) -> Result<(ExecutionResult, index::db_diesel::sql_trace::SqlTrace)> {
    let trace = index::db_diesel::sql_trace::SqlTrace::new();
    let (res, _ctx) =
        execute_in_funnel(index, None, askl_query, Knobs::default(), trace.clone()).await;
    Ok((res?, trace))
}

/// [`run_query_sql_traced_on`] with an explicit read (safety) cap, so a
/// small cap cuts reads on a tiny fixture.
pub async fn run_query_sql_traced_with_read_cap(
    index: Index,
    askl_query: &str,
    read_cap: usize,
) -> Result<(ExecutionResult, index::db_diesel::sql_trace::SqlTrace)> {
    let trace = index::db_diesel::sql_trace::SqlTrace::new();
    let knobs = Knobs {
        read_cap: Some(read_cap),
        ..Knobs::default()
    };
    let (res, _ctx) = execute_in_funnel(index, None, askl_query, knobs, trace.clone()).await;
    Ok((res?, trace))
}

/// Run under an explicit tie order (whatever `ASKL_TIE_ORDER` says), and
/// hand back which statements the worklist took, in order.
pub fn run_query_with_tie_order(
    askl_input: &str,
    askl_query: &str,
    tie_order: TieOrder,
) -> (ExecutionResult, Vec<usize>) {
    let knobs = Knobs {
        tie_order: Some(tie_order),
        ..Knobs::default()
    };
    let (res, ctx) = run_on_fixture(askl_input, askl_query, knobs);
    (res, ctx.worklist_taken)
}

/// Like [`run_query_with_tie_order`], but a refusal is returned, not a panic.
pub fn run_query_err_with_tie_order(
    askl_input: &str,
    askl_query: &str,
    tie_order: TieOrder,
) -> Result<ExecutionResult> {
    let knobs = Knobs {
        tie_order: Some(tie_order),
        ..Knobs::default()
    };
    let mut rt = Runtime::new().unwrap();
    let local = task::LocalSet::new();
    local.block_on(&mut rt, async {
        let index = get_shared_index(askl_input).await;
        let (res, _ctx) = execute_in_funnel(
            index,
            None,
            askl_query,
            knobs,
            index::db_diesel::sql_trace::SqlTrace::new(),
        )
        .await;
        res
    })
}
