//! Structured, non-fatal diagnostics produced during query execution.
//!
//! Runtime warnings (a selector matched nothing, a result was truncated, …) used
//! to be carried as `pest::error::Error<Rule>` and rendered via their terminal
//! `-->  | ^---` caret art. That art is right for a *parse error* but noise for an
//! agent reading markdown, and a pest error can't carry the structured extras a
//! good "did you mean?" needs. A [`Diagnostic`] keeps the location (via [`Span`],
//! which is self-describing — it owns its source) plus the real typed token and
//! any name suggestions, so every consumer (JSON, markdown) can present it well.
//!
//! Parse/build errors stay `pest::error::Error` — they are fatal and the caret is
//! the right presentation there.

use crate::span::Span;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticKind {
    /// A selector matched no symbols. Carries the typed token when it was a plain
    /// name (`"vfs_rea"`), which the statement layer uses to look up suggestions.
    NoMatch,
    /// Any other advisory note (constrained no-match, validation).
    Note,
    /// A result was truncated (verb limit, server result budget).  Never
    /// collapsed by the overlap-dedup in `gather_warnings`: truncation is
    /// acceptable, hidden truncation is not.
    Truncation,
    /// A default optional statement passed over folded symbols.  Like
    /// `Truncation` it is never collapsed: it is the only thing saying the
    /// answer is not all there is.  Unlike `Truncation` the answer is complete
    /// for what was asked -- nothing was cut.
    LeftOut,
    /// A relationship word listed nothing where a bare scope would have
    /// listed something: the word passed over rows drawn with another mark,
    /// or was asked of something that cannot be its source.  Never collapsed,
    /// for the reason `LeftOut` is not: it is the only thing saying that the
    /// empty answer is the word's doing.
    PassedOver,
    /// A statement had more symbols than the result budget (its symbol cap),
    /// and the answer shows the first of them ([`Diagnostic::budget`]).
    /// Never collapsed, for the reason `LeftOut` is not.  Not a truncation:
    /// every symbol was found, so the answer is complete, and a larger
    /// `limits(symbols=…)` shows the rest.
    Budget,
}

impl DiagnosticKind {
    /// Exempt from the overlap-collapse in `gather_warnings`: each of these
    /// says something about ONE statement's answer that no warning of another
    /// statement can stand for.
    pub fn always_surfaces(&self) -> bool {
        matches!(
            self,
            DiagnosticKind::Truncation
                | DiagnosticKind::LeftOut
                | DiagnosticKind::PassedOver
                | DiagnosticKind::Budget
        )
    }
}

/// What a cut read says of what it kept (unit K2): the typed fact its
/// words say, so that nothing has to recognise a warning by its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// "at least N … there may be more" ([`Diagnostic::at_least`]), "none
    /// found … there may be some" when N is 0: what was kept is a lower
    /// bound.
    AtLeast(usize),
    /// "all N symbols … are here, but not every instance of them was read"
    /// ([`Diagnostic::not_every_instance`]).
    NotEveryInstance(usize),
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    /// Where in the query this diagnostic applies (owns its source text).
    pub span: Span,
    pub kind: DiagnosticKind,
    /// Clean, human/agent-readable message — no caret art.
    pub message: String,
    /// The bare typed name (e.g. `vfs_rea`) for a `NoMatch` on a plain-name
    /// selector; drives the suggestion lookup. `None` for globs / other selectors.
    pub token: Option<String>,
    /// Selectors that would match, filled by the statement-level enrichment
    /// pass for `NoMatch` diagnostics that have a `token`: each is query text
    /// to type in place of the selector that missed — the same name under the
    /// type it exists as (`data("x")`, `file("/a/b.c")`), or, for a typo, the
    /// nearest existing names.  Never the selector that was written.
    pub suggestions: Vec<String>,
    /// Set by enrichment when the typed name *exists somewhere visible* but was
    /// excluded by a filter/scope (so it is not a typo).  With `suggestions`,
    /// those are the spellings that find it; without, nothing but
    /// `project(...)` or the scope can be the reason.  Structured (not baked
    /// into `message`) so JSON consumers can distinguish the cases.
    pub name_exists: bool,
    /// Set on the warning of a cut read: which of the two outcomes it says.
    pub cut: Option<Cut>,
}

impl Diagnostic {
    /// A "selector matched nothing" diagnostic. `token` is the bare name to
    /// suggest against, or `None` when suggestions don't apply (glob / non-name).
    pub fn no_match(span: Span, token: Option<String>) -> Self {
        let message = format!("`{}` matched no symbols", span.as_str().trim());
        Diagnostic {
            span,
            kind: DiagnosticKind::NoMatch,
            message,
            token,
            suggestions: Vec::new(),
            name_exists: false,
            cut: None,
        }
    }

    /// A generic advisory note (constrained no-match, validation).
    pub fn note(span: Span, message: impl Into<String>) -> Self {
        Diagnostic {
            span,
            kind: DiagnosticKind::Note,
            message: message.into(),
            token: None,
            suggestions: Vec::new(),
            name_exists: false,
            cut: None,
        }
    }

    /// A truncation notice (verb limit hit, server result budget hit).
    /// Exempt from warning overlap-dedup — it must always surface.
    pub fn truncation(span: Span, message: impl Into<String>) -> Self {
        Diagnostic {
            span,
            kind: DiagnosticKind::Truncation,
            message: message.into(),
            token: None,
            suggestions: Vec::new(),
            name_exists: false,
            cut: None,
        }
    }

    /// A LOWER BOUND, the one text for it (unit K2): a read that kept
    /// `symbols` symbols of the statement or term at `span` stopped at its
    /// limit, so each is a true match and there may be more.  Said by a
    /// statement read alone, a label use, a compiled core's statement, a
    /// derive and an optional statement alike.  A read that kept nothing says
    /// that nothing was found and that there may be some: "at least 0"
    /// would count what was not found (the owner's wording, 2026-12-04).
    ///
    /// `place` and `name` are the statement's ([`crate::command::Command::place`],
    /// [`crate::command::Command::name`]).
    pub fn at_least(place: Span, name: &str, symbols: usize) -> Self {
        Self::lower_bound(place, name, symbols, ("symbol", "symbols"), Self::NARROW)
    }

    /// The words that say how to narrow a statement's read: of its names,
    /// tests and hops.  A source narrowed by words of its own says them
    /// ([`crate::verb::Verb::narrowed_by`]).
    pub(crate) const NARROW: &'static str =
        "a name or glob, a type word, `hide(...)`, `project(...)`, or fewer hops";

    /// [`Self::at_least`] of any read: `count` of what the read kept (`noun`,
    /// singular and plural) in `text`, the read cut at its limit, and how to
    /// narrow it.
    pub(crate) fn lower_bound(
        span: Span,
        text: &str,
        count: usize,
        noun: (&str, &str),
        narrow: &str,
    ) -> Self {
        let found = if count == 0 {
            format!("none found in `{text}` within the read's limit; there may be some")
        } else {
            format!(
                "{} in `{text}`: the read that found them stopped at its limit, so each is a \
                 true match and there may be more",
                counted(count, true, noun.0, noun.1)
            )
        };
        let mut said = Self::truncation(span, format!("{found}. Narrow it with {narrow}"));
        said.cut = Some(Cut::AtLeast(count));
        said
    }

    /// What a statement read on its own says of its cut selection (unit
    /// U2b): every symbol there but not every instance of them read
    /// ([`Self::not_every_instance`]), or symbols missing
    /// ([`Self::at_least`]).  `place` and `name` are the statement's, as for
    /// [`Self::at_least`]; `narrow`, how to narrow its read
    /// ([`crate::verb::Verb::narrowed_by`]).
    pub fn cut_read(
        place: Span,
        name: &str,
        selection: &index::db_diesel::Selection,
        narrow: &str,
    ) -> Self {
        let symbols = selection
            .nodes
            .iter()
            .map(|n| n.symbol_id())
            .collect::<std::collections::HashSet<_>>()
            .len();
        if selection.not_every_instance_read() {
            Self::not_every_instance_of(place, name, symbols, narrow)
        } else {
            Self::lower_bound(place, name, symbols, ("symbol", "symbols"), narrow)
        }
    }

    /// NOT EVERY INSTANCE READ (unit U2b): a read kept to the read cap found
    /// every symbol of the statement at `span` (`symbols` of them) and ran
    /// past its limit of rows, so some symbols come with only some of their
    /// instances, and what is read from those instances may be missing
    /// lines.
    /// `place` and `name` are the statement's, as for [`Self::at_least`].
    pub fn not_every_instance(place: Span, name: &str, symbols: usize) -> Self {
        Self::not_every_instance_of(place, name, symbols, Self::NARROW)
    }

    fn not_every_instance_of(span: Span, text: &str, symbols: usize, narrow: &str) -> Self {
        let found = if symbols == 1 {
            format!(
                "the 1 symbol in `{text}` is here, but not every instance of it was read: the \
                 read stopped at its limit of rows, so a line from an instance it left out may \
                 be missing"
            )
        } else {
            format!(
                "all {symbols} symbols in `{text}` are here, but not every instance of them \
                 was read: the read stopped at its limit of rows, so a line from an instance it \
                 left out may be missing"
            )
        };
        let mut said = Self::truncation(span, format!("{found}. Narrow it with {narrow}"));
        said.cut = Some(Cut::NotEveryInstance(symbols));
        said
    }

    /// "An optional statement that passes over a folded symbol
    /// says so." `names` are the symbols the statement would also
    /// have listed were they not folded; `at_least` when the read that found
    /// them was itself cut.
    /// `place` and `name` are the statement's, as for [`Self::at_least`].
    pub fn left_out(place: Span, name: &str, names: &[String], at_least: bool) -> Self {
        const SHOWN: usize = 3;
        let mut listed = names
            .iter()
            .take(SHOWN)
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ");
        if names.len() > SHOWN {
            if at_least {
                listed.push_str(" and more");
            } else {
                listed.push_str(&format!(" and {} more", names.len() - SHOWN));
            }
        }
        let one = names.len() == 1 && !at_least;
        let message = format!(
            "`{}` leaves out {}: {}. Add `unnest` to list {}, or name {}",
            name,
            counted(
                names.len(),
                at_least,
                "folded (macro-generated) symbol",
                "folded (macro-generated) symbols"
            ),
            listed,
            if one { "it" } else { "them" },
            if one { "it" } else { "one" },
        );
        Diagnostic {
            span: place,
            kind: DiagnosticKind::LeftOut,
            message,
            token: None,
            suggestions: Vec::new(),
            name_exists: false,
            cut: None,
        }
    }

    /// THE RESULT BUDGET, the one text for it: the statement at `place` has
    /// `total` symbols, more than its symbol cap, and the answer shows
    /// `shown` of them.  `at_least` when a limit cut the reading of the
    /// answer's symbols, so `total` is how far the reading got.  `place`
    /// and `name` are the statement's, as for [`Self::at_least`]: an answer
    /// with two cut statements says two sentences, and each names its own.
    ///
    /// `ways` are the ways to narrow the statement the sentence offers, those
    /// that can still narrow it ([`Narrowing`]); with none it says only how
    /// many are shown.
    pub fn budget(
        place: Span,
        name: &str,
        shown: usize,
        total: usize,
        at_least: bool,
        ways: &[Narrowing],
    ) -> Self {
        let offered: Vec<&str> = ways.iter().map(|way| way.text()).collect();
        let narrow = match offered.as_slice() {
            [] => String::new(),
            [one] => format!(" — narrow with {one}"),
            [first, second] => format!(" — narrow with {first} or {second}"),
            [init @ .., last] => format!(" — narrow with {}, or {last}", init.join(", ")),
        };
        Diagnostic {
            span: place,
            kind: DiagnosticKind::Budget,
            message: format!(
                "{shown} of {} in `{name}` are shown{narrow}",
                counted(total, at_least, "symbol", "symbols")
            ),
            token: None,
            suggestions: Vec::new(),
            name_exists: false,
            cut: None,
        }
    }

    /// "A filter that passed over what it would otherwise have answered says
    /// so."  `message` is the whole sentence; see
    /// `crate::statement::passed_over`, which is the one place that writes
    /// them.
    pub fn passed_over(span: Span, message: impl Into<String>) -> Self {
        Diagnostic {
            span,
            kind: DiagnosticKind::PassedOver,
            message: message.into(),
            token: None,
            suggestions: Vec::new(),
            name_exists: false,
            cut: None,
        }
    }

    /// A text on one line, cut to a length that still tells it from its
    /// neighbours: what a message quotes of the query (a statement's words,
    /// [`crate::command::Command::name`]; a term).
    pub(crate) fn quote(text: &str) -> String {
        const MAX: usize = 48;
        let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if one_line.chars().count() <= MAX {
            one_line
        } else {
            let head: String = one_line.chars().take(MAX).collect();
            format!("{} …", head.trim_end())
        }
    }

    /// Byte offset where the diagnostic's span starts — used to order/dedup.
    pub fn start(&self) -> usize {
        self.span.start()
    }

    /// Byte offset where the diagnostic's span ends.
    pub fn end(&self) -> usize {
        self.span.end()
    }
}

/// A WAY TO NARROW A STATEMENT the result budget cut, as its sentence offers
/// it ([`Diagnostic::budget`]), in the order offered.
///
/// ONE LAW decides which are offered: a way is offered where it can still
/// narrow the statement.  A kind of word narrows a statement that holds no
/// setting of it yet, by its own words or a `context` line's (one
/// expression per kind: a statement that says `type` is not told to write a
/// type word); fewer hops narrow a statement a hop reaches, one written in
/// braces.  [`crate::statement::Statement::ways_to_narrow`] applies it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Narrowing {
    /// A type word (`func`).
    TypeWord,
    /// `hide(...)`.
    Hide,
    /// `project(...)`.
    Project,
    /// Fewer hops from the statement above.
    FewerHops,
}

impl Narrowing {
    /// Every way, in the order the sentence offers them.
    pub const ALL: [Narrowing; 4] = [
        Narrowing::TypeWord,
        Narrowing::Hide,
        Narrowing::Project,
        Narrowing::FewerHops,
    ];

    /// The way as the sentence says it.
    pub fn text(self) -> &'static str {
        match self {
            Narrowing::TypeWord => "a type word (`func`)",
            Narrowing::Hide => "`hide(...)`",
            Narrowing::Project => "`project(...)`",
            Narrowing::FewerHops => "fewer hops",
        }
    }
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

/// A count and its noun, the noun agreeing with the number: "1 slot", "3
/// slots", "at least 1 symbol" (`at_least`: the count is a lower bound).
/// Every counted sentence the engine prints goes through here.
pub fn counted(count: usize, at_least: bool, one: &str, many: &str) -> String {
    format!(
        "{}{count} {}",
        if at_least { "at least " } else { "" },
        noun(count, one, many)
    )
}

/// The noun of a count, agreeing with it: `one` for 1, `many` otherwise.
pub fn noun<'a>(count: usize, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 {
        one
    } else {
        many
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_match_builds_message_from_span_text() {
        let span = Span::synthetic("\"vfs_rea\"");
        let d = Diagnostic::no_match(span, Some("vfs_rea".to_string()));
        assert_eq!(d.kind, DiagnosticKind::NoMatch);
        assert_eq!(d.message, "`\"vfs_rea\"` matched no symbols");
        assert_eq!(d.token.as_deref(), Some("vfs_rea"));
        assert!(d.suggestions.is_empty());
    }

    /// THE RESULT BUDGET'S SENTENCE, the one text for it: how many of a
    /// statement's symbols the answer shows, of how many it has ("at least"
    /// when a limit cut the reading), and how to narrow the statement.  Not a
    /// cut read: the answer is complete, and the warning is not a
    /// truncation.
    #[test]
    fn the_budget_says_how_many_of_a_statements_symbols_are_shown() {
        let all = Narrowing::ALL;
        let d = Diagnostic::budget(Span::synthetic("g\"t_*\""), "g\"t_*\"", 1, 42, false, &all);
        assert_eq!(d.kind, DiagnosticKind::Budget);
        assert_eq!(d.span.as_str(), "g\"t_*\"");
        assert_eq!(
            d.message,
            "1 of 42 symbols in `g\"t_*\"` are shown — narrow with a type word \
             (`func`), `hide(...)`, `project(...)`, or fewer hops"
        );
        assert!(d.kind.always_surfaces());
        assert_eq!(d.cut, None);

        // It offers the ways it is given: two joined by `or`, one alone,
        // none at all.
        let says = |ways: &[Narrowing]| {
            Diagnostic::budget(Span::synthetic("x"), "x", 1, 2, false, ways).message
        };
        assert_eq!(
            says(&[Narrowing::Hide, Narrowing::Project]),
            "1 of 2 symbols in `x` are shown — narrow with `hide(...)` or `project(...)`"
        );
        assert_eq!(
            says(&[Narrowing::FewerHops]),
            "1 of 2 symbols in `x` are shown — narrow with fewer hops"
        );
        assert_eq!(says(&[]), "1 of 2 symbols in `x` are shown");

        let d = Diagnostic::budget(Span::synthetic("x"), "{ }", 100, 140, true, &all);
        assert!(
            d.message
                .starts_with("100 of at least 140 symbols in `{ }` are shown — "),
            "{}",
            d.message
        );
    }

    #[test]
    fn note_keeps_message() {
        let span = Span::synthetic("whatever");
        let d = Diagnostic::note(span, "custom note");
        assert_eq!(d.kind, DiagnosticKind::Note);
        assert_eq!(d.message, "custom note");
        assert!(d.token.is_none());
    }
}
