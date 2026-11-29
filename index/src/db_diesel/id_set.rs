//! Sets of row ids that know whether they are all of what they mean.
//!
//! A statement means some rows.  When a read of them ran to its end, the ids
//! it found are all of them: the set is WHOLE, and a row it does not hold is
//! not one of the statement's.  When a limit stopped the read, the ids are
//! some of them: the set is CUT, every id in it is true, and its silence
//! proves nothing.  `7-ir.md` §2 writes the value `Set<T, mode>`; this is it,
//! for the four row types ([`RowId`]).
//!
//! Binding a set as ids is how a read is told what to start from or test
//! against.  Only a whole set says what a test needs (that what it lacks is
//! absent), so a read that requires one takes `Set<_, Whole>`, and a cut set
//! does not convert:
//!
//! ```compile_fail
//! use index::db_diesel::{Cut, ProbeNeighbour, Set};
//! use index::edge::Edge;
//! use index::symbols::SymbolInstanceId;
//!
//! let cut: Set<SymbolInstanceId, Cut> = Set::as_given(vec![SymbolInstanceId::new(1)]);
//! // A probe walks from a neighbour's ids and tests against them: they
//! // must be all of the neighbour.
//! let _ = ProbeNeighbour::parent(cut, Edge::HAS);
//! ```
//!
//! Where the engine binds a cut set today, it says so by calling
//! [`Set::legacy_cut_ids`], so every such place is found by name.
//!
//! Order and duplicates are the caller's: a set keeps the ids in the order it
//! was given them, duplicates included ([`Set::as_given`]), unless it was
//! built [`Set::canonical`], which sorts and deduplicates as the sites that
//! did so by hand did.  The binds a set renders are part of the SQL-cache key
//! and of the trace, so a set never reorders what it was handed.

use std::marker::PhantomData;

use crate::symbols::RowId;

/// The mode of a set that is all of what it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Whole;

/// The mode of a set that is some of what it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut;

/// [`Whole`] or [`Cut`].
pub trait Mode: private::Sealed {}

mod private {
    pub trait Sealed {}
}

impl private::Sealed for Whole {}
impl private::Sealed for Cut {}
impl Mode for Whole {}
impl Mode for Cut {}

/// Ids of one row type, all of what they mean ([`Whole`]) or some of it
/// ([`Cut`]).  See the module documentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Set<T, M> {
    ids: Vec<T>,
    mode: PhantomData<M>,
}

impl<T: RowId, M: Mode> Set<T, M> {
    /// The ids in the order given, duplicates kept: what a site that binds
    /// what it was handed binds.
    pub fn as_given(ids: Vec<T>) -> Self {
        Self {
            ids,
            mode: PhantomData,
        }
    }

    /// The ids sorted, each once: what a site that sorted and deduplicated
    /// its ids by hand binds.
    pub fn canonical(ids: impl IntoIterator<Item = T>) -> Self {
        Self::as_given(canonical_ids(ids))
    }

    /// Whether the ids are sorted and each is there once.
    pub fn is_canonical(&self) -> bool {
        is_canonical(&self.ids)
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// Whether `id` is in the set.
    pub fn contains(&self, id: T) -> bool {
        self.ids.contains(&id)
    }

    /// The ids, to read, in the set's order.  Not to bind: a bind says which
    /// mode it accepts ([`Set::ids`], [`Set::legacy_cut_ids`]).
    pub fn iter(&self) -> impl Iterator<Item = T> + '_ {
        self.ids.iter().copied()
    }
}

impl<T: RowId> Set<T, Whole> {
    /// The ids of a whole set, to bind.
    pub fn ids(&self) -> &[T] {
        &self.ids
    }

    /// The ids of a whole set, to bind.
    pub fn into_ids(self) -> Vec<T> {
        self.ids
    }
}

impl<T: RowId> Set<T, Cut> {
    /// The ids of a cut set, to bind as if they were all of it.
    ///
    /// LEGACY: a read bound by a cut set reads against some of the rows its
    /// neighbour means, and what it does not find is not shown absent.  Each
    /// caller is a place where the engine does this today and the read (or
    /// its caller) accounts for it some other way; the call names it.
    pub fn legacy_cut_ids(&self) -> &[T] {
        &self.ids
    }
}

/// `ids` sorted, each once: the one canonicalisation of the reads, for a
/// site whose binds are part of the SQL-cache key and that sorted and
/// deduplicated them by hand.  A list whose mode is its caller's (a filter
/// leaf, a fragment's binding) is canonicalised here; a set by
/// [`Set::canonical`].
pub fn canonical_ids<T: RowId>(ids: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut ids: Vec<T> = ids.into_iter().collect();
    ids.sort_unstable();
    ids.dedup();
    debug_assert!(is_canonical(&ids));
    ids
}

/// Whether `ids` are sorted and each is there once: what a site that relies
/// on a canonical list (a binary search, a bind it does not sort again)
/// asserts.
pub fn is_canonical<T: RowId>(ids: &[T]) -> bool {
    ids.windows(2).all(|pair| pair[0] < pair[1])
}

/// What a read is given as input: ids of one row type, with their mode.
///
/// Today's reads that take one either require it whole (and take
/// `Set<_, Whole>`) or bind it in either mode and say so per mode; an
/// `Operand` is how a value whose mode is known only at run time (a
/// selection that may have been cut, a derive that may have hit its limit)
/// reaches them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operand<T> {
    Whole(Set<T, Whole>),
    Cut(Set<T, Cut>),
}

impl<T: RowId> Operand<T> {
    /// `ids`, in the order given, whole unless `cut`.
    pub fn as_given(ids: Vec<T>, cut: bool) -> Self {
        if cut {
            Operand::Cut(Set::as_given(ids))
        } else {
            Operand::Whole(Set::as_given(ids))
        }
    }

    /// `ids` sorted and each once, whole unless `cut`.
    pub fn canonical(ids: impl IntoIterator<Item = T>, cut: bool) -> Self {
        if cut {
            Operand::Cut(Set::canonical(ids))
        } else {
            Operand::Whole(Set::canonical(ids))
        }
    }

    pub fn is_cut(&self) -> bool {
        matches!(self, Operand::Cut(_))
    }

    /// The set, when it is whole.
    pub fn whole(&self) -> Option<&Set<T, Whole>> {
        match self {
            Operand::Whole(set) => Some(set),
            Operand::Cut(_) => None,
        }
    }

    /// The set, when it is whole.
    pub fn into_whole(self) -> Option<Set<T, Whole>> {
        match self {
            Operand::Whole(set) => Some(set),
            Operand::Cut(_) => None,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Operand::Whole(set) => set.len(),
            Operand::Cut(set) => set.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The ids, to read, in the set's order (see [`Set::iter`]).
    pub fn iter(&self) -> Box<dyn Iterator<Item = T> + '_> {
        match self {
            Operand::Whole(set) => Box::new(set.iter()),
            Operand::Cut(set) => Box::new(set.iter()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symbols::SymbolInstanceId;

    fn ids(raw: &[i64]) -> Vec<SymbolInstanceId> {
        SymbolInstanceId::all(raw.iter().copied())
    }

    /// A set keeps what it was handed; only `canonical` sorts and dedups.
    #[test]
    fn a_set_keeps_the_order_and_duplicates_it_was_given() {
        let given: Set<_, Whole> = Set::as_given(ids(&[5, 3, 5]));
        assert_eq!(given.ids(), ids(&[5, 3, 5]).as_slice());
        assert!(!given.is_canonical());

        let canonical: Set<_, Whole> = Set::canonical(ids(&[5, 3, 5]));
        assert_eq!(canonical.ids(), ids(&[3, 5]).as_slice());
        assert!(canonical.is_canonical());

        let cut: Set<_, Cut> = Set::as_given(ids(&[9, 1]));
        assert_eq!(cut.legacy_cut_ids(), ids(&[9, 1]).as_slice());
    }

    #[test]
    fn an_operand_has_the_mode_it_was_read_with() {
        let whole = Operand::as_given(ids(&[2, 1]), false);
        assert!(!whole.is_cut());
        assert_eq!(whole.whole().map(Set::ids), Some(ids(&[2, 1]).as_slice()));
        let cut = Operand::canonical(ids(&[2, 1, 2]), true);
        assert!(cut.is_cut());
        assert_eq!(cut.whole(), None);
        assert_eq!(cut.iter().collect::<Vec<_>>(), ids(&[1, 2]));
    }
}
