//! Golden answers: every query the test suite runs through the `run_query*`
//! funnels of [`crate::test_util`] is also compared with a recorded file.
//!
//! A refactoring that claims to change nothing must leave, for every such
//! query, the same canonical answer, the same multiset of SQL with its bind
//! types and values, and the same input hash for every layer activation.
//! The tests keep their own assertions; this is a second, differential check
//! underneath all of them.
//!
//! ## Files
//!
//! One file per test, `askld/golden/<module path>/<test>.golden`, named
//! after the thread the test harness runs the test on (libtest names it
//! with the test's path).  A test that runs several queries holds them in
//! the order it runs them.  The SQL texts are long and repeat across tests,
//! so each distinct text is stored once in `askld/golden/sql.dict`, keyed by
//! a hash the per-test files cite.
//!
//! ## Modes (`ASKL_GOLDEN`)
//!
//! - unset or `check`: a query whose canonical form differs from the file,
//!   or that has no file, fails its test with a diff and the command that
//!   re-records it.
//! - `record`: the files of the tests that run are rewritten (at process
//!   exit); `sql.dict` and `params.kinds` keep exactly the entries some file
//!   cites.  Refused when `CI` is set.
//!
//! At process exit, a run that was not filtered (no test name, no `--skip`,
//! no `--ignored`) checks that every file belongs to a test that ran a
//! query, and every test ran as many queries as its file holds; `check`
//! fails the run on a stale file, `record` deletes it.
//!
//! ## What is canonical, and what is left out
//!
//! The suite runs in parallel against shared fixture databases, so:
//!
//! - ephemeral ids (negative; sequences every test shares) are named by
//!   what they are, looked up after the query in the database ([`Canon`]):
//!   a root shard by its key (root identity and verb inputs); a selection
//!   or layer shard, whose key folds its parent's id, by the names of its
//!   parent and its root shard; a row by its layer and its content;
//! - an id in a bind that two kinds of row share is settled by the other
//!   elements of the bind's array, else by `params.kinds` (the kind each
//!   statement parameter was seen to hold over the whole suite), and only
//!   where neither says anything by what the answer holds it as;
//! - arrays holding ephemeral ids are sorted (their order followed the ids);
//!   an ephemeral instance's depth-first numbers are left out (among
//!   siblings they follow the ids);
//! - in the SQL of a query whose answer says it was cut, ephemeral rows are
//!   named by kind only (`I*`): which of them a cut read stops at follows
//!   their ids;
//! - the SQL is a sorted multiset; cache hit or miss is not recorded (the
//!   cache's history decides it), the branch is, and so is whether a read
//!   was cut (`cut ordered` / `cut unordered` after its path: it returned as
//!   many rows as its limit, see `sql_trace::SqlRecord::cut`);
//! - a layer's populate transaction runs only for the first test that needs
//!   the layer, so its statements are left out, as is the LRU touch of the
//!   layers found; a layer activation is recorded by its role, its root, its
//!   truncated flag and its name, not by whether it was created.
//!
//! What a golden file therefore does NOT protect: the SQL inside a layer's
//! populate transaction (its content is protected only through what the
//! answer and later reads see of the layer), whether a layer was created or
//! found, cache hits, the order of statements and of answer items, the
//! extra key material of a selection shard (`layer {}` rows that reference
//! ephemeral ids), which ephemeral rows a cut query's later reads bind, the
//! depth-first numbers of ephemeral instances, queries run outside the
//! funnels.

use crate::command::LayerActivation;
use crate::execution_context::ProbeActivation;
use crate::statement::ExecutionResult;
use index::db_diesel::sql_trace::{eph_catalogue, EphRow, SqlBind, SqlPath, SqlRecord};
use index::db_diesel::Index;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, Once};

/// The canary layer id: a fixed constant, not a sequence value.
const CANARY_LAYER: i64 = -999_999;

// ============================================================================
// Mode and files
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Check,
    Record,
}

fn mode() -> Mode {
    static MODE: LazyLock<Mode> = LazyLock::new(|| match std::env::var("ASKL_GOLDEN").as_deref() {
        Ok("record") => {
            if std::env::var_os("CI").is_some() {
                panic!("ASKL_GOLDEN=record is refused when CI is set");
            }
            Mode::Record
        }
        Ok("check") | Ok("") | Err(_) => Mode::Check,
        Ok(other) => panic!("ASKL_GOLDEN={other}: expected `check` or `record`"),
    });
    *MODE
}

/// `askld/golden`, or the directory `ASKL_GOLDEN_DIR` names (test support:
/// unit A5 records the suite under the compiled core's switch into a copy).
fn golden_dir() -> PathBuf {
    match std::env::var_os("ASKL_GOLDEN_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("golden"),
    }
}

fn dict_path() -> PathBuf {
    golden_dir().join("sql.dict")
}

fn params_path() -> PathBuf {
    golden_dir().join("params.kinds")
}

/// `<statement hash> <bind place> <kind>` per line: which kind of
/// ephemeral id (0 layer, 1 symbol, 2 instance, 3 reference) a parameter
/// holds, for the parameters where an id alone could be two kinds of row.
fn read_params(path: &Path) -> BTreeMap<Param, BTreeSet<usize>> {
    let mut out: BTreeMap<Param, BTreeSet<usize>> = BTreeMap::new();
    let Ok(text) = std::fs::read_to_string(path) else {
        return out;
    };
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let mut parts = line.split(' ');
        if let (Some(key), Some(Ok(pos)), Some(Ok(kind))) = (
            parts.next(),
            parts.next().map(str::parse::<usize>),
            parts.next().map(str::parse::<usize>),
        ) {
            out.entry((key.to_string(), pos)).or_default().insert(kind);
        }
    }
    out
}

fn write_params(path: &Path, params: &BTreeMap<Param, BTreeSet<usize>>) {
    let mut out = String::from(
        "# kinds of ephemeral id each statement parameter holds (0 layer, 1 symbol, 2 instance, 3 reference)\n",
    );
    for ((key, pos), kinds) in params {
        for kind in kinds {
            let _ = writeln!(out, "{key} {pos} {kind}");
        }
    }
    std::fs::write(path, out).expect("write params.kinds");
}

fn file_of(test: &str) -> PathBuf {
    let mut path = golden_dir();
    for part in test.split("::") {
        path.push(part);
    }
    path.set_extension("golden");
    path
}

fn test_of(file: &Path) -> Option<String> {
    let rel = file.strip_prefix(golden_dir()).ok()?;
    let rel = rel.to_str()?.strip_suffix(".golden")?;
    Some(
        rel.split(std::path::MAIN_SEPARATOR)
            .collect::<Vec<_>>()
            .join("::"),
    )
}

fn rerecord_command(test: &str) -> String {
    format!(
        "( cd askl && devenv shell -- env ASKL_GOLDEN=record cargo test -p askld --lib -- --exact {test} ) </dev/null"
    )
}

/// The test this thread runs: libtest names each test's thread after it.
fn current_test() -> String {
    let thread = std::thread::current();
    match thread.name() {
        Some(name) if name != "main" => name.to_string(),
        other => panic!(
            "golden: a query ran on thread {other:?}, not on a test's own thread; \
             run queries from the test's thread"
        ),
    }
}

// ============================================================================
// Per-process state
// ============================================================================

#[derive(Default)]
struct TestState {
    /// Canonical sections produced by this test so far (check mode).
    sections: Vec<String>,
    /// Sections waiting for their SQL to be rendered (record mode).
    pending: Vec<(String, PendingSql)>,
    /// The sections of its golden file (check mode), read at its first query.
    expected: Option<Vec<String>>,
    /// A query differed: the test stopped there, so its count says nothing.
    differed: bool,
}

#[derive(Default)]
struct State {
    tests: HashMap<String, TestState>,
    /// SQL text by hash, for every text this process rendered.
    texts: BTreeMap<String, String>,
    /// What kinds of ephemeral id each parameter was seen to hold (record).
    learned: BTreeMap<Param, BTreeSet<usize>>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);
static DICT: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| read_dict(&dict_path()));
static PARAMS: LazyLock<BTreeMap<Param, BTreeSet<usize>>> =
    LazyLock::new(|| read_params(&params_path()));
static AT_EXIT: Once = Once::new();

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

const SECTION: &str = "=== query ";

fn split_sections(text: &str) -> Vec<String> {
    let mut sections = Vec::new();
    for line in text.lines() {
        if line.starts_with(SECTION) {
            sections.push(String::new());
        }
        if let Some(cur) = sections.last_mut() {
            cur.push_str(line);
            cur.push('\n');
        }
    }
    sections
}

fn file_text(test: &str, sections: &[String]) -> String {
    let mut out = format!(
        "# golden answers of {test}; re-record:\n# {}\n",
        rerecord_command(test)
    );
    for s in sections {
        out.push_str(s);
    }
    out
}

fn read_dict(path: &Path) -> BTreeMap<String, String> {
    let mut dict = BTreeMap::new();
    let Ok(text) = std::fs::read_to_string(path) else {
        return dict;
    };
    let mut key: Option<String> = None;
    let mut body = String::new();
    for line in text.split_inclusive('\n') {
        if let Some(k) = line.strip_prefix("## ") {
            if let Some(k) = key.take() {
                dict.insert(k, body.trim_end_matches('\n').to_string());
            }
            key = Some(k.trim_end().to_string());
            body.clear();
        } else if key.is_some() {
            body.push_str(line);
        }
    }
    if let Some(k) = key {
        dict.insert(k, body.trim_end_matches('\n').to_string());
    }
    dict
}

fn write_dict(path: &Path, dict: &BTreeMap<String, String>) {
    let mut out = String::from("# SQL texts cited by the golden files, by hash\n");
    for (k, v) in dict {
        let _ = writeln!(out, "## {k}\n{v}");
    }
    std::fs::write(path, out).expect("write sql.dict");
}

fn golden_files() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "golden") {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(&golden_dir(), &mut out);
    out.sort();
    out
}

/// Whether this process runs the whole suite (see [`runs_whole_suite`]).
fn unfiltered_run() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    runs_whole_suite(args.iter().map(String::as_str))
}

/// Whether a test binary given `args` (its arguments after the program
/// name) runs every test: only then may a record delete the golden files no
/// test wrote, and a check call them stale.
///
/// Whole only when every argument is one of libtest's that changes how
/// tests run or report and not which run (the list below, from `--help` of
/// the toolchain's libtest), a value given with `--opt=value` or as the
/// next argument.  Anything else leaves a test out or may: a name filter,
/// `--skip`, `--exact`, `--ignored`, `--include-ignored`,
/// `--exclude-should-panic`, `--bench`, `--list`, `--help`, `--fail-fast`
/// (stops at a failure), and any argument this does not know.
fn runs_whole_suite<'a>(args: impl IntoIterator<Item = &'a str>) -> bool {
    const FLAGS: &[&str] = &[
        "--test",
        "--force-run-in-process",
        "--nocapture",
        "--no-capture",
        "--show-output",
        "-q",
        "--quiet",
        "--report-time",
        "--ensure-time",
        "--shuffle",
    ];
    const WITH_VALUE: &[&str] = &[
        "--test-threads",
        "--color",
        "--format",
        "--logfile",
        "--shuffle-seed",
        "-Z",
    ];
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let name = arg.split_once('=').map_or(arg, |(name, _)| name);
        if FLAGS.contains(&arg) {
            continue;
        }
        if WITH_VALUE.contains(&name) {
            if name == arg {
                args.next();
            }
            continue;
        }
        // `-Zunstable-options`: a short option with its value attached.
        if arg.len() > 2 && arg.starts_with("-Z") {
            continue;
        }
        return false;
    }
    true
}

extern "C" fn at_exit() {
    let mut state = state();
    let mode = mode();
    let mut problems = Vec::new();

    if mode == Mode::Record {
        let mut table = PARAMS.clone();
        for (param, kinds) in std::mem::take(&mut state.learned) {
            table.entry(param).or_default().extend(kinds);
        }
        for (test, t) in &mut state.tests {
            let sections: Vec<String> = std::mem::take(&mut t.pending)
                .into_iter()
                .map(|(head, sql)| format!("{head}{}", sql.render(&table)))
                .collect();
            t.sections = sections;
            let path = file_of(test);
            std::fs::create_dir_all(path.parent().unwrap()).expect("golden dir");
            std::fs::write(&path, file_text(test, &t.sections)).expect("write golden");
        }
        state.learned = table;
    }

    // A test whose file holds more queries than it ran.
    for (test, t) in &state.tests {
        if let Some(expected) = &t.expected {
            if !t.differed && expected.len() > t.sections.len() {
                problems.push(format!(
                    "{test}: ran {} queries, its golden file holds {}",
                    t.sections.len(),
                    expected.len()
                ));
            }
        }
    }

    if unfiltered_run() {
        for file in golden_files() {
            let Some(test) = test_of(&file) else { continue };
            if !state.tests.contains_key(&test) {
                if mode == Mode::Record {
                    let _ = std::fs::remove_file(&file);
                    eprintln!("golden: removed {} (no test ran it)", file.display());
                } else {
                    problems.push(format!(
                        "{}: no test of this run ran a query under this name",
                        file.display()
                    ));
                }
            }
        }
    }

    if mode == Mode::Record {
        // The dictionary: exactly the texts some file cites.
        let mut known = DICT.clone();
        known.extend(state.texts.iter().map(|(k, v)| (k.clone(), v.clone())));
        let mut cited = BTreeSet::new();
        for file in golden_files() {
            if let Ok(text) = std::fs::read_to_string(&file) {
                for line in text.lines() {
                    if let Some(at) = line.find(" #") {
                        let key: String = line[at + 2..]
                            .chars()
                            .take_while(|c| c.is_ascii_hexdigit())
                            .collect();
                        if key.len() == HASH_LEN {
                            cited.insert(key);
                        }
                    }
                }
            }
        }
        let dict: BTreeMap<_, _> = known
            .into_iter()
            .filter(|(k, _)| cited.contains(k))
            .collect();
        write_dict(&dict_path(), &dict);
        let params: BTreeMap<_, _> = state
            .learned
            .iter()
            .filter(|((k, _), _)| cited.contains(k))
            .map(|(p, k)| (p.clone(), k.clone()))
            .collect();
        write_params(&params_path(), &params);
    }

    if !problems.is_empty() {
        eprintln!(
            "\ngolden: stale golden files (ASKL_GOLDEN=record over the whole suite rewrites them):"
        );
        for p in &problems {
            eprintln!("  {p}");
        }
        drop(state);
        crate::test_util::cleanup_containers();
        extern "C" {
            fn _exit(code: std::os::raw::c_int) -> !;
        }
        unsafe { _exit(101) }
    }
}

fn register_at_exit() {
    AT_EXIT.call_once(|| {
        extern "C" {
            fn atexit(f: extern "C" fn()) -> std::os::raw::c_int;
        }
        unsafe {
            atexit(at_exit);
        }
    });
}

// ============================================================================
// The entry point
// ============================================================================

/// What one funnel call ran: its name and knobs, the query, and what came
/// out of it.
pub(crate) struct Observation<'a> {
    pub funnel: String,
    pub query: &'a str,
    pub outcome: Result<&'a ExecutionResult, String>,
    pub layers: &'a [LayerActivation],
    pub probes: &'a [ProbeActivation],
    pub records: Vec<SqlRecord>,
}

/// Compare one query with its golden section (or record it).  Panics on a
/// difference.
pub(crate) async fn observe(index: &Index, obs: Observation<'_>) {
    register_at_exit();
    let test = current_test();
    let canon = Canon::build(index, &obs).await;
    let head = render(&obs, &canon);
    let sql = PendingSql::new(&obs, canon);

    let mut st = state();
    let texts = sql.texts();
    st.texts.extend(texts);
    let mode = mode();
    if mode == Mode::Record {
        sql.learn(&mut st.learned);
    }
    let t = st.tests.entry(test.clone()).or_default();
    let n = t.sections.len() + t.pending.len() + 1;
    let head = format!("{SECTION}{n}\n{head}");

    match mode {
        // Written at exit, once the whole run has said what each parameter
        // holds.
        Mode::Record => t.pending.push((head, sql)),
        Mode::Check => {
            let section = format!("{head}{}", sql.render(&PARAMS));
            t.sections.push(section.clone());
            if t.expected.is_none() {
                t.expected = Some(match std::fs::read_to_string(file_of(&test)) {
                    Ok(text) => split_sections(&text),
                    Err(_) => Vec::new(),
                });
            }
            let expected = t.expected.as_ref().unwrap();
            let want = expected.get(n - 1).cloned();
            if want.as_deref() != Some(section.as_str()) {
                t.differed = true;
                let texts_now = st.texts.clone();
                drop(st);
                let msg = match want {
                    None => format!(
                        "golden: {test} has no recorded query {n} ({}); it ran:\n{}",
                        file_of(&test).display(),
                        expand(&section, &texts_now)
                    ),
                    Some(want) => format!(
                        "golden: query {n} of {test} differs from {}\n{}{}",
                        file_of(&test).display(),
                        diff(&want, &section),
                        unknown_texts(&want, &section, &texts_now),
                    ),
                };
                panic!(
                    "{msg}\nre-record this test with:\n  {}\n",
                    rerecord_command(&test)
                );
            }
        }
    }
}

// ============================================================================
// Canonical names for ephemeral ids
// ============================================================================

/// Names for the ephemeral ids one query met, built after the query from the
/// database: a layer by its input hash, a row by its layer and its content.
#[derive(Default)]
pub(crate) struct Canon {
    layer: HashMap<i64, String>,
    symbol: HashMap<i64, String>,
    instance: HashMap<i64, String>,
    reference: HashMap<i64, String>,
    /// The answer says it was cut.  Which ephemeral rows a cut read stops
    /// at follows their ids, which differ from run to run, and so do the
    /// binds of the reads that follow it: in the SQL of such a query an
    /// ephemeral row is named by its kind alone (`I*`).
    coarse: bool,
    /// Ephemeral symbol and instance ids the answer holds, as what they are.
    answer_symbols: BTreeSet<i64>,
    answer_instances: BTreeSet<i64>,
}

fn short_hash(text: &str, len: usize) -> String {
    let digest = Sha256::digest(text.as_bytes());
    let mut out = String::new();
    for b in digest.iter() {
        let _ = write!(out, "{b:02x}");
    }
    out.truncate(len);
    out
}

const HASH_LEN: usize = 16;

fn is_int_type(sql_type: &str) -> bool {
    matches!(
        sql_type,
        "int2" | "int4" | "int8" | "int2[]" | "int4[]" | "int8[]"
    )
}

/// Every integer literal of `text`, with its byte range.
fn int_tokens(text: &str) -> Vec<(usize, usize, i64)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let starts_word = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        let neg = bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit();
        if starts_word && (neg || bytes[i].is_ascii_digit()) {
            let start = i;
            i += if neg { 1 } else { 0 };
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if let Ok(v) = text[start..i].parse::<i64>() {
                out.push((start, i, v));
            }
        } else {
            i += 1;
        }
    }
    out
}

impl Canon {
    async fn build(index: &Index, obs: &Observation<'_>) -> Canon {
        let mut layers: BTreeSet<i64> = BTreeSet::new();
        for a in obs.layers {
            layers.insert(a.layer_id);
        }
        for r in &obs.records {
            for b in &r.binds {
                if is_int_type(&b.sql_type) {
                    for (_, _, v) in int_tokens(&b.value) {
                        if v < CANARY_LAYER {
                            layers.insert(v);
                        }
                    }
                }
            }
        }
        if let Ok(res) = obs.outcome {
            for n in &res.nodes.0 {
                layers.insert(n.symbol.layer);
                layers.insert(n.symbol_instance.layer);
                layers.insert(n.object.layer);
            }
        }
        layers.retain(|l| *l < CANARY_LAYER);
        let mut canon = Canon::default();
        if let Ok(res) = obs.outcome {
            canon.coarse = res
                .warnings
                .iter()
                .any(|w| w.kind == crate::diagnostic::DiagnosticKind::Truncation);
            for n in &res.nodes.0 {
                canon.answer_symbols.insert(n.symbol.id);
                canon.answer_instances.insert(n.symbol_instance.id);
            }
            for (from, to, _) in &res.edges.0 {
                for end in [from, to] {
                    canon.answer_symbols.insert(end.symbol_id.0);
                    canon.answer_instances.insert(debug_i64(end.instance_id));
                }
            }
            for h in &res.has_edges.0 {
                canon.answer_symbols.extend([h.parent.0, h.child.0]);
                canon
                    .answer_instances
                    .extend([debug_i64(h.parent_instance), debug_i64(h.child_instance)]);
            }
        }
        if layers.is_empty() {
            return canon;
        }
        let ids: Vec<i64> = layers.into_iter().collect();
        let rows = eph_catalogue(index, &ids)
            .await
            .expect("golden: read the ephemeral catalogue");

        // Layers first, then symbols (named by layer), then instances and
        // references (named by layer and symbol).
        let layer_rows: HashMap<i64, &EphRow> = rows
            .iter()
            .filter(|r| r.kind == "layer")
            .map(|r| (r.id, r))
            .collect();
        let mut ids: Vec<i64> = layer_rows.keys().copied().collect();
        ids.sort();
        for id in &ids {
            layer_label(*id, &layer_rows, &mut canon.layer);
        }
        // Two layers that share a name (two selection shards with extra
        // material on one parent) are told apart by creation order.
        let mut by_name: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        for (id, name) in &canon.layer {
            by_name.entry(name.clone()).or_default().push(*id);
        }
        for (name, mut ids) in by_name {
            if ids.len() > 1 {
                ids.sort_by(|a, b| b.cmp(a));
                for (k, id) in ids.into_iter().enumerate().skip(1) {
                    canon.layer.insert(id, format!("{name}~{k}"));
                }
            }
        }
        let layer_name = |canon: &Canon, l: Option<i64>| -> String {
            match l {
                Some(l) => canon.layer_name(l),
                None => "-".to_string(),
            }
        };
        let mut named: Vec<(&'static str, i64, String)> = Vec::new();
        for r in rows.iter().filter(|r| r.kind == "symbol") {
            named.push((
                "symbol",
                r.id,
                format!("S[{} {}]", layer_name(&canon, r.layer), r.content),
            ));
        }
        canon.insert_unique(named);
        let mut named: Vec<(&'static str, i64, String)> = Vec::new();
        for r in rows
            .iter()
            .filter(|r| r.kind == "instance" || r.kind == "ref")
        {
            let sym = r.symbol.map(|s| canon.symbol_name(s)).unwrap_or_default();
            let what = format!("{} {} {}", layer_name(&canon, r.layer), sym, r.content);
            let (kind, tag) = if r.kind == "instance" {
                ("instance", "I")
            } else {
                ("ref", "R")
            };
            named.push((kind, r.id, format!("{tag}:{}", short_hash(&what, 10))));
        }
        canon.insert_unique(named);
        canon
    }

    /// Insert names, making the ones two rows share unique by id order
    /// (the order the rows were created in, the same in every run).
    fn insert_unique(&mut self, mut named: Vec<(&'static str, i64, String)>) {
        named.sort_by(|a, b| (a.0, &a.2, -a.1).cmp(&(b.0, &b.2, -b.1)));
        let mut seen: HashMap<(&'static str, String), usize> = HashMap::new();
        for (kind, id, name) in named {
            let k = seen.entry((kind, name.clone())).or_default();
            let name = if *k == 0 { name } else { format!("{name}~{k}") };
            *k += 1;
            let map = match kind {
                "symbol" => &mut self.symbol,
                "instance" => &mut self.instance,
                _ => &mut self.reference,
            };
            map.insert(id, name);
        }
    }

    fn layer_name(&self, id: i64) -> String {
        if id < CANARY_LAYER {
            self.layer
                .get(&id)
                .cloned()
                .unwrap_or_else(|| "L:?".to_string())
        } else {
            id.to_string()
        }
    }

    fn symbol_name(&self, id: i64) -> String {
        if id < 0 {
            self.symbol
                .get(&id)
                .cloned()
                .unwrap_or_else(|| "S:?".to_string())
        } else {
            id.to_string()
        }
    }

    fn instance_name(&self, id: i64) -> String {
        if id < 0 {
            self.instance.get(&id).cloned().unwrap_or_else(|| {
                if id == -1 {
                    "invalid".to_string()
                } else {
                    "I:?".to_string()
                }
            })
        } else {
            id.to_string()
        }
    }

    fn maps(&self) -> [&HashMap<i64, String>; 4] {
        [&self.layer, &self.symbol, &self.instance, &self.reference]
    }

    /// Which kinds of ephemeral thing of this query have `v` as id (by
    /// index into [`Canon::maps`]): what the database holds, and nothing
    /// else.  Symbols, instances and references draw their ids from
    /// separate sequences, so one id can be two kinds of row by chance.
    fn found_kinds(&self, v: i64) -> Vec<usize> {
        if v >= 0 || v == CANARY_LAYER {
            return Vec::new();
        }
        (0..4)
            .filter(|k| self.maps()[*k].contains_key(&v))
            .collect()
    }

    /// The kinds `v` may be where nothing says what its place holds (no
    /// other element of its array, no kind known for its parameter): a
    /// guess of last resort.  What the answer holds under an id says
    /// nothing certain about what a bind holds under it, so this never
    /// decides against the array or the parameter.
    fn kinds_of(&self, v: i64) -> Vec<usize> {
        let found = self.found_kinds(v);
        if found.len() < 2 {
            return found;
        }
        // Two kinds of row share the id: what the answer holds it as
        // settles it, when the answer holds it as one of them only.
        let held: Vec<usize> = found
            .iter()
            .copied()
            .filter(|k| match k {
                1 => self.answer_symbols.contains(&v),
                2 => self.answer_instances.contains(&v),
                _ => false,
            })
            .collect();
        if held.len() == 1 {
            held
        } else {
            found
        }
    }

    fn name_of(&self, kind: usize, v: i64) -> Option<String> {
        if self.coarse && kind > 0 && self.maps()[kind].contains_key(&v) {
            return Some(["L*", "S*", "I*", "R*"][kind].to_string());
        }
        self.maps()[kind].get(&v).cloned()
    }

    /// A negative integer in a bind, where nothing says what it is an id of:
    /// every ephemeral thing of this query it could name.
    fn any_name(&self, v: i64) -> Option<String> {
        if v >= 0 || v == CANARY_LAYER {
            return None;
        }
        let names: Vec<String> = self
            .kinds_of(v)
            .into_iter()
            .filter_map(|k| self.name_of(k, v))
            .collect();
        if names.is_empty() {
            None
        } else {
            Some(names.join("|"))
        }
    }

    /// A bind value with its ephemeral ids named.  An array that held one
    /// is sorted by name: its order followed the ids, which differ from run
    /// to run.
    /// `hint` is the kind of id the same parameter of the same statement
    /// was seen to hold elsewhere in the query, when that is one kind.
    fn bind(&self, b: &SqlBind, hint: Option<usize>) -> String {
        if !is_int_type(&b.sql_type) {
            return b.value.clone();
        }
        if let Some(inner) = b
            .value
            .strip_prefix("ARRAY[")
            .and_then(|v| v.strip_suffix(']'))
        {
            if inner.is_empty() {
                return b.value.clone();
            }
            // What the array holds ids of: the one kind its unambiguous
            // ephemeral elements agree on, which settles the elements that
            // two kinds of row share as an id.
            let values: Vec<Option<i64>> = inner.split(',').map(|e| e.parse().ok()).collect();
            let mut kinds = BTreeSet::new();
            for v in values.iter().flatten() {
                let found = self.found_kinds(*v);
                if found.len() == 1 {
                    kinds.insert(found[0]);
                }
            }
            let kind = if kinds.len() == 1 {
                kinds.into_iter().next()
            } else {
                hint
            };
            let mut named = false;
            let mut elements: Vec<String> = inner
                .split(',')
                .zip(values)
                .map(|(e, v)| {
                    let name = v.and_then(|v| match kind {
                        Some(kind) if self.found_kinds(v).contains(&kind) => self.name_of(kind, v),
                        _ => self.any_name(v),
                    });
                    match name {
                        Some(name) => {
                            named = true;
                            name
                        }
                        None => e.to_string(),
                    }
                })
                .collect();
            if named {
                elements.sort();
            }
            return format!("ARRAY[{}]", elements.join(","));
        }
        match b.value.parse::<i64>() {
            Ok(v) => match hint {
                Some(kind) if self.found_kinds(v).contains(&kind) => self.name_of(kind, v),
                _ => self.any_name(v),
            }
            .unwrap_or_else(|| b.value.clone()),
            Err(_) => b.value.clone(),
        }
    }
}

fn unhex(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2)
        .filter_map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok())
        .collect()
}

/// The name of an ephemeral layer.  A layer's stored hash is its cache key,
/// but the key of a selection shard folds its parent's id and the key of a
/// layer shard the sharded layer's id, and ids differ from run to run.  So a
/// layer whose key is recomputed exactly from its parent and its root
/// shard's key is named by the names of those two; any other layer (a root
/// shard, keyed on its root's identity and the verb's input hash) by its key.
fn layer_label(id: i64, rows: &HashMap<i64, &EphRow>, names: &mut HashMap<i64, String>) -> String {
    if id >= 0 || id == CANARY_LAYER {
        return id.to_string();
    }
    if let Some(name) = names.get(&id) {
        return name.clone();
    }
    let Some(row) = rows.get(&id) else {
        return "L:?".to_string();
    };
    let stored_hex = row.content.split(' ').next().unwrap_or("");
    let stored = unhex(stored_hex);
    let derived = match (row.layer, row.symbol) {
        (Some(parent), Some(root_shard)) if parent < 0 => rows.get(&root_shard).and_then(|rs| {
            let key: [u8; 32] = unhex(rs.content.split(' ').next().unwrap_or(""))
                .try_into()
                .ok()?;
            // A selection shard whose key also folds extra material (a
            // `layer {}` block's rows that reference ephemeral ids) cannot be
            // recomputed; its rows, named by content, still show what it holds.
            let how = if index::db_diesel::selection_shard_hash(parent, &key, &[])[..] == stored[..]
            {
                "selection"
            } else if index::db_diesel::layer_shard_hash(parent, &key)[..] == stored[..] {
                "layer-shard"
            } else {
                "selection-with-extra"
            };
            let parent = layer_label(parent, rows, names);
            let root_shard = layer_label(root_shard, rows, names);
            Some(format!(
                "L:{}",
                short_hash(&format!("{how} {parent} {root_shard}"), 12)
            ))
        }),
        _ => None,
    };
    let name = derived.unwrap_or_else(|| format!("L:{}", &stored_hex[..stored_hex.len().min(12)]));
    names.insert(id, name.clone());
    name
}

fn debug_i64(id: impl std::fmt::Debug) -> i64 {
    let text = format!("{id:?}");
    int_tokens(&text).first().map(|t| t.2).unwrap_or(0)
}

// ============================================================================
// Rendering
// ============================================================================

fn range(r: &(std::ops::Bound<i32>, std::ops::Bound<i32>)) -> String {
    use std::ops::Bound::*;
    let lo = match r.0 {
        Included(v) => format!("[{v}"),
        Excluded(v) => format!("({v}"),
        Unbounded => "(".to_string(),
    };
    let hi = match r.1 {
        Included(v) => format!("{v}]"),
        Excluded(v) => format!("{v})"),
        Unbounded => ")".to_string(),
    };
    format!("{lo},{hi}")
}

fn opt_range(r: &Option<(std::ops::Bound<i32>, std::ops::Bound<i32>)>) -> String {
    r.as_ref().map(range).unwrap_or_else(|| "-".to_string())
}

fn indent(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let _ = writeln!(out, "    {line}");
    }
    if out.is_empty() {
        out.push_str("    \n");
    }
    out
}

/// The canonical section body for one query, up to its SQL.
fn render(obs: &Observation<'_>, c: &Canon) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "funnel: {}", obs.funnel);
    out.push_str("query:\n");
    out.push_str(&indent(obs.query));

    match &obs.outcome {
        Err(e) => {
            out.push_str("error:\n");
            out.push_str(&indent(e));
        }
        Ok(res) => {
            let mut lines = Vec::new();
            for n in &res.nodes.0 {
                let s = &n.symbol;
                let i = &n.symbol_instance;
                let mut stmts = String::new();
                for q in &n.query_statements {
                    let _ = write!(
                        stmts,
                        " [{}..{} {:?} sym_lim={:?} list_lim={:?}]",
                        q.start, q.end, q.text, q.symbols_limit, q.listing_limit
                    );
                }
                lines.push(format!(
                    "node {} of {} {:?} path={} type={} scope={:?} leaf={:?} folded={} layer={} \
                     | itype={} obj={} {:?} range={} nest={} dfs={} name={} sig={} content={} \
                     | project={} {:?} root={} |{}",
                    c.instance_name(i.id),
                    c.symbol_name(s.id),
                    s.name,
                    s.symbol_path,
                    s.symbol_type,
                    s.symbol_scope,
                    s.leaf_name,
                    s.folded,
                    c.layer_name(s.layer),
                    i.instance_type,
                    n.object.id,
                    n.object.filesystem_path,
                    range(&i.offset_range),
                    i.nesting_level,
                    // An ephemeral instance's depth-first numbers follow the
                    // order of sequence ids among its siblings.
                    if i.id < 0 {
                        "-".to_string()
                    } else {
                        format!("{}..{}", i.dfs_enter, i.dfs_exit)
                    },
                    opt_range(&i.name_range),
                    opt_range(&i.signature_range),
                    opt_range(&i.content_range),
                    n.project.id,
                    n.project.project_name,
                    n.project.root_layer_id,
                    stmts
                ));
            }
            let mut pairs = BTreeSet::new();
            for (from, to, occ) in &res.edges.0 {
                pairs.insert((from.symbol_id, to.symbol_id));
                let occ = match occ {
                    Some(o) => format!(
                        " at file {} {}..{}",
                        debug_i64(o.file),
                        o.offset_range.0,
                        o.offset_range.1
                    ),
                    None => String::new(),
                };
                lines.push(format!(
                    "edge {}/{} -> {}/{}{}",
                    c.symbol_name(from.symbol_id.0),
                    c.instance_name(debug_i64(from.instance_id)),
                    c.symbol_name(to.symbol_id.0),
                    c.instance_name(debug_i64(to.instance_id)),
                    occ
                ));
            }
            for (from, to) in pairs {
                lines.push(format!(
                    "stated {} -> {}: {:?}",
                    c.symbol_name(from.0),
                    c.symbol_name(to.0),
                    res.edges.stated(from, to)
                ));
            }
            for h in &res.has_edges.0 {
                lines.push(format!(
                    "has {}/{} > {}/{}",
                    c.symbol_name(h.parent.0),
                    c.instance_name(debug_i64(h.parent_instance)),
                    c.symbol_name(h.child.0),
                    c.instance_name(debug_i64(h.child_instance)),
                ));
            }
            for s in &res.edges_truncated {
                lines.push(format!("edges-truncated {}", c.symbol_name(s.0)));
            }
            lines.sort();
            out.push_str("answer:\n");
            for l in lines {
                let _ = writeln!(out, "    {l}");
            }
            // Warnings keep their order: it is the order they are shown in.
            out.push_str("warnings:\n");
            for w in &res.warnings {
                let _ = writeln!(
                    out,
                    "    {:?} at {}..{} {:?}: {:?} token={:?} suggestions={:?} name_exists={}",
                    w.kind,
                    w.span.start(),
                    w.span.end(),
                    w.span.as_str(),
                    w.message,
                    w.token,
                    w.suggestions,
                    w.name_exists
                );
            }
        }
    }

    // Layer activations keep their order (roots ascending, shards in role
    // order); created-or-found is left out.
    out.push_str("layers:\n");
    for a in obs.layers {
        let _ = writeln!(
            out,
            "    {:?} root={} truncated={} {}",
            a.role,
            a.root_id,
            a.truncated,
            c.layer_name(a.layer_id)
        );
    }
    out.push_str("probes:\n");
    for p in obs.probes {
        let _ = writeln!(
            out,
            "    round={} resolved={:?} {:?}",
            p.round, p.resolved, p.query_statement
        );
    }

    out
}

/// One statement of a query, kept with what naming its binds needs.
struct SqlLine {
    path: String,
    key: String,
    sql: String,
    binds: Vec<SqlBind>,
}

/// The SQL of one query, waiting to be rendered: its binds are named once
/// the kinds of id each parameter holds are known.
pub(crate) struct PendingSql {
    canon: Canon,
    lines: Vec<SqlLine>,
}

/// A parameter of a statement: the statement's hash and the bind's place.
type Param = (String, usize);

impl PendingSql {
    fn new(obs: &Observation<'_>, canon: Canon) -> PendingSql {
        let lines = obs
            .records
            .iter()
            .filter(|r| r.path != SqlPath::LayerPopulate && !r.is_layer_touch())
            .map(|r| SqlLine {
                path: {
                    let path = match r.cache {
                        Some(cache) => format!("cached/{:?}", cache.branch),
                        None => format!("{:?}", r.path),
                    };
                    // A read that returned as many rows as its limit, and
                    // whether its select orders the rows it kept.
                    match r.cut() {
                        Some(cut) => format!("{path} cut {}", cut.word()),
                        None => path,
                    }
                },
                key: r.shape(),
                sql: r.sql.clone(),
                binds: r.binds.clone(),
            })
            .collect();
        PendingSql { canon, lines }
    }

    /// The kinds of ephemeral id each parameter holds where that is not in
    /// doubt.
    fn learn(&self, into: &mut BTreeMap<Param, BTreeSet<usize>>) {
        for l in &self.lines {
            for (pos, b) in l.binds.iter().enumerate() {
                if is_int_type(&b.sql_type) {
                    for (_, _, v) in int_tokens(&b.value) {
                        let found = self.canon.found_kinds(v);
                        if found.len() == 1 {
                            into.entry((l.key.clone(), pos))
                                .or_default()
                                .insert(found[0]);
                        }
                    }
                }
            }
        }
    }

    fn texts(&self) -> BTreeMap<String, String> {
        self.lines
            .iter()
            .map(|l| (l.key.clone(), l.sql.clone()))
            .collect()
    }

    /// The `sql:` part of a section.  A parameter's kind of id comes from
    /// `table` (learned over the whole suite when it was recorded), else
    /// from this query alone.
    fn render(&self, table: &BTreeMap<Param, BTreeSet<usize>>) -> String {
        let mut here = BTreeMap::new();
        self.learn(&mut here);
        let single = |k: &BTreeSet<usize>| {
            if k.len() == 1 {
                k.iter().next().copied()
            } else {
                None
            }
        };
        let mut multiset: BTreeMap<String, usize> = BTreeMap::new();
        for l in &self.lines {
            let binds: Vec<String> = l
                .binds
                .iter()
                .enumerate()
                .map(|(pos, b)| {
                    let param = (l.key.clone(), pos);
                    let hint = table
                        .get(&param)
                        .and_then(single)
                        .or_else(|| here.get(&param).and_then(single));
                    format!("{} {}", b.sql_type, self.canon.bind(b, hint))
                })
                .collect();
            let head: String = l.sql.chars().take(60).collect();
            let line = format!(
                "{} #{} {:?}\n        binds: {}",
                l.path,
                l.key,
                head,
                binds.join("; ")
            );
            *multiset.entry(line).or_default() += 1;
        }
        let mut out = String::from("sql:\n");
        for (line, count) in multiset {
            let _ = writeln!(out, "    {count}x {line}");
        }
        out
    }
}

// ============================================================================
// Differences
// ============================================================================

/// A line diff of two sections (longest common subsequence), with the
/// changed lines marked `-` (recorded) and `+` (now) and two lines of
/// context.
fn diff(want: &str, got: &str) -> String {
    let a: Vec<&str> = want.lines().collect();
    let b: Vec<&str> = got.lines().collect();
    let (n, m) = (a.len(), b.len());
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut ops: Vec<(char, &str)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            ops.push((' ', a[i]));
            i += 1;
            j += 1;
        } else if j < m && (i == n || lcs[i][j + 1] >= lcs[i + 1][j]) {
            ops.push(('+', b[j]));
            j += 1;
        } else {
            ops.push(('-', a[i]));
            i += 1;
        }
    }
    let keep: Vec<bool> = (0..ops.len())
        .map(|k| {
            let lo = k.saturating_sub(2);
            let hi = (k + 3).min(ops.len());
            ops[lo..hi].iter().any(|(op, _)| *op != ' ')
        })
        .collect();
    let mut out = String::from("--- recorded\n+++ now\n");
    let mut skipped = false;
    for (k, (op, line)) in ops.iter().enumerate() {
        if keep[k] {
            let _ = writeln!(out, "{op} {line}");
            skipped = false;
        } else if !skipped {
            out.push_str("  ...\n");
            skipped = true;
        }
    }
    out
}

fn cited(section: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in section.lines() {
        if let Some(at) = line.find(" #") {
            let key: String = line[at + 2..]
                .chars()
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            if key.len() == HASH_LEN {
                out.insert(key);
            }
        }
    }
    out
}

/// The full text of every SQL statement cited on one side only.
fn unknown_texts(want: &str, got: &str, now: &BTreeMap<String, String>) -> String {
    let (a, b) = (cited(want), cited(got));
    let mut out = String::new();
    for k in a.symmetric_difference(&b) {
        let text = now
            .get(k)
            .or_else(|| DICT.get(k))
            .map(String::as_str)
            .unwrap_or("<not in sql.dict>");
        let side = if a.contains(k) { "recorded" } else { "now" };
        let _ = writeln!(out, "SQL #{k} ({side} only):\n{}", indent(text));
    }
    out
}

fn expand(section: &str, now: &BTreeMap<String, String>) -> String {
    let mut out = section.to_string();
    for k in cited(section) {
        if let Some(text) = now.get(&k) {
            let _ = writeln!(out, "SQL #{k}:\n{}", indent(text));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int8_array(value: &str) -> SqlBind {
        SqlBind {
            sql_type: "int8[]".to_string(),
            value: value.to_string(),
        }
    }

    /// A query whose catalogue holds a symbol and an instance under the same
    /// id (their sequences are separate, so this happens by chance), and
    /// whose answer holds that id as the symbol.
    fn a_shared_id() -> Canon {
        let mut canon = Canon::default();
        canon.symbol.insert(-5, "S:shared".to_string());
        canon.instance.insert(-5, "I:shared".to_string());
        canon.instance.insert(-6, "I:other".to_string());
        canon.answer_symbols.insert(-5);
        canon
    }

    /// AN ARRAY OF INSTANCES NAMES A SHARED ID AS THE INSTANCE.  What the
    /// answer holds under an id says nothing about what a bind holds under
    /// it: the array's own elements do.
    #[test]
    fn an_array_settles_a_shared_id_before_the_answer_does() {
        let canon = a_shared_id();
        assert_eq!(
            canon.bind(&int8_array("ARRAY[-5,-6]"), None),
            "ARRAY[I:other,I:shared]"
        );
        assert_eq!(
            canon.bind(&int8_array("ARRAY[-5,-6]"), Some(2)),
            "ARRAY[I:other,I:shared]"
        );
    }

    /// THE SAME IN A CUT QUERY, where rows are named by kind only: the two
    /// tests that failed by chance had `S*` among eleven `I*`.
    #[test]
    fn a_cut_query_names_a_shared_id_by_the_kind_its_parameter_holds() {
        let mut canon = a_shared_id();
        canon.coarse = true;
        assert_eq!(
            canon.bind(&int8_array("ARRAY[-5,-6]"), Some(2)),
            "ARRAY[I*,I*]"
        );
        let scalar = SqlBind {
            sql_type: "int8".to_string(),
            value: "-5".to_string(),
        };
        assert_eq!(canon.bind(&scalar, Some(2)), "I*");
    }

    /// WHERE NOTHING ELSE SAYS WHAT A SHARED ID IS, THE ANSWER STILL DOES.
    #[test]
    fn the_answer_settles_a_shared_id_when_nothing_else_does() {
        let canon = a_shared_id();
        assert_eq!(
            canon.bind(&int8_array("ARRAY[-5]"), None),
            "ARRAY[S:shared]"
        );
    }

    /// WHICH LIBTEST ARGUMENTS LEAVE A TEST OUT.  A record of a run that
    /// skipped a test would delete its golden file, so every argument that
    /// selects, skips or does not run tests counts as filtered, in both of
    /// libtest's spellings (`--opt value`, `--opt=value`), and so does an
    /// argument this does not know.
    #[test]
    fn a_run_is_whole_only_without_an_argument_that_leaves_a_test_out() {
        let whole: &[&[&str]] = &[
            &[],
            &["--nocapture"],
            &["--no-capture"],
            &["--show-output"],
            &["-q"],
            &["--quiet"],
            &["--test"],
            &["--force-run-in-process"],
            &["--report-time"],
            &["--ensure-time"],
            &["--shuffle"],
            &["--test-threads", "1"],
            &["--test-threads=1"],
            &["--format", "terse"],
            &["--format=json", "-Z", "unstable-options"],
            &["-Zunstable-options"],
            &["--color", "never"],
            &["--color=always"],
            &["--logfile", "out.log"],
            &["--shuffle-seed", "7"],
            &["--shuffle-seed=7"],
            &["--test-threads", "1", "--nocapture", "--report-time"],
        ];
        let filtered: &[&[&str]] = &[
            &["all_tests::kfree"],
            &["--exact", "all_tests::kfree"],
            &["--exact"],
            &["--skip", "kfree"],
            &["--skip=kfree"],
            &["--test-threads", "1", "--skip=kfree"],
            &["--ignored"],
            &["--include-ignored"],
            &["--list"],
            &["--exclude-should-panic"],
            &["--bench"],
            &["--fail-fast"],
            &["--help"],
            &["-h"],
            &["--report-time", "kfree"],
            &["--", "kfree"],
            &["--some-flag-of-a-later-libtest"],
        ];
        for args in whole {
            assert!(runs_whole_suite(args.iter().copied()), "{args:?}");
        }
        for args in filtered {
            assert!(!runs_whole_suite(args.iter().copied()), "{args:?}");
        }
    }
}
