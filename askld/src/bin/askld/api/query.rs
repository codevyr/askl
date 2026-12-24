use actix_web::http::StatusCode;
use actix_web::{get, post, web, HttpResponse, Responder};
use askld::execution_context::ExecutionContext;
use askld::explain::{refused_in, Execution, Explanation, IrPart, Legend, Sections, Style};
use askld::line_index::LineIndex;
use askld::offset_range::range_bounds_to_offsets;
use askld::parser::parse;
use askld::statement::{ExecutionResult, Statement};
use index::db_diesel::sql_trace::collect_here;
use index::db_diesel::RootLayer;
use index::symbols::{FileId, InstanceType, SymbolId, SymbolInstanceId, SymbolType};
use log::{debug, info, warn};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use super::client_text::ClientText;
use super::render::{render_markdown, Projection, SourceMap};
use super::types::{
    AsklData, Edge, ErrorResponse, Graph, GraphObjectEntry, HasEdge, Node, NodeSymbolInstance,
    QueryStatement,
};

const MAX_RESPONSE_BYTES: usize = 1_024 * 1_024; // 1 MB

fn is_statement_timeout(err: &pest::error::Error<askld::parser::Rule>) -> bool {
    match &err.variant {
        pest::error::ErrorVariant::CustomError { message } => message.contains("statement timeout"),
        _ => false,
    }
}

/// One-line hint appended to markdown parse/exec errors so the agent can
/// self-correct rather than fall back to grep.
const SYNTAX_HINT: &str = "Check query syntax: names `\"name\"`, callees `\"x\" { }`, \
callers `{ \"x\" }`, type words like `func`/`file(\"p\")`, scope `project(\"p\")`.";

/// Build an error response in the caller's requested format. JSON mode is
/// unchanged (the serialized `ErrorResponse`); markdown mode fences the pest
/// error (which already renders the `^---` caret) and appends `hint` when given.
/// `hint` is `Some(SYNTAX_HINT)` only for *parse* errors — a timeout is not a
/// syntax problem, so passing `None` there avoids steering the agent to rewrite
/// correct syntax instead of narrowing scope.
fn error_response(
    want_markdown: bool,
    status: StatusCode,
    err: &pest::error::Error<askld::parser::Rule>,
    hint: Option<&str>,
) -> HttpResponse {
    if want_markdown {
        let mut md = format!("# Error\n```text\n{}\n```\n", err);
        if let Some(hint) = hint {
            md.push_str(&format!("\n{}\n", hint));
        }
        HttpResponse::build(status)
            .content_type("text/markdown; charset=utf-8")
            .body(md)
    } else {
        let json_err = serde_json::to_string(&ErrorResponse::from_pest(err)).unwrap();
        HttpResponse::build(status)
            .content_type("application/json")
            .body(json_err)
    }
}

/// Error surfaced while turning a query string into a result graph. Carries the
/// pest error (which renders its own `^---` caret) so the HTTP handler and the
/// MCP tool present the same message. `Storage` is a plain string for infra
/// failures that have no source span.
#[derive(Debug)]
pub enum QueryError {
    Parse(pest::error::Error<askld::parser::Rule>),
    Exec(pest::error::Error<askld::parser::Rule>),
    Timeout(pest::error::Error<askld::parser::Rule>),
    Storage(String),
    /// The request itself is malformed — today, a `projects` narrowing that
    /// names something the index does not have.  Distinct from `Storage`
    /// because the caller can fix it, so it answers 400 rather than 500.
    Request(String),
}

impl QueryError {
    /// The status `/query` answers this error with, in every format.
    fn status(&self) -> StatusCode {
        match self {
            QueryError::Parse(_) | QueryError::Exec(_) | QueryError::Request(_) => {
                StatusCode::BAD_REQUEST
            }
            QueryError::Timeout(_) => StatusCode::GATEWAY_TIMEOUT,
            QueryError::Storage(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// The error as plain text, for `format=explain`: what the markdown
    /// report says, without its fence.
    fn to_text(&self) -> String {
        match self {
            QueryError::Parse(err) | QueryError::Exec(err) => format!("{err}\n\n{SYNTAX_HINT}"),
            QueryError::Timeout(err) => err.to_string(),
            QueryError::Storage(msg) | QueryError::Request(msg) => msg.clone(),
        }
    }

    /// Render as an HTTP response in the caller's requested format, matching the
    /// original `/query` error behavior exactly.
    fn into_http_response(self, want_markdown: bool) -> HttpResponse {
        match self {
            QueryError::Parse(err) => error_response(
                want_markdown,
                StatusCode::BAD_REQUEST,
                &err,
                Some(SYNTAX_HINT),
            ),
            QueryError::Exec(err) => error_response(
                want_markdown,
                StatusCode::BAD_REQUEST,
                &err,
                Some(SYNTAX_HINT),
            ),
            QueryError::Timeout(err) => {
                error_response(want_markdown, StatusCode::GATEWAY_TIMEOUT, &err, None)
            }
            QueryError::Storage(msg) => HttpResponse::InternalServerError().body(msg),
            QueryError::Request(msg) => HttpResponse::BadRequest().body(msg),
        }
    }

    /// Render as markdown for the MCP tool surface — the same `# Error` fence the
    /// HTTP handler emits for `format=markdown`, with the syntax hint on
    /// parse/exec errors (a timeout isn't a syntax problem, so it gets none).
    pub fn to_markdown(&self) -> String {
        match self {
            QueryError::Parse(err) | QueryError::Exec(err) => {
                format!("# Error\n```text\n{}\n```\n\n{}\n", err, SYNTAX_HINT)
            }
            QueryError::Timeout(err) => format!("# Error\n```text\n{}\n```\n", err),
            QueryError::Storage(msg) | QueryError::Request(msg) => format!("# Error\n{}\n", msg),
        }
    }
}

#[post("/query")]
pub async fn query(
    data: web::Data<AsklData>,
    opts: web::Query<QueryOpts>,
    req_body: String,
) -> HttpResponse {
    let log = data.sql_trace_log.as_ref();
    let text = || req_body.clone();
    crate::sql_trace_log::traced(log, "/query", text, answer(&data, &opts, &req_body)).await
}

/// What `/query` answers with (`format=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    /// The result graph (the default).
    Json,
    /// The rendered report (`render.rs`).
    Markdown,
    /// What the engine decided and read ([`askld::explain`]).
    Explain,
}

impl Format {
    fn from_name(name: Option<&str>) -> Result<Format, String> {
        match name {
            None | Some("json") => Ok(Format::Json),
            Some("markdown") | Some("md") => Ok(Format::Markdown),
            Some("explain") => Ok(Format::Explain),
            Some(other) => Err(format!(
                "unknown format '{other}'; expected 'json', 'markdown' or 'explain'"
            )),
        }
    }
}

async fn answer(data: &AsklData, opts: &QueryOpts, req_body: &str) -> HttpResponse {
    let _query = tracing::info_span!("query").entered();

    // Output-shape options are parsed up front so a bad value fails fast,
    // before we run the query. `format=json` (default) is unchanged.
    let format = match Format::from_name(opts.format.as_deref()) {
        Ok(format) => format,
        Err(message) => return HttpResponse::BadRequest().body(message),
    };
    let want_markdown = format == Format::Markdown;
    let projection = match opts.projection.as_deref() {
        None => Projection::default(),
        Some(name) => match Projection::from_name(name) {
            Some(p) => p,
            None => {
                return HttpResponse::BadRequest().body(format!(
                    "unknown projection '{name}'; expected 'names', 'signature', or 'body'"
                ));
            }
        },
    };

    // `sections` is explain only, and like `projection` (markdown only) a
    // bad value is refused whatever the format.
    let sections = match sections(opts) {
        Ok(sections) => sections,
        Err(response) => return response,
    };
    let legend = match legend(opts) {
        Ok(legend) => legend,
        Err(response) => return response,
    };

    // `skeleton` answers with symbol relationships only — instances and call
    // sites are fetched per node/edge. `full` keeps the inlined shape for
    // one-shot consumers (MCP) that cannot lazy-load.
    let want_skeleton = match opts.detail.as_deref() {
        None | Some("full") => false,
        Some("skeleton") => true,
        Some(other) => {
            return HttpResponse::BadRequest().body(format!(
                "unknown detail '{other}'; expected 'skeleton' or 'full'"
            ));
        }
    };

    let projects = parse_project_list(opts.projects.as_deref());
    // The split needs every instance's containment, so the skeleton path
    // assembles uncapped — it ships no instances, so this costs nothing on
    // the wire.
    let listing = if want_skeleton { Some(0) } else { opts.listing };
    if format == Format::Explain {
        return explain(
            data, req_body, opts.limit, &projects, listing, sections, legend,
        )
        .await;
    }
    let mut result_graph =
        match build_result_graph(data, req_body, opts.limit, &projects, listing).await {
            Ok(graph) => graph,
            Err(err) => return err.into_http_response(want_markdown),
        };

    if want_markdown {
        let md = render_graph_markdown(data, req_body, &result_graph, projection).await;
        return HttpResponse::Ok()
            .content_type("text/markdown; charset=utf-8")
            .body(md);
    }

    let json_graph = if want_skeleton {
        serde_json::to_string(&crate::api::skeleton::to_skeleton(result_graph)).unwrap()
    } else {
        let sources = fetch_sources(data, &result_graph).await;
        say_lines(&mut result_graph, &sources);
        serde_json::to_string_pretty(&result_graph).unwrap()
    };
    if too_large(&json_graph) {
        return HttpResponse::PayloadTooLarge().body("Response too large");
    }
    HttpResponse::Ok().body(json_graph)
}

/// Narrow the visible root set to the named projects.
///
/// Visibility is a property of the REQUEST, not of the query text: the roots
/// decide which projects exist at all for this run, while `project("…")`
/// inside a query is a predicate over the rows those roots make visible. The
/// two compose — narrowing to `a` and then writing `project("b")` yields
/// nothing, because `b` is not visible to begin with.
///
/// An empty `names` slice means "no narrowing requested" and keeps every root.
/// Naming a project the index does not have is a client error rather than an
/// empty result: silence there is indistinguishable from "that project has no
/// matches", which is the failure mode this whole entry point exists to avoid.
///
/// Cache note: root shards are keyed on ONE root's identity
/// (`root_shard_hash` folds `root.hash`), so a narrowed run REUSES the shards
/// a broader run populated — never mints a parallel set.
/// `per_root_root_shard_reused_under_narrowed_roots` fences that property.
pub(crate) fn narrow_roots(
    all: Vec<RootLayer>,
    names: &[String],
) -> Result<Vec<RootLayer>, QueryError> {
    if names.is_empty() {
        return Ok(all);
    }

    let unknown: Vec<&str> = names
        .iter()
        .filter(|wanted| !all.iter().any(|root| &root.name == *wanted))
        .map(|s| s.as_str())
        .collect();
    if !unknown.is_empty() {
        let mut known: Vec<&str> = all.iter().map(|r| r.name.as_str()).collect();
        known.sort_unstable();
        return Err(QueryError::Request(format!(
            "unknown project(s): {}. Indexed projects: {}",
            unknown.join(", "),
            if known.is_empty() {
                "(none)".to_string()
            } else {
                known.join(", ")
            }
        )));
    }

    Ok(all
        .into_iter()
        .filter(|root| names.iter().any(|wanted| wanted == &root.name))
        .collect())
}

/// A query parsed and set up to run as a request asks: its root statement,
/// and the execution context with the request's visible roots and caps.
struct Prepared {
    root: Rc<Statement>,
    ctx: ExecutionContext,
    /// The per-node listing cap the response is assembled with.
    listing_default: usize,
}

/// Parse, execute, and assemble the capped result graph for `query_text`. Shared
/// by the `/query` HTTP handler and the MCP `askl_run` tool so both produce the
/// same graph (and thus the same markdown). `limit` overrides the server's
/// default symbol cap (`None` → `data.max_result_symbols`; `0` → unlimited).
/// `projects` narrows the visible roots (empty = every indexed project).
pub async fn build_result_graph(
    data: &AsklData,
    query_text: &str,
    limit: Option<usize>,
    projects: &[String],
    listing: Option<usize>,
) -> Result<Graph, QueryError> {
    let mut prepared = prepare(data, query_text, limit, projects, listing).await?;
    let res = run(data, &mut prepared, query_text).await?;
    Ok(assemble(&prepared, res))
}

/// Parse `query_text` and set up its execution: the visible roots, narrowed
/// to `projects`, and the request's caps on the context.
async fn prepare(
    data: &AsklData,
    query_text: &str,
    limit: Option<usize>,
    projects: &[String],
    listing: Option<usize>,
) -> Result<Prepared, QueryError> {
    debug!("Received query: {}", ClientText::query(query_text));
    let ast = parse(query_text).map_err(|err| {
        // The error quotes the query's line.
        info!("Parse error: {}", ClientText::query(&err.to_string()));
        QueryError::Parse(err)
    })?;
    debug!("Global scope: {:#?}", ast);

    // Resolve the visible root layers, then narrow them to the projects this
    // request asked for. RAM-cached via the SQL result cache, so the narrowing
    // costs one filter, not one query per root set.
    let roots = data.cfg.index.load_root_layers().await.map_err(|err| {
        warn!("Failed to resolve root layers: {}", err);
        QueryError::Storage("Failed to resolve root layers".to_string())
    })?;
    let roots = narrow_roots(roots, projects)?;
    let mut ctx = ExecutionContext::new(roots);
    ctx.probe_cap = data.probe_cap;
    // Read and probe share one cap, so "Resolved" (probe ≤ cap) and "not
    // truncated" (read ≤ cap) name the same threshold.
    ctx.eph.set_read_cap(data.probe_cap);
    // Result limits. `symbols` bounds distinct nodes per command; `listing`
    // bounds every per-node listing (instances, out-edges). Both have a
    // server default here, are overridable per request,
    // and are overridden per command by the `limits()` verb (carried on each
    // node's query_statements provenance). 0 = unlimited.  The symbol cap is
    // the engine's: it decides what the answer shows before the edge reads
    // (`askld::statement::Shown`), and the assembly below ships that.
    let symbols_default = limit.unwrap_or(data.max_result_symbols);
    ctx.symbol_cap = symbols_default;
    let listing_default = listing.unwrap_or(data.listing_cap);
    // The out-edge fetch is DISCOVERY-side (a windowed SQL LIMIT set on the
    // eph before execution), so it must cover the largest `listing` any
    // command requests; render then trims each node's instances and
    // call-sites to its own listing. `0` (unlimited) on either side wins.
    let combine_unlimited = |a: usize, b: usize| if a == 0 || b == 0 { 0 } else { a.max(b) };
    let max_listing = match ast.max_listing_limit() {
        Some(v) => combine_unlimited(listing_default, v),
        None => listing_default,
    };
    ctx.eph.set_edge_cap(max_listing);
    // The symbol cap bounds what the answer shows, and no read: every read
    // that keeps a statement's rows keeps them to the read cap, in symbols
    // (unit U2b), whatever the answer shows of them.
    Ok(Prepared {
        root: ast,
        ctx,
        listing_default,
    })
}

/// Execute a prepared query within the server's time limit.
async fn run(
    data: &AsklData,
    prepared: &mut Prepared,
    query_text: &str,
) -> Result<ExecutionResult, QueryError> {
    let Prepared { root: ast, ctx, .. } = prepared;
    let _query_execute = tracing::info_span!("query_execute").entered();
    // The limit's error is made while the execution is alive, at the read in
    // flight (`Progress::within`, unit N11).
    let progress = ctx.progress();
    let execute_future = ast.execute(ctx, &data.cfg);
    let answered =
        unless_it_panics(progress.within(data.query_timeout, query_text, execute_future))
            .await
            .map_err(QueryError::Storage)?;
    match answered {
        Ok(Err(err)) => {
            if is_statement_timeout(&err) {
                warn!("Query timed out (PG statement_timeout)");
                return Err(QueryError::Timeout(err));
            }
            // A usage error (a word the language does not have, bad params …).
            Err(QueryError::Exec(err))
        }
        Ok(Ok(res)) => Ok(res),
        Err(err) => {
            warn!(
                "Query timed out (tokio timeout after {:?})",
                data.query_timeout
            );
            Err(QueryError::Timeout(err))
        }
    }
}

/// A PANIC OF THE ENGINE IS AN ERROR OF ITS REQUEST: answered with what
/// panicked, never a dropped connection (dev, 2026-12-24: a statement read
/// from a neighbour whose rows were never registered panicked in
/// `SelectorRegistry::contributing_selections` and the caller got no reply).
/// What one request built is its own, and is dropped with it.
async fn unless_it_panics<T>(future: impl std::future::Future<Output = T>) -> Result<T, String> {
    use futures::FutureExt;
    std::panic::AssertUnwindSafe(future)
        .catch_unwind()
        .await
        .map_err(|panic| {
            let what = panic
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "no message".to_string());
            warn!("The engine panicked on a query: {what}");
            format!(
                "the engine failed on this query, which is a fault of the engine and not of \
                 the query: {what}"
            )
        })
}

/// Assemble the response graph of an executed query: the symbols the engine
/// decided to show ([`ExecutionResult::shown`]), the per-node listing cap,
/// the objects the response names.
fn assemble(prepared: &Prepared, res: ExecutionResult) -> Graph {
    assemble_with(prepared.listing_default, res)
}

/// [`assemble`] at the per-node listing cap `listing_default`.
fn assemble_with(listing_default: usize, res: ExecutionResult) -> Graph {
    info!("Symbols: {:#?}", res.nodes.as_vec().len());
    info!("Edges: {:#?}", res.edges.0.len());
    info!("Has edges: {:#?}", res.has_edges.0.len());

    let _build_response = tracing::debug_span!("build_response").entered();
    let mut result_graph = Graph::new();

    // Pass 1: distinct symbols, and the per-symbol `listing` limit from the
    // `limits()` verb (None = fall back to the server default). A symbol
    // reachable from several commands takes the most generous listing.
    let mut all_symbols = HashSet::new();
    let mut sym_listing: HashMap<i64, Option<usize>> = HashMap::new();
    for node in res.nodes.0.iter() {
        all_symbols.insert(node.symbol.clone());
        for stmt in &node.query_statements {
            if let Some(v) = stmt.listing_limit {
                sym_listing
                    .entry(node.symbol.id)
                    .and_modify(|cur| *cur = Some(cur.map_or(v, |c| c.max(v))))
                    .or_insert(Some(v));
            } else {
                sym_listing.entry(node.symbol.id).or_insert(None);
            }
        }
    }

    // The symbols the answer shows: the engine decided them, once, before it
    // read the edges (`askld::statement::Shown`, the per-statement cap).
    result_graph.total_symbols = all_symbols.len();
    let kept = res.shown.symbols();
    result_graph.truncated = res.shown.truncated();

    // Truncated-node list (assembly capping): keep only symbols that survive
    // the symbol cap, same referential rule as edges below.
    result_graph.edges_truncated = kept_truncated_ids(&res.edges_truncated, kept);

    // Objects ship only if something in the RESPONSE references them — a
    // kept edge occurrence or a kept (post-cap) instance.  Registering every
    // result instance's object shipped hundreds of entries nothing pointed
    // at once the caps trimmed the payload.
    let mut shipped_objects: HashSet<String> = HashSet::new();

    // The client draws ONE edge per (from, to) symbol pair; every entry
    // beyond the first only feeds that pair's call-site listing.  A single
    // hot pair can carry thousands of occurrences (measured: 2,454 of 2,898
    // entries on ONE amdgpu pair), so occurrences are capped PER PAIR at
    // render — assembly capping: the overflowing from-symbol joins
    // `edges_truncated` and the references endpoint pages the rest.  The
    // edge set is a HashSet, so sort first or the surviving occurrences
    // would be iteration-order lottery.
    let mut kept_edges: Vec<_> = res
        .edges
        .0
        .iter()
        .filter(|(from, to, _)| kept.contains(&from.symbol_id.0) && kept.contains(&to.symbol_id.0))
        .collect();
    kept_edges.sort_by_key(|(from, to, loc)| {
        (
            from.symbol_id.0,
            to.symbol_id.0,
            loc.as_ref().map(|o| (o.file.to_string(), o.offset_range.0)),
        )
    });
    let listing_for = |sym: i64| -> usize {
        sym_listing
            .get(&sym)
            .copied()
            .flatten()
            .unwrap_or(listing_default)
    };
    // An edge is a (from, to) SYMBOL pair; its call sites are display detail
    // fetched from /v1/edge/{from}/{to}/occurrences when the edge is opened.
    // Ship one edge per pair with its occurrence count — this removes the
    // per-occurrence rows that dominated the payload (one hot pair carried
    // 2,454 of 2,898 entries) and with them the need to cap occurrences.
    // The distinct source files per pair ride along: the client's
    // multi-parent split needs them to route an edge to the right split.
    let mut pair_counts: HashMap<(i64, i64), (usize, BTreeSet<String>)> = HashMap::new();
    for (from, to, loc) in kept_edges {
        let entry = pair_counts
            .entry((from.symbol_id.0, to.symbol_id.0))
            .or_insert_with(|| (0, BTreeSet::new()));
        entry.0 += 1;
        if let Some(occurrence) = loc {
            entry.1.insert(occurrence.file.to_string());
            shipped_objects.insert(occurrence.file.to_string());
        }
    }
    let mut pairs: Vec<((i64, i64), (usize, BTreeSet<String>))> = pair_counts.into_iter().collect();
    pairs.sort_unstable_by_key(|((f, t), _)| (*f, *t));
    // What each pair's references state, as the words every output prints.
    // One word depends on what the target is, so the types of the answer's
    // symbols are gathered once.
    let symbol_types: HashMap<i64, SymbolType> = res
        .nodes
        .0
        .iter()
        .map(|node| (node.symbol.id, SymbolType::from(node.symbol.symbol_type)))
        .collect();
    for ((from, to), (count, objects)) in pairs {
        let stated = res.edges.stated(SymbolId(from), SymbolId(to));
        let kinds = match symbol_types.get(&to) {
            Some(target) => stated.kinds(*target),
            None => Vec::new(),
        };
        result_graph.add_edge(
            Edge::new(
                SymbolId(from),
                SymbolId(to),
                count,
                objects.into_iter().collect(),
            )
            .with_kinds(kinds)
            .with_refers(stated.refers()),
        );
    }
    result_graph.edges_truncated.sort_unstable();
    result_graph.edges_truncated.dedup();

    for has_edge in res.has_edges.0 {
        if !(kept.contains(&has_edge.parent.0) && kept.contains(&has_edge.child.0)) {
            continue;
        }
        result_graph.add_has_edge(HasEdge::new(
            has_edge.parent,
            has_edge.child,
            has_edge.parent_instance,
            has_edge.child_instance,
        ));
    }

    let mut result_objects = HashMap::new();
    for symbol in all_symbols {
        if !kept.contains(&symbol.id) {
            continue;
        }
        let mut seen_stmts = HashSet::new();
        let mut query_stmts = Vec::new();
        let mut symbol_instances = Vec::new();

        for n in res
            .nodes
            .0
            .iter()
            .filter(|n| n.symbol_instance.symbol == symbol.id)
        {
            for stmt in &n.query_statements {
                if seen_stmts.insert((stmt.start, stmt.end)) {
                    query_stmts.push(QueryStatement {
                        start: stmt.start,
                        end: stmt.end,
                        text: stmt.text.clone(),
                    });
                }
            }
            let object_id = FileId::new(n.object.id);
            result_objects.entry(object_id).or_insert(GraphObjectEntry {
                object_id: object_id.to_string(),
                path: n.object.filesystem_path.clone(),
                project_id: n.object.project_id.to_string(),
            });
            let (start_offset, end_offset) =
                range_bounds_to_offsets(&n.symbol_instance.offset_range).unwrap();
            symbol_instances.push(NodeSymbolInstance {
                id: SymbolInstanceId::new(n.symbol_instance.id).to_string(),
                symbol: SymbolId(n.symbol_instance.symbol).to_string(),
                object_id: FileId::new(n.object.id).to_string(),
                project_id: n.object.project_id.to_string(),
                symbol_type: SymbolType::from(symbol.symbol_type),
                instance_type: InstanceType::from(n.symbol_instance.instance_type),
                start_offset,
                end_offset,
                line: None,
            });
        }

        // `total_instances` is how many instances of the symbol THIS answer
        // holds (what the statements kept, and the symbol's comments: the
        // engine's answer lists both, unit BC), before the listing cap; the
        // symbol's own total is the instances endpoint's to give.  A
        // statement stands for instances (DECISIONS 4h), so the two differ
        // whenever a statement matched some of a symbol's instances.  When
        // the read of the comments was cut, any node may lack one: every
        // node says its list is truncated, and the instances endpoint pages
        // the rest.
        let (symbol_instances, instances_truncated, total_instances) =
            cap_instances(symbol_instances, listing_for(symbol.id));
        let instances_truncated = instances_truncated || res.comments_cut;
        for inst in &symbol_instances {
            shipped_objects.insert(inst.object_id.clone());
        }
        result_graph.add_node(
            Node::new(
                SymbolId(symbol.id),
                symbol.name.clone(),
                symbol_instances,
                query_stmts,
                instances_truncated,
                total_instances,
            )
            .of_symbol(SymbolType::from(symbol.symbol_type), symbol.folded),
        );
    }

    result_graph.objects = result_objects
        .into_iter()
        .filter(|(id, _)| shipped_objects.contains(&id.to_string()))
        .map(|(_, entry)| entry)
        .collect();
    result_graph.add_warnings(res.warnings);

    result_graph
}

/// `format=explain`: with `sections=ir`, the IR part from the parse alone
/// ([`explain_ir`]: nothing is run).  Otherwise run the query as the other
/// formats do (the same preparation, caps and time limit) under the SQL
/// trace of this request, and answer with its explanation as text
/// ([`askld::explain`], where the format is documented): the IR part, then
/// the execution part.  The trace is the request's own, or the trace log's
/// when that is on; the other formats never install one for it.  A query
/// that fails while executing is explained up to the failure, with the
/// status the other formats answer it with; one that cannot be prepared (a
/// parse error, an unknown project) or is refused before its IR is
/// answered with the error alone.  The response is not assembled: the
/// explanation reports the engine's answer, whose edges are read among the
/// symbols the request's symbol cap shows, before the listing cap.  It
/// is always timed: the wall time of the preparation and the run, and each
/// statement's own.  With `legend`, it ends with the legend of the tokens it
/// printed (none when it printed none: an error alone).
async fn explain(
    data: &AsklData,
    query_text: &str,
    limit: Option<usize>,
    projects: &[String],
    listing: Option<usize>,
    sections: Sections,
    legend: Legend,
) -> HttpResponse {
    if sections == Sections::Ir {
        let (status, text) = explain_ir(query_text, legend);
        return explanation_response(status, text);
    }
    let started = std::time::Instant::now();
    let (ran, records) = collect_here(async {
        let mut prepared = prepare(data, query_text, limit, projects, listing).await?;
        let res = run(data, &mut prepared, query_text).await;
        Ok::<_, QueryError>((prepared, res))
    })
    .await;
    let elapsed = started.elapsed();
    let (status, text) = match ran {
        Err(err) => (err.status(), refused_in(&err.to_text(), sections)),
        Ok((prepared, res)) => {
            let (status, message) = match &res {
                Ok(_) => (StatusCode::OK, String::new()),
                Err(err) => (err.status(), err.to_text()),
            };
            let explanation = Explanation {
                ir: IrPart::of_executed(query_text, &prepared.root, &prepared.ctx),
                execution: Execution {
                    ctx: &prepared.ctx,
                    outcome: match &res {
                        Ok(res) => Ok(res),
                        Err(_) => Err(message.as_str()),
                    },
                    records: &records,
                    elapsed: Some(elapsed),
                },
            };
            (
                status,
                explanation.render_with(Style::Live, sections, legend),
            )
        }
    };
    explanation_response(status, text)
}

/// `format=explain&sections=ir`: the IR part, from the parse alone.  No
/// database is given and none is read: no root layers, no run, no trace
/// ([`IrPart::of_query`]).  A query that does not parse, or is refused
/// before its IR (a top-level statement that names nothing), is answered
/// with its error alone and the status the other formats answer it with;
/// a project that is not indexed is not checked (that needs the database).
/// With `legend`, the IR block ends with the legend of its tokens.
fn explain_ir(query_text: &str, legend: Legend) -> (StatusCode, String) {
    let built = parse(query_text)
        .map_err(QueryError::Parse)
        .and_then(|root| {
            IrPart::of_query(query_text, &root)
                .map(|ir| ir.render_with(legend))
                .map_err(QueryError::Exec)
        });
    match built {
        Ok(text) => (StatusCode::OK, text),
        Err(err) => (err.status(), refused_in(&err.to_text(), Sections::Ir)),
    }
}

/// The sections `format=explain` prints (`sections=ir|all`, default
/// `all`); any other value is a 400.
fn sections(opts: &QueryOpts) -> Result<Sections, HttpResponse> {
    Sections::from_name(opts.sections.as_deref())
        .map_err(|message| HttpResponse::BadRequest().body(message))
}

/// Whether `format=explain` ends with its legend (`legend=true|false`,
/// default `false`); any other value is a 400.
fn legend(opts: &QueryOpts) -> Result<Legend, HttpResponse> {
    Legend::from_name(opts.legend.as_deref())
        .map_err(|message| HttpResponse::BadRequest().body(message))
}

/// Whether a response body is too large to send: json and explain answer
/// 413 past [`MAX_RESPONSE_BYTES`].
fn too_large(body: &str) -> bool {
    body.len() > MAX_RESPONSE_BYTES
}

/// The explanation as the answer, under the size limit json answers under.
fn explanation_response(status: StatusCode, text: String) -> HttpResponse {
    if too_large(&text) {
        return HttpResponse::PayloadTooLarge().body("Response too large");
    }
    HttpResponse::build(status)
        .content_type("text/plain; charset=utf-8")
        .body(text)
}

/// Fetch the raw bytes of every file the graph references, then render the graph
/// as markdown. Raw bytes (not the lossy `String` accessor) keep byte offsets
/// aligned so `file:line` locations are exact. Shared by `/query?format=markdown`
/// and the MCP `askl_run` tool.
pub async fn render_graph_markdown(
    data: &AsklData,
    query_text: &str,
    graph: &Graph,
    projection: Projection,
) -> String {
    let sources = fetch_sources(data, graph).await;
    render_markdown(query_text, graph, &sources, projection)
}

/// The raw bytes of every file the graph names, by object id.  A file whose
/// content is not stored is left out.
async fn fetch_sources(data: &AsklData, graph: &Graph) -> SourceMap {
    let mut sources = SourceMap::new();
    for obj in &graph.objects {
        let Ok(id) = obj.object_id.parse::<i32>() else {
            continue;
        };
        match data
            .cfg
            .index
            .get_file_contents_bytes(FileId::new(id))
            .await
        {
            Ok(bytes) => {
                sources.insert(obj.object_id.clone(), bytes);
            }
            Err(err) => debug!("no content for object {}: {}", obj.object_id, err),
        }
    }
    sources
}

/// THE FULL ANSWER SAYS WHAT THE REPORT SAYS: the line each instance starts
/// on, from the same bytes and the same table the markdown report reads.
///
/// Only the full answer: it is the one-shot shape, for a consumer that will
/// not come back, and it already names every file whose content this reads.
/// The skeleton ships no instances.  Reading the contents measured 0-75 ms on
/// the kernel index (372 files at the top), the difference between this
/// answer and the markdown one before it.
fn say_lines(graph: &mut Graph, sources: &SourceMap) {
    let tables: HashMap<&str, LineIndex> = sources
        .iter()
        .map(|(object, content)| (object.as_str(), LineIndex::new(content)))
        .collect();
    for node in &mut graph.nodes {
        for inst in node.instances_mut() {
            inst.line = tables
                .get(inst.object_id.as_str())
                .map(|table| table.line_of(inst.start_offset.max(0) as usize));
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct QueryOpts {
    /// `json` (default), `markdown` or `explain`.
    format: Option<String>,
    /// `names` | `signature` | `body` (default `signature`), markdown only.
    projection: Option<String>,
    /// Max distinct symbols PER STATEMENT (each selector gets its own
    /// budget); `0` = unlimited. Defaults to the server's
    /// `max_result_symbols`.
    limit: Option<usize>,
    /// Comma-separated project names to make visible; absent = every indexed
    /// project. Names come from `/projects`; an unknown one is a 400.
    projects: Option<String>,
    /// `skeleton` (symbol relationships only; instances and call sites are
    /// fetched per node/edge) or `full` (everything inlined, the default —
    /// for one-shot consumers like MCP).
    detail: Option<String>,
    /// Per-node listing cap (instances, out-edges);
    /// `0` = uncapped for this request. Defaults to the server's
    /// `listing_cap`, and is overridden per command by the `limits()` verb.
    /// Truncated listings are surfaced via `edges_truncated` /
    /// `instances_truncated` for fetch-more, never warned about.
    listing: Option<usize>,
    /// `ir` (the IR part alone, computed from the query without running
    /// it) or `all` (the default), explain only.
    sections: Option<String>,
    /// `true` (end with the legend: each token printed, with its meaning)
    /// or `false` (the default), explain only.
    legend: Option<String>,
}

/// Split a `projects=a,b` query parameter into names, dropping empty entries so
/// a trailing comma is not an unknown project called "".
pub(crate) fn parse_project_list(raw: Option<&str>) -> Vec<String> {
    raw.map(|s| {
        s.split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    })
    .unwrap_or_default()
}

/// Filter the truncated-node report to symbols that survived the symbol cap
/// (same referential rule as edges: never name a node the response dropped),
/// serialized in `Node.id`'s string encoding.
fn kept_truncated_ids(edges_truncated: &[SymbolId], kept: &HashSet<i64>) -> Vec<String> {
    edges_truncated
        .iter()
        .filter(|sym| kept.contains(&sym.0))
        .map(|sym| sym.0.to_string())
        .collect()
}

/// Render-side instance cap (assembly capping): keep at most `cap` instances
/// per node, REAL ones first.  Sorted by (directory-instance?, object,
/// offset, id): sentinel/containment instances sort last so a truncated list
/// can never misrepresent a code symbol as a directory node, and the
/// definition a renderer looks for stays in the kept prefix.  `cap == 0`
/// disables.  Returns `(kept, truncated, total)` — the total is the result's
/// exact count, not a corpus total.
fn cap_instances(
    mut instances: Vec<NodeSymbolInstance>,
    cap: usize,
) -> (Vec<NodeSymbolInstance>, bool, usize) {
    let total = instances.len();
    if cap == 0 || total <= cap {
        return (instances, false, total);
    }
    let is_directory = |i: &NodeSymbolInstance| {
        matches!(
            i.instance_type,
            index::symbols::InstanceType::Sentinel | index::symbols::InstanceType::Containment
        )
    };
    instances.sort_by(|a, b| {
        (is_directory(a), &a.object_id, a.start_offset, &a.id).cmp(&(
            is_directory(b),
            &b.object_id,
            b.start_offset,
            &b.id,
        ))
    });
    instances.truncate(cap);
    (instances, true, total)
}

#[cfg(test)]
mod tests {
    /// A panic in the engine is answered as an error of the request.
    #[actix_web::test]
    async fn a_panic_is_an_error_of_its_request() {
        let answered = super::unless_it_panics(async {
            if true {
                panic!("Selector should have been added");
            }
            1
        })
        .await;
        assert_eq!(
            answered,
            Err(
                "the engine failed on this query, which is a fault of the engine and not of the \
                 query: Selector should have been added"
                    .to_string()
            )
        );
        assert_eq!(super::unless_it_panics(async { 1 }).await, Ok(1));
    }

    use super::*;

    /// `format=explain` is answered under the same size limit as json: 413
    /// past `MAX_RESPONSE_BYTES`, its own status up to it.
    #[test]
    fn an_explanation_past_the_response_limit_is_413() {
        let at_limit = "x".repeat(MAX_RESPONSE_BYTES);
        let past = "x".repeat(MAX_RESPONSE_BYTES + 1);
        assert_eq!(
            explanation_response(StatusCode::OK, at_limit.clone()).status(),
            StatusCode::OK
        );
        assert_eq!(
            explanation_response(StatusCode::REQUEST_TIMEOUT, at_limit).status(),
            StatusCode::REQUEST_TIMEOUT
        );
        assert_eq!(
            explanation_response(StatusCode::OK, past.clone()).status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        assert_eq!(
            explanation_response(StatusCode::REQUEST_TIMEOUT, past).status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }

    fn inst(id: &str, itype: index::symbols::InstanceType, off: i32) -> NodeSymbolInstance {
        NodeSymbolInstance {
            id: id.to_string(),
            symbol: "1".to_string(),
            object_id: "1".to_string(),
            project_id: "p".to_string(),
            symbol_type: index::symbols::SymbolType::Function,
            instance_type: itype,
            start_offset: off,
            end_offset: off + 1,
            line: None,
        }
    }

    /// THE FULL ANSWER SAYS WHAT THE REPORT SAYS: where each instance is, as a
    /// line.  It gave byte offsets only, and a reader of the JSON had to open
    /// the source and count newlines to say what the markdown says in every
    /// row.
    #[test]
    fn the_full_answer_says_the_line_of_each_instance() {
        use index::symbols::InstanceType::{Declaration, Definition};
        let mut g = Graph::new();
        g.add_node(Node::new(
            index::symbols::SymbolId(1),
            "f".into(),
            vec![
                inst("a", Definition, 19),
                inst("b", Declaration, 6),
                NodeSymbolInstance {
                    object_id: "2".into(),
                    ..inst("c", Declaration, 6)
                },
            ],
            Vec::new(),
            false,
            3,
        ));
        let mut sources = SourceMap::new();
        sources.insert(
            "1".into(),
            b"hello\nint f(void);\nint f(void) { }\n".to_vec(),
        );
        say_lines(&mut g, &sources);

        let json = serde_json::to_value(&g).unwrap();
        let instances = json["nodes"][0]["symbol_instances"].as_array().unwrap();
        assert_eq!(instances[0]["line"], 3);
        assert_eq!(instances[1]["line"], 2);
        // A file whose content is not there has no line to give: the field is
        // absent, not zero.
        assert!(instances[2].get("line").is_none(), "{}", instances[2]);
    }

    /// ...and what each symbol is: its type, which was only on its instances
    /// (and so unknown for a node that shipped none), and whether it is
    /// folded, which was nowhere.
    #[test]
    fn an_edge_says_what_its_references_state() {
        use index::roles::RefKind;

        // The words are the engine's, computed once: no reader of the answer
        // guesses a call from a callback out of the two symbol types.
        let said = Edge::new(SymbolId(1), SymbolId(2), 3, vec!["7".to_string()])
            .with_kinds(vec![RefKind::Calls, RefKind::Reads]);
        assert_eq!(
            serde_json::to_string(&said).unwrap(),
            r#"{"from":"1","to":"2","occurrence_count":3,"from_objects":["7"],"kinds":["calls","reads"]}"#
        );

        // An edge with nothing stated (every edge of an index without roles)
        // is exactly what it was.
        let bare = Edge::new(SymbolId(1), SymbolId(2), 3, vec!["7".to_string()]);
        assert_eq!(
            serde_json::to_string(&bare).unwrap(),
            r#"{"from":"1","to":"2","occurrence_count":3,"from_objects":["7"]}"#
        );

        // A pair whose every row is a relation: an edge, and nothing refers
        // by it.  That is said; an edge that refers says nothing about it.
        let held = Edge::new(SymbolId(1), SymbolId(2), 1, vec!["7".to_string()])
            .with_kinds(vec![RefKind::Holds])
            .with_refers(false);
        assert_eq!(
            serde_json::to_string(&held).unwrap(),
            r#"{"from":"1","to":"2","occurrence_count":1,"from_objects":["7"],"kinds":["holds"],"refers":false}"#
        );
    }

    /// THE BUDGET IS A WARNING OF THE ANSWER.  A statement cut to the
    /// result budget is said by the engine's warning at the statement's
    /// words, in the answer's `warnings` like every other: a reader of the
    /// JSON reads the same sentence the Report prints, and `truncated`,
    /// `total_symbols` stay as they were.  The budget leaves the answer
    /// complete: `incomplete` is not set by it.
    #[test]
    fn the_budget_is_a_warning_of_the_answer() {
        let text = "\"hub\";\ng\"t_*\"";
        let words =
            askld::span::Span::entire(std::sync::Arc::new(text.to_string())).sub_span(7, 13);
        let mut g = Graph::new();
        g.truncated = true;
        g.total_symbols = 5;
        g.add_warnings(vec![askld::diagnostic::Diagnostic::budget(
            words,
            "g\"t_*\"",
            2,
            4,
            false,
            // The ways left to narrow a top-level `g"t_*"`.
            &[
                askld::diagnostic::Narrowing::TypeWord,
                askld::diagnostic::Narrowing::Hide,
                askld::diagnostic::Narrowing::Project,
            ],
        )]);
        let json = serde_json::to_value(&g).unwrap();
        assert_eq!(json["truncated"], true);
        assert_eq!(json["total_symbols"], 5);
        assert!(json.get("incomplete").is_none(), "{json}");
        assert_eq!(
            json["warnings"],
            serde_json::json!([{
                "message": "2 of 4 symbols in `g\"t_*\"` are shown — narrow with a type word \
                            (`func`), `hide(...)`, or `project(...)`",
                "location": {"Span": [7, 13]},
                "line_col": {"Span": [[2, 1], [2, 7]]},
                "path": null,
                "line": "g\"t_*\"",
            }]),
            "{}",
            serde_json::to_string(&json["warnings"]).unwrap()
        );
    }

    #[test]
    fn a_node_says_its_type_and_whether_it_is_folded() {
        use index::symbols::InstanceType::Definition;
        use index::symbols::{SymbolId, SymbolType};
        let from_instances = Node::new(
            SymbolId(1),
            "f".into(),
            vec![inst("a", Definition, 0)],
            Vec::new(),
            false,
            1,
        );
        let json = serde_json::to_value(&from_instances).unwrap();
        assert_eq!(json["symbol_type"], "Function");
        assert_eq!(json["folded"], false);

        let bare = Node::new(SymbolId(2), "g".into(), Vec::new(), Vec::new(), false, 0)
            .of_symbol(SymbolType::Data, true);
        let json = serde_json::to_value(&bare).unwrap();
        assert_eq!(json["symbol_type"], "Data");
        assert_eq!(json["folded"], true);
    }

    #[test]
    fn cap_instances_keeps_real_instances_first_and_reports_the_total() {
        use index::symbols::InstanceType::{Containment, Definition, Sentinel};
        let all = || {
            vec![
                inst("a", Containment, 0),
                inst("b", Sentinel, 5),
                inst("c", Definition, 10),
                inst("d", Definition, 20),
            ]
        };
        // Under the cap: untouched, unsorted, not truncated.
        let (kept, trunc, total) = cap_instances(all(), 10);
        assert!(!trunc);
        assert_eq!((kept.len(), total), (4, 4));
        assert_eq!(kept[0].id, "a", "no cap hit => original order preserved");

        // Capped: the DEFINITIONS survive, the directory instances drop —
        // a truncated list must never turn a code symbol into a directory
        // node or lose the definition the renderer looks for.
        let (kept, trunc, total) = cap_instances(all(), 2);
        assert!(trunc);
        assert_eq!(total, 4);
        let ids: Vec<&str> = kept.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["c", "d"]);

        // cap == 0 disables.
        let many = vec![inst("x", Definition, 0), inst("y", Definition, 1)];
        let (kept, trunc, _) = cap_instances(many, 0);
        assert!(!trunc);
        assert_eq!(kept.len(), 2);
    }

    /// One row of the engine's answer: `usage` (symbol 4) of the fixture of
    /// `kept_comments_test`, its instance `id` of type `itype` at `start`.
    fn row(
        id: i64,
        itype: index::symbols::InstanceType,
        start: i32,
        end: i32,
        statement: bool,
    ) -> index::db_diesel::SelectionNode {
        use index::models_diesel::{Object, Project, Symbol, SymbolInstance};
        use std::ops::Bound::{Excluded, Included};
        index::db_diesel::SelectionNode {
            symbol: Symbol {
                id: 4,
                name: "usage".into(),
                symbol_path: "usage".into(),
                project_id: 1,
                symbol_type: index::symbols::SymbolType::Function as i32,
                symbol_scope: Some(1),
                leaf_name: "usage".into(),
                layer: 1,
                folded: false,
            },
            symbol_instance: SymbolInstance {
                id,
                symbol: 4,
                object_id: 3,
                offset_range: (Included(start), Excluded(end)),
                instance_type: itype as i32,
                layer: 1,
                nesting_level: 0,
                dfs_enter: 0,
                dfs_exit: 0,
                name_range: None,
                signature_range: None,
                content_range: None,
            },
            object: Object {
                id: 3,
                project_id: 1,
                module_path: "x.c".into(),
                filesystem_path: "/x.c".into(),
                filetype: "cc".into(),
                content_hash: "hx".into(),
                layer: 1,
            },
            project: Project {
                id: 1,
                project_name: "p".into(),
                root_path: "/".into(),
                upload_status: "done".into(),
                root_layer_id: 1,
            },
            // A comment kept with its symbol names no statement.
            query_statements: if statement {
                vec![index::db_diesel::QueryStatementRange {
                    start: 0,
                    end: 13,
                    text: "func(\"usage\")".into(),
                    symbols_limit: None,
                    listing_limit: None,
                }]
            } else {
                vec![]
            },
        }
    }

    /// The engine's answer of `func("usage") { "helper" }`: the definition
    /// its statement kept, and the comment kept with the symbol.
    fn kept_with_its_comment(comments_cut: bool) -> ExecutionResult {
        use index::symbols::InstanceType::{Definition, Documentation};
        ExecutionResult::new(
            askld::cfg::NodeList(
                [
                    row(50, Definition, 19, 49, true),
                    row(52, Documentation, 0, 18, false),
                ]
                .into_iter()
                .collect(),
            ),
            askld::cfg::EdgeList::new(),
            askld::cfg::HasEdgeList::new(),
            Vec::new(),
            Vec::new(),
            askld::statement::Shown::all([4]),
            comments_cut,
        )
    }

    /// A KEPT SYMBOL KEEPS ITS COMMENTS (unit BC) in the full answer: the
    /// node lists the comment beside the definition, `total_instances`
    /// counts both (the instances THIS answer holds, DECISIONS 4h), and the
    /// node names the statement that kept it.
    #[test]
    fn a_node_lists_its_comment_and_counts_it() {
        let g = assemble_with(10, kept_with_its_comment(false));
        let json = serde_json::to_value(&g).unwrap();
        let node = &json["nodes"][0];
        let mut types: Vec<String> = node["symbol_instances"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["instance_type"].as_str().unwrap().to_string())
            .collect();
        types.sort();
        assert_eq!(types, vec!["definition", "documentation"], "{node}");
        assert_eq!(node["total_instances"], 2);
        assert_eq!(node["instances_truncated"], false);
        assert_eq!(node["query_statements"].as_array().unwrap().len(), 1);

        // Under a listing cap of one, the definition is kept and the node
        // says so; the total is still both.
        let g = assemble_with(1, kept_with_its_comment(false));
        let json = serde_json::to_value(&g).unwrap();
        assert_eq!(json["nodes"][0]["total_instances"], 2);
        assert_eq!(json["nodes"][0]["instances_truncated"], true);
    }

    /// Past the bound of the comments' read, every node may lack a comment:
    /// it says its list is truncated, and the instances endpoint pages the
    /// rest.
    #[test]
    fn a_cut_read_of_the_comments_truncates_every_node() {
        let g = assemble_with(10, kept_with_its_comment(true));
        let json = serde_json::to_value(&g).unwrap();
        assert_eq!(json["nodes"][0]["instances_truncated"], true);
        assert_eq!(json["nodes"][0]["total_instances"], 2);
    }

    /// The body view of a function kept through a required child shows its
    /// comment, before its code.
    #[test]
    fn the_body_of_a_kept_symbol_shows_its_comment_before_its_code() {
        let g = assemble_with(10, kept_with_its_comment(false));
        let mut sources = SourceMap::new();
        sources.insert(
            "3".into(),
            b"/* Print usage. */\nvoid usage(void) { helper(); }\n".to_vec(),
        );
        let md = render_markdown(
            r#"func("usage") { "helper" }"#,
            &g,
            &sources,
            Projection::Body,
        );
        // The fenced body, after the signature line.
        let body = &md[md.find("```c\n").expect(&md)..];
        assert!(
            body.starts_with("```c\n/* Print usage. */\nvoid usage(void) { helper(); }\n```"),
            "{md}"
        );
    }

    #[test]
    fn kept_truncated_ids_drops_symbols_the_cap_dropped() {
        let truncated = vec![SymbolId::new(5), SymbolId::new(7)];
        let kept: HashSet<i64> = [5i64, 6].into_iter().collect();
        assert_eq!(
            kept_truncated_ids(&truncated, &kept),
            vec!["5".to_string()],
            "a truncated node the symbol cap dropped must not be reported"
        );
    }

    fn root(id: i64, name: &str) -> RootLayer {
        RootLayer {
            id,
            project_id: id as i32,
            name: name.to_string(),
            hash: vec![id as u8; 32],
        }
    }

    fn roots() -> Vec<RootLayer> {
        vec![root(1, "linux"), root(2, "rdma-core"), root(3, "ucx")]
    }

    #[test]
    fn no_narrowing_keeps_every_root() {
        let kept = narrow_roots(roots(), &[]).unwrap();
        assert_eq!(kept, roots(), "an absent `projects` must not narrow");
    }

    #[test]
    fn narrowing_keeps_the_named_roots_in_load_order() {
        let kept = narrow_roots(roots(), &["ucx".to_string(), "linux".to_string()]).unwrap();
        let names: Vec<&str> = kept.iter().map(|r| r.name.as_str()).collect();
        // Load order, not argument order: roots are sorted by layer id, and
        // `EphContext::rooted` sorts them again — the request cannot reorder
        // visibility.
        assert_eq!(names, vec!["linux", "ucx"]);
    }

    #[test]
    fn an_unknown_project_is_an_error_naming_what_exists() {
        let err = narrow_roots(roots(), &["lnux".to_string()]).unwrap_err();
        let QueryError::Request(msg) = err else {
            panic!("an unknown project must be a client error");
        };
        assert!(msg.contains("lnux"), "must name the unknown project: {msg}");
        assert!(
            msg.contains("linux") && msg.contains("rdma-core") && msg.contains("ucx"),
            "must list what is indexed: {msg}"
        );
    }

    #[test]
    fn one_bad_name_among_good_ones_still_errors() {
        // Narrowing to {linux, nope} must not quietly answer over linux
        // alone: the caller asked a question about a project that is not
        // there, and an answer would look like "no matches".
        let err = narrow_roots(roots(), &["linux".to_string(), "nope".to_string()]).unwrap_err();
        assert!(matches!(err, QueryError::Request(_)));
    }

    #[test]
    fn project_list_splits_trims_and_drops_blanks() {
        assert_eq!(parse_project_list(None), Vec::<String>::new());
        assert_eq!(parse_project_list(Some("")), Vec::<String>::new());
        assert_eq!(
            parse_project_list(Some("linux, rdma-core ,")),
            vec!["linux".to_string(), "rdma-core".to_string()],
            "a trailing comma must not become a project named \"\""
        );
    }

    /// A QUERY NESTED TOO DEEP IS ANSWERED LIKE ANY PARSE ERROR.  It used to
    /// be no answer at all (the stack overflowed and the process aborted);
    /// now `parse` returns an error, and that error travels to both clients
    /// the way every parse error does: 400 with the usual body from `/query`,
    /// the `# Error` report from the MCP tool.
    #[actix_web::test]
    async fn a_query_nested_too_deep_is_answered_as_a_parse_error() {
        let limit = askld::parser::MAX_NESTING_DEPTH;
        let deep = "{".repeat(limit + 1);
        let said = format!(
            "nested too deeply: `{{ }}` and `( )`, counted together, may nest at most {limit} \
             levels deep"
        );
        let refused = || QueryError::Parse(parse(&deep).unwrap_err());

        // `/query`: JSON.
        let response = refused().into_http_response(false);
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .unwrap();
        let body: ErrorResponse = serde_json::from_slice(&body).unwrap();
        assert!(body.message.contains(&said), "{}", body.message);
        assert_eq!(
            body.line_col,
            crate::api::types::LineColLocation::Pos((1, limit + 2))
        );

        // `/query?format=markdown`.
        let response = refused().into_http_response(true);
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        assert!(
            body.starts_with("# Error\n```text\n") && body.contains(&said),
            "{body}"
        );

        // The MCP `askl_run` tool.
        let report = refused().to_markdown();
        assert!(
            report.starts_with("# Error\n```text\n") && report.contains(&said),
            "{report}"
        );
    }

    /// `format=explain` is a format beside the other two, and an unknown
    /// one is refused with the three named.
    #[test]
    fn explain_is_a_format() {
        assert_eq!(Format::from_name(None), Ok(Format::Json));
        assert_eq!(Format::from_name(Some("json")), Ok(Format::Json));
        assert_eq!(Format::from_name(Some("markdown")), Ok(Format::Markdown));
        assert_eq!(Format::from_name(Some("md")), Ok(Format::Markdown));
        assert_eq!(Format::from_name(Some("explain")), Ok(Format::Explain));
        assert_eq!(
            Format::from_name(Some("yaml")),
            Err("unknown format 'yaml'; expected 'json', 'markdown' or 'explain'".to_string())
        );
    }

    /// `sections=` is `ir` or `all` (absent: `all`); any other value, `plan`
    /// among them, is a 400 naming both.
    #[actix_web::test]
    async fn sections_is_ir_or_all_and_anything_else_is_a_400() {
        let opts = |q: &str| web::Query::<QueryOpts>::from_query(q).unwrap().into_inner();
        assert_eq!(sections(&opts("format=explain")).ok(), Some(Sections::All));
        assert_eq!(
            sections(&opts("format=explain&sections=all")).ok(),
            Some(Sections::All)
        );
        assert_eq!(
            sections(&opts("format=explain&sections=ir")).ok(),
            Some(Sections::Ir)
        );
        for other in ["plan", "probes"] {
            let Err(response) = sections(&opts(&format!("format=explain&sections={other}"))) else {
                panic!("`{other}` must be refused");
            };
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let body = actix_web::body::to_bytes(response.into_body())
                .await
                .unwrap();
            assert_eq!(
                std::str::from_utf8(&body).unwrap(),
                format!("unknown sections '{other}'; expected 'ir' or 'all'")
            );
        }
    }

    /// `legend=` is `true` or `false` (absent: `false`); any other value is
    /// a 400 naming both.
    #[actix_web::test]
    async fn legend_is_true_or_false_and_anything_else_is_a_400() {
        let opts = |q: &str| web::Query::<QueryOpts>::from_query(q).unwrap().into_inner();
        assert_eq!(legend(&opts("format=explain")).ok(), Some(Legend::Off));
        assert_eq!(
            legend(&opts("format=explain&legend=false")).ok(),
            Some(Legend::Off)
        );
        assert_eq!(
            legend(&opts("format=explain&legend=true")).ok(),
            Some(Legend::On)
        );
        for other in ["yes", "1"] {
            let Err(response) = legend(&opts(&format!("format=explain&legend={other}"))) else {
                panic!("`{other}` must be refused");
            };
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let body = actix_web::body::to_bytes(response.into_body())
                .await
                .unwrap();
            assert_eq!(
                std::str::from_utf8(&body).unwrap(),
                format!("unknown legend '{other}'; expected 'true' or 'false'")
            );
        }
    }

    /// `legend=true` adds the `legend:` section after the explanation;
    /// `legend=false` and no `legend=` do not.  A query refused before its
    /// IR printed no token, and has no legend.
    #[test]
    fn the_legend_is_added_on_request() {
        let opts = |q: &str| web::Query::<QueryOpts>::from_query(q).unwrap().into_inner();
        let text_of_query = "\"main\" { \"a\" }";
        let (_, plain) = explain_ir(text_of_query, Legend::Off);
        assert!(!plain.contains("legend:"), "{plain}");
        for q in [
            "format=explain&sections=ir",
            "format=explain&sections=ir&legend=false",
        ] {
            let (status, text) = explain_ir(text_of_query, legend(&opts(q)).ok().unwrap());
            assert_eq!(status, StatusCode::OK);
            assert_eq!(text, plain, "{q}");
        }
        let on = legend(&opts("format=explain&sections=ir&legend=true"))
            .ok()
            .unwrap();
        let (status, text) = explain_ir(text_of_query, on);
        assert_eq!(status, StatusCode::OK);
        let (before, legend) = text.split_once("\nlegend:\n").expect("a legend");
        assert_eq!(before, plain, "{text}");
        assert!(legend.contains("     op    statement "), "{legend}");
        assert!(legend.contains("     key   edge= "), "{legend}");

        let (_, refused) = explain_ir("\"a\";\nfunc", Legend::On);
        assert!(refused.starts_with("error:\n"), "{refused}");
        assert!(!refused.contains("legend:"), "{refused}");
    }

    /// `sections=ir` is answered from the parse alone ([`explain_ir`] is
    /// given no database): the IR block of a query that parses and is not
    /// refused, whatever its run would do; the error alone, with the status
    /// the other formats answer it with, for one that does not parse or is
    /// refused.
    #[test]
    fn the_ir_is_answered_from_the_parse_alone() {
        let (status, text) = explain_ir("\"main\" { \"a\" }", Legend::Off);
        assert_eq!(status, StatusCode::OK);
        assert!(text.starts_with("== IR ==\n%1 = statement "), "{text}");
        assert!(text.ends_with("core %1 %2 lines=%3\n"), "{text}");

        // It would fail while executing: it is not run.
        let (status, text) = explain_ir(r#"loc("nonexistent_file.c", 1)"#, Legend::Off);
        assert_eq!(status, StatusCode::OK);
        assert!(text.starts_with("== IR ==\n"), "{text}");
        assert!(!text.contains("error:"), "{text}");

        let (status, text) = explain_ir("\"a\" {", Legend::Off);
        assert_eq!(
            status,
            QueryError::Parse(parse("\"a\" {").unwrap_err()).status()
        );
        assert!(text.starts_with("error:\n     "), "{text}");
        assert!(text.contains(SYNTAX_HINT), "{text}");

        let refused = "\"a\";\nfunc";
        let (status, text) = explain_ir(refused, Legend::Off);
        assert_eq!(
            status,
            QueryError::Exec(parse("\"a\" {").unwrap_err()).status()
        );
        assert!(text.starts_with("error:\n     "), "{text}");
        assert!(text.contains("starts from nothing definite"), "{text}");
    }

    /// An explanation answers an error with the status the other formats
    /// answer it with, and a query that does not parse is explained by its
    /// error alone, with the hint the report gives.
    #[actix_web::test]
    async fn an_explained_error_has_the_status_of_the_other_formats() {
        let parse_error = || QueryError::Parse(parse("\"a\" {").unwrap_err());
        let errors = [
            parse_error(),
            QueryError::Exec(parse("\"a\" {").unwrap_err()),
            QueryError::Timeout(parse("\"a\" {").unwrap_err()),
            QueryError::Storage("down".to_string()),
            QueryError::Request("unknown project(s): x".to_string()),
        ];
        for err in errors {
            let status = err.status();
            for markdown in [false, true] {
                let again = match &err {
                    QueryError::Parse(e) => QueryError::Parse(e.clone()),
                    QueryError::Exec(e) => QueryError::Exec(e.clone()),
                    QueryError::Timeout(e) => QueryError::Timeout(e.clone()),
                    QueryError::Storage(m) => QueryError::Storage(m.clone()),
                    QueryError::Request(m) => QueryError::Request(m.clone()),
                };
                assert_eq!(again.into_http_response(markdown).status(), status);
            }
        }
        let text = refused_in(&parse_error().to_text(), Sections::All);
        assert!(text.starts_with("askl explain\n\nerror:\n     "), "{text}");
        assert!(text.contains(SYNTAX_HINT), "{text}");
    }

    /// A STATEMENT TOO LONG IS ANSWERED LIKE ANY PARSE ERROR.  It used to be
    /// no answer at all (the stack overflowed where its predicates were
    /// folded into SQL, and the process aborted); now `parse` returns an
    /// error, which travels to both clients the way every parse error does.
    #[actix_web::test]
    async fn a_statement_too_long_is_answered_as_a_parse_error() {
        let limit = askld::parser::MAX_STATEMENT_TERMS;
        let long = vec!["\"a\""; limit + 1].join(" or ");
        let said = format!("too many terms: a statement may hold at most {limit} terms");
        let refused = || QueryError::Parse(parse(&long).unwrap_err());

        // `/query`: JSON.  The error is the first term past the limit.
        let response = refused().into_http_response(false);
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .unwrap();
        let body: ErrorResponse = serde_json::from_slice(&body).unwrap();
        assert!(body.message.contains(&said), "{}", body.message);
        let start = "\"a\" or ".len() * limit + 1;
        assert_eq!(
            body.line_col,
            crate::api::types::LineColLocation::Span((1, start), (1, start + 3))
        );

        // `/query?format=markdown`.
        let response = refused().into_http_response(true);
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        assert!(
            body.starts_with("# Error\n```text\n") && body.contains(&said),
            "{body}"
        );

        // The MCP `askl_run` tool.
        let report = refused().to_markdown();
        assert!(
            report.starts_with("# Error\n```text\n") && report.contains(&said),
            "{report}"
        );
    }
}

#[derive(Debug, Deserialize)]
pub struct SourceRangeQuery {
    start_offset: Option<i64>,
    end_offset: Option<i64>,
}

#[get["/source/{file_id}"]]
pub async fn file(
    data: web::Data<AsklData>,
    file_id: web::Path<FileId>,
    range: web::Query<SourceRangeQuery>,
) -> impl Responder {
    let _source = tracing::info_span!("source").entered();

    let file_id = *file_id;

    debug!("Received request for file: {}", file_id);
    if let Ok(source) = data.cfg.index.get_file_contents(file_id).await {
        let content = source.into_bytes();
        match slice_content(content, range.start_offset, range.end_offset) {
            Ok(slice) => HttpResponse::Ok().body(slice),
            Err(response) => response,
        }
    } else {
        HttpResponse::NotFound().body("File not found")
    }
}

fn slice_content(
    content: Vec<u8>,
    start_offset: Option<i64>,
    end_offset: Option<i64>,
) -> Result<Vec<u8>, HttpResponse> {
    let len = content.len();
    let start = start_offset.unwrap_or(0);
    let end = end_offset.unwrap_or(len as i64);
    if start < 0 || end < 0 {
        return Err(HttpResponse::BadRequest().body("Offsets must be non-negative"));
    }
    let start = start as usize;
    let end = end as usize;
    if start > end || end > len {
        return Err(HttpResponse::BadRequest().body("Invalid offset range"));
    }
    Ok(content[start..end].to_vec())
}
