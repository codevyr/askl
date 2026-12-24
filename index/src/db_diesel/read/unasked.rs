//! WHAT A LINE DID NOT ASK (unit BN; `DECISIONS.md` §4j): the one read the
//! notices of what was not asked add to the reads that found the rows.
//!
//! A line selects its parent only from an instance that has a body
//! ([`fragments::has_body`]).  What it did not ask is read as the rows it
//! would have related were the test turned round
//! ([`Index::find_unasked_parent_instance_ids`], or [`Index::which_relate`]
//! listing, which asks nothing of a parent); this read says, of rows in
//! hand, which have a body and whether their symbol has one anywhere the
//! request sees: what the three sentences of §4j are decided from.

use super::*;
use crate::db_diesel::INSTANCE_TYPE_SOURCE;

/// Whether a symbol has an instance with a body anywhere the request sees
/// ([`Index::bodies_of`]), as far as its read looked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elsewhere {
    /// One of its instances has a body.
    Body,
    /// None of its instances has one: every one was looked at.
    NoBody,
    /// None of those looked at has one, and there were more than the read
    /// looked at: not known.
    NotKnown,
}

/// One row of [`Index::bodies_of`]: an instance in hand, what it is, and
/// what its symbol has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceBody {
    pub instance: SymbolInstanceId,
    pub symbol: i64,
    pub project: i32,
    pub symbol_type: i32,
    /// The instance has a body ([`fragments::has_body`]).
    pub body: bool,
    /// Its symbol has a body somewhere visible.
    pub elsewhere: Elsewhere,
}

/// The outer query of [`Index::bodies_of`]: six columns.
struct BodiesStatement {
    body: EphSqlFragment<diesel::sql_types::Bool>,
}

impl diesel::query_builder::QueryId for BodiesStatement {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::Query for BodiesStatement {
    type SqlType = (
        diesel::sql_types::BigInt,
        diesel::sql_types::BigInt,
        diesel::sql_types::Integer,
        diesel::sql_types::Integer,
        diesel::sql_types::Bool,
        diesel::sql_types::Integer,
    );
}

impl diesel::query_builder::QueryFragment<Pg> for BodiesStatement {
    fn walk_ast<'b>(
        &'b self,
        out: diesel::query_builder::AstPass<'_, 'b, Pg>,
    ) -> diesel::QueryResult<()> {
        self.body.walk_ast(out)
    }
}

/// The SQL of [`Index::bodies_of`].
///
/// The rows in hand, by id, with their symbol's project and type and
/// whether each has a body; then, per symbol, whether one of its visible
/// instances has a body: the first `looked` of them are read from the heap,
/// stopping at the first that has one (`EXISTS` over a `LIMIT`), in the
/// order of the index on `(symbol, instance_type, layer)`, so that a
/// definition, the instance that has a body where any has, is read first
/// (an order, not a test: the test is the content range); none
/// having one, the instances are counted to `looked + 1` by the index on
/// `(symbol, instance_type, layer)` alone, so that "none has one" is said
/// only of a symbol whose every instance was looked at.
fn bodies_statement(
    instances: &[SymbolInstanceId],
    looked: u64,
    vis: &EphVisibility,
) -> BodiesStatement {
    let given = InstanceSet::Ids(instances.to_vec());
    let body = EphSqlFragment::<diesel::sql_types::Bool>::builder()
        .sql(format!(
            "WITH unasked_rows AS MATERIALIZED (SELECT i.id AS id, i.symbol AS symbol, \
             s.project_id AS project, s.symbol_type AS symbol_type, {} AS body \
             FROM index.symbol_instances i JOIN index.symbols s ON s.id = i.symbol WHERE ",
            fragments::has_body("i")
        ))
        .in_set("i.id", &given)
        .sql(" AND ")
        .eph_visibility("i.layer", vis)
        .sql(" AND ")
        .eph_visibility("s.layer", vis)
        .sql(
            "), unasked_symbols AS MATERIALIZED (SELECT d.symbol AS symbol, \
             CASE WHEN EXISTS (SELECT 1 FROM (SELECT x.content_range \
             FROM index.symbol_instances x WHERE x.symbol = d.symbol AND ",
        )
        .eph_visibility("x.layer", vis)
        .sql(format!(
            " ORDER BY x.instance_type LIMIT {looked}) x WHERE {}) THEN 1 \
             WHEN (SELECT count(*) FROM (SELECT 1 FROM index.symbol_instances y \
             WHERE y.symbol = d.symbol AND ",
            fragments::has_body("x")
        ))
        .eph_visibility("y.layer", vis)
        .sql(format!(
            " LIMIT {}) y) <= {looked} THEN 0 ELSE -1 END AS elsewhere \
             FROM (SELECT DISTINCT symbol FROM unasked_rows) d) \
             SELECT r.id, r.symbol, r.project, r.symbol_type, r.body, s.elsewhere \
             FROM unasked_rows r JOIN unasked_symbols s ON s.symbol = r.symbol",
            looked + 1
        ))
        .build();
    BodiesStatement { body }
}

impl Index {
    /// WHICH OF THESE INSTANCES HAVE A BODY, AND WHETHER THEIR SYMBOLS HAVE
    /// ONE ANYWHERE THE REQUEST SEES (unit BN): one row per instance of
    /// `instances` visible, each with its symbol, project and type.
    ///
    /// Bounded by its input (the rows a bounded read handed over) and, per
    /// symbol, by `looked`: at most that many of the symbol's instances are
    /// read for a body, and a symbol none of those has one of, with more
    /// than that, is [`Elsewhere::NotKnown`].  `looked` 0 knows nothing.
    pub async fn bodies_of(
        &self,
        instances: &[SymbolInstanceId],
        looked: u64,
        eph: &EphContext,
    ) -> Result<Vec<InstanceBody>> {
        let instances = canonical_ids(instances.iter().copied());
        if instances.is_empty() {
            return Ok(vec![]);
        }
        let vis = EphVisibility::combined(eph);
        let rows: std::sync::Arc<Vec<(i64, i64, i32, i32, bool, i32)>> = self
            .cached_load(bodies_statement(&instances, looked, &vis))
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read what has a body: {}", e))?;
        Ok(rows
            .iter()
            .map(
                |&(instance, symbol, project, symbol_type, body, elsewhere)| InstanceBody {
                    instance: SymbolInstanceId::of_column(instance),
                    symbol,
                    project,
                    symbol_type,
                    body,
                    elsewhere: match elsewhere {
                        1 => Elsewhere::Body,
                        0 => Elsewhere::NoBody,
                        _ => Elsewhere::NotKnown,
                    },
                },
            )
            .collect())
    }

    /// WHICH OF THESE ROWS LIE OVER A FILE THE INDEX DID NOT READ (unit NO3;
    /// `DECISIONS.md` §4j choice 13): the rows of `instances` (a container's
    /// places, one over each file it holds) whose file's own row has no
    /// body.  A place always carries a body; only the file's own row says
    /// whether a compilation opened it.  Bounded by its input: one probe of
    /// the file's own rows per row in hand.
    pub async fn over_unread_files(
        &self,
        instances: &[SymbolInstanceId],
        eph: &EphContext,
    ) -> Result<Vec<SymbolInstanceId>> {
        let instances = canonical_ids(instances.iter().copied());
        if instances.is_empty() {
            return Ok(vec![]);
        }
        let vis = EphVisibility::combined(eph);
        let given = InstanceSet::Ids(instances);
        let body = EphSqlFragment::<diesel::sql_types::Bool>::builder()
            .sql("SELECT i.id FROM index.symbol_instances i WHERE ")
            .in_set("i.id", &given)
            .sql(" AND ")
            .eph_visibility("i.layer", &vis)
            .sql(format!(
                " AND EXISTS (SELECT 1 FROM index.symbol_instances f \
                 WHERE f.object_id = i.object_id AND f.instance_type = {INSTANCE_TYPE_SOURCE} \
                 AND NOT {} AND ",
                fragments::has_body("f")
            ))
            .eph_visibility("f.layer", &vis)
            .sql(")")
            .build();
        let rows: std::sync::Arc<Vec<i64>> = self
            .cached_load(UnreadStatement { body })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read which files were not read: {}", e))?;
        Ok(rows
            .iter()
            .map(|&id| SymbolInstanceId::of_column(id))
            .collect())
    }
}

/// The outer query of [`Index::over_unread_files`]: one id column.
struct UnreadStatement {
    body: EphSqlFragment<diesel::sql_types::Bool>,
}

impl diesel::query_builder::QueryId for UnreadStatement {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::Query for UnreadStatement {
    type SqlType = diesel::sql_types::BigInt;
}

impl diesel::query_builder::QueryFragment<Pg> for UnreadStatement {
    fn walk_ast<'b>(
        &'b self,
        out: diesel::query_builder::AstPass<'_, 'b, Pg>,
    ) -> diesel::QueryResult<()> {
        self.body.walk_ast(out)
    }
}
