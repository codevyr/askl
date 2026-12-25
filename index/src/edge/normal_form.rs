//! An edge expression with `and`, `or` and `not`, and its normal form.
//!
//! **An edge expression is decided on one pair, from what the pair is drawn
//! with, in three values** (`2-algebra.md` §4, `1-semantics.md` law 5).
//!
//! The words are the four relationships (`has`, `refs`, `declares`,
//! `holds`), two-valued facts of a pair, and the three roles (`calls`,
//! `writes`, `takes`; `reads` is `takes` under another name), which are
//! three-valued: true where some ordinary reference of the pair states the
//! role, unknown where none does and some states no role, false otherwise.
//! `and`, `or`, `not` are Kleene's strong connectives.  Only "true" is ever
//! returned by a query; "unknown" is counted (decisions 8 and 12).
//!
//! THE NORMAL FORM ([`EdgeNf`]) is what the documents fix: `not` pushed to
//! the words, a disjunction of conjunctions, `refs` added to every
//! conjunction where a role stands positively (a role is stated on an
//! ordinary reference).  Each step is an equivalence of the three-valued
//! semantics, so the normal form gives every pair the verdict its input
//! gives.  Two rewrites are FORBIDDEN and not made: `calls or not calls` is
//! not "every pair" (on a pair that states no role it is unknown), and `not
//! calls` is not `writes or takes` (decision 8: a bare `not calls` is
//! literal, containment included).
//!
//! The form is canonical up to the order and repetition of words and
//! conjunctions and the distribution of `and` over `or`; it does not absorb
//! (`calls or (calls and writes)` keeps both conjunctions) and drops no
//! conjunction, so that a never-true conjunction is still there for
//! [`EdgeNf::never_true`] to find.  (A reading of the documents, which say
//! "normal form" and list its steps but not absorption: absorbing would hide
//! a never-true disjunct behind a wider one, and decision 1 refuses a
//! never-true conjunction "also as one disjunct of a larger expression".)
//!
//! THE READERS (unit PA1): the parser builds every relationship expression
//! through [`EdgeNf::of`] ([`crate::edge::EdgeExpr::of`]), refuses one with a
//! never-true conjunction by [`Conj::never_true_because`], and keeps one
//! that is more than a row test ([`EdgeNf::class`]); the reference
//! evaluator decides it on the pair with [`EdgeAst::eval`].  The engine reads
//! a group expression grouped by pair (unit PA2), a two-table one over both
//! tables (unit TT1).

use super::pair::{Kleene, PairSummary};
use super::{Edge, RefTest};
use crate::roles::{Relation, Roles};

/// One relationship word, as the expression sees it: `reads` is `takes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EdgeAtom {
    /// Containment: the source contains the target.
    Has = 0,
    /// Some row of the pair is an ordinary reference.
    Refs = 1,
    /// Some row of the pair is a `declares` relation.
    Declares = 2,
    /// Some row of the pair is a `holds` relation.
    Holds = 3,
    /// A role: some ordinary reference states the call.
    Calls = 4,
    Writes = 5,
    Takes = 6,
}

impl EdgeAtom {
    /// Every atom, in the order of their bits.
    pub const ALL: [EdgeAtom; 7] = [
        EdgeAtom::Has,
        EdgeAtom::Refs,
        EdgeAtom::Declares,
        EdgeAtom::Holds,
        EdgeAtom::Calls,
        EdgeAtom::Writes,
        EdgeAtom::Takes,
    ];

    /// The bit of the atom, in an [`AtomSet`] and in a [`PairSummary`].
    pub const fn bit(self) -> u8 {
        1 << (self as u8)
    }

    /// The role this atom names, for a role word.
    pub const fn role(self) -> Option<Roles> {
        match self {
            EdgeAtom::Calls => Some(Roles::CALL),
            EdgeAtom::Writes => Some(Roles::WRITE),
            EdgeAtom::Takes => Some(Roles::TAKE),
            _ => None,
        }
    }

    /// A role word: three-valued.  The other four are two-valued facts.
    pub const fn is_role(self) -> bool {
        self.role().is_some()
    }

    /// The word as written (`takes` for the take bit).
    pub const fn word(self) -> &'static str {
        match self {
            EdgeAtom::Has => "has",
            EdgeAtom::Refs => "refs",
            EdgeAtom::Declares => "declares",
            EdgeAtom::Holds => "holds",
            EdgeAtom::Calls => "calls",
            EdgeAtom::Writes => "writes",
            EdgeAtom::Takes => "takes",
        }
    }

    /// The row test of the word alone: what today's engine reads for it.
    pub fn edge(self) -> Edge {
        match self {
            EdgeAtom::Has => Edge::HAS,
            EdgeAtom::Refs => Edge::references(RefTest::ORDINARY),
            EdgeAtom::Declares => Edge::references(RefTest::relation(Relation::Declares)),
            EdgeAtom::Holds => Edge::references(RefTest::relation(Relation::Holds)),
            EdgeAtom::Calls | EdgeAtom::Writes | EdgeAtom::Takes => Edge::references(
                RefTest::stating(self.role().expect("a role atom")).expect("one role"),
            ),
        }
    }
}

/// A set of atoms, as bits ([`EdgeAtom::bit`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AtomSet(u8);

impl AtomSet {
    pub const EMPTY: AtomSet = AtomSet(0);
    const ROLES: u8 =
        (1 << EdgeAtom::Calls as u8) | (1 << EdgeAtom::Writes as u8) | (1 << EdgeAtom::Takes as u8);

    pub const fn of(atom: EdgeAtom) -> AtomSet {
        AtomSet(atom.bit())
    }

    pub const fn contains(self, atom: EdgeAtom) -> bool {
        self.0 & atom.bit() != 0
    }

    pub const fn union(self, other: AtomSet) -> AtomSet {
        AtomSet(self.0 | other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Some role word is in the set.
    pub const fn has_role(self) -> bool {
        self.0 & Self::ROLES != 0
    }

    /// The atoms, in the order of their bits.
    pub fn iter(self) -> impl Iterator<Item = EdgeAtom> {
        EdgeAtom::ALL
            .into_iter()
            .filter(move |atom| self.contains(*atom))
    }

    pub fn len(self) -> usize {
        self.0.count_ones() as usize
    }
}

/// An edge expression as written: words joined by `and`, `or`, `not`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EdgeAst {
    Atom(EdgeAtom),
    Not(Box<EdgeAst>),
    And(Box<EdgeAst>, Box<EdgeAst>),
    Or(Box<EdgeAst>, Box<EdgeAst>),
}

impl EdgeAst {
    pub fn atom(atom: EdgeAtom) -> EdgeAst {
        EdgeAst::Atom(atom)
    }

    #[allow(clippy::should_implement_trait)]
    pub fn not(e: EdgeAst) -> EdgeAst {
        EdgeAst::Not(Box::new(e))
    }

    pub fn and(a: EdgeAst, b: EdgeAst) -> EdgeAst {
        EdgeAst::And(Box::new(a), Box::new(b))
    }

    pub fn or(a: EdgeAst, b: EdgeAst) -> EdgeAst {
        EdgeAst::Or(Box::new(a), Box::new(b))
    }

    /// THE DIRECT EVALUATION: the expression as written, on one pair, by
    /// the rules of the three values and nothing else.  The oracle the
    /// normal form, [`PairSummary::verdict`] and the SQL verdict are checked
    /// against, so it shares none of their code: the value of a word and
    /// the connectives are written out here again, as tables.
    pub fn eval(&self, pair: PairSummary) -> Kleene {
        use Kleene::{False as F, True as T, Unknown as U};
        match self {
            EdgeAst::Atom(atom) => {
                let stated = pair.bits() & atom.bit() != 0;
                let silent = pair.bits() & PairSummary::UNSTATED != 0;
                match (atom.is_role(), stated, silent) {
                    (_, true, _) => T,
                    (true, false, true) => U,
                    _ => F,
                }
            }
            EdgeAst::Not(e) => match e.eval(pair) {
                T => F,
                U => U,
                F => T,
            },
            EdgeAst::And(a, b) => match (a.eval(pair), b.eval(pair)) {
                (F, _) | (_, F) => F,
                (T, T) => T,
                _ => U,
            },
            EdgeAst::Or(a, b) => match (a.eval(pair), b.eval(pair)) {
                (T, _) | (_, T) => T,
                (F, F) => F,
                _ => U,
            },
        }
    }
}

impl std::fmt::Display for EdgeAst {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EdgeAst::Atom(atom) => f.write_str(atom.word()),
            EdgeAst::Not(e) => write!(f, "not {e}"),
            EdgeAst::And(a, b) => write!(f, "({a} and {b})"),
            EdgeAst::Or(a, b) => write!(f, "({a} or {b})"),
        }
    }
}

/// WHY A CONJUNCTION CAN NEVER BE TRUE ([`Conj::never_true_because`]).  A
/// pair is true of a conjunction when its positive words are stated and its
/// negated ones known to be absent; these are the four ways no pair can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeverTrue {
    /// A word required and excluded: `calls and not calls`.
    Both(EdgeAtom),
    /// A role required and `refs` excluded: a role is stated on a
    /// reference (`calls and not refs`).
    RoleIsAReference(EdgeAtom),
    /// Nothing required and all four relationships excluded: a pair is two
    /// symbols with some line between them (`not has and not refs and not
    /// declares and not holds`).
    NoRelationship,
    /// All three roles excluded where the pair can only be related by a
    /// reference (`refs and not calls and not writes and not takes`): a
    /// reference states one of them, or states none and leaves each
    /// unknown, so none is ever known to be absent from all.
    EveryRoleExcluded,
}

/// One conjunction of the normal form: every word of `pos` holds and none
/// of `neg` does.  Never empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Conj {
    pos: AtomSet,
    neg: AtomSet,
}

impl Conj {
    fn literal(atom: EdgeAtom, positive: bool) -> Conj {
        if positive {
            // A role is stated on an ordinary reference: `calls` is `calls
            // and refs`.
            let pos = if atom.is_role() {
                AtomSet::of(atom).union(AtomSet::of(EdgeAtom::Refs))
            } else {
                AtomSet::of(atom)
            };
            Conj {
                pos,
                neg: AtomSet::EMPTY,
            }
        } else {
            Conj {
                pos: AtomSet::EMPTY,
                neg: AtomSet::of(atom),
            }
        }
    }

    fn and(self, other: Conj) -> Conj {
        Conj {
            pos: self.pos.union(other.pos),
            neg: self.neg.union(other.neg),
        }
    }

    /// The words that must hold.
    pub fn positive(self) -> AtomSet {
        self.pos
    }

    /// The words that must not hold.
    pub fn negative(self) -> AtomSet {
        self.neg
    }

    /// WHY THE CONJUNCTION CAN NEVER BE TRUE, read off its words; `None`
    /// when some pair makes it true.  The four reasons are every way a
    /// conjunction is never true ([`NeverTrue`]); the tests hold this to
    /// [`EdgeNf::never_true`], which tries every pair.
    pub fn never_true_because(self) -> Option<NeverTrue> {
        let roles = [EdgeAtom::Calls, EdgeAtom::Writes, EdgeAtom::Takes];
        let both = |atom: &EdgeAtom| self.pos.contains(*atom) && self.neg.contains(*atom);
        // `refs` stands beside every positive role in the normal form, so a
        // negated `refs` is told by the role first.
        if let Some(atom) = self.pos.iter().filter(|a| *a != EdgeAtom::Refs).find(both) {
            return Some(NeverTrue::Both(atom));
        }
        if let Some(role) = self.pos.iter().find(|atom| atom.is_role()) {
            if self.neg.contains(EdgeAtom::Refs) {
                return Some(NeverTrue::RoleIsAReference(role));
            }
        }
        if both(&EdgeAtom::Refs) {
            return Some(NeverTrue::Both(EdgeAtom::Refs));
        }
        let relationships = [
            EdgeAtom::Has,
            EdgeAtom::Refs,
            EdgeAtom::Declares,
            EdgeAtom::Holds,
        ];
        if self.pos.is_empty() && relationships.iter().all(|r| self.neg.contains(*r)) {
            return Some(NeverTrue::NoRelationship);
        }
        let every_role_excluded = roles.iter().all(|r| self.neg.contains(*r));
        let only_a_reference = self.pos.contains(EdgeAtom::Refs)
            || (self.pos.is_empty()
                && [EdgeAtom::Has, EdgeAtom::Declares, EdgeAtom::Holds]
                    .iter()
                    .all(|r| self.neg.contains(*r)));
        if every_role_excluded && !self.pos.has_role() && only_a_reference {
            return Some(NeverTrue::EveryRoleExcluded);
        }
        None
    }

    /// The conjunction's verdict on a pair.
    pub fn verdict(self, pair: PairSummary) -> Kleene {
        let pos = self
            .pos
            .iter()
            .fold(Kleene::True, |acc, atom| acc.and(pair.atom(atom)));
        self.neg
            .iter()
            .fold(pos, |acc, atom| acc.and(pair.atom(atom).not()))
    }

    fn to_ast(self) -> EdgeAst {
        self.pos
            .iter()
            .map(EdgeAst::atom)
            .chain(
                self.neg
                    .iter()
                    .map(|atom| EdgeAst::not(EdgeAst::atom(atom))),
            )
            .reduce(EdgeAst::and)
            .expect("a conjunction is never empty")
    }
}

impl std::fmt::Display for Conj {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let words: Vec<String> = self
            .pos
            .iter()
            .map(|atom| atom.word().to_string())
            .chain(self.neg.iter().map(|atom| format!("not {}", atom.word())))
            .collect();
        f.write_str(&words.join(" and "))
    }
}

/// The normal form of an edge expression: a disjunction of conjunctions,
/// sorted, each once.  Built only by [`EdgeNf::of`] (and [`EdgeNf::from_row`]
/// for today's row tests), so its invariants hold by construction.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EdgeNf {
    conjs: Vec<Conj>,
}

/// What must be read to decide an expression (`2-algebra.md` §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeClass {
    /// Class 0: positive words joined by `or`, decided on one row; exactly
    /// today's [`Edge`].
    Row(Edge),
    /// Class 1: references only, with `and` or `not`: one read grouped by
    /// pair.
    Group,
    /// Class 2: containment and the reference table together in one
    /// conjunction: one table drives, the other is tested per pair.
    TwoTable,
}

impl EdgeNf {
    /// The normal form of `e`: `not` pushed to the words, `and` distributed
    /// over `or`, `refs` added beside every positive role.
    pub fn of(e: &EdgeAst) -> EdgeNf {
        let mut conjs = dnf(e, true);
        conjs.sort();
        conjs.dedup();
        EdgeNf { conjs }
    }

    /// The conjunctions, sorted.
    pub fn conjunctions(&self) -> &[Conj] {
        &self.conjs
    }

    /// NO WORD IS NEGATED (unit PA2): the verdict only grows with what is
    /// known of a pair, so a pair found true on some of its lines is true on
    /// all of them.  A read cut at its budget still decides such an
    /// expression on the pairs it read (a lower bound, decision 12); one
    /// with a `not` it cannot decide on a pair whose lines it did not all
    /// read.
    pub fn negates_nothing(&self) -> bool {
        self.conjs.iter().all(|conj| conj.neg.is_empty())
    }

    /// THE DRIVER OF A LINE DECIDED ON THE PAIR (unit PA2): the rows that
    /// find every pair it can be true of.  Each conjunction is true of a pair
    /// only where the pair has a row of each of its positive words, so a
    /// row of one positive word finds it; the narrowest is taken (a role or
    /// a relation before `refs`), and a disjunction is driven by each of its
    /// conjunctions' words.  The candidates the driver finds are then judged
    /// on all their lines; in the oracle's terms nothing changes, only what
    /// a read can decide when the driver is cut.
    ///
    /// The same rule over two tables (unit TT1): `has` is such a word (the
    /// holders of the child's rows), and is taken first; a conjunction with
    /// no positive word (a bare `not calls`, decision 8) is true of a pair
    /// by any line it has, so it is driven by every row there is, of both
    /// tables ([`Edge::ALL`]): what the parent relates to at all.
    pub fn driver(&self) -> Edge {
        self.conjs
            .iter()
            .map(|conj| {
                conj.pos
                    .iter()
                    .find(|atom| *atom != EdgeAtom::Refs)
                    .or_else(|| conj.pos.iter().next())
                    .map_or(Edge::ALL, EdgeAtom::edge)
            })
            .reduce(|a, b| a | b)
            .expect("a normal form is never empty")
    }

    /// THE ROWS THAT CAN MAKE IT TRUE, for an expression that negates
    /// nothing: the rows of its positive words.  A pair is true of it
    /// exactly when these rows make it true (a row that states nothing it
    /// asks only makes a role unknown, never true), so a read that keeps
    /// only what is known true reads these and no other.
    pub fn true_rows(&self) -> Edge {
        self.conjs
            .iter()
            .flat_map(|conj| {
                // `refs` beside a role is the role's own row.
                let implied = conj.pos.has_role();
                conj.pos
                    .iter()
                    .filter(move |atom| !(implied && *atom == EdgeAtom::Refs))
            })
            .map(|atom| atom.edge())
            .reduce(|a, b| a | b)
            .expect("a normal form is never empty")
    }

    /// WHAT A TRUE PAIR SHOWS (unit TT1; PA1's decision 5, the reference
    /// evaluator's rule): `true` when the pair shows its target SYMBOL (every
    /// row of it), `false` when it shows the instances the parent holds.
    /// Each conjunction that counts on the pair (true; or unknown, where an
    /// unknown pair counts: `possible`) shows what all its positive words
    /// show: with `has` among them the held instances (the rows `has` and a
    /// reference word both show); with only reference words the symbol; with
    /// none (a bare `not calls`) what the pair's own lines show, the symbol
    /// where a reference relates the two, the held instances where only
    /// containment does.  A disjunction shows what any of its conjunctions
    /// that count shows: the symbol when one shows it.
    pub fn shows_symbol(&self, pair: PairSummary, possible: bool) -> bool {
        let counts = |v: Kleene| v == Kleene::True || (possible && v == Kleene::Unknown);
        let referred = [EdgeAtom::Refs, EdgeAtom::Declares, EdgeAtom::Holds]
            .iter()
            .any(|a| pair.has(*a));
        self.conjs.iter().any(|conj| {
            counts(conj.verdict(pair))
                && !conj.pos.contains(EdgeAtom::Has)
                && (!conj.pos.is_empty() || referred)
        })
    }

    /// Some role word stands in it: the only words a pair can leave unknown.
    pub fn asks_a_role(&self) -> bool {
        self.conjs
            .iter()
            .any(|conj| conj.pos.union(conj.neg).has_role())
    }

    /// EVERY CONJUNCTION REQUIRES A STATED ROLE (decision 9): no pair of an
    /// index that states no roles can make it true (`calls and writes`,
    /// `(calls and writes) or takes`).  Said of a positive expression
    /// ([`Self::negates_nothing`]): a `not` over a role is not folded (the
    /// chair's reading of stage 29, point 4), its pairs are undecided.
    pub fn needs_a_stated_role(&self) -> bool {
        self.conjs.iter().all(|conj| conj.pos.has_role())
    }

    /// The verdict on one pair: the Kleene OR of the conjunctions'.
    pub fn verdict(&self, pair: PairSummary) -> Kleene {
        self.conjs
            .iter()
            .fold(Kleene::False, |acc, conj| acc.or(conj.verdict(pair)))
    }

    /// The normal form written back as an expression.  `EdgeNf::of` of it
    /// is this normal form again (the form is idempotent).
    pub fn to_ast(&self) -> EdgeAst {
        self.conjs
            .iter()
            .map(|conj| conj.to_ast())
            .reduce(EdgeAst::or)
            .expect("a normal form is never empty")
    }

    /// THE CONJUNCTIONS THAT CAN NEVER BE TRUE, on any pair there can be
    /// (`calls and not refs`, `has and not has`, `calls and not calls`).
    /// The documents refuse such a conjunction, also as one disjunct of a
    /// larger expression (`2-algebra.md` §4, decision 1); the refusal is
    /// the parser's, with the reason [`Conj::never_true_because`] names.
    ///
    /// Decided by trying every pair summary there is, which mirrors the
    /// verdict instead of restating it.  "Never true" is not "always
    /// false": `calls and not calls` is unknown on a pair that states no
    /// role, and is still never true, so it is listed.
    pub fn never_true(&self) -> Vec<Conj> {
        self.conjs
            .iter()
            .copied()
            .filter(|conj| PairSummary::all().all(|pair| conj.verdict(pair) != Kleene::True))
            .collect()
    }

    /// THE ROWS ITS PAIRS ARE MADE OF: what a read must see to decide the
    /// expression on a pair.  Every word's rows, a role word by every
    /// ordinary reference (whether a role is stated, unstated or absent is
    /// read from all of them); every row there is, where a conjunction has
    /// no positive word (it is true of a pair by any line it has).
    pub fn reads(&self) -> Edge {
        let mut edge: Option<Edge> = None;
        let mut add = |e: Edge| edge = Some(edge.map_or(e, |so_far| so_far | e));
        for conj in &self.conjs {
            if conj.pos.is_empty() {
                add(Edge::ALL);
            }
            for atom in conj.pos.union(conj.neg).iter() {
                add(if atom.is_role() {
                    Edge::references(RefTest::ORDINARY)
                } else {
                    atom.edge()
                });
            }
        }
        edge.expect("a normal form is never empty")
    }

    /// The normal form of today's row test.  `None` for a test no word
    /// asks for: the ordinary references that state no role
    /// ([`RefTest::UNSTATED`]), which a read uses to say what a role word
    /// passed over, and which no expression's TRUE describes (on such a
    /// row every role is unknown).
    pub fn from_row(edge: Edge) -> Option<EdgeNf> {
        let mut atoms: Vec<EdgeAtom> = Vec::new();
        if edge.has() {
            atoms.push(EdgeAtom::Has);
        }
        if let Some(test) = edge.refs() {
            if test.unstated() {
                return None;
            }
            if test.any_ordinary() {
                atoms.push(EdgeAtom::Refs);
            }
            for atom in [EdgeAtom::Calls, EdgeAtom::Writes, EdgeAtom::Takes] {
                if test.roles().contains(atom.role().expect("a role atom")) {
                    atoms.push(atom);
                }
            }
            for relation in test.relations().iter() {
                atoms.push(match relation {
                    Relation::Declares => EdgeAtom::Declares,
                    Relation::Holds => EdgeAtom::Holds,
                });
            }
        }
        atoms
            .into_iter()
            .map(EdgeAst::atom)
            .reduce(EdgeAst::or)
            .map(|e| EdgeNf::of(&e))
    }

    /// The row test this expression is, when it is one (class 0): every
    /// conjunction one positive word (a role with the `refs` it implies).
    pub fn as_row(&self) -> Option<Edge> {
        self.conjs
            .iter()
            .map(|conj| {
                if !conj.neg.is_empty() {
                    return None;
                }
                let word = match conj.pos.len() {
                    1 => conj.pos.iter().next(),
                    2 if conj.pos.contains(EdgeAtom::Refs) && conj.pos.has_role() => {
                        conj.pos.iter().find(|atom| atom.is_role())
                    }
                    _ => None,
                }?;
                Some(word.edge())
            })
            .reduce(|a, b| Some(a? | b?))
            .flatten()
    }

    /// What must be read to decide the expression.
    ///
    /// The documents define class 1 as "references only, with `and` or
    /// `not`" and class 2 as "`has` with a reference word in one
    /// conjunction".  Two cases they did not name are read so, and the
    /// chair's readings of stage 29 (point 1) settle that the reading is a
    /// matter of cost, not of meaning: (a) a conjunction with no positive
    /// word (`not calls`, decision 8: "containment included") is true of
    /// pairs that have no reference at all, so it needs both tables: class
    /// 2; (b) a disjunction of row and group conjunctions (`has or (refs and
    /// not calls)`) is class 1, its row conjunctions read beside the group.
    pub fn class(&self) -> EdgeClass {
        if let Some(edge) = self.as_row() {
            return EdgeClass::Row(edge);
        }
        let references = AtomSet(!EdgeAtom::Has.bit() & 0x7f);
        let two_tables = self.conjs.iter().any(|conj| {
            let words = conj.pos.union(conj.neg);
            conj.pos.is_empty() || (words.contains(EdgeAtom::Has) && words.0 & references.0 != 0)
        });
        if two_tables {
            EdgeClass::TwoTable
        } else {
            EdgeClass::Group
        }
    }
}

impl std::fmt::Display for EdgeNf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let conjs: Vec<String> = self
            .conjs
            .iter()
            .map(|conj| {
                if self.conjs.len() > 1 && conj.pos.len() + conj.neg.len() > 1 {
                    format!("({conj})")
                } else {
                    conj.to_string()
                }
            })
            .collect();
        f.write_str(&conjs.join(" or "))
    }
}

/// The disjunction of conjunctions of `e` when `positive`, of `not e`
/// otherwise: De Morgan and double negation (equivalences of Kleene's
/// logic), then `and` distributed over `or` (Kleene's logic is a
/// distributive lattice).
fn dnf(e: &EdgeAst, positive: bool) -> Vec<Conj> {
    match (e, positive) {
        (EdgeAst::Atom(atom), _) => vec![Conj::literal(*atom, positive)],
        (EdgeAst::Not(inner), _) => dnf(inner, !positive),
        (EdgeAst::Or(a, b), true) | (EdgeAst::And(a, b), false) => {
            let mut all = dnf(a, positive);
            all.extend(dnf(b, positive));
            all
        }
        (EdgeAst::And(a, b), true) | (EdgeAst::Or(a, b), false) => {
            let left = dnf(a, positive);
            let right = dnf(b, positive);
            left.iter()
                .flat_map(|l| right.iter().map(move |r| l.and(*r)))
                .collect()
        }
    }
}

/// The expressions the tests decide, generated.
#[cfg(test)]
pub(crate) mod generated {
    use super::{EdgeAst, EdgeAtom};

    /// Every atom; every negation and every binary `and` / `or` of atoms
    /// (ordered pairs, a word with itself included).  7 + 7 + 2 × 49 = 112.
    pub(crate) fn shallow() -> Vec<EdgeAst> {
        let atoms: Vec<EdgeAst> = EdgeAtom::ALL.into_iter().map(EdgeAst::atom).collect();
        let mut all = atoms.clone();
        for a in &atoms {
            all.push(EdgeAst::not(a.clone()));
        }
        for a in &atoms {
            for b in &atoms {
                all.push(EdgeAst::and(a.clone(), b.clone()));
                all.push(EdgeAst::or(a.clone(), b.clone()));
            }
        }
        all
    }

    /// Depth two, whole: every negation of a shallow expression and every
    /// `and` / `or` of two of them.  112 + 2 × 112² = 25,200.
    pub(crate) fn depth_two() -> Vec<EdgeAst> {
        let shallow = shallow();
        let mut all = Vec::new();
        for a in &shallow {
            all.push(EdgeAst::not(a.clone()));
        }
        for a in &shallow {
            for b in &shallow {
                all.push(EdgeAst::and(a.clone(), b.clone()));
                all.push(EdgeAst::or(a.clone(), b.clone()));
            }
        }
        all
    }

    /// A deterministic pseudo-random generator (xorshift), so a failure
    /// names an expression that is generated again on the next run.
    pub(crate) struct Xorshift(u64);

    impl Xorshift {
        pub(crate) fn new(seed: u64) -> Xorshift {
            Xorshift(seed.max(1))
        }

        pub(crate) fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    /// `count` expressions of depth up to `depth`, nested `not`s included.
    pub(crate) fn deep(count: usize, depth: u32, seed: u64) -> Vec<EdgeAst> {
        fn one(rng: &mut Xorshift, depth: u32) -> EdgeAst {
            if depth == 0 || rng.below(5) == 0 {
                return EdgeAst::atom(EdgeAtom::ALL[rng.below(7) as usize]);
            }
            match rng.below(3) {
                0 => EdgeAst::not(one(rng, depth - 1)),
                1 => EdgeAst::and(one(rng, depth - 1), one(rng, depth - 1)),
                _ => EdgeAst::or(one(rng, depth - 1), one(rng, depth - 1)),
            }
        }
        let mut rng = Xorshift::new(seed);
        (0..count).map(|_| one(&mut rng, depth)).collect()
    }
}

#[cfg(test)]
mod tests;
