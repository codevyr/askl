use crate::{
    hierarchy,
    parser_context::{ParserContext, ScopeFactory},
    span::Span,
    statement::{build_statement, is_context_line, Statement},
};
use anyhow::Result;
use core::fmt::Debug;
use pest::{error::Error, Parser};
use pest_derive::Parser;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Parser)]
#[grammar = "askl.pest"]
struct AsklParser;

#[derive(Debug)]
pub struct Identifier(pub String);

impl Identifier {
    pub fn build(pair: pest::iterators::Pair<Rule>) -> Result<Identifier, Error<Rule>> {
        match pair.as_rule() {
            Rule::ident => {}
            rule => Err(Error::new_from_span(
                pest::error::ErrorVariant::ParsingError {
                    positives: vec![Rule::ident],
                    negatives: vec![rule],
                },
                pair.as_span(),
            ))?,
        }
        let ident = pair.as_str();
        Ok(Identifier(ident.into()))
    }
}

/// The type of a quoted string, selected by an optional prefix glued to the
/// opening quote (`g"..."` = glob; `re"..."` reserved for regex).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringKind {
    Plain,
    Glob,
}

/// The type of an argument value.  Used to say what a verb wanted when it
/// got something else, and to recognise the pre-typed-arguments spelling of
/// a value so the error can teach the replacement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    Str,
    Int,
    Bool,
}

impl ValueType {
    /// Reads after "expects": `expects an integer`.
    pub fn describe(&self) -> &'static str {
        match self {
            ValueType::Str => "a string",
            ValueType::Int => "an integer",
            ValueType::Bool => "a boolean (true or false)",
        }
    }
}

/// A typed argument value.  Strings carry a [`StringKind`] so a glob pattern
/// stays distinguishable from a plain name; integers are 64-bit.
#[derive(Debug, Clone)]
pub enum Value {
    Str { kind: StringKind, text: String },
    Int(i64),
    Bool(bool),
}

impl Value {
    /// Construct a plain string value (used for synthetic arguments built
    /// from shortcuts like `@label`).
    pub fn plain(text: impl Into<String>) -> Value {
        Value::Str {
            kind: StringKind::Plain,
            text: text.into(),
        }
    }

    pub fn type_of(&self) -> ValueType {
        match self {
            Value::Str { .. } => ValueType::Str,
            Value::Int(_) => ValueType::Int,
            Value::Bool(_) => ValueType::Bool,
        }
    }

    /// Reads after "found": `found the string "500"`.
    pub fn describe(&self) -> String {
        match self {
            Value::Str {
                kind: StringKind::Plain,
                text,
            } => format!("the string {:?}", text),
            Value::Str {
                kind: StringKind::Glob,
                text,
            } => format!("the glob string g{:?}", text),
            Value::Int(n) => format!("the integer {}", n),
            Value::Bool(b) => format!("the boolean {}", b),
        }
    }

    /// `Some(literal)` when this is a quoted string that spells a `want`-typed
    /// value — that is, the spelling arguments used before they were typed.
    /// Drives the migration hint (`write limit=500`); `None` when the value is
    /// wrong in a way dropping the quotes would not fix.
    pub fn unquoted_spelling(&self, want: ValueType) -> Option<&str> {
        let text = match self {
            Value::Str {
                kind: StringKind::Plain,
                text,
            } => text.as_str(),
            _ => return None,
        };
        match want {
            ValueType::Str => None,
            ValueType::Int => text.parse::<i64>().is_ok().then_some(text),
            ValueType::Bool => matches!(text, "true" | "false").then_some(text),
        }
    }

    /// The string content, requiring a plain (unprefixed) string.  Use for
    /// arguments where pattern types make no sense (flags, search queries).
    pub fn as_plain(&self) -> anyhow::Result<&str> {
        match self {
            Value::Str {
                kind: StringKind::Plain,
                text,
            } => Ok(text),
            other => anyhow::bail!("expected a plain string, found {}", other.describe()),
        }
    }

    pub fn build(pair: pest::iterators::Pair<Rule>) -> Result<Value, Error<Rule>> {
        match pair.as_rule() {
            // `quoted_string` wraps the `string` it contains (it is not
            // silent, so that it shows up in parse errors); unwrap and recurse.
            Rule::quoted_string => Value::build(pair.into_inner().next().unwrap()),
            Rule::string => Ok(Value::Str {
                kind: StringKind::Plain,
                text: pair.as_str().into(),
            }),
            Rule::boolean => Ok(Value::Bool(pair.as_str() == "true")),
            Rule::integer => pair.as_str().parse::<i64>().map(Value::Int).map_err(|_| {
                Error::new_from_span(
                    pest::error::ErrorVariant::CustomError {
                        message: format!(
                            "integer literal '{}' does not fit in a 64-bit integer",
                            pair.as_str()
                        ),
                    },
                    pair.as_span(),
                )
            }),
            Rule::prefixed_string => {
                let span = pair.as_span();
                let mut inner = pair.into_inner();
                let prefix = inner.next().unwrap();
                let string = inner.next().unwrap();
                let kind = match prefix.as_str() {
                    "g" => StringKind::Glob,
                    "re" => {
                        return Err(Error::new_from_span(
                            pest::error::ErrorVariant::CustomError {
                                message: "regex strings (re\"...\") are reserved but not \
                                          supported yet"
                                    .into(),
                            },
                            span,
                        ))
                    }
                    other => {
                        return Err(Error::new_from_span(
                            pest::error::ErrorVariant::CustomError {
                                message: format!(
                                    "unknown string prefix '{}' (supported: g\"...\" for glob \
                                     patterns)",
                                    other
                                ),
                            },
                            span,
                        ))
                    }
                };
                Ok(Value::Str {
                    kind,
                    text: string.as_str().into(),
                })
            }
            _ => unreachable!("Unknown rule: {:#?}", pair.as_rule()),
        }
    }
}

#[derive(Debug)]
pub struct NamedArgument {
    pub name: Identifier,
    pub value: Value,
}

impl NamedArgument {
    pub fn build(pair: pest::iterators::Pair<Rule>) -> Result<NamedArgument, Error<Rule>> {
        let mut pair = pair.into_inner();
        let ident = pair.next().unwrap();
        let ident = Identifier::build(ident)?;
        let value = pair.next().unwrap();
        let value = Value::build(value)?;
        Ok(NamedArgument {
            name: ident,
            value: value,
        })
    }
}

#[derive(Debug)]
pub struct PositionalArgument {
    pub value: Value,
}

impl PositionalArgument {
    pub fn build(pair: pest::iterators::Pair<Rule>) -> Result<Self, Error<Rule>> {
        let mut pair = pair.into_inner();
        let value = pair.next().unwrap();
        let value = Value::build(value)?;
        Ok(Self { value })
    }
}

/// Rename grammar rules to what a query author would call them, so pest's
/// "expected ..." lists read as the language rather than as grammar
/// internals -- `expected a quoted string, a glob string, an integer, or a
/// boolean`, not `expected prefixed_string, integer, or boolean`.  THE ONE
/// PLACE a rule's name becomes words: a rule a list can name has its words
/// here, and a name two rules share is listed once.
fn name_rules_for_humans(mut err: Error<Rule>) -> Error<Rule> {
    fn named(rule: &Rule) -> String {
        match rule {
            Rule::quoted_string => "a quoted string".to_string(),
            Rule::prefixed_string | Rule::string_prefix => "a glob string (g\"...\")".to_string(),
            Rule::integer => "an integer".to_string(),
            Rule::boolean => "a boolean (true or false)".to_string(),
            Rule::ident => "a word".to_string(),
            // `instances` is a word, read by its own rule.
            Rule::verb | Rule::compound_filter | Rule::instances_kw => {
                "a word or a name".to_string()
            }
            Rule::group => "a group (`( … )`)".to_string(),
            Rule::scope => "braces (`{ … }`)".to_string(),
            Rule::forced_word => "a relationship word".to_string(),
            Rule::named_argument => "a named argument".to_string(),
            Rule::positional_argument => "a positional argument".to_string(),
            Rule::statement => "a statement".to_string(),
            Rule::not_kw => "`not`".to_string(),
            Rule::or_kw => "`or`".to_string(),
            Rule::and_kw => "`and`".to_string(),
            Rule::union_kw => "`union`".to_string(),
            Rule::minus_kw => "`minus`".to_string(),
            Rule::intersect_kw => "`intersect`".to_string(),
            Rule::instances_of => "`instances( … )`".to_string(),
            Rule::where_kw => "`where`".to_string(),
            Rule::EOI => "the end of the query".to_string(),
            other => format!("{:?}", other),
        }
    }
    fn listed(rules: &[Rule]) -> String {
        let mut names: Vec<String> = Vec::new();
        for rule in rules {
            let name = named(rule);
            if !names.contains(&name) {
                names.push(name);
            }
        }
        match names.as_slice() {
            [one] => one.clone(),
            [a, b] => format!("{a} or {b}"),
            [first @ .., last] => format!("{}, or {last}", first.join(", ")),
            [] => String::new(),
        }
    }
    if let pest::error::ErrorVariant::ParsingError {
        positives,
        negatives,
    } = &err.variant
    {
        let message = match (positives.is_empty(), negatives.is_empty()) {
            (false, false) => format!(
                "unexpected {}; expected {}",
                listed(negatives),
                listed(positives)
            ),
            (true, false) => format!("unexpected {}", listed(negatives)),
            (false, true) => format!("expected {}", listed(positives)),
            (true, true) => "unknown parsing error".to_string(),
        };
        err.variant = pest::error::ErrorVariant::CustomError { message };
    }
    err
}

/// How deep a query may nest: the scopes (`{ }`) and groups (`( )`) open at
/// one point, counted together.
///
/// Each level costs stack -- in the parser pest generates, then in every
/// pass that walks the statement tree -- and a stack overflow cannot be
/// answered as an error: it aborts the process, so before this limit one
/// unauthenticated request of a few hundred braces ended the server.
///
/// The number stands between two measurements.  Above it: the deepest query
/// in the tests nests 5 levels, the deepest in the documentation 4.  Below
/// it: on a 2 MiB stack, which is what an actix worker and a test thread
/// have, the tree builder overflowed at 226 levels of braces in a debug
/// build and at 711 in a release build (pest's parser alone at 561 and at
/// 4082).  64 is twelve times the first and under a third of the smallest of
/// the second.  (The tree builder's frame has since been split: it takes
/// 4.6 KB a level in a debug build, no more than pest's 3.7.)  A query at the
/// limit runs, parse to result, in 474 KB of stack in a debug build
/// (`all_tests::a_query_at_the_nesting_limit_runs`, which holds it under
/// 1 MiB).
///
/// The grammar enforces it (`nest_in` in askl.pest) and has to spell the
/// number itself; `the_grammar_and_the_constant_agree` holds the two together.
pub const MAX_NESTING_DEPTH: usize = 64;

/// The grammar's refusal to nest deeper, worded as the limit it is.  pest
/// reports what it expected at the furthest point it reached; here that is
/// `nesting_too_deep`, matched where the grammar required it not to.
fn say_nesting_limit(err: Error<Rule>, source: &str) -> Error<Rule> {
    let too_deep = matches!(
        &err.variant,
        pest::error::ErrorVariant::ParsingError { negatives, .. }
            if negatives.contains(&Rule::nesting_too_deep)
    );
    let at = match err.location {
        pest::error::InputLocation::Pos(at) if too_deep => at,
        _ => return err,
    };
    let Some(position) = pest::Position::new(source, at) else {
        return err;
    };
    Error::new_from_pos(
        pest::error::ErrorVariant::CustomError {
            message: format!(
                "nested too deeply: `{{ }}` and `( )`, counted together, may nest at most \
                 {MAX_NESTING_DEPTH} levels deep"
            ),
        },
        position,
    )
}

/// How many terms one statement may hold.
///
/// A term is what the grammar calls a `verb`: a name (`"a"`), a word (`func`,
/// `calls`), a label, a verb with its arguments (`project("p")`).  Terms are
/// counted wherever they stand in the statement -- side by side, joined with
/// `or` or `and`, inside `( )` -- and for each statement by itself: the
/// statements in its braces have their own count.  Nothing else in a
/// statement is a list the query sets the length of: an operator joins two
/// terms, a second `not` in a row is refused, and an argument list is no
/// longer than its verb declares (`Args::accepts`).
///
/// The number stands between two measurements.  Above it: the longest
/// statement in the tests holds 9 terms (the tests of the two limits aside:
/// the nesting limit's holds 65).  Below it: a long statement was parsed and
/// built without complaint, and then overflowed the stack where its
/// predicates were folded into one SQL expression (`fold_and`, `fold_or` in
/// the index crate), which aborts the process: on a 2 MiB stack, which is
/// what an actix worker has, at 2 426 terms in a debug build and at 11 376
/// in a release build, whichever way the terms were joined.  A request body
/// carries 87 000.  256 is twenty-eight times the first and under a ninth of
/// the smallest of the second.
///
/// That fold is balanced now and no longer the bound: with this limit lifted,
/// the longest statement a body carries runs, or is an error for binding
/// more than 65 535 parameters.  The limit stays for what a long statement
/// costs without overflowing anything: 87 000 uses of a label in one
/// statement held a thread for more than two minutes.
pub const MAX_STATEMENT_TERMS: usize = 256;

/// The statement that holds more than [`MAX_STATEMENT_TERMS`] terms is
/// refused, at the first term it may not hold, before any of it is built.
pub(crate) fn refuse_too_many_terms(
    statement: &pest::iterators::Pair<Rule>,
) -> Result<(), Error<Rule>> {
    let mut terms = 0;
    for part in statement.clone().into_inner() {
        // The scope holds other statements, which count their own terms.
        if part.as_rule() != Rule::compound_filter {
            continue;
        }
        // `flatten` walks pest's token queue front to back, without
        // recursion: every pair under the filter, the groups' included.
        for pair in part.into_inner().flatten() {
            if pair.as_rule() != Rule::verb {
                continue;
            }
            terms += 1;
            if terms > MAX_STATEMENT_TERMS {
                return Err(Error::new_from_span(
                    pest::error::ErrorVariant::CustomError {
                        message: format!(
                            "too many terms: a statement may hold at most \
                             {MAX_STATEMENT_TERMS} terms, counted wherever they stand (side by \
                             side, joined with `or` or `and`, inside `( )`)"
                        ),
                    },
                    pair.as_span(),
                ));
            }
        }
    }
    Ok(())
}

/// The braces that follow position `end` of `input`, as written, when
/// braces follow there on the same line: a statement's braces after its last
/// term.  Read by the grammar's own rule, so a brace in a string or a
/// comment is told from one as the parse told it.
pub(crate) fn braces_after(input: &str, end: usize) -> Option<String> {
    let rest = input.get(end..)?.trim_start_matches([' ', '\t']);
    if !rest.starts_with('{') {
        return None;
    }
    let braces = AsklParser::parse(Rule::scope, rest).ok()?.next()?;
    Some(braces.as_str().to_string())
}

/// The term that follows position `end` of `input`, as written, when one
/// follows on the same line: what a word in front of it is about.  Read by
/// the grammar's own rule.
pub(crate) fn term_after(input: &str, end: usize) -> Option<String> {
    let rest = input.get(end..)?.trim_start_matches([' ', '\t']);
    let term = AsklParser::parse(Rule::compound_filter, rest)
        .ok()?
        .next()?;
    Some(term.as_str().trim().to_string()).filter(|t| !t.is_empty())
}

pub fn parse(ask_code: &str) -> Result<Rc<Statement>, pest::error::Error<Rule>> {
    parse_inner(ask_code).map_err(name_rules_for_humans)
}

fn parse_inner(ask_code: &str) -> Result<Rc<Statement>, pest::error::Error<Rule>> {
    let source = Arc::new(ask_code.to_string());
    let pairs =
        AsklParser::parse(Rule::ask, &source).map_err(|err| say_nesting_limit(err, &source))?;

    let ctx = ParserContext::new(source.clone(), ScopeFactory::Children);
    let mut statements = vec![];
    for pair in pairs {
        match pair.as_rule() {
            Rule::statement => statements.push(pair),
            Rule::EOI => {}
            _ => {
                return Err(Error::new_from_span(
                    pest::error::ErrorVariant::ParsingError {
                        positives: vec![Rule::statement],
                        negatives: vec![pair.as_rule()],
                    },
                    pair.as_span(),
                ))?
            }
        };
    }

    // POSITION DECIDES NOTHING (decision 27).  Every `context` line is
    // installed on the query's context before any statement is built, so a
    // line holds for the statements before it as for those after it, and
    // two lines of one kind are refused whatever their order.  The tree
    // keeps the statements in the order written.
    let mut built: Vec<Option<Rc<Statement>>> = vec![None; statements.len()];
    for pass in [true, false] {
        for (at, pair) in statements.iter().enumerate() {
            if is_context_line(pair) == pass {
                built[at] = Some(build_statement(ctx.clone(), pair.clone())?);
            }
        }
    }
    let ast: Vec<Rc<Statement>> = built
        .into_iter()
        .map(|statement| statement.expect("every statement is built in one of the two passes"))
        .collect();

    let scope = ctx.new_scope(ast);

    for statement in scope.statements() {
        hierarchy::populate_parents(&statement);
    }

    let whole_span: Span = Span::entire(source.clone());
    let (command, context) = ctx.command(whole_span);
    let statement = Statement::new(command, context, scope.clone());
    scope.set_parent(Rc::downgrade(&statement));

    Ok(statement)
}
