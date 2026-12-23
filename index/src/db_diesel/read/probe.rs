//! Probes: the reads that size a statement, or find what passes its
//! neighbours' tests, before it is read; and the asks of `which_relate`.

use super::*;

impl Index {
    /// THE READ OF A STATEMENT'S OWN WORDS KEPT TO A CAP IN SYMBOLS (unit
    /// U2b, [`SymbolCap`]): what the probe and the symbols step of a
    /// statement's own read both ask, one statement ([`symbols_read`]).
    ///
    /// The rows `filter` selects are read to the kept-rows budget
    /// (`cap.rows()`), and the read STOPS AT `cap + 1` SYMBOLS: a statement
    /// with more symbols than the cap is cut after the rows that showed it
    /// so, whatever the budget.  Within the cap and the budget every row was
    /// read: the statement is whole, and its instance ids are returned.
    /// Past the budget with at most `cap` symbols, one more read, stopped
    /// at its first row, says whether a symbol the budget did not reach
    /// exists: if one does symbols are missing (cut), if none does every
    /// symbol is among those found, and only their rows can be missing
    /// (not every instance read).  That look has a budget of its own (unit H1,
    /// [`SymbolCap::look`]): one that reads to it has settled nothing, and
    /// the read is cut, with the rows it counted its symbols over.  No
    /// order: which symbols a cut read keeps is the executor's.  Combined
    /// visibility, through the SQL cache.
    ///
    /// ONE STATEMENT FOR BOTH ASKS: the probe of a statement and the
    /// symbols step of its own read are the same text with the same binds
    /// wherever the probe cap is the read cap (the default), so the SQL
    /// cache answers the second from the first.
    pub(super) async fn symbols_of(
        &self,
        filter: &NodePredicate,
        cap: SymbolCap,
        eph: &EphContext,
    ) -> Result<SymbolsRead> {
        let vis = EphVisibility::combined(eph);
        let rows: std::sync::Arc<Vec<(i64, i64)>> =
            self.cached_load(symbols_read(filter, cap, &vis)).await?;
        let mut instances = Vec::new();
        let mut symbols = Vec::new();
        let (mut past_budget, mut other) = (false, false);
        for &(kind, id) in rows.iter() {
            match kind {
                SYMBOLS_READ_INSTANCE => instances.push(id),
                SYMBOLS_READ_SYMBOL => symbols.push(SymbolId::from(id)),
                SYMBOLS_READ_PAST_BUDGET => past_budget = true,
                _ => other = true,
            }
        }
        let symbols = canonical_ids(symbols);
        let outcome = if cap.symbols().is_cut(symbols.len()) || other {
            CapOutcome::Cut
        } else if past_budget {
            CapOutcome::InPart
        } else {
            CapOutcome::Whole
        };
        // Past the budget the counted rows come back unless the look found a
        // symbol past them: not every instance read, or cut by a look that settled
        // nothing (unit H1), whose rows are the same.
        let counted = outcome != CapOutcome::Whole && !instances.is_empty();
        let rows = || Set::canonical(SymbolInstanceId::all(instances.iter().copied()));
        Ok(SymbolsRead {
            instances: (outcome == CapOutcome::Whole).then(rows),
            counted: counted.then(rows),
            symbols,
            outcome,
        })
    }

    /// THE SYMBOLS A STATEMENT'S OWN READ KEEPS (unit U2b, the symbols step
    /// of [`SymbolCap`]): the distinct symbols of the rows `filter` selects,
    /// at most `cap + 1`, and whether symbols are missing
    /// ([`Self::symbols_of`]).
    pub(super) async fn kept_symbols(
        &self,
        filter: &NodePredicate,
        cap: SymbolCap,
        eph: &EphContext,
    ) -> Result<KeptSymbols> {
        let read = self.symbols_of(filter, cap, eph).await?;
        Ok(KeptSymbols {
            cut: read.outcome == CapOutcome::Cut,
            ids: read.symbols,
            rows: read.counted,
        })
    }

    /// Capped cardinality probe (unit U2b: in symbols): the instance ids of
    /// the rows `filter` selects, kept to the probe cap AS ANY READ OF A
    /// STATEMENT'S ROWS IS ([`SymbolCap::of_probe`], [`Self::symbols_of`]).
    ///
    /// This is the dynamic-cost primitive of probe-driven execution: an
    /// id-fetch, NOT a `COUNT(*)`.  WHOLE ([`ProbeOutcome::Resolved`]) when
    /// the statement has at most `cap` symbols and their rows fit the row
    /// budget (`cap × KEPT_ROWS_PER_CAP`): the probe then holds the
    /// statement's exact current-instance set and never needs re-running.
    /// Otherwise capped: the read stopped at `cap + 1` symbols or past the
    /// row budget, and returned no ids but the symbols it kept, which are
    /// the symbols step of the statement's own read where the probe cap is
    /// the read cap ([`ReadBound::by_kept`]).
    ///
    /// Runs in Combined visibility through the SQL cache, mirroring
    /// [`Index::resolve_filter_to_ids`].
    pub async fn probe_instance_ids(
        &self,
        filter: &NodePredicate,
        cap: usize,
        eph: &EphContext,
    ) -> Result<ProbeOutcome> {
        let _span = tracing::info_span!("probe_instance_ids", cap).entered();
        let t0 = std::time::Instant::now();
        let read = self
            .symbols_of(filter, SymbolCap::of_probe(cap), eph)
            .await?;
        let symbols = read.symbols.len();
        let outcome = match read.instances {
            Some(ids) => ProbeOutcome::Resolved(ids),
            None => ProbeOutcome::Capped(KeptSymbols {
                cut: read.outcome == CapOutcome::Cut,
                ids: read.symbols,
                rows: read.counted,
            }),
        };
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            symbols,
            capped = matches!(outcome, ProbeOutcome::Capped(_)),
            "probe completed",
        );
        Ok(outcome)
    }

    /// Which rows of one statement relate to some row of its neighbour.
    ///
    /// WHEN THE LISTS CANNOT PROVE AN ABSENCE, THE ENGINE ASKS WHICH ROWS
    /// RELATE.  Narrowing drops a row for want of evidence, and its evidence
    /// is two lists, one from each side, each cut at the read limit.  When
    /// both are cut the drop proves nothing.  But the question narrowing has
    /// is not "list everything between these two statements" -- 12,903
    /// reference occurrences between `mod("amdgpu")` and what in it uses
    /// `spinlock_t` -- it is "which of these rows relate at all".  That set
    /// is no larger than the statement asked about, which fits the cap by
    /// construction, so it cannot overflow.
    ///
    /// `parents` and `children` are the instances of the two statements; `want`
    /// says whose rows the answer names; `by_symbol` which of the two
    /// statements says `symbol`.  The relation is the line's (`DECISIONS.md`
    /// §4h, unit M2): a parent THING to a child's thing along containment (a
    /// containment row reaches the held instance) and to a child's symbol
    /// along a reference.  A thing is a row itself, every place of a
    /// container (read through its symbol), or, for a statement that says
    /// `symbol`, every instance of its symbol.  A parent row relates when
    /// some place of its thing holds a visible instance of a child's thing
    /// or encloses a reference to a child's symbol; a child row when some
    /// place of a parent's thing holds an instance of its thing or refers to
    /// its symbol.  So a notice counts what the line would relate.  No listing filter: the neighbour's own side read
    /// never has one, so the union the lists form does not either, and what an
    /// optional statement leaves out is absent from its rows already.
    ///
    /// The answer is bounded in rows, not in work: a container that refers to
    /// none of the symbols has every reference inside it looked at.  So the
    /// references are read from ONE side into a bounded step
    /// ([`ASK_REFERENCES_PER_CAP`]) -- the side with fewer rows first, the
    /// other if that ran out -- and joined to the other side's extents.  If
    /// both ran out, `whole` is false: the ids are still true, and the caller
    /// is where it was without asking.
    ///
    /// `edge` is what "relate" means here: containment if it accepts it, and
    /// the references that pass its test, read under that test.
    ///
    /// `way` is which way the line is followed (`DECISIONS.md` §4j, unit
    /// BE): where it SELECTS the parent, a place of a parent's thing relates
    /// only when it has a body ([`fragments::has_body`]), as the statement's
    /// own read asks; where it LISTS the child from a parent that is there
    /// already, every place does.  So a notice counts what the line would
    /// relate, by the same rule.
    ///
    /// Either side may be cut: the rows asked about are then some of their
    /// statement's, and what relates is found among those.
    pub async fn which_relate(
        &self,
        parents: &Operand<SymbolInstanceId>,
        children: &Operand<SymbolInstanceId>,
        want: AskSide,
        by_symbol: BySymbol,
        edge: Edge,
        way: Way,
        eph: &EphContext,
    ) -> Result<Related> {
        self.relate(parents, children, want, by_symbol, edge, way, false, eph)
            .await
    }

    /// [`Self::which_relate`], the references read from the PARENTS' side
    /// only (unit BN): where the parents are a few rows a notice holds and
    /// the children a target with hundreds of thousands of references
    /// (`u32`), the references inside the parents are what is cheap to read.
    /// Past the budget it is not whole, as `which_relate` is when both sides
    /// ran out.
    #[allow(clippy::too_many_arguments)]
    pub async fn which_relate_inside_parents(
        &self,
        parents: &Operand<SymbolInstanceId>,
        children: &Operand<SymbolInstanceId>,
        want: AskSide,
        by_symbol: BySymbol,
        edge: Edge,
        way: Way,
        eph: &EphContext,
    ) -> Result<Related> {
        self.relate(parents, children, want, by_symbol, edge, way, true, eph)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn relate(
        &self,
        parents: &Operand<SymbolInstanceId>,
        children: &Operand<SymbolInstanceId>,
        want: AskSide,
        by_symbol: BySymbol,
        edge: Edge,
        way: Way,
        inside_parents_only: bool,
        eph: &EphContext,
    ) -> Result<Related> {
        use super::relation::PROBE_OVERFLOW;

        let canonical = |ids: &Operand<SymbolInstanceId>| {
            canonical_ids(
                match ids {
                    Operand::Whole(set) => set.ids(),
                    Operand::Cut(set) => set.legacy_cut_ids(),
                }
                .iter()
                .copied(),
            )
        };
        let (parents, children) = (canonical(parents), canonical(children));
        if parents.is_empty() || children.is_empty() {
            return Ok(Related {
                ids: vec![],
                whole: true,
            });
        }
        let _span = tracing::info_span!(
            "which_relate",
            parents = parents.len(),
            children = children.len(),
            refs = edge.refs().is_some(),
            has = edge.has()
        )
        .entered();
        let t0 = std::time::Instant::now();
        let vis = EphVisibility::combined(eph);
        let budget: Option<i64> = match eph.read_cap() {
            0 => None,
            cap => Some((cap * ASK_REFERENCES_PER_CAP) as i64),
        };

        let mut ids: Vec<i64> = Vec::new();
        let mut whole = true;
        let mut walked = "";
        if edge.has() {
            let rows: std::sync::Arc<Vec<i64>> = self
                .cached_load(ask_statement(
                    &parents,
                    &children,
                    want,
                    by_symbol,
                    way,
                    AskStep::Containment,
                    RefTest::EVERY,
                    budget,
                    &vis,
                ))
                .await
                .map_err(|e| anyhow::anyhow!("Failed to ask which rows hold: {}", e))?;
            // The places of the parents' things ran past the budget: the
            // rows found are true, and not all of them.
            whole &= !rows.contains(&PROBE_OVERFLOW);
            ids.extend(rows.iter().copied().filter(|&id| id != PROBE_OVERFLOW));
        }
        if let Some(test) = edge.refs() {
            // Fewer rows first: one file against the thousand things it
            // names is read from the file, a module against one hot type
            // from the type.
            let order: &[AskStep] = if inside_parents_only {
                &[AskStep::ReferencesInParents]
            } else if children.len() <= parents.len() {
                &[AskStep::ReferencesToChildren, AskStep::ReferencesInParents]
            } else {
                &[AskStep::ReferencesInParents, AskStep::ReferencesToChildren]
            };
            let had = whole;
            whole = false;
            for &step in order {
                let rows: std::sync::Arc<Vec<i64>> = self
                    .cached_load(ask_statement(
                        &parents, &children, want, by_symbol, way, step, test, budget, &vis,
                    ))
                    .await
                    .map_err(|e| anyhow::anyhow!("Failed to ask which rows refer: {}", e))?;
                if rows.contains(&PROBE_OVERFLOW) {
                    continue;
                }
                ids.extend(rows.iter().copied());
                whole = had;
                walked = match step {
                    AskStep::ReferencesToChildren => "children",
                    _ => "parents",
                };
                break;
            }
        }
        let ids = canonical_ids(SymbolInstanceId::all(ids));
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            rows = ids.len(),
            whole,
            walked,
            "which_relate completed",
        );
        Ok(Related { ids, whole })
    }
}

/// THE SYMBOLS OF A STATEMENT'S ROWS, STOPPED AT `cap + 1` (unit U2b): the
/// head of the probe and of the symbols step of a statement's own read.
///
/// `WITH RECURSIVE {p}_rows AS MATERIALIZED (rows LIMIT (SELECT budget)),
/// {p}_symbols(symbol) AS (… UNION …), {p}_seen AS MATERIALIZED (SELECT
/// symbol FROM {p}_symbols LIMIT cap + 1)`; `tail` follows (more relations,
/// then the outer query).
///
/// - The distinct symbols are STREAMED: a recursive `UNION` hands on each
///   symbol the first time a row shows it (its non-recursive term is read
///   row by row, each new one returned at once), so `{p}_seen` stops reading
///   `{p}_rows` at `cap + 1` symbols.  `SELECT DISTINCT` reads every row
///   before it returns one: `g"*lock*"` (150,536 rows of 82,597 symbols on
///   the kernel) read 10,001 rows where 1,234 show 1,001 symbols.
/// - The row budget is a `LIMIT` THE PLANNER CANNOT SEE (`(SELECT n)`): it
///   then plans the rows for their first tenth, as a cursor's are, which is
///   what a read that stops at `cap + 1` symbols takes of them.  Written as
///   a constant, the budget of 10,001 was most of the rows the planner
///   expected of a glob, and it chose a plan for all of them (a bitmap of
///   the project's 5.3 M symbols, 150 ms before the first row of
///   `g"*alloc*"`; 22 ms with the budget hidden).
///
/// `rows` selects the symbol as `symbol`.  The budget and the cap are
/// written as numbers.
fn streamed_symbols(
    prefix: &str,
    rows: impl diesel::query_builder::QueryFragment<Pg> + Send + 'static,
    cap: SymbolCap,
    tail: relation::Spliced,
) -> SymbolsStatement {
    let budget = match cap.rows() {
        ReadLimit::UNLIMITED => String::new(),
        rows => format!(" LIMIT (SELECT {}::bigint)", rows.get()),
    };
    let seen = match cap.symbols() {
        ReadLimit::UNLIMITED => String::new(),
        symbols => format!(" LIMIT {}", symbols.get()),
    };
    SymbolsStatement {
        body: relation::Spliced::new()
            .sql(format!("WITH RECURSIVE {prefix}_rows AS MATERIALIZED ("))
            .part(rows)
            .sql(format!(
                "{budget}), {prefix}_symbols(symbol) AS (SELECT symbol FROM {prefix}_rows \
                 UNION SELECT symbol FROM {prefix}_symbols WHERE false), \
                 {prefix}_seen AS MATERIALIZED (SELECT symbol FROM {prefix}_symbols{seen})"
            ))
            .part(tail),
    }
}

/// Whether the rows of [`streamed_symbols`] (`prefix`) are within the cap
/// in symbols and the budget in rows: SQL, each count a one-time condition,
/// the rows counted only when the symbols are within the cap (then they
/// were all read).  A `CASE`, because the planner orders the operands of
/// an `AND` as it likes: counted first, the rows of a statement cut in
/// symbols would be read on to the budget.
fn within_cap(prefix: &str, cap: SymbolCap) -> String {
    format!(
        "CASE WHEN (SELECT count(*) FROM {prefix}_seen) < {} \
         THEN (SELECT count(*) FROM {prefix}_rows) < {} ELSE false END",
        cap.symbols().get(),
        cap.rows().get()
    )
}

/// The kinds of the rows of [`symbols_read`], its first column.
const SYMBOLS_READ_INSTANCE: i64 = 1;
const SYMBOLS_READ_SYMBOL: i64 = 2;
const SYMBOLS_READ_PAST_BUDGET: i64 = 3;
const SYMBOLS_READ_OTHER: i64 = 4;

/// The statement of [`Index::symbols_of`] under `vis`: `(kind, id)` rows.
///
/// - `(1, instance)`: every row read, when within the cap in symbols and
///   the budget in rows ([`within_cap`]), or past the budget with no symbol
///   found past it (not every instance read, unit D2: the rows the symbols were
///   counted over, so a row of each; or cut by a look that settled
///   nothing, unit H1);
/// - `(2, symbol)`: the symbols seen ([`streamed_symbols`]), at most
///   `cap + 1`;
/// - `(3, 0)` when the rows ran past the budget with at most `cap` symbols,
///   and then `(4, 0)` when a row of another symbol lies past the budget
///   (`sym_other`, read only then, stopped at its first row), or the look
///   read to its limit without finding one (unit H1, [`relation::Look`]:
///   the statement's rows read to [`SymbolCap::look`], settled nothing).  A
///   `CASE`, so that the planner cannot read it first: 29 ms of `g"*_init"`
///   for nothing.
fn symbols_read(filter: &NodePredicate, cap: SymbolCap, vis: &EphVisibility) -> SymbolsStatement {
    let rows_of = || {
        let mut q = build_current_id_query(vis);
        if let Some(expr) = filter.compose_current(vis) {
            q = q.filter(expr);
        }
        q
    };
    let rows = rows_of().select(diesel::dsl::sql::<diesel::sql_types::BigInt>(
        "\"index\".\"symbol_instances\".\"id\" AS id, \"index\".\"symbols\".\"id\" AS symbol",
    ));
    // The look past the budget (unit H1): the statement's rows again, read
    // to the look's limit, hidden from the planner as the budget is
    // ([`streamed_symbols`]); a row of a symbol not seen among them cuts,
    // and so does a look that reads to its limit, having settled nothing.
    let look = match cap.look() {
        ReadLimit::UNLIMITED => String::new(),
        limit => format!(" LIMIT (SELECT {}::bigint)", limit.get()),
    };
    let other = rows_of().select(diesel::dsl::sql::<diesel::sql_types::BigInt>(
        "\"index\".\"symbols\".\"id\" AS symbol",
    ));
    let not_seen = "NOT (o.symbol IN (SELECT symbol FROM sym_seen))";
    let looked = relation::Look {
        look: "sym_other",
        not_kept: not_seen,
        limit: cap.look().get(),
    };
    let whole = within_cap("sym", cap);
    let past = format!(
        "CASE WHEN {whole} THEN false ELSE (SELECT count(*) FROM sym_seen) < {} END",
        cap.symbols().get()
    );
    // The rows kept (unit D2, [`relation::KeptRows`]): the symbols were
    // counted over `sym_rows`, read to the budget, so the rows kept are
    // those, whole or not every instance read (no symbol past the budget).
    let seen = relation::RelationName::named("sym_seen");
    let kept = relation::KeptRows {
        counted: "sym_rows",
        row: "c.id AS id, c.symbol AS symbol",
        test: None,
        kept: &seen,
    }
    .all();
    // The rows the symbols were counted over are kept unless the look found
    // a symbol past them: a look that settled nothing keeps them, and the
    // read is cut (its rows are what it kept whatever the look found).
    let kept_when = format!(
        "CASE WHEN {whole} THEN true WHEN {past} THEN NOT {} ELSE false END",
        looked.found()
    );
    streamed_symbols(
        "sym",
        rows,
        cap,
        relation::Spliced::new()
            .sql(", sym_other AS MATERIALIZED (")
            .part(other)
            .sql(format!(
                "{look}) (SELECT {SYMBOLS_READ_INSTANCE}::bigint, k.id FROM ({kept}) k WHERE {kept_when}) \
                 UNION ALL (SELECT {SYMBOLS_READ_SYMBOL}::bigint, symbol FROM sym_seen) \
                 UNION ALL (SELECT {SYMBOLS_READ_PAST_BUDGET}::bigint, 0::bigint WHERE {past}) \
                 UNION ALL (SELECT {SYMBOLS_READ_OTHER}::bigint, 0::bigint \
                 WHERE CASE WHEN {past} THEN {} ELSE false END)",
                looked.cuts()
            )),
    )
}

/// A statement of [`streamed_symbols`]: two `bigint` columns.
pub(super) struct SymbolsStatement {
    body: relation::Spliced,
}

impl diesel::query_builder::QueryId for SymbolsStatement {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::Query for SymbolsStatement {
    type SqlType = (diesel::sql_types::BigInt, diesel::sql_types::BigInt);
}

impl diesel::query_builder::QueryFragment<Pg> for SymbolsStatement {
    fn walk_ast<'b>(
        &'b self,
        out: diesel::query_builder::AstPass<'_, 'b, Pg>,
    ) -> diesel::QueryResult<()> {
        self.body.walk_ast(out)
    }
}

/// The outer query of an ask ([`ask_statement`]): raw SQL over the
/// statement's relations; one id column.
pub(super) struct ProbeSurvivors {
    pub(super) sql: String,
}

impl diesel::query_builder::QueryId for ProbeSurvivors {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::Query for ProbeSurvivors {
    type SqlType = diesel::sql_types::BigInt;
}

impl diesel::query_builder::QueryFragment<Pg> for ProbeSurvivors {
    fn walk_ast<'b>(
        &'b self,
        mut out: diesel::query_builder::AstPass<'_, 'b, Pg>,
    ) -> diesel::QueryResult<()> {
        out.push_sql(&self.sql);
        Ok(())
    }
}

/// How many reference rows a bounded read may read per row of its cap.
///
/// The derive of children through references (`find_child_instance_ids`)
/// reads the references first, at most `cap * PROBE_ROLE_ROWS_PER_CAP`
/// rows; past that it says "capped" without looking further (see
/// `Relation::bounded`).
///
/// Ten, measured on the kernel at the default cap of 1000: reading 10,001
/// reference rows takes 40-300 ms for the hottest names there are
/// (`device`, `inode`, `NULL`, `u32`, `task_struct`), against 17 s to 60 s+
/// for reading them all.
pub const PROBE_ROLE_ROWS_PER_CAP: usize = 10;

/// WHICH WAY A LINE IS FOLLOWED (`DECISIONS.md` §4j, unit BE): it selects
/// its parent, or it lists its child from a parent that is there already.
/// A line selects its parent only when what the parent stands for has a
/// body: unmarked, the instance at its parent end ([`fragments::has_body`]);
/// under `symbol`, the symbol (unit BS); a line that lists asks nothing of
/// it.  The reference evaluator states the same (`Way` there).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// The line is the reason the parent statement's row is kept: the line
    /// of a required child, and the line through which an optional
    /// statement is found from its child.
    SelectsParent,
    /// The parent is there; the line finds an optional child listed from
    /// it (`"a" { }`, `"a" { func }`).
    ListsChild,
    /// The line starts at each instance of the parent that has a body
    /// itself, whatever the parent stands for: what an UNMARKED statement
    /// asks, read over every place of a symbol (`BySymbol::parents`).  The
    /// question of the notices of what was not asked (unit BN): whether
    /// an unmarked statement asked a symbol through another of its
    /// instances.  Under `symbol` a line selects its parent by the symbol's
    /// body ([`Way::SelectsParent`], unit BS), which is not that question.
    AtOwnBodies,
}

/// Whose rows [`Index::which_relate`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskSide {
    /// The parents that refer to, or hold, one of the children.
    Parents,
    /// The children that one of the parents refers to, or holds.
    Children,
}

/// Which of the two statements [`Index::which_relate`] asks about says
/// `symbol` (`DECISIONS.md` §4h): its rows stand for their symbols, every
/// instance of which is a place of the thing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BySymbol {
    pub parents: bool,
    pub children: bool,
}

/// What [`Index::which_relate`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Related {
    /// Rows that relate (sorted).  Every one is true whatever `whole` says.
    pub ids: Vec<SymbolInstanceId>,
    /// These are all of them.  False when the references could not be read
    /// within the budget from either side: the rest is not known.
    pub whole: bool,
}

/// How many references [`Index::which_relate`] may read per row of the cap.
///
/// The ask reads the references on one side of the question -- those to the
/// children's symbols, or those inside the parents -- and joins them to the
/// other side.  Measured on the kernel, warm: 167,488 references to the 129
/// symbols between `mod("amdgpu")` and `spinlock_t` in 70 ms, the 823,002
/// inside the module in 212 ms.  Two hundred per cap row is 200,000 at the
/// default cap: about 85 ms to read, and no more than twice that when the
/// first side runs out and the second is tried.  Past it the ask answers
/// "not known" and narrowing marks the statement incomplete, as it did
/// before there was an ask.
pub const ASK_REFERENCES_PER_CAP: usize = 200;

/// One statement of [`Index::which_relate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AskStep {
    /// Join the two sets of extents.
    Containment,
    /// Read the references to the children's symbols, find the parents
    /// around them.
    ReferencesToChildren,
    /// Read the references inside the parents, keep those to the children's
    /// symbols.
    ReferencesInParents,
}

/// `WITH <the two statements' rows, the references read> <the rows wanted>`.
///
/// The spellings are those that planned well on the kernel
/// (`perf/PROBE_BASELINE.md`, "Walk and test"): each side's rows in a
/// materialised relation of their own, the one bounded read driven from an index (`to_symbol`, or
/// `(from_object, dfs_enter)`), and a plain join after it.
#[allow(clippy::too_many_arguments)]
fn ask_statement(
    parents: &[SymbolInstanceId],
    children: &[SymbolInstanceId],
    want: AskSide,
    by_symbol: BySymbol,
    way: Way,
    step: AskStep,
    test: RefTest,
    budget: Option<i64>,
    vis: &EphVisibility,
) -> With<ProbeSurvivors> {
    let parent_set = InstanceSet::Ids(parents.to_vec());
    let child_set = InstanceSet::Ids(children.to_vec());
    let bounded = |relation: Relation| match budget {
        Some(budget) => relation.bounded(budget),
        None => relation,
    };
    let columns = |x: &str, marked: bool| {
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql(format!(
                "SELECT {x}.id AS id, {x}.symbol AS symbol, {x}.object_id AS object_id, \
                 {x}.dfs_enter AS dfs_enter, {x}.dfs_exit AS dfs_exit, \
                 {x}.nesting_level AS nesting_level, "
            ))
            .thing_in(x, marked)
            .sql(" AS thing")
    };
    // Whether a place of a parent's thing may start the line (unit BE): one
    // with a body where the line selects its parent, any where it lists.
    let body = |x: &str| match way {
        Way::SelectsParent | Way::AtOwnBodies => {
            format!(", {} AS {}", fragments::has_body(x), fragments::BODY)
        }
        Way::ListsChild => format!(", true AS {}", fragments::BODY),
    };
    // The parents asked about, and the places of their things (unit W2,
    // W1's point 4: a given container row stands for every place of its
    // container; unit M2: a row of a statement that says `symbol` for every
    // instance of its symbol): the given rows, and every visible place
    // (type `Containment`, a bind; any instance, marked) of each thing 0
    // among them, read through its symbol.  Bounded by the budget of the
    // references read: past it the ask is not whole.
    let given = Relation::new(
        "ask_given",
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql("SELECT x.id AS id, x.symbol AS symbol, ")
            .thing_in("x", by_symbol.parents)
            .sql(" AS thing FROM index.symbol_instances x WHERE ")
            .eph_visibility("x.layer", vis)
            .sql(" AND ")
            .in_set("x.id", &parent_set)
            .build(),
    );
    // UNDER `symbol` THE SYMBOL IS ASKED AS A WHOLE (unit BS): where the
    // line selects a marked parent, a place starts it when the SYMBOL has a
    // body, decided once per symbol (`g.symbol`, a value in the `LATERAL`,
    // so the probe is computed once per symbol: `init_module` has 9,714
    // places).  Every given row of a marked statement is a place of its
    // symbol, read again by the `LATERAL`: the given rows are not read as
    // their own arm.
    let places = if by_symbol.parents && way == Way::SelectsParent {
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql(format!(
                "SELECT p.* FROM (SELECT DISTINCT symbol FROM {} WHERE thing = 0) g \
                 CROSS JOIN LATERAL (SELECT p.id AS id, p.symbol AS symbol, \
                 p.object_id AS object_id, p.dfs_enter AS dfs_enter, p.dfs_exit AS dfs_exit, \
                 p.nesting_level AS nesting_level, 0::bigint AS thing, ({} OR ",
                given.name(),
                fragments::has_body("p")
            ))
            .symbol_has_body("g.symbol", vis)
            .sql(format!(
                ") AS {} FROM index.symbol_instances p WHERE p.symbol = g.symbol AND ",
                fragments::BODY
            ))
    } else {
        columns("x", by_symbol.parents)
            .sql(body("x"))
            .sql(" FROM index.symbol_instances x WHERE ")
            .eph_visibility("x.layer", vis)
            .sql(" AND ")
            .in_set("x.id", &parent_set)
            .sql(format!(
                " UNION SELECT p.* FROM (SELECT DISTINCT symbol FROM {} WHERE thing = 0) g \
                 CROSS JOIN LATERAL (",
                given.name()
            ))
            .sql(format!(
                "SELECT p.id AS id, p.symbol AS symbol, p.object_id AS object_id, \
                 p.dfs_enter AS dfs_enter, p.dfs_exit AS dfs_exit, \
                 p.nesting_level AS nesting_level, 0::bigint AS thing{} \
                 FROM index.symbol_instances p WHERE p.symbol = g.symbol AND ",
                body("p")
            ))
    };
    let places = if by_symbol.parents {
        places
    } else {
        places
            .sql("p.instance_type = ")
            .instance_type(crate::symbols::InstanceType::Containment)
            .sql(" AND ")
    };
    let places = bounded(Relation::new(
        "ask_parents",
        places
            .eph_visibility("p.layer", vis)
            .sql(" OFFSET 0) p")
            .build(),
    ));
    // The children asked about, each with its thing in the child's sense.
    let children_rel = Relation::new(
        "ask_children",
        columns("y", by_symbol.children)
            .sql(" FROM index.symbol_instances y WHERE ")
            .eph_visibility("y.layer", vis)
            .sql(" AND ")
            .in_set("y.id", &child_set)
            .build(),
    );
    // A parent relates by its THING: some place of it relates (`places`,
    // the rows the step's answer names).
    let by_thing = |answer: String| -> String {
        match want {
            AskSide::Parents => format!(
                "SELECT g.id FROM {given} g WHERE (g.symbol, g.thing) IN \
                 (SELECT p.symbol, p.thing FROM {places} p WHERE p.id IN ({answer}))",
                given = given.name(),
                places = places.name(),
            ),
            AskSide::Children => answer,
        }
    };
    let mut relations = Vec::new();
    let sql = match step {
        AskStep::Containment => {
            let (steps, answer) = containment::ask_answer(
                want,
                places.name(),
                children_rel.name(),
                by_symbol.children,
                vis,
            );
            relations.extend(steps);
            by_thing(answer)
        }
        AskStep::ReferencesToChildren => {
            let points = bounded(Relation::new(
                "ask_points",
                references_to::ask_points(test, vis),
            ));
            let complete = points
                .complete_sql()
                .map(|sql| format!(" AND {sql}"))
                .unwrap_or_default();
            relations.push(points);
            by_thing(references_to::ask_answer(want, &complete))
        }
        AskStep::ReferencesInParents => {
            let inside = bounded(Relation::new(
                "ask_inside",
                references_in::ask_inside(test, vis),
            ));
            let complete = inside
                .complete_sql()
                .map(|sql| format!(" AND {sql}"))
                .unwrap_or_default();
            relations.push(inside);
            by_thing(references_in::ask_answer(want, &complete))
        }
    };
    let relations: Vec<Relation> = [given, places, children_rel]
        .into_iter()
        .chain(relations)
        .collect();
    With::new(relations, ProbeSurvivors { sql })
        .or_overflow_row(format!("{}::bigint", super::relation::PROBE_OVERFLOW))
}

/// What [`Index::symbols_of`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolsRead {
    /// Every row's instance id, when whole.
    pub instances: Option<Set<SymbolInstanceId, Whole>>,
    /// Past the budget (unit D2): the rows the symbols were counted over, to
    /// the budget, a row of each symbol among them: the rows a statement
    /// keeps, not every instance read, or cut by a look that settled nothing (unit
    /// H1).  `None` when a symbol was found past them.
    pub counted: Option<Set<SymbolInstanceId, Whole>>,
    /// The symbols seen, sorted, each once: at most `cap + 1`.
    pub symbols: Vec<SymbolId>,
    pub outcome: CapOutcome,
}

/// The symbols step of a read kept to the read cap
/// ([`Index::kept_symbols`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptSymbols {
    /// The symbols kept, sorted, each once: at most `cap + 1`.
    pub ids: Vec<SymbolId>,
    /// More than `cap` symbols: the read is cut in symbols.
    pub cut: bool,
    /// Past the budget (unit D2): the rows the symbols were counted over, a
    /// row of each; the statement keeps these (`relation::KeptRows`).  With
    /// `cut`, the look past them settled nothing (unit H1).
    pub rows: Option<Set<SymbolInstanceId, Whole>>,
}

/// What a capped cardinality probe learned (unit U2b: in symbols).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// At most `cap` symbols, their rows within the row budget; these are
    /// ALL the rows (sorted, deduped) — the probe result IS the statement's
    /// exact current-instance set.
    Resolved(Set<SymbolInstanceId, Whole>),
    /// More than `cap` symbols, or more rows than the row budget: no ids,
    /// the symbols kept ([`Index::kept_symbols`]'s answer for the same cap).
    Capped(KeptSymbols),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_diesel::reference_test::passes;

    /// THE LONE READ'S LOOK HAS A BUDGET (unit H1): the statement's rows
    /// read again to the look's limit (twice the row budget, one more,
    /// hidden from the planner as the budget is), the test of a symbol not
    /// seen outside it; the read is cut when the look finds one or reads to
    /// its limit, and keeps its counted rows unless it found one.
    #[test]
    fn the_lone_reads_look_reads_to_its_own_limit() {
        let eph = EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 424242,
            name: "p1".to_string(),
            hash: vec![0x42; 32],
        }]);
        let vis = EphVisibility::combined(&eph);
        let cap = SymbolCap::of_limit(ReadLimit::safety(1000));
        let sql = format!(
            "{}",
            diesel::debug_query::<Pg, _>(&symbols_read(&NodePredicate::and(vec![]), cap, &vis))
        );
        let found = "EXISTS (SELECT 1 FROM sym_other o \
                     WHERE NOT (o.symbol IN (SELECT symbol FROM sym_seen)))";
        for part in [
            "\"index\".\"symbols\".\"id\" AS symbol FROM".to_string(),
            " LIMIT (SELECT 20001::bigint)) (SELECT 1::bigint, k.id".to_string(),
            format!(" THEN NOT {found} ELSE false END"),
            format!(
                "THEN CASE WHEN {found} THEN true \
                 ELSE (SELECT count(*) FROM sym_other) >= 20001 END ELSE false END"
            ),
        ] {
            assert!(sql.contains(&part), "{part}: {sql}");
        }
        assert!(!sql.contains("ORDER BY"), "{sql}");
    }

    /// A READ FOR ANY REFERENCE IS THE STATEMENT IT WAS.  Every read that
    /// takes a reference test renders `RefTest::EVERY` as nothing at all, and
    /// a narrower test exactly once, on the reference row it reads -- so the
    /// two texts differ, and with them the SQL-cache keys.  No database.
    #[test]
    fn every_read_renders_its_test_and_any_reference_renders_none() {
        use crate::roles::Roles;

        fn text<Q: diesel::query_builder::QueryFragment<Pg>>(query: &Q) -> String {
            format!("{:?}", diesel::debug_query::<Pg, _>(query))
        }
        fn with(relations: Vec<Relation>, outer: String) -> String {
            text(&With::new(relations, ProbeSurvivors { sql: outer }))
        }

        let eph = EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 424242,
            name: "p1".to_string(),
            hash: vec![0x42; 32],
        }]);
        let vis = EphVisibility::combined(&eph);
        let seed = InstanceSet::Ids(SymbolInstanceId::all([1, 2]));
        let reads = |test: RefTest| -> Vec<(&'static str, String)> {
            let referred = with(
                vec![Relation::new(
                    "role",
                    references_in::role_body(&seed, test, &vis),
                )],
                "SELECT 1".to_string(),
            );
            let ask = |step: AskStep| {
                text(&ask_statement(
                    &SymbolInstanceId::all([1]),
                    &SymbolInstanceId::all([2]),
                    AskSide::Parents,
                    BySymbol::default(),
                    Way::SelectsParent,
                    step,
                    test,
                    Some(10),
                    &vis,
                ))
            };
            vec![
                (
                    "the parents family and the derive of parents",
                    text(&build_parents_query(
                        (&InstanceSet::Ids(SymbolInstanceId::all([1, 2]))).into(),
                        test,
                        &vis,
                    )),
                ),
                (
                    "the children family and the derive of children",
                    text(&build_children_query(&seed, test, &vis)),
                ),
                ("what is referred to from within", referred),
                (
                    "the ask from the children",
                    ask(AskStep::ReferencesToChildren),
                ),
                (
                    "the ask from the parents",
                    ask(AskStep::ReferencesInParents),
                ),
            ]
        };

        let calls = RefTest::stating(Roles::CALL).unwrap();
        let any = reads(RefTest::EVERY);
        let narrowed = reads(calls);
        assert_eq!(any.len(), narrowed.len());
        for ((read, any), (_, narrowed)) in any.iter().zip(&narrowed) {
            assert!(
                !any.contains("roles &") && !any.contains("relation NOT IN"),
                "{read}: any reference is no condition, got: {any}"
            );
            let condition = [" sr", " t", "symbol_refs"]
                .iter()
                .filter_map(|alias| passes(alias.trim(), calls))
                .find(|condition| narrowed.contains(condition.as_str()))
                .unwrap_or_else(|| panic!("{read}: the test is not rendered, got: {narrowed}"));
            assert_eq!(
                narrowed.matches("roles &").count(),
                1,
                "{read}: the test is rendered once ({condition}), got: {narrowed}"
            );
            assert_ne!(any, narrowed, "{read}: two tests, two cache keys");
        }
    }
}
