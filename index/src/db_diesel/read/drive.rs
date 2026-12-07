//! A drive: one read of a statement's rows, as one value.
//!
//! A statement's own read (`select_current`): its rows are led to by the
//! index, kept if they pass the statement's predicate, and read up to a
//! LIMIT.  A [`Drive`] says which, and [`Drive::render`] writes it.

use super::*;

/// One read of a statement's rows: what each must pass, how many rows are
/// read, in what order.  Built by [`Drive::own_read`].
#[derive(Debug, Clone)]
pub struct Drive {
    /// What every row must satisfy, about the row alone.
    predicate: NodePredicate,
    /// The `LIMIT` the rows are read with.
    limit: ReadLimit,
    order: Order,
}

/// The order a drive's rows come in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// No `ORDER BY`: the rows come in the plan's order, and a cut read
    /// stops wherever the plan reached.  Cut reads are unordered by the
    /// user's decision (R6b, dropped).
    Unordered,
}

impl Drive {
    /// A statement's own read: the rows its predicate selects, up to
    /// `limit`.
    pub fn own_read(predicate: NodePredicate, limit: ReadLimit) -> Self {
        Self {
            predicate,
            limit,
            order: Order::Unordered,
        }
    }

    pub fn limit(&self) -> ReadLimit {
        self.limit
    }

    /// The drive as SQL under `vis`: the statement's rows.
    pub(super) fn render(&self, vis: &EphVisibility) -> CurrentQuery<'static> {
        match self.order {
            Order::Unordered => {}
        }
        let mut q = build_current_query(vis);
        if let Some(expr) = self.predicate.compose_current(vis) {
            q = q.filter(expr);
        }
        q.limit(self.limit.get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_diesel::ExactNameMixin;

    fn text<Q: diesel::query_builder::QueryFragment<Pg>>(query: &Q) -> String {
        format!("{}", diesel::debug_query::<Pg, _>(query))
    }

    fn eph() -> EphContext {
        EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 424242,
            name: "p1".to_string(),
            hash: vec![0x42; 32],
        }])
    }

    /// An own read: the statement's rows, under the predicate, the layers
    /// and the limit; no step.
    #[test]
    fn the_index_drives_a_plain_read_of_the_rows() {
        let eph = eph();
        let vis = EphVisibility::root_only(&eph);
        let drive = Drive::own_read(
            NodePredicate::leaf(ExactNameMixin::new("spinlock_t")),
            ReadLimit::rows(5),
        );
        assert_eq!(drive.limit(), ReadLimit::rows(5));
        let query = drive.render(&vis);
        let sql = text(&query);
        assert!(sql.starts_with("SELECT "), "{sql}");
        assert!(!sql.contains("WITH ") && !sql.contains("probe_"), "{sql}");
        assert!(sql.contains(" LIMIT $"), "{sql}");
        let binds = sql.split("-- binds: ").nth(1).expect("binds");
        assert!(binds.contains("\"spinlock_t\""), "{binds}");
        assert!(
            binds.contains(", 5]"),
            "the limit is the last bind: {binds}"
        );
        assert_eq!(
            vis.members(),
            2,
            "an own read has two members, its symbol and its instance"
        );
    }
}
