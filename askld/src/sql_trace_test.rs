//! The SQL trace seen from a query: what each of the engine's four ways of
//! issuing SQL leaves in it, and that it is what the connection sent.

use crate::test_util::*;
use index::db_diesel::sql_trace::{
    self, CacheBranch, CacheOutcome, Cut, SqlBind, SqlPath, SqlRecord, SqlTrace,
};
use index::db_diesel::{EphContext, SqlResultCache, DEFAULT_SQL_CACHE_BYTES};
use std::sync::Arc;

fn fresh_cache() -> Arc<SqlResultCache> {
    SqlResultCache::new(DEFAULT_SQL_CACHE_BYTES)
}

/// One query under a fresh trace, on connections that report what they send.
async fn traced(fixture: &str, cache: &Arc<SqlResultCache>, query: &str) -> SqlTrace {
    let index = get_wiretapped_index(fixture, cache.clone()).await;
    let (_res, trace) = run_query_sql_traced_on(index, query).await.unwrap();
    trace
}

fn sorted(mut lines: Vec<String>) -> Vec<String> {
    lines.sort();
    lines
}

/// The statements the trace says went to Postgres, as the connection words
/// them.
fn sent(records: &[SqlRecord]) -> Vec<String> {
    records
        .iter()
        .filter(|r| r.was_sent())
        .map(|r| r.rendered.clone())
        .collect()
}

fn on_path(records: &[SqlRecord], path: SqlPath) -> Vec<&SqlRecord> {
    records.iter().filter(|r| r.path == path).collect()
}

fn outcomes(records: &[SqlRecord]) -> Vec<CacheOutcome> {
    records
        .iter()
        .filter_map(|r| r.cache.map(|c| c.outcome))
        .collect()
}

fn branches(records: &[SqlRecord]) -> Vec<CacheBranch> {
    let mut seen: Vec<CacheBranch> = records
        .iter()
        .filter_map(|r| r.cache.map(|c| c.branch))
        .collect();
    seen.sort();
    seen.dedup();
    seen
}

fn bind(sql_type: &str, value: &str) -> SqlBind {
    SqlBind {
        sql_type: sql_type.to_string(),
        value: value.to_string(),
    }
}

#[tokio::test]
async fn a_miss_and_then_a_hit_leave_the_same_statements() {
    const QUERY: &str = r#""a" { }"#;
    let cache = fresh_cache();

    let cold = traced(TEST_INPUT_A, &cache, QUERY).await;
    let warm = traced(TEST_INPUT_A, &cache, QUERY).await;
    let (cold_records, warm_records) = (cold.records(), warm.records());

    assert!(
        cold_records.len() >= 3,
        "a query issues statements, got {cold_records:#?}"
    );
    assert!(cold_records.iter().all(|r| r.path == SqlPath::CachedRead));
    assert!(outcomes(&cold_records).contains(&CacheOutcome::Miss));

    // The same statements, in the same order, whether or not Postgres was
    // asked: only the outcome differs.
    let said = |records: &[SqlRecord]| -> Vec<(String, Vec<SqlBind>, CacheBranch)> {
        records
            .iter()
            .map(|r| (r.sql.clone(), r.binds.clone(), r.cache.unwrap().branch))
            .collect()
    };
    assert_eq!(said(&cold_records), said(&warm_records));
    assert!(
        outcomes(&warm_records)
            .iter()
            .all(|o| *o == CacheOutcome::Hit),
        "the second run is served from the cache: {:?}",
        outcomes(&warm_records)
    );

    // And the connection agrees: every miss was sent, no hit was.
    assert_eq!(sorted(cold.wire()), sorted(sent(&cold_records)));
    assert!(!cold.wire().is_empty());
    assert_eq!(warm.wire(), Vec::<String>::new());
    assert_eq!(sent(&warm_records), Vec::<String>::new());
}

#[tokio::test]
async fn the_cache_branch_taken_is_reported() {
    // No ephemeral chain: a read that has no ephemeral visibility to
    // partition is plain, and a partitioned read issues its persistent half
    // only.
    let plain = traced(TEST_INPUT_A, &fresh_cache(), r#""a""#)
        .await
        .records();
    assert_eq!(
        branches(&plain),
        vec![CacheBranch::Plain, CacheBranch::Persistent]
    );
    assert_eq!(
        plain[0].cache.unwrap().branch,
        CacheBranch::Plain,
        "the first statement resolves the root layers: {}",
        plain[0].sql
    );

    // Under a chain (the layers `search` made) a partitioned read issues
    // both halves.
    let chained = traced(TEST_INPUT_SEARCH, &fresh_cache(), r#"search("foo") { }"#)
        .await
        .records();
    assert!(
        branches(&chained).contains(&CacheBranch::Ephemeral),
        "{:?}",
        branches(&chained)
    );

    // An optional statement (the unfolding of a child statement) is a test on
    // the rows its read joins, so its read is partitioned too: with no chain,
    // its persistent half only.  (Its references read, whose outer-parent bound
    // consults the chain, reads with combined visibility through the plain
    // load.)
    let listing = traced(TEST_INPUT_A, &fresh_cache(), r#""a" { }"#)
        .await
        .records();
    assert_eq!(
        branches(&listing),
        vec![CacheBranch::Plain, CacheBranch::Persistent]
    );
}

/// The reads an optional statement walks under: those whose SQL holds a
/// traversal's test on a neighbour's `folded` (the optional statement, `NOT …
/// .folded`, and its complement), on the three channels a partitioned read
/// renders.
fn listing_reads(records: &[SqlRecord]) -> Vec<&SqlRecord> {
    const CHANNELS: [&str; 3] = [
        "contained_symbols.folded",
        "container_symbols.folded",
        "parent_symbols.folded",
    ];
    records
        .iter()
        .filter(|r| CHANNELS.iter().any(|c| r.sql.contains(c)))
        .collect()
}

#[tokio::test]
async fn an_optional_statements_read_under_a_chain_shares_its_persistent_half_with_another_chain() {
    // A derive under an optional statement: `{ func }` read as what the module contains,
    // and a bare `{ }` read as the containers of, and the references to, `bar`.
    // Two chains that differ (one ephemeral instance of the root directory in
    // its own object, two extents), and that no statement selects, so every
    // bind but the layers is the same under both: each optional statement's read
    // is loaded in two halves, and the persistent half, which holds no chain,
    // is the same read under both.
    let under = |start: u32, end: u32, query: &str| {
        format!(
            "layer {{ ephemeral_instance(symbol_id=50, object_id=2, \
             start={start}, end={end}, instance_type=4) }}; {query}"
        )
    };
    for query in [r#"mod("testmodule") { func }"#, r#"{ "bar" }"#] {
        let cache = fresh_cache();
        let first = traced(TEST_INPUT_CONTAINMENT, &cache, &under(10, 20, query))
            .await
            .records();
        let second = traced(TEST_INPUT_CONTAINMENT, &cache, &under(30, 40, query))
            .await
            .records();

        let reads = listing_reads(&first);
        assert!(
            !reads.is_empty(),
            "{query}: an optional statement's read is issued"
        );
        assert_eq!(
            branches(&reads.iter().map(|r| (*r).clone()).collect::<Vec<_>>()),
            vec![CacheBranch::Persistent, CacheBranch::Ephemeral],
            "{query}: an optional statement's read under a chain is loaded partitioned: {:#?}",
            reads.iter().map(|r| &r.sql).collect::<Vec<_>>()
        );

        let persistent: Vec<&SqlRecord> = listing_reads(&second)
            .into_iter()
            .filter(|r| r.cache.unwrap().branch == CacheBranch::Persistent)
            .collect();
        assert!(!persistent.is_empty(), "{query}: a persistent half is read");
        for read in persistent {
            assert_eq!(
                read.cache.unwrap().outcome,
                CacheOutcome::Hit,
                "{query}: the persistent half under another chain is the \
                 first chain's: {}",
                read.sql
            );
        }
    }
}

#[tokio::test]
async fn a_query_that_populates_a_layer_traces_the_transaction() {
    // `limit` is part of the layer hash and this value is used nowhere else
    // in the suite, so the first run populates.
    const QUERY: &str = r#"search("foo", whole_word=true, limit=7919)"#;
    let cache = fresh_cache();

    let first = traced(TEST_INPUT_SEARCH, &cache, QUERY).await;
    let records = first.records();
    let populate = on_path(&records, SqlPath::LayerPopulate);
    let texts: Vec<&str> = populate.iter().map(|r| r.sql.as_str()).collect();
    let has = |needle: &str| texts.iter().any(|sql| sql.contains(needle));
    assert!(has("BEGIN"), "{texts:#?}");
    assert!(has(r#"INSERT INTO "index"."layers""#), "{texts:#?}");
    assert!(has("to_tsquery") || has("LIKE"), "the scan: {texts:#?}");
    assert!(has("INSERT INTO index.symbols "), "{texts:#?}");
    assert!(has("INSERT INTO index.symbol_instances"), "{texts:#?}");
    assert!(has(r#"SET "populated" = $1"#), "{texts:#?}");
    assert!(has("COMMIT"), "{texts:#?}");
    assert!(populate.iter().all(|r| r.cache.is_none()));
    // The inserts carry their rows as typed arrays.
    let insert = populate
        .iter()
        .find(|r| r.sql.contains("INSERT INTO index.symbols "))
        .unwrap();
    let types: Vec<&str> = insert.binds.iter().map(|b| b.sql_type.as_str()).collect();
    assert_eq!(
        types,
        ["text[]", "text[]", "int4[]", "int4[]", "int4[]", "text[]", "int8", "int4"]
    );
    // The layer is opened by its hash: 32 bytes, as a bytea literal.
    let open = populate
        .iter()
        .find(|r| r.sql.contains(r#"INSERT INTO "index"."layers""#))
        .unwrap();
    let hash = open.binds.iter().find(|b| b.sql_type == "bytea").unwrap();
    assert!(
        hash.value.starts_with(r"'\x") && hash.value.len() == 4 + 64,
        "{hash:?}"
    );
    assert_eq!(sorted(first.wire()), sorted(sent(&records)));

    // The layer exists now: the transaction opens, finds it and commits.
    let second = traced(TEST_INPUT_SEARCH, &cache, QUERY).await;
    let records = second.records();
    let populate = on_path(&records, SqlPath::LayerPopulate);
    assert!(!populate.is_empty());
    assert!(
        populate.iter().all(|r| r.sql == "BEGIN"
            || r.sql == "COMMIT"
            || r.sql.contains(r#"INSERT INTO "index"."layers""#)),
        "{:#?}",
        populate.iter().map(|r| &r.sql).collect::<Vec<_>>()
    );
    assert_eq!(sorted(second.wire()), sorted(sent(&records)));
}

#[tokio::test]
async fn a_fetch_more_read_is_traced() {
    let index = get_wiretapped_index(TEST_INPUT_A, fresh_cache()).await;
    let trace = SqlTrace::new();
    trace
        .scope(async {
            let eph = EphContext::rooted(index.load_root_layers().await.unwrap());
            // Every pagination read there is, each once.
            index
                .find_symbol_references(1, None, 10, &eph)
                .await
                .unwrap();
            index
                .find_symbol_contained(1, None, 10, &eph)
                .await
                .unwrap();
            index.count_symbol_references(1, 10, &eph).await.unwrap();
            index
                .list_symbol_instances(1, None, 10, &eph)
                .await
                .unwrap();
            index
                .list_symbol_instances_under(1, 2, None, 10, &eph)
                .await
                .unwrap();
            index
                .find_edge_occurrences(1, 2, None, 10, &eph)
                .await
                .unwrap();
            index.count_symbol_instances(1, &eph).await.unwrap();
            index.count_symbol_contained(1, 10, &eph).await.unwrap();
        })
        .await;
    let records = trace.records();
    let pages = on_path(&records, SqlPath::FetchMore);
    assert_eq!(pages.len(), 8, "{records:#?}");
    assert_eq!(records.len(), 9, "and the root layers before them");
    assert!(pages.iter().all(|r| r.cache.is_none()));
    for page in &pages {
        assert!(
            page.binds.contains(&bind("int8", "1")),
            "the symbol asked about: {:?}",
            page.binds
        );
        assert!(
            page.binds.iter().any(|b| b.sql_type == "int8[]"),
            "the visible layers: {:?}",
            page.binds
        );
    }
    assert_eq!(sorted(trace.wire()), sorted(sent(&records)));
}

#[tokio::test]
async fn binds_carry_values_and_types() {
    let records = traced(TEST_INPUT_A, &fresh_cache(), r#""a""#)
        .await
        .records();
    let named: Vec<&SqlRecord> = records
        .iter()
        .filter(|r| r.binds.contains(&bind("text", "'a'")))
        .collect();
    assert!(
        !named.is_empty(),
        "no statement binds the name: {records:#?}"
    );
    for record in named {
        // One placeholder per bind, each with a type the trace can name.
        for (n, bind) in record.binds.iter().enumerate() {
            assert!(record.sql.contains(&format!("${}", n + 1)), "{record:#?}");
            assert!(!bind.sql_type.starts_with("oid:"), "{record:#?}");
            assert!(!bind.value.starts_with("<bytes:"), "{record:#?}");
        }
        // The visible root layers go in as one array of layer ids.
        assert!(
            record
                .binds
                .iter()
                .any(|b| b.sql_type == "int8[]" && b.value.starts_with("ARRAY[")),
            "{record:#?}"
        );
    }
}

#[tokio::test]
async fn with_the_collector_off_nothing_is_recorded() {
    let cache = fresh_cache();
    let trace = traced(TEST_INPUT_A, &cache, r#""a""#).await;
    let before = (trace.records(), trace.wire());
    assert!(!before.0.is_empty());

    // The same connections, the same query, no collector in scope.
    assert!(!sql_trace::is_on());
    let index = get_wiretapped_index(TEST_INPUT_A, fresh_cache()).await;
    run_query_traced_on(index, r#""a" { }"#).await.unwrap();
    assert_eq!((trace.records(), trace.wire()), before);
}

/// The proof that the trace is complete and exact for the queries below:
/// a statement issued at a site that does not record would be on the wire and
/// not in the trace; a site recording something else than it executes would
/// differ in text or binds.
#[tokio::test]
async fn the_trace_is_what_the_connections_sent() {
    for (fixture, query) in [
        (TEST_INPUT_A, r#""a""#),
        (TEST_INPUT_A, r#""a" { }"#),
        (TEST_INPUT_A, r#"{ "a" }"#),
        (VERB_TEST, r#"func { "config.Debug" }"#),
        (VERB_TEST, r#""driver" { data { "info_a" } }"#),
        (VERB_TEST, r#"func("tar") or data("config.Port")"#),
        (VERB_TEST, r#"loc("main.c", 1)"#),
        (VERB_TEST, r#"loc("main.c", 1) { }"#),
        (
            TEST_INPUT_SEARCH,
            r#"search("hello foo") { search("foo") }"#,
        ),
        (
            TEST_INPUT_SEARCH,
            r#"search("foo", whole_word=true) where project("search_proj_1")"#,
        ),
        (
            TEST_INPUT_SEARCH,
            r#"search("Foo", case="insensitive", whole_word=true) { }"#,
        ),
        (
            TEST_INPUT_MODULES,
            r#"dir("/") { has mod { has file { has func } } }"#,
        ),
        (TEST_INPUT_REFERENCE_ROLES, r#""caller" { has or calls }"#),
        (
            TEST_INPUT_REFERENCE_ROLES,
            r#""caller" { refs { calls "hook" } }"#,
        ),
    ] {
        let trace = traced(fixture, &fresh_cache(), query).await;
        let records = trace.records();
        assert!(!records.is_empty(), "{query}");
        assert_eq!(
            sorted(trace.wire()),
            sorted(sent(&records)),
            "{query} on {fixture}"
        );
    }
}

fn cuts(records: &[SqlRecord]) -> Vec<(String, Option<Cut>)> {
    records
        .iter()
        .filter(|r| r.limit.is_some())
        .map(|r| (r.sql.chars().take(60).collect(), r.cut()))
        .collect()
}

/// A read is cut when it returns as many rows as its limit, and a cut read
/// without an `ORDER BY` of its own kept an arbitrary subset.  The trace says
/// which reads can be cut (their limit), what each returned, and whether it
/// was cut, ordered or not.
#[tokio::test]
async fn a_read_that_returns_as_many_rows_as_its_limit_is_cut_and_says_whether_it_is_ordered() {
    // Cut and unordered: under a read cap of 3, `{ "lock" }` reads more
    // `lock`-named rows than the cap lets through, and the engine's reads
    // carry no ORDER BY.
    let index = get_wiretapped_index(TEST_INPUT_ESCALATION, fresh_cache()).await;
    let (_res, trace) = run_query_sql_traced_with_read_cap(index, r#"{ "lock" }"#, 3)
        .await
        .unwrap();
    let capped = cuts(&trace.records());
    assert!(
        capped.iter().any(|(_, cut)| *cut == Some(Cut::Unordered)),
        "{capped:#?}"
    );
    assert!(
        !capped.iter().any(|(_, cut)| *cut == Some(Cut::Ordered)),
        "{capped:#?}"
    );

    // Not cut: the same query under the default cap reads the same shapes,
    // each with its limit, and none returns as many rows as it.
    let index = get_wiretapped_index(TEST_INPUT_ESCALATION, fresh_cache()).await;
    let (_res, trace) = run_query_sql_traced_on(index, r#"{ "lock" }"#)
        .await
        .unwrap();
    let whole = cuts(&trace.records());
    assert!(!whole.is_empty(), "the reads declare their limit");
    assert!(whole.iter().all(|(_, cut)| cut.is_none()), "{whole:#?}");
    for r in trace.records().iter().filter(|r| r.limit.is_some()) {
        let limit = r.limit.unwrap();
        assert!(
            limit.rows.is_some_and(|rows| !limit.limit.is_cut(rows)),
            "{r:#?}"
        );
    }

    // Cut and ordered: a page of instances asks for one more row than it
    // shows, in display order, and `twin` has three instances.
    let index = get_wiretapped_index(TEST_INPUT_MANY_REFS_ONE_TARGET, fresh_cache()).await;
    let trace = SqlTrace::new();
    trace
        .scope(async {
            let eph = EphContext::rooted(index.load_root_layers().await.unwrap());
            let (page, more) = index.list_symbol_instances(2, None, 1, &eph).await.unwrap();
            assert_eq!((page.len(), more), (1, true));
            let (page, more) = index.list_symbol_instances(2, None, 5, &eph).await.unwrap();
            assert_eq!((page.len(), more), (3, false));
        })
        .await;
    let pages: Vec<Option<Cut>> = on_path(&trace.records(), SqlPath::FetchMore)
        .iter()
        .map(|r| r.cut())
        .collect();
    assert_eq!(pages, vec![Some(Cut::Ordered), None]);
}

/// One query under a fresh trace, as the server runs it (root layers, then
/// the query), outside the golden funnels: what is checked is the trace.
async fn unfunnelled(fixture: &str, cache: &Arc<SqlResultCache>, query: &str) -> Vec<SqlRecord> {
    let index = get_wiretapped_index(fixture, cache.clone()).await;
    let (outcome, records) = sql_trace::collect(async {
        let roots = index.load_root_layers().await?;
        let cfg = crate::cfg::ControlFlowGraph::from_symbols(index);
        let root = crate::parser::parse(query)?;
        let mut ctx = crate::execution_context::ExecutionContext::new(roots);
        root.execute(&mut ctx, &cfg).await?;
        Ok::<_, anyhow::Error>(())
    })
    .await;
    outcome.unwrap_or_else(|e| panic!("{query}: {e}"));
    records
}

/// EVERY STATEMENT SAYS HOW LONG IT TOOK, on each of the four paths: cached
/// reads (misses, then the same query again for hits), direct loads, the
/// populate transaction, the fetch-more reads.  The time is the engine's
/// wait in microseconds; a hit, served from RAM, is timed too.
#[tokio::test]
async fn every_statement_on_every_path_says_how_long_it_took() {
    let untimed = |records: &[SqlRecord]| -> Vec<String> {
        records
            .iter()
            .filter(|r| r.took_us.is_none())
            .map(|r| format!("{} {}", r.path.word(), r.sql))
            .collect()
    };
    let mut seen: Vec<SqlPath> = Vec::new();
    let mut hits = 0;
    let cache = fresh_cache();
    for (fixture, query) in [
        (TEST_INPUT_A, r#""a" { }"#),
        (TEST_INPUT_A, r#""a" { }"#),
        (VERB_TEST, r#"loc("main.c", 1) { }"#),
        (
            TEST_INPUT_SEARCH,
            r#"search("foo", whole_word=true, limit=7907) { }"#,
        ),
        (
            TEST_INPUT_MODULES,
            r#"dir("/") { has mod { has file { has func } } }"#,
        ),
    ] {
        let records = unfunnelled(fixture, &cache, query).await;
        assert_eq!(untimed(&records), Vec::<String>::new(), "{query}");
        seen.extend(records.iter().map(|r| r.path));
        hits += outcomes(&records)
            .iter()
            .filter(|o| **o == CacheOutcome::Hit)
            .count();
    }
    let index = get_wiretapped_index(TEST_INPUT_A, fresh_cache()).await;
    let trace = SqlTrace::new();
    trace
        .scope(async {
            let eph = EphContext::rooted(index.load_root_layers().await.unwrap());
            index
                .find_symbol_references(1, None, 10, &eph)
                .await
                .unwrap();
            index.count_symbol_instances(1, &eph).await.unwrap();
        })
        .await;
    let records = trace.records();
    assert_eq!(untimed(&records), Vec::<String>::new());
    seen.extend(records.iter().map(|r| r.path));
    for path in [
        SqlPath::CachedRead,
        SqlPath::DirectLoad,
        SqlPath::LayerPopulate,
        SqlPath::FetchMore,
    ] {
        assert!(seen.contains(&path), "no {path:?} statement was reached");
    }
    assert!(
        hits > 0,
        "the second run of a query is served from the cache"
    );
}
