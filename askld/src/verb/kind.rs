//! ONE EXPRESSION PER KIND PER STATEMENT (`DECISIONS.md` §1, decision 1).
//!
//! The kinds are name, type, project, package and relationship.  A statement
//! holds at most one expression of each: two of one kind side by side are
//! refused, and the refusal prints both ways to join them, with `and` and
//! with `or`, in the user's own words.  Expressions of different kinds side
//! by side all hold, in any order: `func "main"` is `"main" func`.
//!
//! An expression may span several kinds (`"main" or func`, `func("x")`,
//! which is the type and the name together); it then takes each of them, and
//! nothing beside it may say one of them again.
//!
//! A conjunction that can never match is refused too, with the `or` to
//! write: `"a" and "b"`, `func and data`, also when it is one disjunct of a
//! larger expression.  "Never" is decided on the predicate the expression
//! compiles to, by what its leaves say they fix of a symbol row
//! ([`index::db_diesel::FilterLeaf::fixes`]): the refusal can only follow
//! what the engine would run.
//!
//! What has no kind is outside the rule: sources (`#x`, `search(…)`,
//! `loc(…)`, `layer { }`, `all`; [`super::source`]), a
//! hiding word (`hide(…)`, `unhide(…)`, a bare `unhide`, on a statement or a
//! `context` line: hidings add up),
//! and the statement words (labels, limits, `nested` / `unnest`, `forced`,
//! `quiet`, `context`).

use index::db_diesel::{CompositeFilter, Fixed};

/// A kind of test.  One expression of each per statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// A name or a glob: `"main"`, `g"vfs_*"`, the name of `func("main")`
    /// or `any("main")`.
    Name,
    /// A type word: `func`, `data`, …, the type of `func("main")` (and of
    /// `any("main")`, which is none).
    Type,
    /// `project(…)`.
    Project,
    /// `package(…)`.
    Package,
    /// A relationship word or an expression of them: `calls`, `has or refs`.
    Relationship,
}

impl Kind {
    /// The kinds `any( … )` cancels the setting of (`any(type)`, …): every
    /// kind a `context` line sets, which is every kind but the name
    /// (`verb/hiding.rs`, `build_any_kind`).
    pub(crate) const CANCELLED_BY_ANY: [Kind; 4] =
        [Kind::Type, Kind::Project, Kind::Package, Kind::Relationship];

    /// The kind's name, as a message says it.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Name => "name",
            Kind::Type => "type",
            Kind::Project => "project",
            Kind::Package => "package",
            Kind::Relationship => "relationship",
        }
    }
}

/// Add `kinds` to `into`, each once, in the order first seen.
pub(crate) fn add_kinds(into: &mut Vec<Kind>, kinds: impl IntoIterator<Item = Kind>) {
    for kind in kinds {
        if !into.contains(&kind) {
            into.push(kind);
        }
    }
}

/// One term of a statement, as the statement builder sees it: what kinds it
/// takes, its text, and the predicate it is (for a test; a relationship
/// expression has none).
#[derive(Debug, Clone)]
pub(crate) struct WrittenTerm {
    pub kinds: Vec<Kind>,
    /// The term as written, trimmed.
    pub text: String,
    /// Its top level is an `or`: joined with `and` it needs parentheses
    /// (`and` binds tighter).
    pub top_or: bool,
    /// What the term asks of a symbol, as the engine compiles it; `None` for
    /// a relationship expression, and for a term that is no test.
    pub predicate: Option<CompositeFilter>,
    /// The term is a source, or sources joined with `union`
    /// ([`super::source`]).
    pub source: Option<super::source::SourceTerm>,
}

impl WrittenTerm {
    /// The term is a test: true or false of one symbol, of some kind other
    /// than the relationship (a name, a type, a project, a package).
    pub(crate) fn is_test(&self) -> bool {
        self.kinds.iter().any(|kind| *kind != Kind::Relationship)
    }

    fn joined_with_and(&self) -> String {
        if self.top_or {
            format!("({})", self.text)
        } else {
            self.text.clone()
        }
    }
}

/// The refusal for two expressions of one kind side by side, if `terms`
/// (a statement's terms, in the order written) hold any: the index of the
/// term to point at (the first that repeats a kind) and the message.
pub(crate) fn two_of_a_kind(terms: &[WrittenTerm]) -> Option<(usize, String)> {
    let (at, kind) = terms.iter().enumerate().find_map(|(j, term)| {
        term.kinds
            .iter()
            .find(|kind| terms[..j].iter().any(|t| t.kinds.contains(kind)))
            .map(|kind| (j, *kind))
    })?;
    let same: Vec<&WrittenTerm> = terms.iter().filter(|t| t.kinds.contains(&kind)).collect();
    let quoted: Vec<String> = same.iter().map(|t| format!("`{}`", t.text)).collect();
    let listed = match quoted.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => unreachable!("a repeated kind is held by two terms"),
    };
    let and = same
        .iter()
        .map(|t| t.joined_with_and())
        .collect::<Vec<_>>()
        .join(" and ");
    let or = same
        .iter()
        .map(|t| t.text.as_str())
        .collect::<Vec<_>>()
        .join(" or ");
    // The `and` is offered as written; when it can never match, the message
    // says so, so that it is not taken for the fix.
    let predicates: Option<Vec<CompositeFilter>> =
        same.iter().map(|t| t.predicate.clone()).collect();
    let note = predicates
        .and_then(|parts| never_matches(&CompositeFilter::and(parts)))
        .map(|reason| format!(" (`{and}` can never match: {reason})"))
        .unwrap_or_default();
    Some((
        at,
        format!(
            "two {kind} expressions side by side, {listed}: a statement holds one expression \
             of each kind. Join them with `and` (all hold) or with `or` (any holds): `{and}`, \
             or `{or}`{note}",
            kind = kind.word(),
        ),
    ))
}

/// Why no symbol can satisfy `predicate`, when that is certain from what its
/// leaves fix of a row; `None` when it may match (or is too large to tell).
pub(crate) fn never_matches(predicate: &CompositeFilter) -> Option<String> {
    let region = region(predicate)?;
    if !region.is_empty() {
        return None;
    }
    Some(reason(predicate).unwrap_or_else(|| "its parts exclude each other".to_string()))
}

/// Whether every row `predicate` can be true of is a symbol of one of
/// `types`: each conjunction of what it fixes of a row fixes the symbol's
/// type to some of them.  `false` when that is not certain (a disjunct that
/// fixes no type, or a region too large to tell).
pub(crate) fn only_of_types(predicate: &CompositeFilter, types: &[i32]) -> bool {
    let Some(region) = region(predicate) else {
        return false;
    };
    !region.is_empty()
        && region.iter().all(|conjunction| {
            conjunction.iter().any(|fixed| {
                matches!(fixed, Fixed::SymbolType(ts) if ts.iter().all(|t| types.contains(t)))
            })
        })
}

/// The reason two leaves of `predicate` exclude each other, by the column
/// they both fix.
fn reason(predicate: &CompositeFilter) -> Option<String> {
    let mut facts = Vec::new();
    leaves(predicate, &mut facts);
    for (i, a) in facts.iter().enumerate() {
        for b in &facts[i + 1..] {
            if a.excludes(b) {
                return Some(
                    match a {
                        Fixed::LeafName(_) | Fixed::FullName(_) => "a symbol has one name",
                        Fixed::SymbolType(_) => "a symbol has one type",
                        Fixed::Project(_) => "a symbol is in one project",
                        Fixed::Under(_) => "neither package lies under the other",
                    }
                    .to_string(),
                );
            }
        }
    }
    None
}

fn leaves(predicate: &CompositeFilter, out: &mut Vec<Fixed>) {
    match predicate {
        CompositeFilter::Leaf(leaf) => out.extend(leaf.fixes()),
        CompositeFilter::And(parts) | CompositeFilter::Or(parts) => {
            parts.iter().for_each(|part| leaves(part, out))
        }
        // What a `not` says is no fact about the row.
        CompositeFilter::Not(_) => {}
    }
}

/// How many conjunctions a region may hold before it is too large to tell.
const MOST: usize = 64;

/// The rows `predicate` can be true of, as a disjunction of conjunctions of
/// fixed columns: empty when it is true of none.  A leaf that fixes nothing,
/// and a `not`, are true of an unknown part of every region, so they add no
/// fact.  `None` when the region grows past [`MOST`]: then nothing is said.
fn region(predicate: &CompositeFilter) -> Option<Vec<Vec<Fixed>>> {
    match predicate {
        CompositeFilter::Leaf(leaf) => Some(vec![leaf.fixes().into_iter().collect()]),
        CompositeFilter::Not(_) => Some(vec![vec![]]),
        CompositeFilter::Or(parts) => {
            let mut out = Vec::new();
            for part in parts {
                out.extend(region(part)?);
                if out.len() > MOST {
                    return None;
                }
            }
            Some(out)
        }
        CompositeFilter::And(parts) => {
            let mut so_far: Vec<Vec<Fixed>> = vec![vec![]];
            for part in parts {
                let next = region(part)?;
                let mut met = Vec::new();
                for a in &so_far {
                    for b in &next {
                        if a.iter().any(|x| b.iter().any(|y| x.excludes(y))) {
                            continue;
                        }
                        met.push(a.iter().chain(b).cloned().collect());
                        if met.len() > MOST {
                            return None;
                        }
                    }
                }
                so_far = met;
            }
            Some(so_far)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use index::db_diesel::{LeafNameMixin, PackageDescendantLeaf, SymbolTypeMixin};
    use index::db_diesel::{SYMBOL_TYPE_DATA, SYMBOL_TYPE_FUNCTION};

    fn name(n: &str) -> CompositeFilter {
        CompositeFilter::leaf(LeafNameMixin::new(n, true))
    }
    fn ty(t: i32) -> CompositeFilter {
        CompositeFilter::leaf(SymbolTypeMixin::new(t))
    }

    #[test]
    fn a_region_is_empty_only_when_every_way_through_it_collides() {
        let and = |p| CompositeFilter::And(p);
        let or = |p| CompositeFilter::Or(p);
        assert!(never_matches(&and(vec![name("a"), name("b")])).is_some());
        assert!(never_matches(&and(vec![name("a"), name("a")])).is_none());
        // `("a" or "b") and "b"` matches b.
        assert!(never_matches(&and(vec![or(vec![name("a"), name("b")]), name("b")])).is_none());
        assert!(
            never_matches(&and(vec![ty(SYMBOL_TYPE_FUNCTION), ty(SYMBOL_TYPE_DATA)])).is_some()
        );
        // A `not` fixes nothing.
        assert!(never_matches(&and(vec![name("a"), CompositeFilter::not(name("a"))])).is_none());
        // Different columns never collide.
        assert!(never_matches(&and(vec![name("a"), ty(SYMBOL_TYPE_DATA)])).is_none());
        let under = |p| CompositeFilter::leaf(PackageDescendantLeaf::new(p).unwrap());
        assert!(never_matches(&and(vec![under("k8s.io"), under("k8s.io/klog")])).is_none());
        assert_eq!(
            never_matches(&and(vec![under("a/x"), under("b/y")])).as_deref(),
            Some("neither package lies under the other")
        );
    }
}
