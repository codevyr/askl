use crate::name_pattern::NamePattern;
use crate::parser::{Identifier, NamedArgument, PositionalArgument, Rule, Value};
use crate::parser_context::{SYMBOL_TYPE_DIRECTORY, SYMBOL_TYPE_FILE};
use crate::span::Span;
use crate::statement::Selects;
use index::db_diesel::{CompositeFilter, CompoundNameMixin, LeafNameMixin};
use pest::error::Error;
use pest::error::ErrorVariant::CustomError;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::vec;

use super::context::ContextVerb;
use super::labels::{LabelVerb, UserVerb};
use super::words::{self, Means, WordKind};
use super::{Args, Verb};

mod ephemeral;
mod filters;
mod loc;
mod modifiers;
mod search;
mod selectors;

pub use self::selectors::{GenericSelector, NameSelector, UnitVerb};

pub(super) use self::ephemeral::LayerVerb;
pub(super) use self::ephemeral::{EphemeralInstanceVerb, EphemeralRefVerb, EphemeralSymbolVerb};
pub(crate) use self::ephemeral::{EphemeralOps, LabelResolutions, LiteralFailed};
pub(super) use self::filters::{PackageFilter, ProjectFilter};
pub(super) use self::loc::LocSelector;
pub(super) use self::modifiers::{
    ForcedWord, LimitsVerb, NestedModifier, QuietWord, RelationshipVerb, SelectsWord, SymbolWord,
    UnnestModifier,
};
pub(super) use self::search::SearchSelector;
pub(super) use self::selectors::TypeSelector;

pub(crate) fn build_generic_verb(
    ctx: Rc<crate::parser_context::ParserContext>,
    pair: pest::iterators::Pair<Rule>,
) -> Result<Arc<dyn Verb>, Error<Rule>> {
    let verb_span = Span::from_pest(pair.as_span(), ctx.source());
    let mut pair = pair.into_inner();
    let ident = pair.next().unwrap();
    let mut positional: Vec<Value> = vec![];
    let mut named: HashMap<String, Value> = HashMap::new();
    pair.map(|pair| match pair.as_rule() {
        Rule::positional_argument => {
            let arg = PositionalArgument::build(pair)?;
            positional.push(arg.value);
            Ok(())
        }
        Rule::named_argument => {
            let arg = NamedArgument::build(pair)?;
            named.insert(arg.name.0, arg.value);
            Ok(())
        }
        rule => Err(Error::new_from_span(
            pest::error::ErrorVariant::ParsingError {
                positives: vec![Rule::positional_argument, Rule::named_argument],
                negatives: vec![rule],
            },
            pair.as_span(),
        )),
    })
    .collect::<Result<Vec<_>, _>>()?;

    let span = ident.as_span();
    let ident_name = Identifier::build(ident)?.0;
    let args = Args::new(ident_name.clone(), positional, named);

    // The word is looked up in the one list of the language's words
    // (`verb/words.rs`); what it means is matched, every case of it.
    let Some(word) = words::named(&ident_name) else {
        return Err(Error::new_from_span(
            CustomError {
                message: words::unknown_word(&ident_name),
            },
            span,
        ));
    };

    // A `layer { }` block holds only its literals.
    if ctx.get_eph_ops().is_some() && word.kind() != WordKind::LayerLiteral {
        return Err(Error::new_from_span(
            CustomError {
                message: words::not_in_a_layer(&ident_name),
            },
            span,
        ));
    }

    let res = match word.means {
        // `all` is the whole index at top level, and in braces what the
        // parent relates to; where it may stand in braces (the left side of
        // `minus` only) is the set expression's question (`verb/source.rs`).
        Means::All => GenericSelector::all(verb_span, &args),
        Means::Quiet => QuietWord::new(verb_span, &args),
        Means::Some => SelectsWord::new(Selects::Some, verb_span, &args),
        Means::No => SelectsWord::new(Selects::No, verb_span, &args),
        Means::Symbol => SymbolWord::new(verb_span, &args),
        Means::Project => ProjectFilter::new(verb_span, &args),
        Means::Package => PackageFilter::new(verb_span, &args),
        Means::Label => LabelVerb::new(verb_span, &args),
        Means::Use => UserVerb::new(verb_span, &args),
        Means::Context => ContextVerb::new(verb_span, &args),
        Means::Relationship(word) => RelationshipVerb::word(verb_span, &args, word),
        Means::Limits => LimitsVerb::new(verb_span, &args),
        Means::Unnest => UnnestModifier::new(verb_span, &args),
        Means::Nested => NestedModifier::new(verb_span, &args),
        Means::Type(symbol_type) => TypeSelector::new(verb_span, &args, symbol_type),
        Means::Loc => LocSelector::new(verb_span, &args),
        Means::Search => SearchSelector::new(verb_span, &args),
        Means::Layer => LayerVerb::new(verb_span, &args),
        Means::EphemeralSymbol | Means::EphemeralInstance | Means::EphemeralRef => ctx
            .get_eph_ops()
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "'{}' can only be used inside a layer {{ }} block",
                    ident_name
                )
            })
            .and_then(|eph_ops| {
                let op = match word.means {
                    Means::EphemeralSymbol => {
                        EphemeralSymbolVerb::new_op(verb_span.clone(), &args)?
                    }
                    Means::EphemeralInstance => {
                        EphemeralInstanceVerb::new_op(verb_span.clone(), &args)?
                    }
                    _ => EphemeralRefVerb::new_op(verb_span.clone(), &args)?,
                };
                eph_ops.lock().unwrap().push(op);
                Ok(UnitVerb::new(verb_span))
            }),
        // An operator where a term stands: no term before it (`(or)`), or
        // another operator (`func or or`).  When it begins a line after
        // another, that is why: the grammar continues an expression across a
        // newline only after a TRAILING operator.
        Means::Or | Means::And | Means::Union | Means::Minus | Means::Intersect => {
            let op = word.text;
            let input = span.get_input();
            let before = &input[..span.start()];
            let starts_a_line = before
                .rfind('\n')
                .is_some_and(|newline| before[newline..].chars().all(char::is_whitespace));
            let message = if starts_a_line {
                format!(
                    "`{op}` starts this line, but an expression continues \
                     across lines only from a trailing operator — move `{op}` to \
                     the end of the previous line"
                )
            } else {
                let after = crate::parser::term_after(input, span.end());
                match (word.means, after) {
                    (Means::Minus, Some(removed)) => {
                        let said = format!(
                            "`minus` removes `{removed}` from what stands on its left, and \
                             nothing stands there"
                        );
                        if ctx.statement_is_top_level() {
                            format!(
                                "{said}: write `all minus {removed}` (everything outside \
                                 `{removed}`)"
                            )
                        } else {
                            format!(
                                "{said}: write `all minus {removed}` (what the parent relates \
                                 to, outside `{removed}`)"
                            )
                        }
                    }
                    (Means::Union | Means::Intersect, Some(_)) => format!(
                        "`{op}` stands between two sources, and no source comes before it \
                         here: `#a {op} #b`"
                    ),
                    (Means::Union | Means::Intersect | Means::Minus, None) => {
                        format!("`{op}` stands between two sources: `#a {op} #b`")
                    }
                    _ => format!(
                        "`{op}` stands between two terms, and no term comes before it here: \
                         `\"a\" {op} \"b\"`"
                    ),
                }
            };
            return Err(Error::new_from_span(CustomError { message }, span));
        }
        // `instances` with no parentheses after it.
        Means::Instances => Err(anyhow::anyhow!(
            "`instances( )` makes `minus` or `intersect` compare exact instances, and stands on \
             their right side only: write `#a minus instances(#b)`"
        )),
        // `where` where a test stands: `"a" (where)`, `func or where`.
        Means::Where => Err(anyhow::anyhow!(super::where_needs_a_source())),
        // The grammar reads these words by their own rules, before a verb is
        // tried (`askl.pest`: `not_kw`, `forced_verb`, `hide_verb`,
        // `unhide_verb`): written anywhere, they never come here.
        Means::Not | Means::Forced | Means::Hide | Means::Unhide => {
            Err(anyhow::anyhow!("`{}` cannot stand here", word.text))
        }
    };

    // A word the query wrote wrongly (an argument, a place, a word the
    // language does not have) is said in the cause's own words, at the word:
    // the query is what is wrong, not the engine's building of it (unit K2).
    match res {
        Ok(res) => Ok(res),
        Err(err) => Err(Error::new_from_span(
            CustomError {
                message: err.to_string(),
            },
            span,
        )),
    }
}

/// Returns a name filter for the type-agnostic case (bare selectors).
/// Treats '.' as a separator (code symbol convention).
/// Every typed selector that could be written for an exact name: its
/// spelling (`data("x")`) and the predicate that spelling runs.  For the
/// no-match diagnostics, which answer "what WOULD have matched" with a query
/// the reader can type.
pub(crate) fn typed_selectors_for(name: &str) -> Vec<(String, CompositeFilter)> {
    let pattern = NamePattern::Exact(name.to_string());
    TypeSelector::WORDS
        .iter()
        .map(|(id, word)| {
            (
                typed_selector_text(word, name),
                TypeSelector::typed_name_filter(&pattern, *id),
            )
        })
        .collect()
}

/// `word("name")`, with the two characters a quoted string escapes.
pub(crate) fn typed_selector_text(word: &str, name: &str) -> String {
    let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
    format!("{word}(\"{escaped}\")")
}

/// The type word that selects a symbol of this type by name, when a bare
/// name does not: a file or a directory.
pub(crate) fn word_a_bare_name_cannot_replace(symbol_types: &[i32]) -> Option<&'static str> {
    match symbol_types {
        [SYMBOL_TYPE_FILE] => Some(TypeSelector::NAME_FILE),
        [SYMBOL_TYPE_DIRECTORY] => Some(TypeSelector::NAME_DIRECTORY),
        _ => None,
    }
}

pub(crate) fn name_filter(pattern: &NamePattern) -> CompositeFilter {
    match pattern {
        NamePattern::Exact(name) => {
            let is_compound = name.contains('.') || name.contains('/') || name.contains(':');
            if is_compound {
                CompositeFilter::leaf(CompoundNameMixin::new(name))
            } else {
                CompositeFilter::leaf(LeafNameMixin::new(name, true))
            }
        }
        NamePattern::Glob(glob) => glob.filter(true, true),
    }
}
