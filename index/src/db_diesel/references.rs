//! Paginated per-symbol reference/containment reads for the fetch-more API
//! (F2): "the instances referenced by symbol A", keyset-paginated.
//!
//! Semantics mirror the engine's edge discovery (`find_edges_between`): the
//! same containment rule ties a reference to its enclosing source instance
//! (the parent's DFS interval encloses the ref's `dfs_enter`), the row unit is the
//! engine's own dedup key `(from_instance, ref)`, and the target instance is
//! the lowest-id instance of the referenced symbol other than the source —
//! resolved per PAGE row through a LATERAL, not per scanned row.
//!
//! The page shape is built for streaming: the source instances are walked in
//! id order, each one's references in ref-id order (a LATERAL preserves the
//! outer order, so the planner runs an incremental sort and the LIMIT stops
//! after the first source instances).  Measured on the live index: 3 ms for
//! the worst hub node (931 instances, ~1 M refs) vs 2.9 s for the naive
//! DISTINCT-ON form, and sub-millisecond for ordinary nodes.
//!
//! Assembly capping territory: these reads serve pagination of a settled
//! node's neighbourhood.  Nothing here touches `Selection` or warnings.
//!
//! Visibility: one combined query over `eph.visible_ids()`, the objects at
//! `eph.root_ids()` (no object is in an ephemeral layer, see
//! `EphVisibility`).  The endpoint context is roots-only, so the read is not
//! partitioned; a caller with materialised eph chains would see chain rows
//! without the partition-cache treatment (acceptable: results are not
//! SQL-cached).

use anyhow::Result;
use diesel::sql_types::{Array, BigInt, Int4range, Integer, Nullable, SmallInt, Text};
use diesel_async::RunQueryDsl;

use super::read::Index;
use super::read_limit::ReadLimit;
use super::selection::EphContext;
use super::sql::{containment, references_in};
use super::sql_trace::SqlPath;

/// One reference out of the queried symbol: the engine's `(from_instance,
/// ref)` unit plus what a client needs to render and open the call site.
#[derive(diesel::QueryableByName, Debug, Clone)]
pub struct SymbolReferenceRow {
    #[diesel(sql_type = BigInt)]
    pub ref_id: i64,
    #[diesel(sql_type = BigInt)]
    pub from_instance_id: i64,
    #[diesel(sql_type = BigInt)]
    pub to_symbol: i64,
    #[diesel(sql_type = Text)]
    pub to_symbol_name: String,
    /// Lowest-id instance of the target other than the source — where "open
    /// target" should land.  `None` when the referenced symbol has no other
    /// instance (a self-reference): the engine drops such edges, and the
    /// endpoint filters these rows out of the response — but they still
    /// occupy scan positions, so pagination sees them (see `find_symbol_references`).
    #[diesel(sql_type = Nullable<BigInt>)]
    pub to_instance_id: Option<i64>,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub from_object: i32,
    #[diesel(sql_type = Text)]
    pub path: String,
    #[diesel(sql_type = Nullable<Text>)]
    pub project_id: Option<String>,
    #[diesel(sql_type = Int4range)]
    pub from_offset_range: (std::ops::Bound<i32>, std::ops::Bound<i32>),
    /// What this occurrence says about the target, and the target's symbol
    /// type, which is what [`crate::roles::Stated::kinds`] needs to print it.
    /// An occurrence can be several stored references (see
    /// `find_symbol_references`); it says the union of what they say.
    #[diesel(sql_type = SmallInt)]
    pub roles: i16,
    #[diesel(sql_type = SmallInt)]
    pub relation: i16,
    #[diesel(sql_type = Integer)]
    pub to_symbol_type: i32,
}

/// One instance contained by the queried symbol (the has-kind page row).
#[derive(diesel::QueryableByName, Debug, Clone)]
pub struct ContainedInstanceRow {
    #[diesel(sql_type = BigInt)]
    pub parent_instance_id: i64,
    #[diesel(sql_type = BigInt)]
    pub child_instance_id: i64,
    #[diesel(sql_type = BigInt)]
    pub child_symbol: i64,
    #[diesel(sql_type = Text)]
    pub child_symbol_name: String,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub object_id: i32,
    #[diesel(sql_type = Text)]
    pub path: String,
    #[diesel(sql_type = Nullable<Text>)]
    pub project_id: Option<String>,
    #[diesel(sql_type = Int4range)]
    pub offset_range: (std::ops::Bound<i32>, std::ops::Bound<i32>),
}

/// One instance of the queried symbol (the instance-pagination page row).
#[derive(diesel::QueryableByName, Debug, Clone)]
pub struct SymbolInstancePageRow {
    #[diesel(sql_type = BigInt)]
    pub instance_id: i64,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub instance_type: i32,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub object_id: i32,
    #[diesel(sql_type = Text)]
    pub path: String,
    #[diesel(sql_type = Nullable<Text>)]
    pub project_id: Option<String>,
    #[diesel(sql_type = Int4range)]
    pub offset_range: (std::ops::Bound<i32>, std::ops::Bound<i32>),
}

impl SymbolInstancePageRow {
    /// The instance's start offset (lower bound of its range) — the middle
    /// component of the display keyset cursor.
    pub fn start_offset(&self) -> i32 {
        match self.offset_range.0 {
            std::ops::Bound::Included(v) => v,
            std::ops::Bound::Excluded(v) => v + 1,
            std::ops::Bound::Unbounded => i32::MIN,
        }
    }
}

/// One call site of an edge (a reference from one symbol to another).
#[derive(diesel::QueryableByName, Debug, Clone)]
pub struct EdgeOccurrenceRow {
    #[diesel(sql_type = BigInt)]
    pub ref_id: i64,
    #[diesel(sql_type = BigInt)]
    pub from_instance_id: i64,
    #[diesel(sql_type = Integer)]
    pub from_object: i32,
    #[diesel(sql_type = Text)]
    pub path: String,
    #[diesel(sql_type = Nullable<Text>)]
    pub project_id: Option<String>,
    #[diesel(sql_type = Int4range)]
    pub from_offset_range: (std::ops::Bound<i32>, std::ops::Bound<i32>),
    /// What this occurrence says about the target (`symbol_refs.roles`,
    /// `symbol_refs.relation`), and the target's symbol type, which is what
    /// [`crate::roles::Stated::kinds`] needs to print it.
    #[diesel(sql_type = SmallInt)]
    pub roles: i16,
    #[diesel(sql_type = SmallInt)]
    pub relation: i16,
    #[diesel(sql_type = Integer)]
    pub to_symbol_type: i32,
    /// Where a relation happened ([`Witness`]), as stored and as resolved:
    /// the object the witness names, found through `objects.local_id`, its
    /// path, the place in it, and how many places there are.  All `None` on
    /// a reference; read through [`Self::witness`].
    #[diesel(sql_type = Nullable<Integer>)]
    pub witness_object: Option<i32>,
    #[diesel(sql_type = Nullable<Text>)]
    pub witness_path: Option<String>,
    #[diesel(sql_type = Nullable<Int4range>)]
    pub witness_range: Option<(std::ops::Bound<i32>, std::ops::Bound<i32>)>,
    #[diesel(sql_type = Nullable<Integer>)]
    pub witness_sites: Option<i32>,
}

/// WHERE A RELATION HAPPENED.  A relation row (`declares`, `holds`) sits on
/// the declaration of its source, so its own place says who is related: the
/// same header line for everything a slot holds.  The witness is one place in
/// the code that made the relation (`.read = bt_bmc_read`), the first in file
/// order, and how many such places there are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Witness {
    pub object: i32,
    pub path: String,
    pub start_offset: i32,
    pub end_offset: i32,
    /// How many places made the relation; this one is the first.
    pub sites: i32,
}

impl EdgeOccurrenceRow {
    /// The occurrence's witness, when it has one that can be shown.
    ///
    /// `None` for a reference, for a relation with no place to name, and for
    /// a witness whose object is not in the project: its chunk has not
    /// arrived yet (an upload names every such object before it is finalized,
    /// see `askld`'s `index_store::upload`).
    pub fn witness(&self) -> Option<Witness> {
        let (start, end) = self.witness_range.as_ref()?;
        let start_offset = match start {
            std::ops::Bound::Included(v) => *v,
            std::ops::Bound::Excluded(v) => v + 1,
            std::ops::Bound::Unbounded => return None,
        };
        let end_offset = match end {
            std::ops::Bound::Included(v) => v + 1,
            std::ops::Bound::Excluded(v) => *v,
            std::ops::Bound::Unbounded => return None,
        };
        Some(Witness {
            object: self.witness_object?,
            path: self.witness_path.clone()?,
            start_offset,
            end_offset,
            sites: self.witness_sites?,
        })
    }

    /// Start offset of the call site — middle component of the display cursor.
    pub fn start_offset(&self) -> i32 {
        match self.from_offset_range.0 {
            std::ops::Bound::Included(v) => v,
            std::ops::Bound::Excluded(v) => v + 1,
            std::ops::Bound::Unbounded => i32::MIN,
        }
    }
}

#[derive(diesel::QueryableByName, Debug)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

/// Keyset cursor: the engine's row key `(from_instance_id, ref/child id)`.
/// `None` starts from the beginning.
pub type ReferenceCursor = Option<(i64, i64)>;

/// Keyset cursor in DISPLAY order — `(object_id, start_offset, row_id)`.
/// Used by instance pages and by edge-occurrence pages: cheap ints, local to
/// the listing being paged, continuous, so pages append contiguously to what
/// the UI shows. `None` = first page.
pub type DisplayCursor = Option<(i32, i32, i64)>;

fn cursor_parts(after: ReferenceCursor) -> (i64, i64) {
    after.unwrap_or((i64::MIN, i64::MIN))
}

impl Index {
    /// One page of the references OUT of `symbol_id`, ordered by
    /// `(from_instance_id, ref_id)` strictly after `after`.  Returns up to
    /// `limit` rows and whether more remain (the `limit + 1` sentinel).
    ///
    /// The target lookup is a LEFT join ON PURPOSE: a self-reference (the
    /// referenced symbol's only instance IS the source) yields
    /// `to_instance_id = None`.  Making that join lossy instead broke
    /// pagination in production — `has_more` was counted after the drop, so a
    /// page with one self-ref among `limit + 1` fetched rows reported
    /// `has_more = false` with 1000+ rows remaining.  Rows keep their scan
    /// position here; the caller filters `None` targets out of the RESPONSE
    /// while taking the cursor from the last RAW row.
    ///
    /// ONE ROW PER OCCURRENCE, not per stored reference.  One token read
    /// inside several declarations is several references that differ only in
    /// where they sit (`symbol_refs_layer_uq`).  From a declaration that holds
    /// all of them -- the file, the module -- they are one place in the text
    /// naming one symbol, and listing the same line once per generated
    /// function would be noise.  The earliest of them stands for the
    /// occurrence, and the cursor is compared against THAT id: compared
    /// against the raw rows, the second reference of an occurrence would
    /// reappear on the page after the one its first reference ended.
    pub async fn find_symbol_references(
        &self,
        symbol_id: i64,
        after: ReferenceCursor,
        limit: usize,
        eph: &EphContext,
    ) -> Result<(Vec<SymbolReferenceRow>, bool)> {
        let (af, ar) = cursor_parts(after);
        let vis = eph.visible_ids();
        // The objects are at the visible roots: no object is in an
        // ephemeral layer (see `EphVisibility`).
        let roots = eph.root_ids();
        let fetch = ReadLimit::one_more_than(limit);
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let query = diesel::sql_query(references_in::occurrences_page_sql())
            .bind::<BigInt, _>(symbol_id)
            .bind::<Array<BigInt>, _>(&vis)
            .bind::<BigInt, _>(af)
            .bind::<BigInt, _>(ar)
            .bind::<BigInt, _>(fetch.get())
            .bind::<Array<BigInt>, _>(&roots);
        let traced = super::sql_trace::record_limited(SqlPath::FetchMore, &query, fetch);
        let mut rows: Vec<SymbolReferenceRow> = traced
            .time(query.get_results(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to page symbol references: {}", e))?;
        super::sql_trace::note_rows(traced, rows.len());

        let has_more = fetch.is_cut(rows.len());
        rows.truncate(limit);
        Ok((rows, has_more))
    }

    /// One page of the instances CONTAINED by `symbol_id` (the has-kind),
    /// ordered by `(parent_instance_id, child_instance_id)` strictly after
    /// `after`.  Same streaming shape and sentinel as
    /// [`Self::find_symbol_references`]; the containment rule (same object,
    /// covering range, container type level >= contained's) mirrors the
    /// engine's has-children read.
    pub async fn find_symbol_contained(
        &self,
        symbol_id: i64,
        after: ReferenceCursor,
        limit: usize,
        eph: &EphContext,
    ) -> Result<(Vec<ContainedInstanceRow>, bool)> {
        let (af, ac) = cursor_parts(after);
        let vis = eph.visible_ids();
        // The objects are at the visible roots: no object is in an
        // ephemeral layer (see `EphVisibility`).
        let roots = eph.root_ids();
        let fetch = ReadLimit::one_more_than(limit);
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let query = diesel::sql_query(containment::contained_page_sql())
            .bind::<BigInt, _>(symbol_id)
            .bind::<Array<BigInt>, _>(&vis)
            .bind::<BigInt, _>(af)
            .bind::<BigInt, _>(ac)
            .bind::<BigInt, _>(fetch.get())
            .bind::<Array<BigInt>, _>(&roots);
        let traced = super::sql_trace::record_limited(SqlPath::FetchMore, &query, fetch);
        let mut rows: Vec<ContainedInstanceRow> = traced
            .time(query.get_results(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to page contained instances: {}", e))?;
        super::sql_trace::note_rows(traced, rows.len());

        let has_more = fetch.is_cut(rows.len());
        rows.truncate(limit);
        Ok((rows, has_more))
    }

    /// Reference count for `symbol_id`, CAPPED at `cap`: returns
    /// `(n, capped)` where `capped` means "cap+ — at least this many".  An
    /// exact count over a hub node's references is the unbounded scan the
    /// bounded-reads work eliminated, so this counts through the same
    /// streaming shape and stops at `cap + 1` rows.
    ///
    /// Counts OCCURRENCES, like the listing it sits above: one token read in
    /// several declarations is counted once per instance that holds it.
    pub async fn count_symbol_references(
        &self,
        symbol_id: i64,
        cap: usize,
        eph: &EphContext,
    ) -> Result<(usize, bool)> {
        let vis = eph.visible_ids();
        let limit = ReadLimit::one_more_than(cap);
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let query = diesel::sql_query(references_in::occurrences_count_sql())
            .bind::<BigInt, _>(symbol_id)
            .bind::<Array<BigInt>, _>(&vis)
            .bind::<BigInt, _>(limit.get());
        // The count is what was read under the limit: as many as the limit
        // is a cut.
        let traced = super::sql_trace::record_limited(SqlPath::FetchMore, &query, limit);
        let row: CountRow = traced
            .time(query.get_result(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to count symbol references: {}", e))?;
        super::sql_trace::note_rows(traced, usize::try_from(row.n).unwrap_or(0));

        let n = row.n as usize;
        Ok((n.min(cap), limit.is_cut(n)))
    }

    /// One page of `symbol_id`'s instances, keyset-paginated on the DISPLAY
    /// order `(object_id, start_offset, id)` — cheap ints local to this
    /// symbol's instances — so pages are contiguous with what the UI shows
    /// (file then position) and "load more" is monotone. Replaces the earlier
    /// global-instance-id cursor, which scattered pages relative to the
    /// display. `after` = the previous page's last `(object_id, start_offset,
    /// id)`; `None` = first page. `limit + 1` sentinel decides `has_more`.
    pub async fn list_symbol_instances(
        &self,
        symbol_id: i64,
        after: DisplayCursor,
        limit: usize,
        eph: &EphContext,
    ) -> Result<(Vec<SymbolInstancePageRow>, bool)> {
        let (a_obj, a_off, a_id) = after.unwrap_or((i32::MIN, i32::MIN, i64::MIN));
        let vis = eph.visible_ids();
        // The objects are at the visible roots: no object is in an
        // ephemeral layer (see `EphVisibility`).
        let roots = eph.root_ids();
        let fetch = ReadLimit::one_more_than(limit);
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let query = diesel::sql_query(
            "SELECT si.id AS instance_id, si.instance_type, si.object_id, \
                    o.filesystem_path AS path, o.project_id::text AS project_id, \
                    si.offset_range \
             FROM index.symbol_instances si \
             JOIN index.objects o ON o.id = si.object_id AND o.layer = ANY($7) \
             WHERE si.symbol = $1 AND si.layer = ANY($2) \
               AND (si.object_id, lower(si.offset_range), si.id) > ($3, $4, $5) \
             ORDER BY si.object_id, lower(si.offset_range), si.id \
             LIMIT $6",
        )
        .bind::<BigInt, _>(symbol_id)
        .bind::<Array<BigInt>, _>(&vis)
        .bind::<Integer, _>(a_obj)
        .bind::<Integer, _>(a_off)
        .bind::<BigInt, _>(a_id)
        .bind::<BigInt, _>(fetch.get())
        .bind::<Array<BigInt>, _>(&roots);
        let traced = super::sql_trace::record_limited(SqlPath::FetchMore, &query, fetch);
        let mut rows: Vec<SymbolInstancePageRow> = traced
            .time(query.get_results(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to page symbol instances: {}", e))?;
        super::sql_trace::note_rows(traced, rows.len());

        let has_more = fetch.is_cut(rows.len());
        rows.truncate(limit);
        Ok((rows, has_more))
    }

    /// One page of a symbol's instances CONTAINED BY `parent_symbol` — the
    /// listing behind a node that the server placed in a containment
    /// context — and the symbol's comments wherever they are (unit BC: a
    /// node lists its symbol's comments).  The same symbol under several
    /// parents is several nodes, each paging its own partition and, beside
    /// it, the comments; the union of all parents plus the parentless case
    /// is the symbol's whole set. Same display-order keyset as the unscoped
    /// page.
    pub async fn list_symbol_instances_under(
        &self,
        symbol_id: i64,
        parent_symbol: i64,
        after: DisplayCursor,
        limit: usize,
        eph: &EphContext,
    ) -> Result<(Vec<SymbolInstancePageRow>, bool)> {
        let (a_obj, a_off, a_id) = after.unwrap_or((i32::MIN, i32::MIN, i64::MIN));
        let vis = eph.visible_ids();
        // The objects are at the visible roots: no object is in an
        // ephemeral layer (see `EphVisibility`).
        let roots = eph.root_ids();
        let fetch = ReadLimit::one_more_than(limit);
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let query = diesel::sql_query(containment::instances_under_page_sql())
            .bind::<BigInt, _>(symbol_id)
            .bind::<Array<BigInt>, _>(&vis)
            .bind::<BigInt, _>(parent_symbol)
            .bind::<Integer, _>(a_obj)
            .bind::<Integer, _>(a_off)
            .bind::<BigInt, _>(a_id)
            .bind::<BigInt, _>(fetch.get())
            .bind::<Array<BigInt>, _>(&roots)
            .bind::<Integer, _>(super::mixins::INSTANCE_TYPE_DOCUMENTATION);
        let traced = super::sql_trace::record_limited(SqlPath::FetchMore, &query, fetch);
        let mut rows: Vec<SymbolInstancePageRow> = traced
            .time(query.get_results(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to page scoped instances: {}", e))?;
        super::sql_trace::note_rows(traced, rows.len());

        let has_more = fetch.is_cut(rows.len());
        rows.truncate(limit);
        Ok((rows, has_more))
    }

    /// One page of the call sites of ONE edge — the references from
    /// `from_symbol` to `to_symbol`. An edge IS a (from, to) pair, so this is
    /// its own listing rather than a filter over the whole references stream.
    /// Same containment rule as edge discovery (a reference belongs to the
    /// source instance whose range covers it). Paged in DISPLAY order
    /// `(from_object, from_offset, ref_id)` so pages append contiguously.
    ///
    /// One row per place in the text, as in [`Self::find_symbol_references`]:
    /// several references on one token are one call site, represented by the
    /// earliest, and the cursor is compared after they are collapsed.
    ///
    /// A RELATION SAYS WHERE IT HAPPENED.  The occurrence of a relation row
    /// carries its [`Witness`] beside its own place.  The witness names its
    /// object by the id the upload gave it, and it is resolved here, for the
    /// rows of this page, through the object's project and
    /// `objects.local_id` (`objects_project_local_id_idx`): a reference has
    /// no witness and looks nothing up.
    pub async fn find_edge_occurrences(
        &self,
        from_symbol: i64,
        to_symbol: i64,
        after: DisplayCursor,
        limit: usize,
        eph: &EphContext,
    ) -> Result<(Vec<EdgeOccurrenceRow>, bool)> {
        let (a_obj, a_off, a_id) = after.unwrap_or((i32::MIN, i32::MIN, i64::MIN));
        let vis = eph.visible_ids();
        // The objects are at the visible roots: no object is in an
        // ephemeral layer (see `EphVisibility`).
        let roots = eph.root_ids();
        let fetch = ReadLimit::one_more_than(limit);
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let query = diesel::sql_query(references_in::edge_occurrences_page_sql())
            .bind::<BigInt, _>(from_symbol)
            .bind::<Array<BigInt>, _>(&vis)
            .bind::<BigInt, _>(to_symbol)
            .bind::<Integer, _>(a_obj)
            .bind::<Integer, _>(a_off)
            .bind::<BigInt, _>(a_id)
            .bind::<BigInt, _>(fetch.get())
            .bind::<Array<BigInt>, _>(&roots);
        let traced = super::sql_trace::record_limited(SqlPath::FetchMore, &query, fetch);
        let mut rows: Vec<EdgeOccurrenceRow> = traced
            .time(query.get_results(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to page edge occurrences: {}", e))?;
        super::sql_trace::note_rows(traced, rows.len());

        let has_more = fetch.is_cut(rows.len());
        rows.truncate(limit);
        Ok((rows, has_more))
    }

    /// EXACT instance count for `symbol_id` — one index-driven count over a
    /// single symbol's instances, bounded by that symbol's own size (unlike
    /// edge counts, which must stay capped).
    pub async fn count_symbol_instances(&self, symbol_id: i64, eph: &EphContext) -> Result<usize> {
        let vis = eph.visible_ids();
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let query = diesel::sql_query(
            "SELECT count(*) AS n FROM index.symbol_instances si \
             WHERE si.symbol = $1 AND si.layer = ANY($2)",
        )
        .bind::<BigInt, _>(symbol_id)
        .bind::<Array<BigInt>, _>(&vis);
        let row: CountRow = super::sql_trace::record(SqlPath::FetchMore, &query)
            .time(query.get_result(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to count symbol instances: {}", e))?;

        Ok(row.n as usize)
    }

    /// Contained-instance count for `symbol_id`, CAPPED at `cap` — the
    /// has-kind mirror of [`Self::count_symbol_references`], same shape and
    /// same "cap+" contract.
    pub async fn count_symbol_contained(
        &self,
        symbol_id: i64,
        cap: usize,
        eph: &EphContext,
    ) -> Result<(usize, bool)> {
        let vis = eph.visible_ids();
        let limit = ReadLimit::one_more_than(cap);
        let connection = &mut self
            .pool
            .get()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get connection: {}", e))?;

        let query = diesel::sql_query(containment::contained_count_sql())
            .bind::<BigInt, _>(symbol_id)
            .bind::<Array<BigInt>, _>(&vis)
            .bind::<BigInt, _>(limit.get());
        // The count is what was read under the limit: as many as the limit
        // is a cut.
        let traced = super::sql_trace::record_limited(SqlPath::FetchMore, &query, limit);
        let row: CountRow = traced
            .time(query.get_result(&mut *connection))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to count contained instances: {}", e))?;
        super::sql_trace::note_rows(traced, usize::try_from(row.n).unwrap_or(0));

        let n = row.n as usize;
        Ok((n.min(cap), limit.is_cut(n)))
    }
}
