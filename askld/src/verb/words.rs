//! THE WORDS OF THE LANGUAGE: ONE LIST (unit N9).
//!
//! Every word a query can write stands in [`words`] once, with what it
//! means ([`Means`]) and so its kind ([`WordKind`]).  The verb table
//! (`build_generic_verb`) looks a written word up here and matches on what
//! it means, every case of it: a word the list does not have is unknown
//! there, and a word the list has cannot go without its meaning.  The
//! grammar spells its keywords itself (`askl.pest`, the `*_kw` rules); each
//! is a word of the list that names its rule ([`Means::keyword_rule`]), and
//! `word_list_test.rs` reads the grammar and holds the two together.
//!
//! What is no word: a name (`"x"`, `g"x*"`), which is the user's, never the
//! language's; a value (`true`, `false`, `contains`); a label (`@x`, `#x`);
//! and the kinds `any( … )` cancels, which are the argument of that word.

#[cfg(test)]
use crate::parser::Rule;
use crate::parser_context::{
    SYMBOL_TYPE_DATA, SYMBOL_TYPE_DIRECTORY, SYMBOL_TYPE_FIELD, SYMBOL_TYPE_FILE,
    SYMBOL_TYPE_FUNCTION, SYMBOL_TYPE_MACRO, SYMBOL_TYPE_MODULE, SYMBOL_TYPE_TYPE,
};
use crate::relationship::Word;
use std::sync::LazyLock;

use super::context::ContextVerb;
use super::generic::{
    EphemeralInstanceVerb, EphemeralRefVerb, EphemeralSymbolVerb, GenericSelector, LayerVerb,
    LimitsVerb, LocSelector, NestedModifier, PackageFilter, ProjectFilter, QuietWord,
    SearchSelector, SelectsWord, SymbolWord, TypeSelector, UnnestModifier,
};
use super::labels::{LabelVerb, UserVerb};
use super::Kind;

/// What a word is, in the engine's own terms (`verb/kind.rs`,
/// `verb/source.rs`, `verb/hiding.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WordKind {
    /// A test of one kind: a type word (`func`, …, `any`), `project`,
    /// `package`, a relationship word.
    Test(Kind),
    /// A source: `all`, `search`, `loc`, `layer`, `use`.
    Source,
    /// A hiding word: `hide`, `unhide`.
    Hiding,
    /// A statement word: `label`, `context`, `limits`, `nested`, `unnest`,
    /// `forced`, `quiet`, `some`, `symbol`.
    Statement,
    /// A logical word, over tests: `or`, `and`, `not`.
    Logical,
    /// The set words `union`, `minus`, `intersect`, over sources;
    /// `instances`, which makes the right side of `minus` or `intersect`
    /// compare exact instances; and `where`, which puts the tests of a
    /// source after it.
    SetWord,
    /// A literal of a `layer { }` block: `ephemeral_symbol`, ….
    LayerLiteral,
}

impl WordKind {
    /// The kind's name, as the editor's document (`GET /v1/language`,
    /// [`crate::language`]) serves it: a test by the kind it tests (`type`,
    /// `project`, `package`, `relationship`), every other kind by its own.
    pub(crate) fn name(self) -> &'static str {
        match self {
            WordKind::Test(kind) => kind.word(),
            WordKind::Source => "source",
            WordKind::Hiding => "hiding",
            WordKind::Statement => "statement",
            WordKind::Logical => "logical",
            WordKind::SetWord => "set",
            WordKind::LayerLiteral => "layerLiteral",
        }
    }
}

/// What a word means: one case per word, or per family of words that is
/// built alike (the type words, the relationship words).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Means {
    /// A type word; `any` is the name at every type.
    Type(Option<i32>),
    Project,
    Package,
    Relationship(Word),
    All,
    Search,
    Loc,
    Layer,
    Use,
    Hide,
    Unhide,
    Label,
    Context,
    Limits,
    Nested,
    Unnest,
    Forced,
    Quiet,
    Some,
    No,
    Symbol,
    Or,
    And,
    Not,
    Union,
    Minus,
    Intersect,
    Instances,
    Where,
    EphemeralSymbol,
    EphemeralInstance,
    EphemeralRef,
}

impl Means {
    /// What the word is.
    pub(crate) fn kind(self) -> WordKind {
        match self {
            Means::Type(_) => WordKind::Test(Kind::Type),
            Means::Project => WordKind::Test(Kind::Project),
            Means::Package => WordKind::Test(Kind::Package),
            Means::Relationship(_) => WordKind::Test(Kind::Relationship),
            Means::All | Means::Search | Means::Loc | Means::Layer | Means::Use => WordKind::Source,
            Means::Hide | Means::Unhide => WordKind::Hiding,
            Means::Label
            | Means::Context
            | Means::Limits
            | Means::Nested
            | Means::Unnest
            | Means::Forced
            | Means::Quiet
            | Means::Some
            | Means::No
            | Means::Symbol => WordKind::Statement,
            Means::Or | Means::And | Means::Not => WordKind::Logical,
            Means::Union | Means::Minus | Means::Intersect | Means::Instances | Means::Where => {
                WordKind::SetWord
            }
            Means::EphemeralSymbol | Means::EphemeralInstance | Means::EphemeralRef => {
                WordKind::LayerLiteral
            }
        }
    }

    /// The grammar's rule that spells the word, for a word the grammar
    /// reads itself (`askl.pest`); `None` for a word the verb table reads.
    /// (`any` is both: `any(type)` is the grammar's, `any("x")` the table's.)
    /// Read by the test that holds the grammar to the list.
    #[cfg(test)]
    pub(crate) fn keyword_rule(self) -> Option<Rule> {
        match self {
            Means::Type(None) => Some(Rule::any_kw),
            Means::Forced => Some(Rule::forced_kw),
            Means::Hide => Some(Rule::hide_kw),
            Means::Unhide => Some(Rule::unhide_kw),
            Means::Or => Some(Rule::or_kw),
            Means::And => Some(Rule::and_kw),
            Means::Not => Some(Rule::not_kw),
            Means::Union => Some(Rule::union_kw),
            Means::Minus => Some(Rule::minus_kw),
            Means::Intersect => Some(Rule::intersect_kw),
            Means::Instances => Some(Rule::instances_kw),
            Means::Where => Some(Rule::where_kw),
            _ => None,
        }
    }
}

/// One word of the language.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LanguageWord {
    pub text: &'static str,
    pub means: Means,
}

impl LanguageWord {
    pub(crate) fn kind(&self) -> WordKind {
        self.means.kind()
    }
}

static WORDS: LazyLock<Vec<LanguageWord>> = LazyLock::new(|| {
    let word = |text, means| LanguageWord { text, means };
    let mut words = vec![
        word(
            TypeSelector::NAME_FUNCTION,
            Means::Type(Some(SYMBOL_TYPE_FUNCTION)),
        ),
        word(TypeSelector::NAME_FILE, Means::Type(Some(SYMBOL_TYPE_FILE))),
        word(
            TypeSelector::NAME_MODULE,
            Means::Type(Some(SYMBOL_TYPE_MODULE)),
        ),
        word(
            TypeSelector::NAME_DIRECTORY,
            Means::Type(Some(SYMBOL_TYPE_DIRECTORY)),
        ),
        word(TypeSelector::NAME_TYPE, Means::Type(Some(SYMBOL_TYPE_TYPE))),
        word(TypeSelector::NAME_DATA, Means::Type(Some(SYMBOL_TYPE_DATA))),
        word(
            TypeSelector::NAME_MACRO,
            Means::Type(Some(SYMBOL_TYPE_MACRO)),
        ),
        word(
            TypeSelector::NAME_FIELD,
            Means::Type(Some(SYMBOL_TYPE_FIELD)),
        ),
        word(
            TypeSelector::NAME_METHOD,
            Means::Type(Some(SYMBOL_TYPE_FIELD)),
        ),
        word(TypeSelector::NAME_ANY, Means::Type(None)),
        word(ProjectFilter::NAME, Means::Project),
        word(PackageFilter::NAME, Means::Package),
    ];
    words.extend(
        Word::ALL
            .into_iter()
            .map(|relationship| word(relationship.text(), Means::Relationship(relationship))),
    );
    words.extend([
        word(GenericSelector::NAME_ALL, Means::All),
        word(SearchSelector::NAME, Means::Search),
        word(LocSelector::NAME, Means::Loc),
        word(LayerVerb::NAME, Means::Layer),
        word(UserVerb::NAME, Means::Use),
        word("hide", Means::Hide),
        word("unhide", Means::Unhide),
        word(LabelVerb::NAME, Means::Label),
        word(ContextVerb::NAME, Means::Context),
        word(LimitsVerb::NAME, Means::Limits),
        word(NestedModifier::NAME, Means::Nested),
        word(UnnestModifier::NAME, Means::Unnest),
        word("forced", Means::Forced),
        word(QuietWord::NAME, Means::Quiet),
        word(SelectsWord::NAME_SOME, Means::Some),
        word(SelectsWord::NAME_NO, Means::No),
        word(SymbolWord::NAME, Means::Symbol),
        word("or", Means::Or),
        word("and", Means::And),
        word("not", Means::Not),
        word("union", Means::Union),
        word("minus", Means::Minus),
        word("intersect", Means::Intersect),
        word("instances", Means::Instances),
        word("where", Means::Where),
        word(EphemeralSymbolVerb::NAME, Means::EphemeralSymbol),
        word(EphemeralInstanceVerb::NAME, Means::EphemeralInstance),
        word(EphemeralRefVerb::NAME, Means::EphemeralRef),
    ]);
    words
});

/// Every word of the language, in the order an offer lists them: the tests
/// (type words, `project`, `package`, relationship words), the sources, the
/// hiding words, the statement words, the logical and set words, the
/// literals of a layer.
pub(crate) fn words() -> &'static [LanguageWord] {
    &WORDS
}

/// The word spelled `text`.
pub(crate) fn named(text: &str) -> Option<LanguageWord> {
    words().iter().find(|word| word.text == text).copied()
}

/// The refusal of a word the language does not have, with the words of the
/// list close to it.
pub(crate) fn unknown_word(text: &str) -> String {
    let message = format!("`{text}` is not a word of the language");
    match did_you_mean(&nearest(text, words().iter().map(|word| word.text))) {
        Some(offer) => format!("{message}; {offer}"),
        None => message,
    }
}

/// The literals of a `layer { }` block, as a message lists them: "`a`, `b`
/// or `c`".
fn layer_literals() -> String {
    let quoted: Vec<String> = words()
        .iter()
        .filter(|word| word.kind() == WordKind::LayerLiteral)
        .map(|word| format!("`{}`", word.text))
        .collect();
    match quoted.as_slice() {
        [first @ .., last] if !first.is_empty() => format!("{} or {last}", first.join(", ")),
        _ => quoted.concat(),
    }
}

/// THE REFUSAL OF A TERM IN A `layer { }` BLOCK that is none of its literals,
/// `written` as the query wrote it: the one sentence, wherever the term is
/// built.
pub(crate) fn not_in_a_layer(written: &str) -> String {
    format!(
        "`{written}` cannot stand in a `layer {{ }}` block, which holds only its literals: {}",
        layer_literals()
    )
}

/// The refusal of a `layer { }` block that holds none of its literals.
pub(crate) fn an_empty_layer() -> String {
    format!(
        "a `layer {{ }}` block holds at least one of its literals: {}",
        layer_literals()
    )
}

/// A WRITTEN WORD IS CLOSE TO A WORD WHEN AT MOST TWO STEPS TURN ONE INTO THE
/// OTHER, AND FEWER THAN HALF AS MANY AS THE WRITTEN WORD HAS LETTERS; a step
/// adds, drops or changes one letter or swaps two neighbours.  The nearest
/// words are offered, at most three, in the order of `among`.
pub(crate) fn nearest<'a>(written: &str, among: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let written: Vec<char> = written.chars().collect();
    let mut nearest: Vec<&str> = Vec::new();
    let mut best = usize::MAX;
    for word in among {
        let n = steps(&written, &word.chars().collect::<Vec<_>>());
        if n == 0 || n > 2 || 2 * n >= written.len() || n > best {
            continue;
        }
        if n < best {
            best = n;
            nearest.clear();
        }
        if nearest.len() < 3 && !nearest.contains(&word) {
            nearest.push(word);
        }
    }
    nearest
}

/// "did you mean `a`?", "… `a` or `b`?", "… `a`, `b` or `c`?"; nothing for
/// no words.
pub(crate) fn did_you_mean(words: &[&str]) -> Option<String> {
    let quoted: Vec<String> = words.iter().map(|word| format!("`{word}`")).collect();
    match quoted.as_slice() {
        [] => None,
        [one] => Some(format!("did you mean {one}?")),
        [first @ .., last] => Some(format!("did you mean {} or {last}?", first.join(", "))),
    }
}

/// The steps between `a` and `b` (the optimal string alignment distance:
/// adding, dropping or changing a letter, swapping two neighbours).
fn steps(a: &[char], b: &[char]) -> usize {
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=b.len() {
        d[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let change = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + change);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_count_a_swap_once() {
        let s = |a: &str, b: &str| {
            steps(
                &a.chars().collect::<Vec<_>>(),
                &b.chars().collect::<Vec<_>>(),
            )
        };
        assert_eq!(s("fucn", "func"), 1);
        assert_eq!(s("fiel", "field"), 1);
        assert_eq!(s("dta", "data"), 1);
        assert_eq!(s("func", "func"), 0);
        assert_eq!(s("", "abc"), 3);
    }

    #[test]
    fn every_word_is_written_once() {
        let mut seen = std::collections::HashSet::new();
        for word in words() {
            assert!(seen.insert(word.text), "`{}` twice", word.text);
        }
    }
}
