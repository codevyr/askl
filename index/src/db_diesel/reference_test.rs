//! Which references a read asks for.
//!
//! A READ OF REFERENCES READS THE ROWS ITS TEST ADMITS.
//!
//! An edge of a query is containment, or a reference that passes a test
//! ([`crate::edge::RefTest`]): any row of the reference table, the ordinary
//! references, those stating a role, the rows that are a relation.  Every
//! read that attributes a reference to a declaration takes the test of the
//! edge it reads for and puts it where the reference row is read, so a tested
//! read costs what passes and its limit counts what passes.
//!
//! This is the ONE place a test is written as SQL, as
//! [`super::attribution::belongs_to`] is for attribution.  The reads render it
//! from here: the two reference families and the derive reads (through
//! `build_parents_query` / `build_children_query`), the probe's roles, its
//! walk and its tests, and the ask.  In memory the same test is
//! [`RefTest::admits`], on the two columns this reads; a test pins that the
//! two agree row by row.
//!
//! EVERY ROW IS NO CONDITION.  [`RefTest::EVERY`] renders nothing at all, so
//! a read that asks for any reference is the statement it was before there
//! were tests -- same text, same plan, same cache key.  A narrower test is
//! literal text and so part of the SQL-cache key: two reads under two tests
//! never share a result.
//!
//! Cost.  The test reads `relation` and `roles`.  Both are in
//! `symbol_refs_layer_uq` (`INCLUDE`, migration `2026-11-22-000001`), so a
//! read that enters the references by target symbol stays index-only.

use crate::edge::{RefTest, Relations};
use crate::roles::Roles;

/// SQL: the reference row `reference` passes `test`.  `None` when every row
/// does and there is nothing to say.
///
/// `reference` names a row with `relation` and `roles` (a `symbol_refs` row).
/// The result is parenthesised: it can be ANDed to anything.
pub(crate) fn passes(reference: &str, test: RefTest) -> Option<String> {
    if test.is_every() {
        return None;
    }
    // An ordinary reference is a row that is no relation this engine knows
    // (`Relation::from_stored`): written as "not one of them" so that a
    // relation a newer indexer wrote reads here as it does in memory.
    let known = Relations::ALL
        .iter()
        .map(|relation| (relation as i16).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let ordinary = format!("{reference}.relation NOT IN ({known})");

    let mut arms: Vec<String> = Vec::new();
    if test.any_ordinary() {
        arms.push(ordinary);
    } else {
        if test.roles().bits() != 0 {
            arms.push(format!(
                "({ordinary} AND ({reference}.roles & {}) <> 0)",
                test.roles().bits()
            ));
        }
        // States none of the roles this engine knows: what a role word
        // passes over (`RefTest::UNSTATED`).
        if test.unstated() {
            arms.push(format!(
                "({ordinary} AND ({reference}.roles & {}) = 0)",
                Roles::ALL.bits()
            ));
        }
    }
    for relation in test.relations().iter() {
        arms.push(format!("{reference}.relation = {}", relation as i16));
    }
    Some(format!("({})", arms.join(" OR ")))
}

/// [`passes`] as a conjunct to append: `" AND (…)"`, or nothing at all when
/// every row passes.
pub(crate) fn and_passes(reference: &str, test: RefTest) -> String {
    passes(reference, test)
        .map(|sql| format!(" AND {sql}"))
        .unwrap_or_default()
}

/// A boxed read of `symbol_refs`, narrowed to the references `test` admits:
/// the read itself when every row passes (see `reference_test`).
pub(crate) fn under_test<'a, Q>(query: Q, test: RefTest) -> Q
where
    Q: diesel::query_dsl::methods::FilterDsl<
        diesel::expression::SqlLiteral<diesel::sql_types::Bool>,
        Output = Q,
    >,
{
    match passes("symbol_refs", test) {
        Some(sql) => query.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&sql)),
        None => query,
    }
}

#[cfg(test)]
mod tests {
    use super::{and_passes, passes};
    use crate::edge::RefTest;
    use crate::roles::{Relation, Roles};

    #[test]
    fn every_row_is_no_condition() {
        assert_eq!(passes("sr", RefTest::EVERY), None);
        assert_eq!(and_passes("sr", RefTest::EVERY), "");
        // However it was put together.
        let all = RefTest::ORDINARY
            .or(RefTest::relation(Relation::Declares))
            .or(RefTest::relation(Relation::Holds));
        assert_eq!(passes("sr", all), None);
    }

    #[test]
    fn an_ordinary_reference_is_no_relation() {
        assert_eq!(
            passes("sr", RefTest::ORDINARY).as_deref(),
            Some("(sr.relation NOT IN (1, 2))")
        );
    }

    #[test]
    fn a_role_is_a_bit_of_an_ordinary_reference() {
        let calls = RefTest::stating(Roles::CALL).unwrap();
        assert_eq!(
            passes("t", calls).as_deref(),
            Some("((t.relation NOT IN (1, 2) AND (t.roles & 1) <> 0))")
        );
        let calls_or_writes = RefTest::stating(Roles::CALL | Roles::WRITE).unwrap();
        assert_eq!(
            passes("t", calls_or_writes).as_deref(),
            Some("((t.relation NOT IN (1, 2) AND (t.roles & 3) <> 0))")
        );
    }

    #[test]
    fn an_unstated_reference_is_an_ordinary_one_with_no_known_role() {
        assert_eq!(
            passes("sr", RefTest::UNSTATED).as_deref(),
            Some("((sr.relation NOT IN (1, 2) AND (sr.roles & 7) = 0))")
        );
        let calls_or_unstated = RefTest::stating(Roles::CALL).unwrap().or(RefTest::UNSTATED);
        assert_eq!(
            passes("sr", calls_or_unstated).as_deref(),
            Some(
                "((sr.relation NOT IN (1, 2) AND (sr.roles & 1) <> 0) \
                 OR (sr.relation NOT IN (1, 2) AND (sr.roles & 7) = 0))"
            )
        );
        // Every role and none is every ordinary reference again.
        assert_eq!(
            passes(
                "sr",
                RefTest::stating(Roles::ALL).unwrap().or(RefTest::UNSTATED)
            ),
            passes("sr", RefTest::ORDINARY)
        );
    }

    #[test]
    fn a_relation_is_its_stored_value() {
        assert_eq!(
            passes("sr", RefTest::relation(Relation::Holds)).as_deref(),
            Some("(sr.relation = 2)")
        );
        assert_eq!(
            passes("sr", RefTest::relation(Relation::Declares)).as_deref(),
            Some("(sr.relation = 1)")
        );
    }

    /// Every edge expression the engine can build today: each set of the
    /// eight relationship words joined by `or` (`reads` is `takes`; no word
    /// is the bare `{ }`, every relationship), and the top level's every
    /// reference.
    fn every_buildable_expression() -> Vec<crate::edge::EdgeExpr> {
        use crate::edge::{Edge, EdgeExpr};
        let words = [
            Edge::HAS,
            Edge::references(RefTest::ORDINARY),
            Edge::references(RefTest::relation(Relation::Declares)),
            Edge::references(RefTest::relation(Relation::Holds)),
            Edge::references(RefTest::stating(Roles::CALL).unwrap()),
            Edge::references(RefTest::stating(Roles::WRITE).unwrap()),
            Edge::references(RefTest::stating(Roles::TAKE).unwrap()),
            // `reads`
            Edge::references(RefTest::stating(Roles::TAKE).unwrap()),
        ];
        let mut all = Vec::new();
        for subset in 0u32..(1 << words.len()) {
            let chosen: Vec<EdgeExpr> = (0..words.len())
                .filter(|i| subset & (1 << i) != 0)
                .map(|i| EdgeExpr::row(words[i]))
                .collect();
            all.push(match chosen.split_first() {
                None => EdgeExpr::row(Edge::ALL),
                Some((first, rest)) => rest.iter().fold(first.clone(), |acc, e| acc.or(e.clone())),
            });
        }
        all.push(EdgeExpr::row(Edge::EVERY_REFERENCE));
        all
    }

    /// The bytes `value` feeds a hasher: what every identity and layer key
    /// made from it hashes (`Identity::of_relationship` feeds a SHA-256).
    fn fed_bytes(value: &impl std::hash::Hash) -> Vec<u8> {
        struct Bytes(Vec<u8>);
        impl std::hash::Hasher for Bytes {
            fn write(&mut self, bytes: &[u8]) {
                self.0.extend_from_slice(bytes);
            }
            fn finish(&self) -> u64 {
                unreachable!("only the bytes are read")
            }
        }
        let mut bytes = Bytes(Vec::new());
        value.hash(&mut bytes);
        bytes.0
    }

    /// TODAY'S EXPRESSIONS HASH AND RENDER AS THEY DID BEFORE THE NORMAL
    /// FORM EXISTED.  The digest below was recorded at `8edd7e8`, before
    /// `PairSummary` and `EdgeNf` were written: it covers, for every
    /// expression the engine can build, the bytes its `Hash` feeds (the
    /// layer keys) and the SQL its row test renders.
    #[test]
    fn today_s_expressions_hash_and_render_as_before() {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        let all = every_buildable_expression();
        for expr in &all {
            let edge = expr.row_test();
            h.update(fed_bytes(expr));
            h.update(format!(
                "|has={}|refs={:?}\n",
                edge.has(),
                edge.refs().map(|test| passes("sr", test))
            ));
        }
        let digest: String = h
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(all.len(), 257);
        assert_eq!(
            digest,
            "f64904e5c5791fe727118271f5c0c839089d9025809b1156d96af3e20d0748ca"
        );
    }

    #[test]
    fn a_union_is_a_disjunction() {
        let calls_or_holds = RefTest::stating(Roles::CALL)
            .unwrap()
            .or(RefTest::relation(Relation::Holds));
        assert_eq!(
            and_passes("sr", calls_or_holds),
            " AND ((sr.relation NOT IN (1, 2) AND (sr.roles & 1) <> 0) OR sr.relation = 2)"
        );
        let refs_or_declares = RefTest::ORDINARY.or(RefTest::relation(Relation::Declares));
        assert_eq!(
            and_passes("sr", refs_or_declares),
            " AND (sr.relation NOT IN (1, 2) OR sr.relation = 1)"
        );
    }
}
