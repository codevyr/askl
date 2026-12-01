//! Content search: the byte ranges a text occurs at in indexed objects,
//! and the object ranges a search's scope fuses into its SQL.

use super::*;

impl Index {
    /// Resolve a container scope to the `(object_id, lo, hi)` byte-range of
    /// every instance in it.  Content verbs (`search`/`loc`) fuse an enclosing
    /// container into their scan with these: a match is kept iff it lies inside
    /// one of the ranges (same object, `lo <= start_byte < hi`).
    ///
    /// **Degrade-to-unscoped contract:** fusion is a pre-filter, never a
    /// semantic gate — anything this resolve cannot handle cheaply and
    /// faithfully returns `None` (unscoped scan; the composition still
    /// constrains, so results are identical, just unfused):
    /// - `Skip`/`Unscoped` parent — nothing to fuse;
    /// - a condition that composes to no current-query predicate ("no
    ///   constraint" semantics — resolving it would dump the whole index);
    /// - more than [`SCOPE_FUSION_MAX_RANGES`] instances (a broad container:
    ///   inlining tens of thousands of literals would be slower than the
    ///   unscoped scan it replaces);
    /// - any instance with an unbounded `offset_range` (fusion must mirror the
    ///   engine's containment predicate, not guess).
    ///
    /// `Some(vec![])` means the scope genuinely matched nothing => no matches
    /// survive.  Condition-based: it composes the scope's filter directly, so
    /// it never waits for the scope's statement to compute; the
    /// pre-resolved-ids branch is the fast path for an already-computed
    /// parent.  Runs on the caller's connection (populate closures must not
    /// check out a second pooled connection).  `[lo, hi)` follows the stored
    /// `int4range` `[)` convention.
    pub async fn resolve_scope_object_ranges(
        connection: &mut AsyncPgConnection,
        scope: &ScopeContext,
        eph: &EphContext,
    ) -> Result<Option<Vec<(i32, i32, i32)>>> {
        use crate::schema_diesel::*;
        let (ids, filter) = match scope {
            ScopeContext::Scope { ids, filter, .. } => (ids.as_slice(), filter.as_ref()),
            ScopeContext::Absent | ScopeContext::Deferred | ScopeContext::Unscoped => {
                return Ok(None)
            }
        };
        let vis = EphVisibility::combined(eph);
        // Same join shape as `build_current_query` (compose_current predicates
        // target it) but a narrow projection: 12 bytes per row, not 4 models.
        let mut query = symbols::dsl::symbols
            .inner_join(
                symbol_instances::dsl::symbol_instances
                    .on(symbols::dsl::id.eq(symbol_instances::dsl::symbol)),
            )
            .inner_join(projects::dsl::projects.on(symbols::dsl::project_id.eq(projects::dsl::id)))
            .inner_join(
                objects::dsl::objects.on(objects::dsl::id.eq(symbol_instances::dsl::object_id)),
            )
            .select((
                symbol_instances::dsl::object_id,
                symbol_instances::dsl::offset_range,
            ))
            .into_boxed::<Pg>();
        query = query.filter(vis.pred("symbols.layer"));
        query = query.filter(vis.pred("symbol_instances.layer"));
        query = query.filter(vis.object_pred("objects.layer"));
        // The parent is either a not-yet-computed condition (adopt its "ifs")
        // or an already-computed instance-id set — never both, per
        // `build_parent_scope`.  Neither => an empty scope (matched nothing).
        if let Some(f) = filter {
            match f.compose_current(&vis) {
                Some(expr) => query = query.filter(expr),
                // "No constraint" condition: unscoped, NOT everything-resolved.
                None => return Ok(None),
            }
        } else if !ids.is_empty() {
            query = query.filter(symbol_instances::dsl::id.eq_any(ids.to_vec()));
        } else {
            return Ok(Some(Vec::new()));
        }
        let limit = ReadLimit::rows(SCOPE_FUSION_MAX_RANGES + 1);
        let query = query.limit(limit.get());
        let traced = super::sql_trace::record_limited(SqlPath::DirectLoad, &query, limit);
        let rows: Vec<(i32, (std::ops::Bound<i32>, std::ops::Bound<i32>))> = traced
            .time(query.load(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to resolve scope object ranges: {}", e))?;
        super::sql_trace::note_rows(traced, rows.len());
        if limit.is_cut(rows.len()) {
            return Ok(None);
        }
        let mut out: Vec<(i32, i32, i32)> = Vec::with_capacity(rows.len());
        for (object_id, range) in &rows {
            match crate::offset_range::range_bounds_to_offsets(range) {
                Some((lo, hi)) => out.push((*object_id, lo, hi)),
                None => return Ok(None),
            }
        }
        out.sort_unstable();
        out.dedup();
        Ok(Some(out))
    }
}

/// Cap on how many container instances scope-fusion will inline into the
/// content-scan SQL.  Above this, fusion degrades to the unscoped scan (see
/// [`Index::resolve_scope_object_ranges`]) — correct either way, and a broad
/// container's literal list would cost more than it saves.  Tunable.
pub const SCOPE_FUSION_MAX_RANGES: i64 = 1024;

/// One byte-range match produced by [`Index::search_content_matches`].
#[derive(diesel::QueryableByName, Debug, Clone, PartialEq, Eq)]
pub struct SearchMatchRow {
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub object_id: i32,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub project_id: i32,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub start_byte: i32,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub end_byte: i32,
}

/// LIKE-escape a raw user query and wrap with the surrounding wildcards.  The
/// three LIKE metacharacters (`\`, `%`, `_`) are escaped with a backslash so
/// they match literally in the pre-filter.  Without this, a query like
/// `"mana_ib_reg_user_"` would have each `_` treated as a single-character
/// wildcard, ballooning the pg_trgm recheck candidate set by an order of
/// magnitude — see the EXPLAIN ANALYZE numbers in the plan.
fn make_like_pattern(query: &str) -> String {
    format!("%{}%", super::mixins::escape_like(query))
}

/// Build one of the four search SQL variants.  Each variant uses the same
/// `content_store ⋈ objects ⋈ LATERAL find_substr_byte_ranges(...)` skeleton
/// and differs only in three places — what gets passed to the helper
/// (lowercased haystack/needle vs raw), the pre-filter predicate the GIN
/// indexes can hit, and whether a whole-word boundary check is appended.
///
/// Bind slots:
///   $1 = needle (raw query, used by `find_substr_byte_ranges`'s `position()`)
///   $2 = limit + 1
///   $3 = either `make_like_pattern(query)` (variants 1, 2, 4) OR `visible_project_ids`
///        (variant 3 with project filter) — depends on `uses_like_pattern`
///   $4 = `visible_project_ids` (only when variant uses LIKE AND project filter is present)
///
/// When a project filter is present, the search query adds
/// `AND o.project_id = ANY($N)` on the objects join.  Content shared
/// across projects (same content_hash, different project_id on the
/// referring objects) is naturally scoped: each project's object comes
/// through the same objects JOIN and the ANY() filter keeps only the
/// caller's project's entries.
///
/// PostgreSQL 16 rejects prepared statements with unreferenced parameters
/// ("wrong number of parameters"), so the bind chain — and therefore the
/// project-filter slot — must match exactly which params the SQL uses.
fn build_search_sql(
    whole_word: bool,
    case_sensitive: bool,
    eph_branch: bool,
    scope: Option<&[(i32, i32, i32)]>,
) -> String {
    let uses_like_pattern = !(whole_word && !case_sensitive);

    // Haystack/needle passed to find_substr_byte_ranges.
    let (haystack_expr, needle_expr) = if case_sensitive {
        ("cs.content_text", "$1")
    } else {
        ("lower(cs.content_text)", "lower($1)")
    };

    // Index-hitting pre-filter.  Variants 1/2/4 reference the pre-escaped
    // LIKE pattern bound as $3 (see make_like_pattern above).
    let pre_filter = match (whole_word, case_sensitive) {
        (false, false) => "cs.content_text ILIKE $3",
        (false, true) => "cs.content_text LIKE $3",
        (true, false) => "cs.content_tsv @@ phraseto_tsquery('simple', lower($1))",
        (true, true) => "cs.content_text LIKE $3",
    };

    // Whole-word boundary check appended to WHERE (variants 3 and 4 only).
    // Uses p.start_char against the *original* content_text — `is_word_char`
    // only inspects ASCII ranges so original case is fine.
    let boundary_clauses = if whole_word {
        " AND (p.start_char = 1 \
                OR NOT index.is_word_char(substring(cs.content_text from p.start_char - 1 for 1))) \
           AND (p.start_char + char_length($1) > char_length(cs.content_text) \
                OR NOT index.is_word_char(substring(cs.content_text from p.start_char + char_length($1) for 1)))"
    } else {
        ""
    };

    // Project-level scoping: ALWAYS present.  Per-root populate scopes
    // every search to one project; the caller intersects the composite
    // filter's resolved project set with the root's project and binds the
    // result (possibly empty — zero rows, the uniform empty shard).  Content
    // shared across projects is naturally scoped: for each cs row the JOIN
    // produces one object per project that references it, and
    // `o.project_id = ANY($N)` keeps only the caller's.  Slot shifts based
    // on whether $3 holds the LIKE pattern.
    let (proj_slot, layer_slot) = if uses_like_pattern {
        ("$4", "$5")
    } else {
        ("$3", "$4")
    };
    let project_filter = format!(" AND o.project_id = ANY({proj_slot})");
    let layer_filter = format!(
        " AND o.layer = ANY({layer_slot}){}",
        if eph_branch { " AND o.layer < 0" } else { "" }
    );
    // Container scope-fusion.  The resolved (object, [lo,hi)) ranges are inlined
    // as literals (trusted DB integers, never user text) so the object-level
    // `o.id IN (...)` is a plain top-level predicate the planner pushes BEFORE
    // the LATERAL — pruning `find_substr_byte_ranges` to the container's objects
    // (the actual speedup).  The `EXISTS (VALUES …)` then refines to the byte
    // range for a finer container (a `func` body); for a whole-object container
    // (`file`/`dir`) it is trivially satisfied.  `None` => unscoped (no clause);
    // an empty scope => the container matched nothing => `AND FALSE`.
    let scope_filter = match scope {
        None => String::new(),
        Some(ranges) if ranges.is_empty() => " AND FALSE".to_string(),
        Some(ranges) => {
            let mut oids: Vec<i32> = ranges.iter().map(|r| r.0).collect();
            oids.sort_unstable();
            oids.dedup();
            let oid_list = oids
                .iter()
                .map(|o| o.to_string())
                .collect::<Vec<_>>()
                .join(",");
            let values = ranges
                .iter()
                .map(|(o, lo, hi)| format!("({o},{lo},{hi})"))
                .collect::<Vec<_>>()
                .join(",");
            format!(
                " AND o.id IN ({oid_list}) \
                 AND EXISTS (SELECT 1 FROM (VALUES {values}) AS c(oid, lo, hi) \
                     WHERE c.oid = o.id AND p.start_byte >= c.lo AND p.start_byte < c.hi)"
            )
        }
    };

    // No ORDER BY: with a bare `LIMIT $2` Postgres can stop the LATERAL recheck
    // as soon as limit+1 matches exist, instead of ranking every GIN candidate
    // before truncating.  Truncation is therefore non-deterministic in *which*
    // matches drop (the count and the `truncated` flag are unaffected) — an
    // accepted trade-off for the dense-common-term case.  Re-sort the ≤limit set
    // in Rust if a stable display order is ever needed.
    format!(
        "SELECT \
            o.id AS object_id, \
            o.project_id, \
            p.start_byte, \
            p.end_byte \
         FROM index.content_store cs \
         JOIN index.objects o ON o.content_hash = cs.content_hash \
         CROSS JOIN LATERAL index.find_substr_byte_ranges({haystack}, {needle}, $2) AS p \
         WHERE {pre_filter}{project_filter}{layer_filter}{scope_filter}{boundary} \
         LIMIT $2",
        haystack = haystack_expr,
        needle = needle_expr,
        pre_filter = pre_filter,
        project_filter = project_filter,
        layer_filter = layer_filter,
        scope_filter = scope_filter,
        boundary = boundary_clauses,
    )
}

impl Index {
    /// Find every byte-range occurrence of `query` in the content of indexed
    /// objects, subject to the surrounding command's `composite_filter`.
    ///
    /// The candidate query joins `content_store` to `objects` directly so
    /// files without indexed symbols (docs, configs, headers) are reachable.
    /// `composite_filter.compose_objects()` is materialised as a `Vec<i32>`
    /// of visible object_ids and bound into the SQL; selectors that don't
    /// constrain objects (most filters) yield no extra clause.
    ///
    /// Returns at most `limit` matches.  The fence is enforced via SQL
    /// `LIMIT N+1`: if more than `limit` rows came back, the (limit+1)th is
    /// dropped and `truncated = true` is returned so the caller can persist
    /// the flag on the layer and surface the warning.
    ///
    /// Takes a caller-supplied connection: the only caller is search's
    /// deferred populate closure, which runs inside an [`EphTransaction`]
    /// and must not check out a second pool connection while the layer's
    /// row lock is held (a pool-exhaustion deadlock under concurrent
    /// searches).
    pub async fn search_content_matches_on(
        connection: &mut AsyncPgConnection,
        query: &str,
        case_sensitive: bool,
        whole_word: bool,
        composite_filter: &NodePredicate,
        limit: usize,
        project_id: i32,
        visible_layers: &[i64],
        eph_branch: bool,
        scope: Option<&[(i32, i32, i32)]>,
    ) -> Result<(Vec<SearchMatchRow>, bool)> {
        use crate::schema_diesel::objects;
        use diesel::sql_types::{Array, BigInt, Integer, Text};

        // SATURATING, not `as i32`: the bind is a 32-bit Integer, and a
        // truncating cast turns a too-large cap into a small or negative one
        // (`limit=2^32` truncated to 0; `limit=2^31` bound a negative LIMIT).
        // A cap the bind cannot express means "no effective cap".
        // `SearchSelector` clamps to `i32::MAX` before the value ever gets
        // here, so this is the guard for other callers, not the live fix.
        let limit_plus_one = i32::try_from(limit).unwrap_or(i32::MAX).saturating_add(1);

        // Per-root scoping is computed as bind PREPARATION (not row
        // filtering): when the composite filter constrains objects (today:
        // ProjectFilterMixin via objects_expr), a single indexed EXISTS
        // probe answers the only question asked — "does this root's project
        // pass the filter" — instead of loading every matching project's
        // id.  With no filter, the root's project passes through.  The
        // resulting bind is `[project_id]` or `[]` — an empty array yields
        // zero rows, the uniform empty shard for a filtered-out root.  No
        // special-casing per filter type — any future FilterLeaf that
        // implements objects_expr is picked up automatically (the typed
        // expression is applied verbatim inside the probe).
        let passes = match composite_filter.compose_objects() {
            Some(expr) => {
                let query = diesel::select(diesel::dsl::exists(
                    objects::table
                        .filter(expr)
                        .filter(objects::project_id.eq(project_id)),
                ));
                super::sql_trace::record(SqlPath::DirectLoad, &query)
                    .time(query.get_result::<bool>(&mut *connection))
                    .await
                    .map_err(|e| {
                        anyhow::anyhow!("Failed to probe project visibility for search: {}", e)
                    })?
            }
            None => true,
        };
        let project_ids: Vec<i32> = if passes { vec![project_id] } else { Vec::new() };

        // Variant 3 (whole_word=true, case_sensitive=false) uses the tsvector
        // pre-filter and does not reference $3; binding the LIKE pattern
        // anyway makes PostgreSQL 16 reject the prepared statement
        // ("wrong number of parameters").  Bind $3 only when the SQL
        // actually uses it.
        let uses_like_pattern = !(whole_word && !case_sensitive);
        let like_pattern = if uses_like_pattern {
            Some(make_like_pattern(query))
        } else {
            None
        };

        let sql = build_search_sql(whole_word, case_sensitive, eph_branch, scope);

        let traced;
        let rows: Vec<SearchMatchRow> = match like_pattern.as_ref() {
            Some(pat) => {
                let query = diesel::sql_query(&sql)
                    .bind::<Text, _>(query)
                    .bind::<Integer, _>(limit_plus_one)
                    .bind::<Text, _>(pat)
                    .bind::<Array<Integer>, _>(&project_ids)
                    .bind::<Array<BigInt>, _>(visible_layers);
                traced = super::sql_trace::record_limited(
                    SqlPath::DirectLoad,
                    &query,
                    ReadLimit::rows(limit_plus_one.into()),
                );
                traced
                    .time(query.load::<SearchMatchRow>(&mut *connection))
                    .await
            }
            None => {
                let query = diesel::sql_query(&sql)
                    .bind::<Text, _>(query)
                    .bind::<Integer, _>(limit_plus_one)
                    .bind::<Array<Integer>, _>(&project_ids)
                    .bind::<Array<BigInt>, _>(visible_layers);
                traced = super::sql_trace::record_limited(
                    SqlPath::DirectLoad,
                    &query,
                    ReadLimit::rows(limit_plus_one.into()),
                );
                traced
                    .time(query.load::<SearchMatchRow>(&mut *connection))
                    .await
            }
        }
        .map_err(|e| anyhow::anyhow!("Failed to run search content query: {}", e))?;
        super::sql_trace::note_rows(traced, rows.len());

        let truncated = rows.len() > limit;
        let matches: Vec<SearchMatchRow> = rows.into_iter().take(limit).collect();
        Ok((matches, truncated))
    }
}
