//! Derive reads: a statement's instances read from its neighbour's, as
//! the children of given parents or the parents of given children.

use super::*;

/// What a probe found for the statement being derived, as an
/// [`InstanceSet`], sorted and deduplicated: the binds are part of the
/// SQL-cache key, so the same set must render the same way.
fn canonical_instance_set(within: &Set<SymbolInstanceId, Whole>) -> InstanceSet {
    InstanceSet::Ids(canonical_ids(within.iter()))
}

/// The ids a derive reads from, sorted and deduplicated (the binds are part
/// of the SQL-cache key; callers pass selection-order ids).
///
/// A cut neighbour is derived from as it is: what it holds or refers to is
/// read for the rows it has, and the derive's own limit says whether the
/// result is all of what those rows lead to.
fn derive_sources(from: &Operand<SymbolInstanceId>) -> Vec<SymbolInstanceId> {
    let ids = match from {
        Operand::Whole(set) => set.ids(),
        Operand::Cut(set) => set.legacy_cut_ids(),
    };
    canonical_ids(ids.iter().copied())
}

/// A row of a derive kept to the read cap: the derived instance's symbol
/// and id, and the layers of the rows it was read through (what the leak
/// check reads).  The mark row ([`kept_to_cap`]) is all zeros: no instance
/// has id 0 ([`relation::PROBE_OVERFLOW`]).
type DerivedRow = (i64, i64, i64, i64, i64, i64);

/// The outer query of [`kept_to_cap`]: [`DerivedRow`]s.
struct KeptOut {
    sql: String,
}

impl diesel::query_builder::QueryId for KeptOut {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::Query for KeptOut {
    type SqlType = (
        diesel::sql_types::BigInt,
        diesel::sql_types::BigInt,
        diesel::sql_types::BigInt,
        diesel::sql_types::BigInt,
        diesel::sql_types::BigInt,
        diesel::sql_types::BigInt,
    );
}

impl diesel::query_builder::QueryFragment<Pg> for KeptOut {
    fn walk_ast<'b>(
        &'b self,
        mut out: diesel::query_builder::AstPass<'_, 'b, Pg>,
    ) -> diesel::QueryResult<()> {
        out.push_sql(&self.sql);
        Ok(())
    }
}

/// The select list a derive's rows are read with ([`DerivedRow`]): the
/// derived side's symbol and instance (`symbol`, `id`), and four layers.
fn derived_columns(
    symbol: &str,
    id: &str,
    layers: [&str; 4],
) -> diesel::expression::SqlLiteral<(
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
    diesel::sql_types::BigInt,
)> {
    diesel::dsl::sql(&format!(
        "{symbol} AS symbol, {id} AS id, {} AS l1, {} AS l2, {} AS l3, {} AS l4",
        layers[0], layers[1], layers[2], layers[3]
    ))
}

/// THE ROWS A DERIVE KEEPS, TO THE READ CAP (unit U2, [`SymbolCap`]): of the
/// `rows` the derive reads (a select of [`derived_columns`], read to the
/// row budget, `cap.rows()`, by its caller's `LIMIT`), the rows of at most
/// `cap + 1` symbols, every such row, each instance once.  Three steps
/// after the read's own `relations`: the rows read (`derived`), the symbols
/// kept (`SELECT DISTINCT symbol … LIMIT cap+1`), and the outer query, the
/// rows of those symbols, with a mark row (all zeros) when the symbols ran
/// past the cap or the rows past the budget; a bounded relation of the
/// read's own that ran past its budget gives the same row
/// ([`With::or_overflow_row`]).  The same rule as a compiled core's
/// statements (`compiled::Steps::kept_to_cap`); no order.
fn kept_to_cap(
    mut relations: Vec<Relation>,
    rows: impl diesel::query_builder::QueryFragment<Pg> + Send + 'static,
    cap: SymbolCap,
) -> With<KeptOut> {
    let derived = Relation::new("derived", rows);
    let symbols = Relation::new(
        "derived_symbols",
        relation::Spliced::new().sql(format!(
            "SELECT DISTINCT d.symbol AS symbol FROM {} d LIMIT {}",
            derived.name(),
            cap.symbols().get()
        )),
    );
    let sql = format!(
        "(SELECT DISTINCT d.symbol, d.id, d.l1, d.l2, d.l3, d.l4 FROM {derived} d WHERE {}) \
         UNION ALL (SELECT 0::bigint, 0::bigint, 0::bigint, 0::bigint, 0::bigint, 0::bigint \
         WHERE (SELECT count(*) FROM {symbols}) >= {} OR (SELECT count(*) FROM {derived}) >= {})",
        symbols.name().hashed("d.symbol", "symbol"),
        cap.symbols().get(),
        cap.rows().get(),
        derived = derived.name(),
        symbols = symbols.name(),
    );
    relations.push(derived);
    relations.push(symbols);
    With::new(relations, KeptOut { sql })
        .or_overflow_row("0::bigint, 0::bigint, 0::bigint, 0::bigint, 0::bigint, 0::bigint")
}

/// The instances a derive kept ([`kept_to_cap`]'s rows, both halves of a
/// partitioned read merged) and whether they are cut: a mark row, or more
/// symbols than the cap or more rows than the budget among them (each half
/// keeps the rows of at most `cap + 1` symbols; together they may have
/// more, which only a statement past the cap has).  Fails on a row of a
/// layer the request does not see.
fn derived_ids(
    rows: &[DerivedRow],
    cap: SymbolCap,
    eph_ids: &[i64],
    what: &str,
) -> Result<(Vec<SymbolInstanceId>, bool)> {
    let mut marked = false;
    let mut ids = Vec::with_capacity(rows.len());
    let mut symbols = std::collections::HashSet::new();
    for &(symbol, id, l1, l2, l3, l4) in rows {
        if id == relation::PROBE_OVERFLOW {
            marked = true;
            continue;
        }
        if [l1, l2, l3, l4].iter().any(|l| is_eph_leak(*l, eph_ids)) {
            tracing::error!(?eph_ids, "layer leak in {what}");
            anyhow::bail!("internal error: ephemeral layer isolation violation");
        }
        symbols.insert(symbol);
        ids.push(SymbolInstanceId::from(id));
    }
    let cut = marked || cap.is_cut(symbols.len(), ids.len());
    Ok((ids, cut))
}

impl Index {
    /// Query child instance IDs directly from DB given parent instance IDs.
    ///
    /// `within` is what a probe already found for the statement being derived
    /// (see `ProbeFacts::resolved`): every instance the statement
    /// can have, at most the cap of them.  The derive then answers "which of
    /// THESE do the parents hold or refer to", in SQL, so it is bounded by
    /// what the statement is and not by what one neighbour reaches.  `None`
    /// when no probe resolved the statement: the read is the neighbour's
    /// whole side, under the limit.
    ///
    /// `edge` is the edge being derived along: containment if it accepts it,
    /// and the references that pass its test.  `traversal` is how the read walks
    /// from the parents (what an optional statement shows, or what it left
    /// out), with the outer-parent bound of its references read; `filter` is
    /// the derived statement's own predicate, on the children.
    ///
    /// The ids come back sorted, each once, and cut when a read hit its
    /// limit.
    pub async fn find_child_instance_ids(
        &self,
        parents: &Operand<SymbolInstanceId>,
        edge: Edge,
        traversal: &ChildTraversal,
        filter: &NodePredicate,
        within: Option<&Set<SymbolInstanceId, Whole>>,
        eph: &EphContext,
    ) -> Result<Operand<SymbolInstanceId>> {
        let within: Option<InstanceSet> = within.map(canonical_instance_set);
        // Canonical binds: callers pass selection-order ids; the SQL cache
        // keys on rendered binds, so sort+dedup for run-stable keys (see
        // find_edges_between).
        let source_ids = derive_sources(parents);
        let parent_ids: &[SymbolInstanceId] = &source_ids;

        let visible_ids = eph.visible_ids();
        let eph_ids: &[i64] = &visible_ids;
        // What the read cap counts (unit U2): symbols, each with every row
        // the derive has of it, the rows bounded by the kept-rows budget;
        // `read_cap == 0` disables both (see `SymbolCap`).
        let cap = SymbolCap::of(eph);
        let mut all_ids: Vec<SymbolInstanceId> = Vec::new();
        // Discovery-capping signal: if any branch's read hit the safety
        // limit, the id set is truncated.  A downstream filter (applied by
        // `find_symbol_by_instance_id`, which re-reads these ids) can shrink
        // the survivors below the cap, so the by-id re-read alone cannot
        // re-detect the truncation — carry it out explicitly.
        let mut derive_capped = false;

        if edge.has() {
            let _span = tracing::info_span!(
                "find_child_instance_ids_has",
                source_count = parent_ids.len(),
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();
            // The partitioned reads take the traversal without the
            // outer-parent bound (`ChildTraversal`): it is not a test on the
            // rows they join.
            let listing = traversal.traversal();
            let has_children_filtered =
                listing.constrains_has_children() || filter.constrains_derive_has_children();
            // The rows of the children kept to the read cap (unit U2): the
            // rows of at most `cap + 1` symbols, within the kept-rows budget.
            let columns = || {
                derived_columns(
                    "contained_symbols.id",
                    "contained_instances.id",
                    [
                        "symbols.layer",
                        "symbol_instances.layer",
                        "contained_symbols.layer",
                        "contained_instances.layer",
                    ],
                )
            };
            let results: Vec<DerivedRow> = if has_children_filtered {
                self.cached_load_partitioned(eph, None, |vis| {
                    let mut q =
                        build_has_children_query(&InstanceSet::Ids(source_ids.clone()), vis);
                    if let Some(expr) = listing.compose_has_children(vis) {
                        q = q.filter(expr);
                    }
                    // M4: restrict the derived children to the receiver's
                    // own predicate (separate channel; see FilterLeaf).
                    if let Some(expr) = filter.compose_derive_has_children(vis) {
                        q = q.filter(expr);
                    }
                    if let Some(within) = &within {
                        q = q.filter(within.holds("contained_instances.id"));
                    }
                    kept_to_cap(Vec::new(), q.select(columns()).limit(cap.rows().get()), cap)
                })
                .await
                .map_err(|e| anyhow::anyhow!("Failed to find has-child instance IDs: {}", e))?
            } else {
                // Fast path: CTE-materialised source set (planner-hint fix).
                self.cached_load_partitioned(eph, None, |vis| {
                    let candidates = has_children_candidates(source_ids.clone(), vis);
                    let mut children =
                        build_has_children_query(&InstanceSet::Of(candidates.name().clone()), vis);
                    if let Some(within) = &within {
                        children = children.filter(within.holds("contained_instances.id"));
                    }
                    kept_to_cap(
                        vec![candidates],
                        children.select(columns()).limit(cap.rows().get()),
                        cap,
                    )
                })
                .await
                .map_err(|e| anyhow::anyhow!("Failed to find has-child instance IDs: {}", e))?
            };
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = results.len(),
                "find_child_instance_ids (has) completed",
            );
            let (ids, cut) = derived_ids(&results, cap, eph_ids, "find_child_instance_ids (has)")?;
            derive_capped |= cut;
            all_ids.extend(ids);
        }

        if let Some(test) = edge.refs() {
            let _span = tracing::info_span!(
                "find_child_instance_ids_refs",
                source_count = parent_ids.len(),
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();

            // A REFERENCE IS READ ONCE, however many instances its target
            // has.  What comes out of this read is instances, and its limit
            // counts them: the references are read first, one row each (the
            // `referenced` step, the query the children family reads), then
            // the instances of the symbols they name, kept to the read cap.
            //
            // It used to be one join, a row per reference AND per instance of
            // its target, with the limit on those rows.  `file("…/bt-bmc.c")
            // { }` refers 331 times to symbols with 812 instances between
            // them: 2,373 rows against a limit of 1,001, so a complete answer
            // was cut and called incomplete -- and which children survived
            // the cut was up to the plan.
            //
            // This is a probe's question, "which instances do these parents
            // refer to", asked with this statement's filters, and it is
            // bounded the way a probe role is: the references read have a
            // budget, and a read that ran past it says "capped" without
            // looking further.  Combined visibility for the same reason as
            // there: the two steps consult chain-visible rows (the second
            // reads instances the references do not join, and a listing's
            // outer-parent bound consults instances too,
            // [`Traversal::outer_parent`]).
            let vis = EphVisibility::combined(eph);
            let mut references =
                build_children_query(&InstanceSet::Ids(source_ids.clone()), test, &vis);
            if let Some(expr) = traversal.compose_children(&vis)? {
                references = references.filter(expr);
            }
            // M4: restrict the derived (ref) children to the receiver's own
            // predicate (canonical `symbols` is the child here).
            if let Some(expr) = filter.compose_derive_child(&vis) {
                references = references.filter(expr);
            }
            // Both steps stay within what the probe found: the references
            // read are those naming one of its symbols, so a parent that
            // refers to everything does not spend the budget on the rest.
            if let Some(within) = &within {
                references = references.filter(children_in_scope(within, &vis));
            }
            let referenced = Relation::new(
                "referenced",
                references.select(crate::schema_diesel::symbol_refs::to_symbol),
            );
            let referenced = match eph.read_cap() {
                0 => referenced,
                cap => referenced.bounded((cap * PROBE_ROLE_ROWS_PER_CAP) as i64),
            };
            let mut instances =
                build_current_id_query(&vis).filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                    &referenced.name().holds("symbols.id", "to_symbol"),
                ));
            if let Some(complete) = referenced.complete_sql() {
                instances =
                    instances.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&complete));
            }
            if let Some(within) = &within {
                instances = instances.filter(within.holds("symbol_instances.id"));
            }
            // The instances kept to the read cap (unit U2): those of at most
            // `cap + 1` symbols, within the kept-rows budget.
            let instances = instances
                .select(derived_columns(
                    "symbols.id",
                    "symbol_instances.id",
                    [
                        "symbols.layer",
                        "symbol_instances.layer",
                        "symbols.layer",
                        "symbol_instances.layer",
                    ],
                ))
                .limit(cap.rows().get());
            let results: std::sync::Arc<Vec<DerivedRow>> = self
                .cached_load(kept_to_cap(vec![referenced], instances, cap))
                .await
                .map_err(|e| anyhow::anyhow!("Failed to find ref-child instance IDs: {}", e))?;
            let (ids, cut) = derived_ids(&results, cap, eph_ids, "find_child_instance_ids (refs)")?;
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = results.len(),
                cut,
                "find_child_instance_ids (refs) completed",
            );
            derive_capped |= cut;
            all_ids.extend(ids);
        }

        Ok(Operand::canonical(all_ids, derive_capped))
    }

    /// Query parent instance IDs directly from DB given child instance IDs;
    /// `traversal` and `filter` as in [`Self::find_child_instance_ids`].
    pub async fn find_parent_instance_ids(
        &self,
        children: &Operand<SymbolInstanceId>,
        edge: Edge,
        traversal: &Traversal,
        filter: &NodePredicate,
        within: Option<&Set<SymbolInstanceId, Whole>>,
        eph: &EphContext,
    ) -> Result<Operand<SymbolInstanceId>> {
        // See `find_child_instance_ids`: what a probe found for the statement
        // being derived, when one did.
        let within: Option<InstanceSet> = within.map(canonical_instance_set);
        // Canonical binds: callers pass selection-order ids; the SQL cache
        // keys on rendered binds, so sort+dedup for run-stable keys.
        let source_ids = derive_sources(children);
        let child_ids: &[SymbolInstanceId] = &source_ids;
        let sources = InstanceSet::Ids(source_ids.clone());

        let visible_ids = eph.visible_ids();
        let eph_ids: &[i64] = &visible_ids;
        // What the read cap counts (unit U2): symbols, each with every row
        // the derive has of it, the rows bounded by the kept-rows budget;
        // `read_cap == 0` disables both (see `SymbolCap`).
        let cap = SymbolCap::of(eph);
        let mut all_ids: Vec<SymbolInstanceId> = Vec::new();
        // See `find_child_instance_ids`: carry the truncation signal out because
        // a downstream filter can hide it from the by-id re-read.
        let mut derive_capped = false;

        if let Some(test) = edge.refs() {
            let _span = tracing::info_span!(
                "find_parent_instance_ids_refs",
                source_count = child_ids.len(),
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();
            // The enclosing instances kept to the read cap (unit U2): those
            // of at most `cap + 1` symbols, within the kept-rows budget.
            let results: Vec<DerivedRow> = self
                .cached_load_partitioned(eph, None, |vis| {
                    // The instances named, not their symbols bound: this
                    // caller holds ids only, and bound symbols planned worse
                    // here (`references_to.rs`, `build_parents_query`).
                    let mut q = build_parents_query((&sources).into(), test, vis);
                    if let Some(expr) = traversal.compose_parents(vis) {
                        q = q.filter(expr);
                    }
                    // M4: restrict the derived (ref) parents to the receiver's
                    // own predicate (`parent_symbols` alias).
                    if let Some(expr) = filter.compose_derive_parent(vis) {
                        q = q.filter(expr);
                    }
                    if let Some(within) = &within {
                        q = q.filter(within.holds("parent_decls.id"));
                    }
                    let q = q
                        .select(derived_columns(
                            "parent_decls.symbol",
                            "parent_decls.id",
                            [
                                "symbol_refs.layer",
                                "parent_decls.layer",
                                "parent_symbols.layer",
                                "parent_decls.layer",
                            ],
                        ))
                        .limit(cap.rows().get());
                    kept_to_cap(Vec::new(), q, cap)
                })
                .await
                .map_err(|e| anyhow::anyhow!("Failed to find ref-parent instance IDs: {}", e))?;
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = results.len(),
                "find_parent_instance_ids (refs) completed",
            );
            let (ids, cut) =
                derived_ids(&results, cap, eph_ids, "find_parent_instance_ids (refs)")?;
            derive_capped |= cut;
            all_ids.extend(ids);
        }

        if edge.has() {
            let _span = tracing::info_span!(
                "find_parent_instance_ids_has",
                source_count = child_ids.len(),
                eph_count = eph_ids.len(),
            )
            .entered();
            let t0 = std::time::Instant::now();
            // The containers kept to the read cap (unit U2): those of at most
            // `cap + 1` symbols, within the kept-rows budget (each row's lateral
            // and the read bounded by it).
            let results: Vec<DerivedRow> = self
                .cached_load_partitioned(eph, None, |vis| {
                    let mut q = containers_of(source_ids.clone(), cap.rows(), vis).columns(
                        derived_columns(
                            "container_symbols.id",
                            "container_instances.id",
                            [
                                "symbols.layer",
                                "symbol_instances.layer",
                                "container_symbols.layer",
                                "container_instances.layer",
                            ],
                        ),
                    );
                    if let Some(expr) = traversal.compose_has_parents(vis) {
                        q = q.filter(expr);
                    }
                    // M4: restrict the derived containers to the receiver's own
                    // predicate (`container_symbols` alias).
                    if let Some(expr) = filter.compose_derive_has_parents(vis) {
                        q = q.filter(expr);
                    }
                    if let Some(within) = &within {
                        q = q.filter(within.holds("container_instances.id"));
                    }
                    kept_to_cap(Vec::new(), q, cap)
                })
                .await
                .map_err(|e| anyhow::anyhow!("Failed to find has-parent instance IDs: {}", e))?;
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                result_rows = results.len(),
                "find_parent_instance_ids (has) completed",
            );
            let (ids, cut) = derived_ids(&results, cap, eph_ids, "find_parent_instance_ids (has)")?;
            derive_capped |= cut;
            all_ids.extend(ids);
        }

        Ok(Operand::canonical(all_ids, derive_capped))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DERIVE KEEPS THE ROWS OF AT MOST CAP + 1 SYMBOLS (unit U2): the
    /// rows read to the kept-rows budget (10 × the cap), the symbols kept to the cap, the rows of
    /// those symbols, a mark row when either ran past; no order.
    #[test]
    fn a_derive_keeps_the_rows_of_at_most_cap_symbols() {
        let cap = SymbolCap::of_limit(ReadLimit::one_more_than(8));
        let rows = relation::Spliced::new().sql("SELECT 1 AS symbol, 2 AS id LIMIT 81");
        let sql = format!(
            "{}",
            diesel::debug_query::<Pg, _>(&kept_to_cap(Vec::new(), rows, cap))
        );
        for step in [
            "WITH derived AS MATERIALIZED (SELECT 1 AS symbol, 2 AS id LIMIT 81) ",
            ", derived_symbols AS MATERIALIZED (SELECT DISTINCT d.symbol AS symbol FROM derived d LIMIT 9) ",
            "(SELECT DISTINCT d.symbol, d.id, d.l1, d.l2, d.l3, d.l4 FROM derived d \
             WHERE (d.symbol IN (SELECT symbol FROM derived_symbols)) IS TRUE)",
            "WHERE (SELECT count(*) FROM derived_symbols) >= 9 OR (SELECT count(*) FROM derived) >= 81)",
        ] {
            assert!(sql.contains(step), "{step}: {sql}");
        }
        assert!(!sql.contains("ORDER BY"), "{sql}");
    }

    /// The instances kept, and whether they are cut: a mark row, more
    /// symbols than the cap, or more rows than the budget.  Many rows of
    /// few symbols are whole.
    #[test]
    fn a_derive_is_cut_by_symbols_not_rows() {
        let cap = SymbolCap::of_limit(ReadLimit::one_more_than(2));
        let row = |symbol, id| (symbol, id, 1, 1, 1, 1);
        let many_rows: Vec<DerivedRow> = (1..=6).map(|id| row(7, id)).collect();
        let (ids, cut) = derived_ids(&many_rows, cap, &[1], "t").unwrap();
        assert_eq!((ids.len(), cut), (6, false));
        let three: Vec<DerivedRow> = vec![row(7, 1), row(8, 2), row(9, 3)];
        assert!(derived_ids(&three, cap, &[1], "t").unwrap().1);
        let marked = vec![row(7, 1), (0, 0, 0, 0, 0, 0)];
        let (ids, cut) = derived_ids(&marked, cap, &[1], "t").unwrap();
        assert_eq!((ids.len(), cut), (1, true));
        let past: Vec<DerivedRow> = (1..=21).map(|id| row(7, id)).collect();
        assert!(derived_ids(&past, cap, &[1], "t").unwrap().1);
        assert!(derived_ids(&[row(7, 1)], cap, &[2], "t").is_err(), "a leak");
    }
}
