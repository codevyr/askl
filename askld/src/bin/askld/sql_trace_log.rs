//! The server's SQL trace log (`ASKL_SQL_TRACE_LOG`, off by default).
//!
//! With the switch on, every request to `/query` and to the three "load
//! more" endpoints runs under the SQL trace of
//! [`index::db_diesel::sql_trace`], and when it is done the statements it
//! issued are written to standard error, which is the server's log.  It is
//! how the kernel plan corpus (`perf/plans.py`) learns, on a deployed
//! server, which statements a query sends and with which binds.
//!
//! ## The lines
//!
//! One request is written as one block of lines, all at once (concurrent
//! requests never interleave inside a block), each line [`LINE_TAG`]
//! followed by one JSON object:
//!
//! ```text
//! ASKL_SQL_TRACE {"request":7,"endpoint":"/query","text":"project(\"linux\") \"kfree\" { }","elapsed_ms":41.2,"statements":2}
//! ASKL_SQL_TRACE {"request":7,"seq":0,"path":"cached_read","branch":"plain","outcome":"miss","sent":true,"limit":1001,"ordered":false,"rows":1001,"cut":"unordered","time_us":18342,"sql":"SELECT …","binds":[{"type":"int8[]","value":"ARRAY[449]"}]}
//! ASKL_SQL_TRACE {"request":7,"seq":1,…}
//! ```
//!
//! The first line of a block is the request: a number counted from 0 since
//! start-up, the endpoint, the request text (the body of a `/query`, the
//! path and query string of a GET), the time the traced part took
//! (`elapsed_ms`: the request's wall time from the start of the trace to
//! the response, statements and everything else), and how many statement
//! lines follow.  Then one line per statement in the order
//! they were issued: its path (`cached_read`, `direct_load`,
//! `layer_populate`, `fetch_more`), for a cached read its branch and whether
//! the result cache answered it (`sent` is false only for a hit), for a read
//! that can be cut its `limit`, whether the select that `LIMIT` closes has
//! an `ORDER BY` (`ordered`), and the `rows` it returned against it (all
//! three null otherwise), `cut` (`"ordered"`, `"unordered"`, or null when the read was
//! not cut: it returned fewer rows than its limit, or has none),
//! `time_us`, how long the engine waited for the statement in microseconds
//! (`SqlRecord::took_us`: a cache hit is near zero; null for a statement
//! whose future never finished), the SQL
//! text with `$n` placeholders, and the binds in placeholder order with
//! their Postgres types and their values as SQL literals.  An `unordered`
//! read returned an arbitrary subset: its select has no `ORDER BY`.
//! Statements of one request run concurrently, so their times add up to
//! more than `elapsed_ms` when they overlap.
//!
//! The response to a traced request carries its number in the header
//! [`REQUEST_HEADER`] (`x-askl-trace-request: 7`), so a client finds its own
//! block in the log, and knows when that block did not reach the log whole
//! (fewer statement lines than its first line says) or at all: the log
//! driver between standard error and the reader may drop lines (journald
//! rate-limits).
//!
//! The binds are the request's data: names, ids, path patterns.  The log is
//! not for a deployment whose queries are private.
//!
//! ## Off
//!
//! The switch is read once, at start-up, into [`crate::api::types::AsklData`]
//! as an `Option<SqlTraceLog>`.  With `None`, [`traced`] is the request's
//! future itself: no trace scope is installed, nothing is rendered, nothing
//! is written, and the sites that record statements find no collector (one
//! task-local lookup each, as without this module).

use std::future::Future;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use actix_web::http::header::{HeaderName, HeaderValue};
use actix_web::HttpResponse;
use index::db_diesel::sql_trace::{SqlRecord, SqlTrace};
use serde_json::{json, Value};

/// What every line of the log starts with.
pub const LINE_TAG: &str = "ASKL_SQL_TRACE ";

/// The response header that names the request's block in the log: its
/// `request` number.  Sent only when the log is on.
pub const REQUEST_HEADER: &str = "x-askl-trace-request";

/// Where the traced requests are written, and their count.
pub struct SqlTraceLog {
    next_request: AtomicU64,
    sink: Mutex<Box<dyn Write + Send>>,
}

impl SqlTraceLog {
    /// A log that writes to `sink`.
    pub fn new(sink: Box<dyn Write + Send>) -> Self {
        Self {
            next_request: AtomicU64::new(0),
            sink: Mutex::new(sink),
        }
    }

    /// The server's log: standard error.
    pub fn stderr() -> Self {
        Self::new(Box::new(std::io::stderr()))
    }

    async fn run<F: Future<Output = HttpResponse>>(
        &self,
        endpoint: &str,
        text: &str,
        fut: F,
    ) -> HttpResponse {
        let trace = SqlTrace::new();
        let started = Instant::now();
        let out = trace.scope(fut).await;
        let elapsed = started.elapsed();
        let request = self.next_request.fetch_add(1, Ordering::Relaxed);
        let block = lines(request, endpoint, text, elapsed, &trace.records());
        {
            let mut sink = self.sink.lock().unwrap_or_else(|e| e.into_inner());
            // A log that cannot be written must not fail the request.
            let _ = sink.write_all(block.as_bytes());
            let _ = sink.flush();
        }
        let mut out = out;
        out.headers_mut().insert(
            HeaderName::from_static(REQUEST_HEADER),
            HeaderValue::from(request),
        );
        out
    }
}

/// Run one request's future, under the SQL trace and logged when `log` is
/// `Some`, as itself when it is `None`.
/// `text` names the request in the log; it is only called when the log is
/// on.
pub async fn traced<F: Future<Output = HttpResponse>>(
    log: Option<&SqlTraceLog>,
    endpoint: &str,
    text: impl FnOnce() -> String,
    fut: F,
) -> HttpResponse {
    match log {
        None => fut.await,
        Some(log) => log.run(endpoint, &text(), fut).await,
    }
}

fn line(object: Value) -> String {
    format!("{LINE_TAG}{object}\n")
}

/// The block of lines one request is logged as (see the module's
/// documentation).  Every line ends with a newline.
pub fn lines(
    request: u64,
    endpoint: &str,
    text: &str,
    elapsed: Duration,
    records: &[SqlRecord],
) -> String {
    let mut out = line(json!({
        "request": request,
        "endpoint": endpoint,
        "text": text,
        "elapsed_ms": elapsed.as_secs_f64() * 1000.0,
        "statements": records.len(),
    }));
    for (seq, record) in records.iter().enumerate() {
        let binds: Vec<Value> = record
            .binds
            .iter()
            .map(|b| json!({ "type": b.sql_type, "value": b.value }))
            .collect();
        out.push_str(&line(json!({
            "request": request,
            "seq": seq,
            "path": record.path.word(),
            "branch": record.cache.map(|c| c.branch.word()),
            "outcome": record.cache.map(|c| c.outcome.word()),
            "sent": record.was_sent(),
            "limit": record.limit.map(|l| l.limit.get()),
            "ordered": record.limit.map(|l| l.ordered),
            "rows": record.limit.and_then(|l| l.rows),
            "cut": record.cut().map(|c| c.word()),
            "time_us": record.took_us,
            "sql": record.sql,
            "binds": binds,
        })));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::HttpResponse;
    use index::db_diesel::sql_trace::{
        is_on, CacheBranch, CacheOutcome, CacheUse, ReadLimit, SqlBind, SqlPath, TracedLimit,
    };
    use std::sync::Arc;

    /// A sink the test can read back.
    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);

    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Buffer {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    fn record(
        path: SqlPath,
        cache: Option<CacheUse>,
        sql: &str,
        binds: &[(&str, &str)],
    ) -> SqlRecord {
        SqlRecord {
            path,
            cache,
            sql: sql.to_string(),
            binds: binds
                .iter()
                .map(|(t, v)| SqlBind {
                    sql_type: t.to_string(),
                    value: v.to_string(),
                })
                .collect(),
            rendered: String::new(),
            limit: None,
            issuer: None,
            took_us: None,
        }
    }

    fn parse(block: &str) -> Vec<Value> {
        block
            .lines()
            .map(|l| {
                let json = l
                    .strip_prefix(LINE_TAG)
                    .unwrap_or_else(|| panic!("a line without the tag: {l}"));
                serde_json::from_str(json).unwrap()
            })
            .collect()
    }

    #[test]
    fn a_request_is_one_header_line_then_one_line_per_statement() {
        let records = vec![
            SqlRecord {
                took_us: Some(12),
                ..record(
                    SqlPath::CachedRead,
                    Some(CacheUse {
                        branch: CacheBranch::Persistent,
                        outcome: CacheOutcome::Hit,
                    }),
                    "SELECT $1, $2",
                    &[("int8[]", "ARRAY[1,2]"), ("text", "'it''s'")],
                )
            },
            record(SqlPath::LayerPopulate, None, "BEGIN", &[]),
            SqlRecord {
                limit: Some(TracedLimit {
                    limit: ReadLimit::rows(3),
                    ordered: false,
                    rows: Some(3),
                }),
                ..record(
                    SqlPath::FetchMore,
                    None,
                    "SELECT a FROM t LIMIT $1",
                    &[("int8", "3")],
                )
            },
            SqlRecord {
                limit: Some(TracedLimit {
                    limit: ReadLimit::rows(3),
                    ordered: true,
                    rows: Some(2),
                }),
                ..record(
                    SqlPath::DirectLoad,
                    None,
                    "SELECT a FROM t ORDER BY a LIMIT $1",
                    &[("int8", "3")],
                )
            },
        ];
        let block = lines(
            7,
            "/query",
            "project(\"linux\")\n\"kfree\" { }",
            Duration::from_millis(41),
            &records,
        );
        assert!(block.ends_with('\n'));
        let lines = parse(&block);
        assert_eq!(lines.len(), 5, "{block}");
        assert_eq!(
            lines[0],
            json!({
                "request": 7,
                "endpoint": "/query",
                "text": "project(\"linux\")\n\"kfree\" { }",
                "elapsed_ms": 41.0,
                "statements": 4,
            })
        );
        assert_eq!(
            lines[1],
            json!({
                "request": 7,
                "seq": 0,
                "path": "cached_read",
                "branch": "persistent",
                "outcome": "hit",
                "sent": false,
                "limit": null,
                "ordered": null,
                "rows": null,
                "cut": null,
                "time_us": 12,
                "sql": "SELECT $1, $2",
                "binds": [
                    {"type": "int8[]", "value": "ARRAY[1,2]"},
                    {"type": "text", "value": "'it''s'"},
                ],
            })
        );
        assert_eq!(
            lines[2],
            json!({
                "request": 7,
                "seq": 1,
                "path": "layer_populate",
                "branch": null,
                "outcome": null,
                "sent": true,
                "limit": null,
                "ordered": null,
                "rows": null,
                "cut": null,
                "time_us": null,
                "sql": "BEGIN",
                "binds": [],
            })
        );
        // A read that can be cut: its limit, what it returned, and whether
        // it was cut (here: as many rows as the limit, no ORDER BY).
        assert_eq!(
            (
                &lines[3]["limit"],
                &lines[3]["ordered"],
                &lines[3]["rows"],
                &lines[3]["cut"]
            ),
            (&json!(3), &json!(false), &json!(3), &json!("unordered"))
        );
        // Fewer rows than the limit: not cut, ordered or not.
        assert_eq!(
            (
                &lines[4]["limit"],
                &lines[4]["ordered"],
                &lines[4]["rows"],
                &lines[4]["cut"]
            ),
            (&json!(3), &json!(true), &json!(2), &Value::Null)
        );
    }

    /// What a handler answers, with whether it saw a trace in scope.
    fn answer_seeing_whether_on() -> HttpResponse {
        HttpResponse::Ok().body(if is_on() { "on" } else { "off" })
    }

    async fn body_text(response: HttpResponse) -> String {
        let bytes = actix_web::body::to_bytes(response.into_body()).await;
        String::from_utf8(bytes.unwrap().to_vec()).unwrap()
    }

    #[tokio::test]
    async fn on_the_request_runs_under_a_trace_and_is_written_once_done() {
        let buffer = Buffer::default();
        let log = SqlTraceLog::new(Box::new(buffer.clone()));
        let query = diesel::sql_query("SELECT 1");
        for _ in 0..2 {
            let response = traced(Some(&log), "/query", || "\"kfree\"".to_string(), async {
                index::db_diesel::sql_trace::record(SqlPath::DirectLoad, &query);
                assert!(buffer.text().is_empty() || buffer.text().lines().count() == 2);
                answer_seeing_whether_on()
            })
            .await;
            assert_eq!(body_text(response).await, "on");
        }
        let lines = parse(&buffer.text());
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0]["request"], 0);
        assert_eq!(lines[1]["sql"], "SELECT 1");
        assert_eq!(lines[1]["path"], "direct_load");
        assert_eq!(lines[2]["request"], 1);
    }

    /// The response names its block (`REQUEST_HEADER`): a client finds its
    /// own request in the log by number, and can tell a block that did not
    /// reach the log whole from an earlier request's.
    #[tokio::test]
    async fn on_the_response_names_its_block_in_the_log() {
        let buffer = Buffer::default();
        let log = SqlTraceLog::new(Box::new(buffer.clone()));
        for want in 0..3u64 {
            let response = traced(Some(&log), "/query", || "\"kfree\"".to_string(), async {
                HttpResponse::NotFound().finish()
            })
            .await;
            let header = response
                .headers()
                .get(REQUEST_HEADER)
                .unwrap_or_else(|| panic!("no {REQUEST_HEADER} header"));
            assert_eq!(header.to_str().unwrap(), want.to_string());
            assert_eq!(response.status(), actix_web::http::StatusCode::NOT_FOUND);
            let last = parse(&buffer.text()).pop().unwrap();
            assert_eq!(last["request"], want);
        }
    }

    /// Off is `None`, decided at start-up: the request is its own future,
    /// with no trace in scope, and nothing is written, whatever the
    /// environment says by the time the request comes.
    #[tokio::test]
    async fn off_no_trace_is_in_scope_and_nothing_is_written() {
        let buffer = Buffer::default();
        let _unused = SqlTraceLog::new(Box::new(buffer.clone()));
        let response = traced(
            None,
            "/query",
            || panic!("the request is not named when the log is off"),
            async { answer_seeing_whether_on() },
        )
        .await;
        assert!(response.headers().get(REQUEST_HEADER).is_none());
        assert_eq!(body_text(response).await, "off");
        assert!(buffer.text().is_empty());
    }
}
