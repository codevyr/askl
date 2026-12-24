//! THE SET STEPS IN THE ORACLE (point 10 of the module text; `28-lens-d.md`
//! §1 and §2; `DECISIONS.md` "The set steps").
//!
//! A set expression is the head of a statement: it gives the statement's
//! candidates, and the statement's other words act on its result.  Its value
//! is computed here from its operands' rows, by [`bound`], which is also
//! the law of partial values: the oracle's operands are whole, and the
//! same function says what an answer built from cut operands may hold.

use super::NotSupported;
use super::Rows;
use crate::verb::{SetExpression, SetWord};
use index::db_diesel::CompositeFilter;
use std::collections::HashSet;

/// What the evaluation of a set expression needs of its statement.
pub(super) trait Operands {
    /// The rows of the source written at `at`, and whether they are cut (a
    /// lower bound: every row true, rows may be missing).
    fn leaf(&self, at: usize) -> Result<(Rows, bool), NotSupported>;
    /// `rows` filtered by the tests of an operand's own parentheses.
    fn filter(&self, rows: Rows, filter: &[CompositeFilter]) -> Result<Rows, NotSupported>;
    /// The symbol of a row.
    fn symbol(&self, row: usize) -> i64;
}

/// THE VALUE OF A SET EXPRESSION, BOUNDED (the sign law, `28-lens-d.md` §2).
///
/// A value stands at a sign: count the `no` words above it and the times it
/// stands on the right side of `minus`.  At an EVEN sign what a value holds
/// is used as true, so it must not hold more than the truth: what is
/// computed there is a LOWER bound.  At an ODD sign what a value does not
/// hold is used as false, so it must hold all of the truth: what is
/// computed there is an UPPER bound.  A cut value is a lower bound.  So it
/// may be used as it is at an even sign; at an odd sign nothing bounds it
/// from above, and absence from it is unknown (`None`): every row whose
/// decision rests on that absence is undecided, and is not kept.
///
/// - `union` and `intersect` grow with each operand: their operands stand
///   at their own sign;
/// - `minus` grows with its left side and shrinks as its right grows: the
///   right side stands at the other sign.  At an even sign an unknown right
///   side leaves every left row undecided, so the step keeps none; at an
///   odd sign an unknown left side leaves the step unknown;
/// - under `no` (`odd` from the start) an unknown value tells nothing of
///   whether the parent has such a child, so the parent is undecided: not
///   kept (unit NO5, `CoreNode::cut_source` in the engine).  One law, not a
///   second mechanism.
///
/// With every operand whole, as the oracle's are, the bound is the value.
pub(super) fn bound(
    expression: &SetExpression,
    odd: bool,
    operands: &dyn Operands,
) -> Result<Option<Rows>, NotSupported> {
    match expression {
        SetExpression::Operand { at, .. } => {
            let (rows, cut) = operands.leaf(*at)?;
            Ok((!(cut && odd)).then_some(rows))
        }
        SetExpression::Filtered { inner, filter, .. } => match bound(inner, odd, operands)? {
            Some(rows) => Ok(Some(operands.filter(rows, filter)?)),
            None => Ok(None),
        },
        SetExpression::Step {
            word,
            left,
            right,
            instances,
            ..
        } => {
            let right_odd = match word {
                SetWord::Minus => !odd,
                SetWord::Union | SetWord::Intersect => odd,
            };
            let Some(left) = bound(left, odd, operands)? else {
                return Ok(None);
            };
            let Some(right) = bound(right, right_odd, operands)? else {
                return Ok(match word {
                    // Every left row is undecided.
                    SetWord::Minus => Some(Rows::new()),
                    SetWord::Union | SetWord::Intersect => None,
                });
            };
            Ok(Some(step(*word, *instances, &left, &right, operands)))
        }
    }
}

/// One step over two values (`28-lens-d.md` §1, with the owner's
/// `intersect`): `union`, the rows of either; `minus`, the rows of the left
/// side whose key is not among the right side's; `intersect`, the rows of
/// each side whose key is among the other's.  The key is the row's symbol,
/// or, with `instances( … )` on the right (`by_rows`), the row itself.
pub(super) fn step(
    word: SetWord,
    by_rows: bool,
    left: &Rows,
    right: &Rows,
    operands: &dyn Operands,
) -> Rows {
    let symbols =
        |rows: &Rows| -> HashSet<i64> { rows.iter().map(|&r| operands.symbol(r)).collect() };
    match (word, by_rows) {
        (SetWord::Union, _) => left.union(right).copied().collect(),
        (SetWord::Minus, true) => left.difference(right).copied().collect(),
        (SetWord::Minus, false) => {
            let removed = symbols(right);
            left.iter()
                .copied()
                .filter(|&r| !removed.contains(&operands.symbol(r)))
                .collect()
        }
        (SetWord::Intersect, true) => left.intersection(right).copied().collect(),
        (SetWord::Intersect, false) => {
            let (of_left, of_right) = (symbols(left), symbols(right));
            left.iter()
                .copied()
                .filter(|&r| of_right.contains(&operands.symbol(r)))
                .chain(
                    right
                        .iter()
                        .copied()
                        .filter(|&r| of_left.contains(&operands.symbol(r))),
                )
                .collect()
        }
    }
}

/// Whether the expression holds a step other than `union`.
pub(super) fn compares(expression: &SetExpression) -> bool {
    match expression {
        SetExpression::Operand { .. } => false,
        SetExpression::Filtered { inner, .. } => compares(inner),
        SetExpression::Step {
            word, left, right, ..
        } => *word != SetWord::Union || compares(left) || compares(right),
    }
}

#[cfg(test)]
mod tests {
    //! THE SIGN LAW HOLDS: whatever operands are cut, at an even sign the
    //! bound holds no row the whole value does not, and at an odd sign it
    //! holds every row the whole value does, or says it does not know.
    use super::*;
    use crate::span::Span;

    /// Rows 0..8, two to a symbol; each leaf whole, or cut to a subset.
    struct Fake {
        leaves: Vec<(Rows, bool)>,
    }

    impl Operands for Fake {
        fn leaf(&self, at: usize) -> Result<(Rows, bool), NotSupported> {
            Ok(self.leaves[at].clone())
        }
        fn filter(&self, rows: Rows, _: &[CompositeFilter]) -> Result<Rows, NotSupported> {
            Ok(rows)
        }
        fn symbol(&self, row: usize) -> i64 {
            (row / 2) as i64
        }
    }

    fn leaf(at: usize) -> Box<SetExpression> {
        Box::new(SetExpression::Operand {
            at,
            text: format!("#{at}"),
            all_in_braces: false,
        })
    }

    fn step(
        word: SetWord,
        left: Box<SetExpression>,
        right: Box<SetExpression>,
        by_rows: bool,
    ) -> Box<SetExpression> {
        Box::new(SetExpression::Step {
            word,
            at: Span::synthetic(word.word()),
            left,
            right,
            instances: by_rows,
        })
    }

    /// Every expression of up to two steps over three leaves.
    fn expressions() -> Vec<Box<SetExpression>> {
        let words = [SetWord::Union, SetWord::Minus, SetWord::Intersect];
        let mut out = Vec::new();
        for w1 in words {
            for w2 in words {
                for by_rows in [false, true] {
                    out.push(step(w1, leaf(0), leaf(1), by_rows));
                    out.push(step(
                        w2,
                        step(w1, leaf(0), leaf(1), false),
                        leaf(2),
                        by_rows,
                    ));
                    out.push(step(
                        w1,
                        leaf(0),
                        step(w2, leaf(1), leaf(2), by_rows),
                        false,
                    ));
                }
            }
        }
        out
    }

    #[test]
    fn a_bound_never_says_more_than_the_truth() {
        let truths: [Rows; 3] = [
            [0, 1, 2, 4, 5].into_iter().collect(),
            [1, 3, 4, 6].into_iter().collect(),
            [2, 5, 7].into_iter().collect(),
        ];
        let whole = Fake {
            leaves: truths.iter().map(|t| (t.clone(), false)).collect(),
        };
        let mut checked = 0;
        for expression in expressions() {
            let truth = bound(&expression, false, &whole).unwrap().unwrap();
            // Each leaf whole, or cut to the rows below its cut point.
            for cuts in 0..27usize {
                let leaves = (0..3)
                    .map(|i| {
                        let cut = (cuts / 3usize.pow(i as u32)) % 3;
                        let rows: Rows = truths[i]
                            .iter()
                            .copied()
                            .filter(|&r| cut == 0 || r < 2 * cut + 1)
                            .collect();
                        (rows, cut != 0)
                    })
                    .collect();
                let fake = Fake { leaves };
                let lower = bound(&expression, false, &fake)
                    .unwrap()
                    .expect("even: always a bound");
                assert!(
                    lower.is_subset(&truth),
                    "{expression:?} {cuts}: {lower:?} ⊄ {truth:?}"
                );
                if let Some(upper) = bound(&expression, true, &fake).unwrap() {
                    assert!(
                        upper.is_superset(&truth),
                        "{expression:?} {cuts}: {upper:?} ⊅ {truth:?}"
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 1000);
    }

    /// A cut right side of `minus` decides nothing: the step keeps none
    /// (until ST2 tests each left row); a cut left side is a lower bound.
    #[test]
    fn a_cut_right_side_of_minus_keeps_nothing_and_a_cut_left_side_is_a_lower_bound() {
        let e = step(SetWord::Minus, leaf(0), leaf(1), false);
        let fake = Fake {
            leaves: vec![
                ([0, 2, 4].into_iter().collect(), false),
                ([2].into_iter().collect(), true),
            ],
        };
        assert_eq!(bound(&e, false, &fake).unwrap(), Some(Rows::new()));
        let fake = Fake {
            leaves: vec![
                ([0, 4].into_iter().collect(), true),
                ([2].into_iter().collect(), false),
            ],
        };
        assert_eq!(
            bound(&e, false, &fake).unwrap(),
            Some([0, 4].into_iter().collect())
        );
    }

    /// Unit NO5's law is the same one: a cut source under one `no` (an odd
    /// sign) is unknown, so the parent is undecided; under two, it is used
    /// as it is; `{ no all minus #k }` is even for `#k`.
    #[test]
    fn a_cut_source_under_no_is_the_same_law() {
        let cut = Fake {
            leaves: vec![
                ([0, 1].into_iter().collect(), true),
                ([2].into_iter().collect(), true),
            ],
        };
        assert_eq!(bound(&leaf(0), true, &cut).unwrap(), None);
        assert_eq!(
            bound(&leaf(0), false, &cut).unwrap(),
            Some([0, 1].into_iter().collect())
        );
        let e = step(SetWord::Minus, leaf(0), leaf(1), false);
        let left_whole = Fake {
            leaves: vec![
                ([0, 1, 4].into_iter().collect(), false),
                ([2].into_iter().collect(), true),
            ],
        };
        assert_eq!(
            bound(&e, true, &left_whole).unwrap(),
            Some([0, 1, 4].into_iter().collect())
        );
    }
}
