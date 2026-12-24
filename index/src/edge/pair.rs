//! What a pair is drawn with, and the three values an edge expression takes
//! on it.
//!
//! **A pair is summarised by eight facts, and every edge expression is a
//! function of them** (`2-algebra.md` §4).
//!
//! A pair is a source and a target: for reference facts the source body
//! (today an instance) that a reference sits in and the symbol it names;
//! for containment the source and a contained instance (`2-algebra.md` §2,
//! `7-ir.md` §2: a reference pair is `(enclosing(r), target(r))`, a
//! containment pair `(i, contained(i))`; `1-semantics.md` law 5, amended by
//! `2-algebra.md` §10.5).  What it is drawn with is a containment fact and
//! the rows of the reference table between the two:
//!
//! | Bit | True when |
//! |---|---|
//! | `has` | the source contains the target (no row of `symbol_refs`: the numbering) |
//! | `refs` | some row is an ordinary reference (`relation` is no relation this engine knows) |
//! | `declares`, `holds` | some row is that relation (`relation` 1, 2) |
//! | `calls`, `writes`, `takes` | some ORDINARY row states that role (`roles` bit 1, 2, 4) |
//! | `unstated` | some ordinary row states none of the three roles |
//!
//! A role bit on a relation row is not read: a relation row is no token, as
//! [`RefTest::admits`](super::RefTest::admits) reads it.  So every ordinary
//! row either states a role or is unstated, and `refs` is exactly "some
//! role or unstated": half of the 256 patterns cannot occur, and
//! [`PairSummary`] cannot hold them.  A pair is drawn with at least one
//! fact, so the empty pattern is no pair either: 127 summaries exist
//! ([`PairSummary::all`]).
//!
//! Read by the reference evaluator (unit PA1), which judges a pair with
//! [`EdgeAst::eval`](super::EdgeAst::eval) on its summary; the engine's grouped
//! read is unit PA2.

use super::normal_form::{EdgeAtom, EdgeNf};
use crate::roles::{Relation, Roles};

/// True, unknown or false.  Ordered `False < Unknown < True`, so `and` is
/// the minimum and `or` the maximum (Kleene's strong logic).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kleene {
    False,
    Unknown,
    True,
}

impl Kleene {
    pub fn and(self, other: Kleene) -> Kleene {
        self.min(other)
    }

    pub fn or(self, other: Kleene) -> Kleene {
        self.max(other)
    }

    #[allow(clippy::should_implement_trait)]
    pub fn not(self) -> Kleene {
        match self {
            Kleene::True => Kleene::False,
            Kleene::Unknown => Kleene::Unknown,
            Kleene::False => Kleene::True,
        }
    }

    /// The two-valued fact as a verdict.
    pub fn of(fact: bool) -> Kleene {
        if fact {
            Kleene::True
        } else {
            Kleene::False
        }
    }
}

/// The eight facts of one pair.  Small enough to copy; built from rows, or
/// checked when read back as bits, so it only holds patterns a pair can
/// have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PairSummary(u8);

impl PairSummary {
    /// The bit of "some ordinary row states no role"; the seven atoms have
    /// the bits [`EdgeAtom::bit`].
    pub const UNSTATED: u8 = 1 << 7;
    const ROLES: u8 =
        (1 << EdgeAtom::Calls as u8) | (1 << EdgeAtom::Writes as u8) | (1 << EdgeAtom::Takes as u8);

    /// A containment pair: the source contains the target.
    pub const fn containment() -> PairSummary {
        PairSummary(EdgeAtom::Has.bit())
    }

    /// What one row of the reference table states: its `roles` and
    /// `relation` columns.  Read as [`RefTest::admits`](super::RefTest::admits)
    /// reads them: a relation this engine does not know is an ordinary
    /// reference, and a role is read only on an ordinary reference.
    pub fn row(roles: i16, relation: i16) -> PairSummary {
        PairSummary(match Relation::from_stored(relation) {
            Some(Relation::Declares) => EdgeAtom::Declares.bit(),
            Some(Relation::Holds) => EdgeAtom::Holds.bit(),
            None => {
                let mut bits = EdgeAtom::Refs.bit();
                for atom in [EdgeAtom::Calls, EdgeAtom::Writes, EdgeAtom::Takes] {
                    if roles & atom.role().expect("a role atom").bits() != 0 {
                        bits |= atom.bit();
                    }
                }
                if roles & Roles::ALL.bits() == 0 {
                    bits |= Self::UNSTATED;
                }
                bits
            }
        })
    }

    /// Both: a pair drawn with the facts of each.
    pub const fn add(self, other: PairSummary) -> PairSummary {
        PairSummary(self.0 | other.0)
    }

    /// The bits, as [`PairSummary::from_bits`] reads them back.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// The summary of these bits, if a pair can have them: some fact, and
    /// `refs` exactly when some role or `unstated` is set.
    pub const fn from_bits(bits: u8) -> Option<PairSummary> {
        let refs = bits & EdgeAtom::Refs.bit() != 0;
        let ordinary = bits & (Self::ROLES | Self::UNSTATED) != 0;
        if bits != 0 && refs == ordinary {
            Some(PairSummary(bits))
        } else {
            None
        }
    }

    /// Every summary a pair can have: 127 of them.
    pub fn all() -> impl Iterator<Item = PairSummary> {
        (0..=u8::MAX).filter_map(PairSummary::from_bits)
    }

    /// The pair has this fact, read two-valued: for a role, some ordinary
    /// row states it.
    pub const fn has(self, atom: EdgeAtom) -> bool {
        self.0 & atom.bit() != 0
    }

    /// Some ordinary row states no role.
    pub const fn unstated(self) -> bool {
        self.0 & Self::UNSTATED != 0
    }

    /// The value of one word on the pair.  A relationship is a fact; a role
    /// is true if stated, unknown if not stated and some ordinary row states
    /// nothing, false otherwise (`1-semantics.md` law 5).
    pub fn atom(self, atom: EdgeAtom) -> Kleene {
        if self.has(atom) {
            Kleene::True
        } else if atom.is_role() && self.unstated() {
            Kleene::Unknown
        } else {
            Kleene::False
        }
    }

    /// THE VERDICT of an edge expression on this pair.  Only `True` is
    /// returned by a query; `Unknown` is counted in a notice.
    pub fn verdict(self, e: &EdgeNf) -> Kleene {
        e.verdict(self)
    }
}

impl std::fmt::Display for PairSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut words: Vec<&str> = EdgeAtom::ALL
            .into_iter()
            .filter(|atom| self.has(*atom))
            .map(|atom| atom.word())
            .collect();
        if self.unstated() {
            words.push("unstated");
        }
        write!(f, "{{{}}}", words.join(", "))
    }
}
