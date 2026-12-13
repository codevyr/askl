use crate::name_pattern::NamePattern;
use crate::parser::{Identifier, NamedArgument, PositionalArgument, Rule, Value};
use crate::parser_context::{
    SYMBOL_TYPE_DATA, SYMBOL_TYPE_DIRECTORY, SYMBOL_TYPE_FIELD, SYMBOL_TYPE_FILE,
    SYMBOL_TYPE_FUNCTION, SYMBOL_TYPE_MACRO, SYMBOL_TYPE_MODULE, SYMBOL_TYPE_TYPE,
};
use crate::relationship::Word;
use crate::span::Span;
use index::db_diesel::{CompositeFilter, CompoundNameMixin, LeafNameMixin};
use pest::error::Error;
use pest::error::ErrorVariant::CustomError;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::vec;

use super::context::ContextVerb;
use super::labels::{LabelVerb, UserVerb};
use super::{Args, Verb};

mod ephemeral;
mod filters;
mod loc;
mod modifiers;
mod search;
mod selectors;

pub use self::selectors::{GenericSelector, NameSelector, UnitVerb};

pub(super) use self::ephemeral::LayerVerb;
use self::ephemeral::{EphemeralInstanceVerb, EphemeralRefVerb, EphemeralSymbolVerb};
pub(crate) use self::ephemeral::{EphemeralOps, LabelResolutions};
pub(super) use self::filters::{PackageFilter, ProjectFilter};
pub(super) use self::loc::LocSelector;
pub(super) use self::modifiers::{
    ForcedWord, LimitsVerb, NestedModifier, QuietWord, RelationshipVerb, SomeWord, SymbolWord,
    UnnestModifier,
};
pub(super) use self::search::SearchSelector;
pub(super) use self::selectors::TypeSelector;

/// Every verb name [`build_generic_verb`] knows (the relationship words
/// aside: [`Word::ALL`]), for the test that keeps the explanation's tokens
/// apart from the query's words (`crate::explain::vocab`).
#[cfg(test)]
pub(crate) fn verb_names() -> Vec<&'static str> {
    vec![
        GenericSelector::NAME_ALL,
        QuietWord::NAME,
        SomeWord::NAME,
        SymbolWord::NAME,
        ProjectFilter::NAME,
        PackageFilter::NAME,
        LabelVerb::NAME,
        UserVerb::NAME,
        ContextVerb::NAME,
        LimitsVerb::NAME,
        UnnestModifier::NAME,
        NestedModifier::NAME,
        TypeSelector::NAME_ANY,
        TypeSelector::NAME_FUNCTION,
        TypeSelector::NAME_FILE,
        TypeSelector::NAME_MODULE,
        TypeSelector::NAME_DIRECTORY,
        TypeSelector::NAME_TYPE,
        TypeSelector::NAME_DATA,
        TypeSelector::NAME_MACRO,
        TypeSelector::NAME_FIELD,
        TypeSelector::NAME_METHOD,
        LocSelector::NAME,
        SearchSelector::NAME,
        LayerVerb::NAME,
        EphemeralSymbolVerb::NAME,
        EphemeralInstanceVerb::NAME,
        EphemeralRefVerb::NAME,
    ]
}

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

    // Reject non-ephemeral verbs inside layer blocks.
    if ctx.get_eph_ops().is_some() {
        match ident_name.as_str() {
            EphemeralSymbolVerb::NAME | EphemeralInstanceVerb::NAME | EphemeralRefVerb::NAME => {}
            other => {
                return Err(Error::new_from_span(
                    CustomError {
                        message: format!(
                            "only ephemeral verbs are allowed inside layer blocks, found '{}'",
                            other
                        ),
                    },
                    span,
                ));
            }
        }
    }

    let res = match ident_name.as_str() {
        // `all` is the whole index at top level.  In braces it would be what
        // the parent relates to, and is written only as the left side of
        // `minus` (`6-selections.md` §3.5), which this unit does not have.
        // OPEN (L1b): what `{ all where func }` means is not decided; it is
        // refused until it is.
        GenericSelector::NAME_ALL if !ctx.statement_is_top_level() => Err(anyhow::anyhow!(
            "`all` stands at top level: a statement in braces already starts from what its \
             parent relates to, so write its tests alone (`{{ func }}`)"
        )),
        GenericSelector::NAME_ALL => GenericSelector::all(verb_span, &args),
        QuietWord::NAME => QuietWord::new(verb_span, &args),
        SomeWord::NAME => SomeWord::new(verb_span, &args),
        SymbolWord::NAME => SymbolWord::new(verb_span, &args),
        ProjectFilter::NAME => ProjectFilter::new(verb_span, &args),
        PackageFilter::NAME => PackageFilter::new(verb_span, &args),
        LabelVerb::NAME => LabelVerb::new(verb_span, &args),
        UserVerb::NAME => UserVerb::new(verb_span, &args),
        ContextVerb::NAME => ContextVerb::new(verb_span, &args),
        word if Word::named(word).is_some() => {
            let word = Word::named(word).expect("checked by the guard");
            RelationshipVerb::word(verb_span, &args, word)
        }
        LimitsVerb::NAME => LimitsVerb::new(verb_span, &args),
        UnnestModifier::NAME => UnnestModifier::new(verb_span, &args),
        NestedModifier::NAME => NestedModifier::new(verb_span, &args),
        TypeSelector::NAME_ANY => TypeSelector::new(verb_span, &args, None),
        TypeSelector::NAME_FUNCTION => {
            TypeSelector::new(verb_span, &args, Some(SYMBOL_TYPE_FUNCTION))
        }
        TypeSelector::NAME_FILE => TypeSelector::new(verb_span, &args, Some(SYMBOL_TYPE_FILE)),
        TypeSelector::NAME_MODULE => TypeSelector::new(verb_span, &args, Some(SYMBOL_TYPE_MODULE)),
        TypeSelector::NAME_DIRECTORY => {
            TypeSelector::new(verb_span, &args, Some(SYMBOL_TYPE_DIRECTORY))
        }
        TypeSelector::NAME_TYPE => TypeSelector::new(verb_span, &args, Some(SYMBOL_TYPE_TYPE)),
        TypeSelector::NAME_DATA => TypeSelector::new(verb_span, &args, Some(SYMBOL_TYPE_DATA)),
        TypeSelector::NAME_MACRO => TypeSelector::new(verb_span, &args, Some(SYMBOL_TYPE_MACRO)),
        TypeSelector::NAME_FIELD | TypeSelector::NAME_METHOD => {
            TypeSelector::new(verb_span, &args, Some(SYMBOL_TYPE_FIELD))
        }
        LocSelector::NAME => LocSelector::new(verb_span, &args),
        SearchSelector::NAME => SearchSelector::new(verb_span, &args),
        LayerVerb::NAME => LayerVerb::new(verb_span, &args),
        EphemeralSymbolVerb::NAME | EphemeralInstanceVerb::NAME | EphemeralRefVerb::NAME => ctx
            .get_eph_ops()
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "'{}' can only be used inside a layer {{ }} block",
                    ident_name
                )
            })
            .and_then(|eph_ops| {
                let op = match ident_name.as_str() {
                    EphemeralSymbolVerb::NAME => {
                        EphemeralSymbolVerb::new_op(verb_span.clone(), &args)?
                    }
                    EphemeralInstanceVerb::NAME => {
                        EphemeralInstanceVerb::new_op(verb_span.clone(), &args)?
                    }
                    EphemeralRefVerb::NAME => EphemeralRefVerb::new_op(verb_span.clone(), &args)?,
                    _ => unreachable!(),
                };
                eph_ops.lock().unwrap().push(op);
                Ok(UnitVerb::new(verb_span))
            }),
        // An operator in verb position means the line began with it: the
        // grammar continues an expression across a newline only after a
        // TRAILING operator, so say that instead of "not a word of the language".
        op @ ("or" | "and") => {
            return Err(Error::new_from_span(
                CustomError {
                    message: format!(
                        "`{op}` starts this line, but a boolean expression continues \
                         across lines only from a trailing operator — move `{op}` to \
                         the end of the previous line"
                    ),
                },
                span,
            ))
        }
        unknown => Err(anyhow::anyhow!("`{unknown}` is not a word of the language")),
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
