//! The relationship a scope asks for, with the words that asked for it.
//!
//! **A relationship word selects the edges drawn with its mark; words join
//! with `or`, and, decided on the pair, with `and` and `not`.**
//!
//! There are four relationships, one per mark an answer draws, and they are
//! disjoint: `has` (`▸`, containment), `refs` (`→`, an ordinary reference: a
//! token of the parent names the child), `declares` (`↦`, the parent's
//! invocation declared the child) and `holds` (`⇢`, the parent is a slot and
//! the child is stored in it, or an interface method and an implementer).
//! A bare `{ }` asks for all four.
//!
//! Three more words narrow `refs` to the references that STATE what they do
//! to the child: `calls` (the token is the callee of a call), `writes` (the
//! child is assigned or initialised) and `takes` (its value or address is
//! taken, not called).  `reads` is `takes` under the name an answer prints
//! for data and fields: one bit, either word, any target.  AN UNSTATED ROLE
//! IS UNKNOWN, NEVER "NO" -- and never "yes" either, so no role word matches a
//! reference that states nothing; what a word passed over for that reason
//! the answer says (`crate::statement::passed_over`).
//!
//! A WORD SAYS HOW ITS STATEMENT IS REACHED FROM ITS PARENT, wherever it
//! stands among the statement's terms: `"vfs_read" { calls func }` is what
//! `vfs_read` calls, `{ calls "kfree" }` who calls `kfree`.  Each child has
//! its own word; one with none is reached by any of the four.  A top-level
//! statement has no parent, and a word on it is refused.
//! A `context` line in braces holds a word for every statement of the block
//! that writes none, at any depth
//! (`crate::parser_context::ParserContext::write_relationship`).
//!
//! `calls` is literal.  A call through a slot is a call of the slot; the
//! functions stored in it are one more hop, written
//! `{ calls field { holds func } }`.
//!
//! WORDS JOINED WITH `or` MATCH A PAIR IF ANY OF ITS ROWS DOES.  What the
//! engine reads is the union of what the words ask for, one [`EdgeExpr`];
//! this type keeps the words beside it, in the order they were written,
//! because an answer that says what an expression passed over has to say it
//! in the query's own words (`reads` and `takes` are one bit and two
//! spellings).  WORDS JOINED WITH `and` / `not` ARE TRUE OF THE PAIR (one
//! instance of the parent and one target symbol, over all the lines between
//! them; `DECISIONS.md` "The pair test"): the expression keeps what was
//! written ([`Relationship::expression`]), and is a row test only where it
//! is one.

use index::edge::{Edge, EdgeAst, EdgeAtom, EdgeExpr, RefTest};
use index::roles::{Relation, Roles};

/// What one relationship word asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asks {
    Has,
    Refs,
    Relation(Relation),
    Role(Roles),
}

/// One relationship word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Word {
    text: &'static str,
    /// The form after "they": "whether they `call` it".
    they: &'static str,
    asks: Asks,
}

impl Word {
    /// Every relationship word: the four relationships in the order their
    /// marks are drawn, then the roles.
    pub const ALL: [Word; 8] = [
        Word::new("has", "have", Asks::Has),
        Word::new("refs", "refer to", Asks::Refs),
        Word::new("declares", "declare", Asks::Relation(Relation::Declares)),
        Word::new("holds", "hold", Asks::Relation(Relation::Holds)),
        Word::new("calls", "call", Asks::Role(Roles::CALL)),
        Word::new("writes", "write", Asks::Role(Roles::WRITE)),
        Word::new("takes", "take", Asks::Role(Roles::TAKE)),
        Word::new("reads", "read", Asks::Role(Roles::TAKE)),
    ];

    const fn new(text: &'static str, they: &'static str, asks: Asks) -> Word {
        Word { text, they, asks }
    }

    /// The word spelled `text`, if it is a relationship word.
    pub fn named(text: &str) -> Option<Word> {
        Word::ALL.into_iter().find(|word| word.text == text)
    }

    /// The word as it is written.
    pub fn text(self) -> &'static str {
        self.text
    }

    /// The form after "they" (`call` for `calls`).
    pub fn they(self) -> &'static str {
        self.they
    }

    /// The role a role word asks for.
    pub fn role(self) -> Option<Roles> {
        match self.asks {
            Asks::Role(role) => Some(role),
            _ => None,
        }
    }

    /// The relation a relation word asks for.
    pub fn relation(self) -> Option<Relation> {
        match self.asks {
            Asks::Relation(relation) => Some(relation),
            _ => None,
        }
    }

    /// One of the four relationships (a mark of its own), not a role.
    pub fn is_relationship(self) -> bool {
        !matches!(self.asks, Asks::Role(_))
    }

    /// The word is `has`.
    pub fn is_has(self) -> bool {
        self.asks == Asks::Has
    }

    /// The word as an atom of an edge expression (`reads` is `takes`).
    pub fn atom(self) -> EdgeAtom {
        match self.asks {
            Asks::Has => EdgeAtom::Has,
            Asks::Refs => EdgeAtom::Refs,
            Asks::Relation(Relation::Declares) => EdgeAtom::Declares,
            Asks::Relation(Relation::Holds) => EdgeAtom::Holds,
            Asks::Role(role) if role == Roles::CALL => EdgeAtom::Calls,
            Asks::Role(role) if role == Roles::WRITE => EdgeAtom::Writes,
            Asks::Role(_) => EdgeAtom::Takes,
        }
    }

    /// The edges the word selects.
    pub fn edge(self) -> Edge {
        match self.asks {
            Asks::Has => Edge::HAS,
            Asks::Refs => Edge::references(RefTest::ORDINARY),
            Asks::Relation(relation) => Edge::references(RefTest::relation(relation)),
            Asks::Role(role) => Edge::references(
                RefTest::stating(role).expect("a role word names a role: the table above"),
            ),
        }
    }
}

/// The relationship a scope asks for: the edge expression to read, and the
/// words that asked for it.
///
/// The two cannot disagree: the expression is the union of the words' edges,
/// or, for words joined by `and` / `not`, the expression they write
/// ([`Relationship::expression`]), built here and nowhere else.  A scope
/// that wrote no word has none ([`Relationship::unwritten`]): the bare `{
/// }`, and a top-level statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relationship {
    expr: EdgeExpr,
    words: Vec<Word>,
    /// The expression as written, when it joins words with `and` or `not`
    /// (`refs and not calls`): words joined with `or` are written by their
    /// words ([`Relationship::written`]).
    text: Option<String>,
    /// Written as `any(relationship)`: no word narrowed anything, so it has
    /// no words, and says nothing a word would say (a relation the index
    /// does not record, a role it does not state): it is as quiet as the
    /// bare braces whose edge it reads.
    any: bool,
}

impl Relationship {
    /// The relationship of a scope that wrote no word.
    pub fn unwritten(expr: EdgeExpr) -> Relationship {
        Relationship {
            expr,
            words: Vec::new(),
            text: None,
            any: false,
        }
    }

    /// The relationship one word asks for.
    pub fn of(word: Word) -> Relationship {
        Relationship {
            expr: EdgeExpr::row(word.edge()),
            words: vec![word],
            text: None,
            any: false,
        }
    }

    /// `any(relationship)`: any of the four relationships, the edge a bare
    /// `{ }` reads.  It names no word: what a word passed over, none did.
    pub fn any() -> Relationship {
        Relationship {
            expr: EdgeExpr::row(Edge::ALL),
            words: Vec::new(),
            text: None,
            any: true,
        }
    }

    /// Words joined with `and` / `not` (`written`, without its outer
    /// parentheses): the expression `e` they write ([`EdgeExpr::of`]: a
    /// row test when it is one, `calls and refs` is `calls`; else decided
    /// on the pair), and the words, in the order written, each once.
    pub fn expression(e: &EdgeAst, words: Vec<Word>, written: String) -> Relationship {
        let mut kept: Vec<Word> = Vec::new();
        for word in words {
            if !kept.contains(&word) {
                kept.push(word);
            }
        }
        Relationship {
            expr: EdgeExpr::of(e),
            words: kept,
            text: Some(written),
            any: false,
        }
    }

    /// The relationship as an edge expression as written: its words joined
    /// with `or`; for `any(relationship)` the four relationships.
    pub fn ast(&self) -> EdgeAst {
        if let Some(pair) = self.expr.pair() {
            return pair.ast().clone();
        }
        let atoms: Vec<EdgeAtom> = if self.any || self.words.is_empty() {
            vec![
                EdgeAtom::Has,
                EdgeAtom::Refs,
                EdgeAtom::Declares,
                EdgeAtom::Holds,
            ]
        } else {
            self.words.iter().map(|w| w.atom()).collect()
        };
        atoms
            .into_iter()
            .map(EdgeAst::atom)
            .reduce(EdgeAst::or)
            .expect("one atom at least")
    }

    /// Either: the union of the expressions, and the words of both in the
    /// order they were written, each once.
    pub fn or(mut self, other: Relationship) -> Relationship {
        self.expr = self.expr.or(other.expr);
        self.text = None;
        self.any |= other.any;
        for word in other.words {
            if !self.words.contains(&word) {
                self.words.push(word);
            }
        }
        self
    }

    /// What the engine reads.
    pub fn expr(&self) -> &EdgeExpr {
        &self.expr
    }

    /// The words, in the order written.  Empty for a scope that wrote none.
    pub fn words(&self) -> &[Word] {
        &self.words
    }

    /// `any(relationship)` was written: it absorbs every word beside it.
    pub fn is_any(&self) -> bool {
        self.any
    }

    /// The expression as the query wrote it, without its parentheses:
    /// `calls or holds`.  `None` for a scope that wrote no word.
    pub fn written(&self) -> Option<String> {
        if self.any {
            return Some("any(relationship)".to_string());
        }
        if let Some(text) = &self.text {
            return Some(text.clone());
        }
        (!self.words.is_empty()).then(|| join(self.words.iter().map(|word| word.text)))
    }
}

/// Relationship words joined the one way they join.
pub fn join<'a>(words: impl Iterator<Item = &'a str>) -> String {
    words.collect::<Vec<_>>().join(" or ")
}

/// What a line drawn by the query states: the words of `forced( … )`.
///
/// **A drawn line states what its `forced` says, and nothing when it says
/// nothing** (decision 16).  It is made of the rows the index would store
/// for those words, and every relationship word is then applied to it as to
/// rows read from the index ([`RefTest::admits`](index::edge::RefTest)):
/// one ordinary reference carrying the roles of the role words (`calls`,
/// `writes`, `takes` / `reads`), and one row for each relation word
/// (`declares`, `holds`), which the index never stores on an ordinary
/// reference.  `refs` is the ordinary reference with nothing stated, so
/// `forced(refs)` is `forced`.  The words are joined with `and`: a line is
/// a fact, all of whose words hold.  `has` is not one of them: containment
/// is the numbered tree the answer nests by, not a row a query can add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawnLine {
    /// The words, in the order written, each once.
    words: Vec<Word>,
}

impl DrawnLine {
    /// The line of `forced`, with no words: an ordinary reference that
    /// states nothing.
    pub fn plain() -> DrawnLine {
        DrawnLine { words: Vec::new() }
    }

    /// The line `words` state; the error is a word that cannot be drawn
    /// (`has`).
    pub fn of(words: impl IntoIterator<Item = Word>) -> Result<DrawnLine, Word> {
        let mut line = DrawnLine::plain();
        for word in words {
            if word.is_has() {
                return Err(word);
            }
            if !line.words.contains(&word) {
                line.words.push(word);
            }
        }
        Ok(line)
    }

    /// The words the line states, in the order written.
    pub fn words(&self) -> &[Word] {
        &self.words
    }

    /// The rows of the line, as `(roles, relation)` columns of the
    /// reference table.
    pub fn rows(&self) -> Vec<(i16, i16)> {
        let roles = self
            .words
            .iter()
            .filter_map(|word| word.role())
            .fold(Roles::NONE, |all, role| all | role);
        let relations: Vec<Relation> = self.words.iter().filter_map(|w| w.relation()).collect();
        let refs = self.words.iter().any(|word| word.asks == Asks::Refs);
        let mut rows = Vec::new();
        if relations.is_empty() || roles != Roles::NONE || refs {
            rows.push((roles.bits(), 0));
        }
        rows.extend(relations.into_iter().map(|relation| (0, relation as i16)));
        rows
    }

    /// The words as written in the parentheses, joined with `and`; `None`
    /// when there are none.
    pub fn states(&self) -> Option<String> {
        (!self.words.is_empty()).then(|| {
            self.words
                .iter()
                .map(|word| word.text())
                .collect::<Vec<_>>()
                .join(" and ")
        })
    }

    /// The word as it is written: `forced`, `forced(calls and writes)`.
    pub fn written(&self) -> String {
        match self.states() {
            Some(words) => format!("forced({words})"),
            None => "forced".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relationship_is_the_union_of_its_words() {
        let word = |text: &str| Relationship::of(Word::named(text).unwrap());
        let calls_or_holds = word("calls").or(word("holds"));
        assert_eq!(
            calls_or_holds.expr().row_test(),
            Word::named("calls").unwrap().edge() | Word::named("holds").unwrap().edge()
        );
        assert_eq!(calls_or_holds.written().as_deref(), Some("calls or holds"));

        // The four relationships are every edge there is.
        let all = word("has")
            .or(word("refs"))
            .or(word("declares"))
            .or(word("holds"));
        assert_eq!(all.expr().row_test(), Edge::ALL);
        // A word is kept once, in the place it was first written.
        assert_eq!(
            word("holds")
                .or(word("calls"))
                .or(word("holds"))
                .written()
                .as_deref(),
            Some("holds or calls")
        );
        // `reads` and `takes` are one bit and two words.
        assert_eq!(word("reads").expr(), word("takes").expr());
        assert_eq!(
            word("takes").or(word("reads")).written().as_deref(),
            Some("takes or reads")
        );
        // A scope that wrote nothing has no words.
        assert_eq!(
            Relationship::unwritten(EdgeExpr::row(Edge::ALL)).written(),
            None
        );
        assert_eq!(Word::named("derive"), None);
    }
}
