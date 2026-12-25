//! THE AGREEMENT TEST: the SQL verdict, run in Postgres, against the Rust
//! verdict of the normal form and the direct evaluation of the expression
//! as written, on every pair summary there is; and the aggregates that
//! make the summary, against the summary Rust makes of the same rows.

use diesel::sql_types::{Integer, Text};
use diesel::{Connection, PgConnection, QueryableByName, RunQueryDsl};

use super::*;
use crate::edge::generated::{deep, depth_two, shallow};
use crate::edge::{EdgeAst, Kleene, PairSummary};

#[derive(QueryableByName)]
struct Verdicts {
    #[diesel(sql_type = Integer)]
    id: i32,
    #[diesel(sql_type = Text)]
    verdicts: String,
}

/// The summaries as a `VALUES` list `s(id, has, refs, …, unstated)`; the id
/// is the summary's bits.
fn summaries_values() -> String {
    let rows: Vec<String> = PairSummary::all()
        .map(|s| {
            let bits: Vec<&str> = (0..8)
                .map(|bit| {
                    if s.bits() & (1 << bit) != 0 {
                        "TRUE"
                    } else {
                        "FALSE"
                    }
                })
                .collect();
            format!("({}, {})", s.bits(), bits.join(", "))
        })
        .collect();
    format!(
        "(VALUES {}) AS s(id, {})",
        rows.join(", "),
        SUMMARY_COLUMNS.join(", ")
    )
}

fn parse(v: &str) -> Kleene {
    match v {
        "t" | "true" => Kleene::True,
        "f" | "false" => Kleene::False,
        "U" => Kleene::Unknown,
        other => panic!("not a verdict: {other}"),
    }
}

/// The verdicts of `sqls` (boolean expressions over `s`) on every row of
/// `from`, keyed by the row's id: one string per row, `t` / `f` / `U`.
fn run(conn: &mut PgConnection, from: &str, sqls: &[String]) -> Vec<(i32, Vec<Kleene>)> {
    let mut out: Vec<(i32, Vec<Kleene>)> = Vec::new();
    for chunk in sqls.chunks(150) {
        let query = format!(
            "SELECT s.id::int4 AS id, array_to_string(ARRAY[{}]::boolean[], ',', 'U') AS verdicts \
             FROM {from} ORDER BY s.id",
            chunk.join(", ")
        );
        let rows: Vec<Verdicts> = diesel::sql_query(&query)
            .load(conn)
            .unwrap_or_else(|e| panic!("the verdicts run: {e}"));
        if out.is_empty() {
            out = rows.iter().map(|r| (r.id, Vec::new())).collect();
        }
        assert_eq!(rows.len(), out.len());
        for (row, (id, verdicts)) in rows.iter().zip(out.iter_mut()) {
            assert_eq!(row.id, *id);
            verdicts.extend(row.verdicts.split(',').map(parse));
        }
    }
    out
}

/// The expressions the SQL is checked on: the shallow set whole, every
/// negation of it, a stride through depth two, and deep ones.
fn expressions() -> Vec<EdgeAst> {
    let mut all = shallow();
    all.extend(shallow().into_iter().map(EdgeAst::not));
    all.extend(depth_two().into_iter().step_by(23));
    all.extend(deep(500, 6, 0xa1));
    all
}

async fn database(
    docker: &testcontainers::clients::Cli,
) -> anyhow::Result<(
    testcontainers::Container<'_, testcontainers::GenericImage>,
    PgConnection,
)> {
    let (node, url) = crate::symbols_test::start_postgres(docker);
    crate::symbols_test::wait_for_postgres(&url).await?;
    Ok((node, PgConnection::establish(&url)?))
}

#[tokio::test(flavor = "current_thread")]
async fn the_sql_verdict_is_the_rust_verdict_and_the_expression_as_written() -> anyhow::Result<()> {
    let docker = testcontainers::clients::Cli::default();
    let (_node, mut conn) = database(&docker).await?;
    let cols = SummaryColumns::qualified("s");
    let exprs = expressions();
    let forms: Vec<EdgeNf> = exprs.iter().map(EdgeNf::of).collect();
    let sqls: Vec<String> = forms.iter().map(|nf| verdict_sql(nf, &cols)).collect();

    let rows = run(&mut conn, &summaries_values(), &sqls);
    assert_eq!(rows.len(), 127, "every summary");
    let mut comparisons = 0usize;
    let mut seen = [0usize; 3];
    for (id, verdicts) in rows {
        let s = PairSummary::from_bits(id as u8).expect("a summary");
        assert_eq!(verdicts.len(), exprs.len());
        for ((e, nf), sql) in exprs.iter().zip(&forms).zip(verdicts) {
            let rust = s.verdict(nf);
            assert_eq!(sql, rust, "SQL against Rust: `{e}` -> `{nf}` on {s}");
            assert_eq!(rust, e.eval(s), "Rust against as written: `{e}` on {s}");
            seen[sql as usize] += 1;
            comparisons += 1;
        }
    }
    eprintln!(
        "{} expressions x 127 summaries = {comparisons} comparisons; false/unknown/true = {seen:?}",
        exprs.len()
    );
    assert!(
        seen.iter().all(|n| *n > 1_000),
        "each value is seen: {seen:?}"
    );
    Ok(())
}

/// The kinds of row the aggregation is checked on: ordinary rows stating
/// nothing, each role, each two roles, all three, a role nobody can ask for; the
/// two relations, a relation row carrying a role bit, and a relation this
/// engine does not know.
const ROWS: [(i16, i16); 13] = [
    (0, 0),
    (1, 0),
    (2, 0),
    (4, 0),
    (3, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (64, 0),
    (0, 1),
    (0, 2),
    (1, 2),
    (0, 9),
];

#[tokio::test(flavor = "current_thread")]
async fn the_aggregates_make_the_summary_rust_makes_of_the_same_rows() -> anyhow::Result<()> {
    let docker = testcontainers::clients::Cli::default();
    let (_node, mut conn) = database(&docker).await?;

    // Every set of up to four kinds of row is a pair, once with
    // containment and once without; and a pair with containment and no
    // reference, as an outer join gives it (one row of NULLs).
    let mut pairs: Vec<(Vec<(i16, i16)>, bool)> = Vec::new();
    for mask in 1u32..(1 << ROWS.len()) {
        if mask.count_ones() <= 4 {
            let rows: Vec<_> = (0..ROWS.len())
                .filter(|i| mask & (1 << i) != 0)
                .map(|i| ROWS[i])
                .collect();
            pairs.push((rows.clone(), false));
            pairs.push((rows, true));
        }
    }
    pairs.push((Vec::new(), true));
    let values: Vec<String> = pairs
        .iter()
        .enumerate()
        .flat_map(|(pair, (rows, contained))| {
            let rows: Vec<String> = if rows.is_empty() {
                vec![format!("({pair}, {contained}, NULL::int2, NULL::int2)")]
            } else {
                rows.iter()
                    .map(|(roles, relation)| {
                        format!("({pair}, {contained}, {roles}::int2, {relation}::int2)")
                    })
                    .collect()
            };
            rows
        })
        .collect();
    let aggregates: Vec<String> = reference_aggregates("sr")
        .iter()
        .map(|(name, sql)| format!("{sql} AS {name}"))
        .collect();
    let grouped = format!(
        "(SELECT sr.pair AS id, bool_or(sr.contained) AS has, {} \
          FROM (VALUES {}) AS sr(pair, contained, roles, relation) \
          GROUP BY sr.pair) AS s",
        aggregates.join(", "),
        values.join(", ")
    );

    // The bits (a NULL column, from the outer join's row, is the fact's
    // absence), and the verdicts of the shallow expressions straight over
    // the aggregates.
    let cols = SummaryColumns::qualified("s");
    let mut sqls: Vec<String> = SUMMARY_COLUMNS
        .iter()
        .map(|name| format!("(s.{name} IS TRUE)"))
        .collect();
    let exprs = shallow();
    let forms: Vec<EdgeNf> = exprs.iter().map(EdgeNf::of).collect();
    sqls.extend(forms.iter().map(|nf| verdict_sql(nf, &cols)));

    let rows = run(&mut conn, &grouped, &sqls);
    assert_eq!(rows.len(), pairs.len());
    let mut kinds = std::collections::BTreeSet::new();
    for (id, verdicts) in rows {
        let (pair_rows, contained) = &pairs[id as usize];
        let s = pair_rows
            .iter()
            .map(|(roles, relation)| PairSummary::row(*roles, *relation))
            .chain(contained.then(PairSummary::containment))
            .reduce(PairSummary::add)
            .expect("a pair is drawn with something");
        kinds.insert(s);
        let bits: u8 = verdicts[..8]
            .iter()
            .enumerate()
            .map(|(bit, v)| match v {
                Kleene::True => 1u8 << bit,
                Kleene::False => 0,
                Kleene::Unknown => panic!("`IS TRUE` is never NULL"),
            })
            .sum();
        assert_eq!(bits, s.bits(), "{pair_rows:?}: SQL {bits:08b}, Rust {s}");
        for ((e, nf), sql) in exprs.iter().zip(&forms).zip(&verdicts[8..]) {
            assert_eq!(*sql, s.verdict(nf), "`{e}` on {pair_rows:?}");
        }
    }
    eprintln!("{} pairs, {} distinct summaries", pairs.len(), kinds.len());
    assert_eq!(kinds.len(), 127, "every summary a pair can have");
    Ok(())
}

#[test]
fn the_verdict_renders_as_sql_words() {
    let cols = SummaryColumns::qualified("s");
    let calls = EdgeAst::atom(crate::edge::EdgeAtom::Calls);
    let refs = EdgeAst::atom(crate::edge::EdgeAtom::Refs);
    let has = EdgeAst::atom(crate::edge::EdgeAtom::Has);
    assert_eq!(
        verdict_sql(
            &EdgeNf::of(&EdgeAst::and(refs, EdgeAst::not(calls.clone()))),
            &cols
        ),
        "(((s.refs IS TRUE) AND \
         (CASE WHEN s.calls THEN FALSE WHEN s.unstated THEN NULL ELSE TRUE END)))"
    );
    assert_eq!(
        verdict_sql(&EdgeNf::of(&EdgeAst::or(calls, has)), &cols),
        "(((s.has IS TRUE)) OR ((s.refs IS TRUE) AND \
         (CASE WHEN s.calls THEN TRUE WHEN s.unstated THEN NULL ELSE FALSE END)))"
    );
}

#[test]
fn each_aggregate_is_the_row_test_of_its_fact() {
    let aggregates = reference_aggregates("sr");
    assert_eq!(
        aggregates[0],
        ("refs", "bool_or((sr.relation NOT IN (1, 2)))".to_string())
    );
    assert_eq!(
        aggregates[3],
        (
            "calls",
            "bool_or(((sr.relation NOT IN (1, 2) AND (sr.roles & 1) <> 0)))".to_string()
        )
    );
    assert_eq!(
        aggregates[6],
        (
            "unstated",
            "bool_or(((sr.relation NOT IN (1, 2) AND (sr.roles & 7) = 0)))".to_string()
        )
    );
}

/// THE GROUPED READ'S VARIANTS (unit PA2): the verdict over the aggregates
/// themselves ([`SummaryColumns::aggregated`], what a compiled core's
/// `pair_verdicts` step and a derive's `HAVING` render), kept by each
/// [`PairKeep`] ([`PairTest::having`]), against the Rust verdict of the
/// summary Rust makes of the same rows: `Sure` keeps true, `Possible` true
/// or unknown, `Unknown` unknown only.
#[tokio::test(flavor = "current_thread")]
async fn the_grouped_verdict_keeps_what_each_keep_says() -> anyhow::Result<()> {
    let docker = testcontainers::clients::Cli::default();
    let (_node, mut conn) = database(&docker).await?;
    // Every set of up to three kinds of reference row is a pair (a group
    // expression reads no containment).
    let mut pairs: Vec<Vec<(i16, i16)>> = Vec::new();
    for mask in 1u32..(1 << ROWS.len()) {
        if mask.count_ones() <= 3 {
            pairs.push(
                (0..ROWS.len())
                    .filter(|i| mask & (1 << i) != 0)
                    .map(|i| ROWS[i])
                    .collect(),
            );
        }
    }
    let values: Vec<String> = pairs
        .iter()
        .enumerate()
        .flat_map(|(pair, rows)| {
            rows.iter()
                .map(move |(roles, relation)| format!("({pair}, {roles}::int2, {relation}::int2)"))
        })
        .collect();
    let exprs: Vec<EdgeAst> = shallow()
        .into_iter()
        .chain(shallow().into_iter().map(EdgeAst::not))
        .filter(|e| EdgeNf::of(e).class() == crate::edge::EdgeClass::Group)
        .collect();
    assert!(exprs.len() > 20, "group expressions: {}", exprs.len());
    let keeps = [PairKeep::Sure, PairKeep::Possible, PairKeep::Unknown];
    let mut sqls: Vec<String> = Vec::new();
    for e in &exprs {
        for keep in keeps {
            sqls.push(PairTest::new(EdgeNf::of(e), keep).having("sr"));
        }
    }
    let mut rows_out: Vec<(i32, Vec<Kleene>)> = Vec::new();
    for chunk in sqls.chunks(150) {
        let query = format!(
            "SELECT sr.pair::int4 AS id, array_to_string(ARRAY[{}]::boolean[], ',', 'U') AS verdicts \
             FROM (VALUES {}) AS sr(pair, roles, relation) GROUP BY sr.pair ORDER BY sr.pair",
            chunk.join(", "),
            values.join(", ")
        );
        let rows: Vec<Verdicts> = diesel::sql_query(&query).load(&mut conn)?;
        if rows_out.is_empty() {
            rows_out = rows.iter().map(|r| (r.id, Vec::new())).collect();
        }
        for (row, (id, out)) in rows.iter().zip(rows_out.iter_mut()) {
            assert_eq!(row.id, *id);
            out.extend(row.verdicts.split(',').map(parse));
        }
    }
    assert_eq!(rows_out.len(), pairs.len());
    let mut compared = 0usize;
    for (id, kept) in rows_out {
        let s = pairs[id as usize]
            .iter()
            .map(|(roles, relation)| PairSummary::row(*roles, *relation))
            .reduce(PairSummary::add)
            .expect("a pair has a row");
        for (at, e) in exprs.iter().enumerate() {
            let v = s.verdict(&EdgeNf::of(e));
            for (k, keep) in keeps.iter().enumerate() {
                let want = match keep {
                    PairKeep::Sure => v == Kleene::True,
                    PairKeep::Possible => v != Kleene::False,
                    PairKeep::Unknown => v == Kleene::Unknown,
                };
                assert_eq!(
                    kept[at * keeps.len() + k],
                    Kleene::of(want),
                    "`{e}` kept {keep:?} on {s}"
                );
                compared += 1;
            }
        }
    }
    eprintln!("{compared} comparisons");
    Ok(())
}

/// THE TWO-TABLE READ'S VARIANTS (unit TT1): the verdict over the
/// aggregates of reference rows and containment rows together
/// ([`SummaryColumns::two_tables`]: a containment row carries NULL `roles`
/// and `relation` and `contained` true), kept by each [`PairKeep`], and what
/// a kept pair shows ([`PairTest::shows`]), against the Rust verdict and
/// [`EdgeNf::shows_symbol`] of the summary Rust makes of the same rows.
#[tokio::test(flavor = "current_thread")]
async fn the_two_table_verdict_keeps_and_shows_what_rust_says() -> anyhow::Result<()> {
    let docker = testcontainers::clients::Cli::default();
    let (_node, mut conn) = database(&docker).await?;
    // Every set of up to two kinds of reference row, with containment and
    // without, and containment alone.
    let mut pairs: Vec<(Vec<(i16, i16)>, bool)> = vec![(Vec::new(), true)];
    for mask in 1u32..(1 << ROWS.len()) {
        if mask.count_ones() <= 2 {
            let rows: Vec<(i16, i16)> = (0..ROWS.len())
                .filter(|i| mask & (1 << i) != 0)
                .map(|i| ROWS[i])
                .collect();
            pairs.push((rows.clone(), false));
            pairs.push((rows, true));
        }
    }
    let values: Vec<String> = pairs
        .iter()
        .enumerate()
        .flat_map(|(pair, (rows, contained))| {
            rows.iter()
                .map(move |(roles, relation)| {
                    format!("({pair}, {roles}::int2, {relation}::int2, FALSE)")
                })
                .chain(
                    contained
                        .then(|| format!("({pair}, NULL::int2, NULL::int2, TRUE)"))
                        .into_iter(),
                )
        })
        .collect();
    let exprs: Vec<EdgeAst> = shallow()
        .into_iter()
        .chain(shallow().into_iter().map(EdgeAst::not))
        .chain(depth_two().into_iter().step_by(97))
        .filter(|e| {
            let nf = EdgeNf::of(e);
            nf.class() == crate::edge::EdgeClass::TwoTable && nf.never_true().is_empty()
        })
        .collect();
    assert!(exprs.len() > 20, "two-table expressions: {}", exprs.len());
    let keeps = [PairKeep::Sure, PairKeep::Possible, PairKeep::Unknown];
    let mut sqls: Vec<String> = Vec::new();
    for e in &exprs {
        for keep in keeps {
            let test = PairTest::new(EdgeNf::of(e), keep);
            sqls.push(test.having("sr"));
            sqls.push(test.shows("sr"));
        }
    }
    let mut rows_out: Vec<(i32, Vec<Kleene>)> = Vec::new();
    for chunk in sqls.chunks(150) {
        let query = format!(
            "SELECT sr.pair::int4 AS id, array_to_string(ARRAY[{}]::boolean[], ',', 'U') AS verdicts \
             FROM (VALUES {}) AS sr(pair, roles, relation, contained) GROUP BY sr.pair \
             ORDER BY sr.pair",
            chunk.join(", "),
            values.join(", ")
        );
        let rows: Vec<Verdicts> = diesel::sql_query(&query).load(&mut conn)?;
        if rows_out.is_empty() {
            rows_out = rows.iter().map(|r| (r.id, Vec::new())).collect();
        }
        for (row, (id, out)) in rows.iter().zip(rows_out.iter_mut()) {
            assert_eq!(row.id, *id);
            out.extend(row.verdicts.split(',').map(parse));
        }
    }
    assert_eq!(rows_out.len(), pairs.len());
    let mut compared = 0usize;
    for (id, got) in rows_out {
        let (rows, contained) = &pairs[id as usize];
        let s = rows
            .iter()
            .map(|(roles, relation)| PairSummary::row(*roles, *relation))
            .chain(contained.then(PairSummary::containment))
            .reduce(PairSummary::add)
            .expect("a pair has a row");
        for (at, e) in exprs.iter().enumerate() {
            let nf = EdgeNf::of(e);
            let v = s.verdict(&nf);
            for (k, keep) in keeps.iter().enumerate() {
                let kept = match keep {
                    PairKeep::Sure => v == Kleene::True,
                    PairKeep::Possible => v != Kleene::False,
                    PairKeep::Unknown => v == Kleene::Unknown,
                };
                let i = (at * keeps.len() + k) * 2;
                assert_eq!(got[i], Kleene::of(kept), "`{e}` kept {keep:?} on {s}");
                if kept {
                    let shows = nf.shows_symbol(s, *keep != PairKeep::Sure);
                    assert_eq!(got[i + 1], Kleene::of(shows), "`{e}` shows {keep:?} on {s}");
                }
                compared += 1;
            }
        }
    }
    eprintln!("{compared} comparisons");
    Ok(())
}
