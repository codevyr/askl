//! A statement's tests, evaluated in Rust on one symbol row.
//!
//! The parsed query hands every statement its predicate as a tree of
//! [`CompositeFilter`]s whose leaves are the engine's SQL builders.  The
//! evaluator does NOT render them: it reads what each leaf holds (the values
//! the parser normalised: a leaf token, a LIKE pattern, a type id) from the
//! leaf's `Debug` form and decides the leaf here, on the columns the fixture
//! stores (`data::Sym`).  The tree (`and`, `or`, `not`) is walked here too,
//! two-valued, as a predicate on one row is.  So the one thing shared with
//! the engine is the parse; the SQL of every channel, and the polarity rule
//! that decides what a channel cannot say (roadmap unit L2c), are not used.
//!
//! A leaf the evaluator does not know is [`NotSupported`].

use super::data::{FixtureData, Inst, Sym};
use super::NotSupported;
use index::db_diesel::CompositeFilter;

/// A test on one row, as the evaluator decides it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Test {
    And(Vec<Test>),
    Or(Vec<Test>),
    Not(Box<Test>),
    /// `symbols.leaf_name = v`.
    LeafName(String),
    /// `symbols.name = v`.
    ExactName(String),
    /// `symbols.leaf_name LIKE p` (`ILIKE` when not case sensitive).
    LeafGlob {
        pattern: String,
        case_sensitive: bool,
    },
    /// `symbols.name LIKE p` (`ILIKE` when not case sensitive).
    NameGlob {
        pattern: String,
        case_sensitive: bool,
    },
    /// `symbols.symbol_type IN (…)`.
    Types(Vec<i32>),
    /// The symbol's project is called `v`.
    Project(String),
    /// The symbol's path lies strictly below `base` (`ltree @>`, not equal).
    Below(String),
    /// A compound name: `leaf_name = leaf` when given, every token a label
    /// of the path, and the path matching the lquery.
    Compound {
        lquery: Option<String>,
        leaf: Option<String>,
        tokens: Vec<String>,
    },
    /// The row is one of these instances.
    Instances(Vec<i64>),
}

impl Test {
    /// The test a filter tree states.
    pub(crate) fn of(filter: &CompositeFilter) -> Result<Test, NotSupported> {
        Ok(match filter {
            CompositeFilter::And(parts) => {
                Test::And(parts.iter().map(Test::of).collect::<Result<Vec<_>, _>>()?)
            }
            CompositeFilter::Or(parts) => {
                Test::Or(parts.iter().map(Test::of).collect::<Result<Vec<_>, _>>()?)
            }
            CompositeFilter::Not(inner) => Test::Not(Box::new(Test::of(inner)?)),
            CompositeFilter::Leaf(leaf) => leaf_test(&format!("{leaf:?}"))?,
        })
    }

    /// Whether the test reads the instance, not only its symbol (a test
    /// of instance ids): of two instances of one symbol it may pass one.
    pub(crate) fn reads_instances(&self) -> bool {
        match self {
            Test::And(parts) | Test::Or(parts) => parts.iter().any(Test::reads_instances),
            Test::Not(inner) => inner.reads_instances(),
            Test::Instances(_) => true,
            _ => false,
        }
    }

    /// Whether `instance` (and its symbol) passes.
    pub(crate) fn holds(&self, data: &FixtureData, instance: &Inst) -> bool {
        let sym = data.symbol_of(instance);
        self.holds_on(sym, instance)
    }

    fn holds_on(&self, sym: &Sym, instance: &Inst) -> bool {
        match self {
            Test::And(parts) => parts.iter().all(|t| t.holds_on(sym, instance)),
            Test::Or(parts) => parts.iter().any(|t| t.holds_on(sym, instance)),
            Test::Not(inner) => !inner.holds_on(sym, instance),
            Test::LeafName(v) => sym.leaf_name == *v,
            Test::ExactName(v) => sym.name == *v,
            Test::LeafGlob {
                pattern,
                case_sensitive,
            } => like(&sym.leaf_name, pattern, *case_sensitive),
            Test::NameGlob {
                pattern,
                case_sensitive,
            } => like(&sym.name, pattern, *case_sensitive),
            Test::Types(ids) => ids.contains(&sym.symbol_type),
            Test::Project(name) => sym.project == *name,
            Test::Below(base) => {
                let labels: Vec<&str> = sym.path.split('.').collect();
                let base: Vec<&str> = base.split('.').collect();
                labels.len() > base.len() && labels[..base.len()] == base[..]
            }
            Test::Compound {
                lquery,
                leaf,
                tokens,
            } => {
                let labels: Vec<&str> = sym.path.split('.').collect();
                leaf.as_ref().map_or(true, |l| sym.leaf_name == *l)
                    && tokens.iter().all(|t| labels.contains(&t.as_str()))
                    && lquery.as_ref().map_or(true, |q| lquery_matches(q, &labels))
            }
            Test::Instances(ids) => ids.contains(&instance.id),
        }
    }
}

// ---------------------------------------------------------------- leaves

/// The test one leaf states, read from its `Debug` form.
fn leaf_test(debug: &str) -> Result<Test, NotSupported> {
    let value = Value::parse(debug)
        .ok_or_else(|| NotSupported(format!("a leaf the evaluator cannot read: {debug}")))?;
    let Value::Struct(name, fields) = &value else {
        return Err(NotSupported(format!(
            "a leaf that is not a struct: {debug}"
        )));
    };
    let field = |f: &str| fields.iter().find(|(k, _)| k == f).map(|(_, v)| v);
    let string = |f: &str| match field(f) {
        Some(Value::Str(s)) => Some(s.clone()),
        _ => None,
    };
    let unknown = || NotSupported(format!("a leaf the evaluator does not know: {debug}"));
    let test = match name.as_str() {
        "LeafNameMixin" => Test::LeafName(string("leaf_name").ok_or_else(unknown)?),
        "ExactNameMixin" => Test::ExactName(string("name").ok_or_else(unknown)?),
        "GlobNameMixin" | "FullNameGlobMixin" => {
            let pattern = string("sql_pattern").ok_or_else(unknown)?;
            let case_sensitive = match field("case_sensitive") {
                Some(Value::Bool(b)) => *b,
                _ => return Err(unknown()),
            };
            if name == "GlobNameMixin" {
                Test::LeafGlob {
                    pattern,
                    case_sensitive,
                }
            } else {
                Test::NameGlob {
                    pattern,
                    case_sensitive,
                }
            }
        }
        "SymbolTypeMixin" => match field("symbol_type_id") {
            Some(Value::Int(id)) => Test::Types(vec![*id as i32]),
            _ => return Err(unknown()),
        },
        "DefaultSymbolTypeMixin" => match field("symbol_type_ids") {
            Some(Value::List(ids)) => Test::Types(
                ids.iter()
                    .map(|v| match v {
                        Value::Int(id) => Ok(*id as i32),
                        _ => Err(unknown()),
                    })
                    .collect::<Result<_, _>>()?,
            ),
            _ => return Err(unknown()),
        },
        "ProjectFilterMixin" => Test::Project(string("project_name").ok_or_else(unknown)?),
        "PackageDescendantLeaf" => Test::Below(string("base_path").ok_or_else(unknown)?),
        "CompoundNameMixin" => {
            let opt = |f: &str| match field(f) {
                Some(Value::Some(inner)) => match inner.as_ref() {
                    Value::Str(s) => Ok(Some(s.clone())),
                    _ => Err(unknown()),
                },
                Some(Value::Ident(none)) if none == "None" => Ok(None),
                _ => Err(unknown()),
            };
            let lquery = opt("lquery")?;
            let leaf = opt("leaf_token")?;
            let tokens = match field("tokens") {
                Some(Value::List(items)) => items
                    .iter()
                    .map(|v| match v {
                        Value::Str(s) => Ok(s.clone()),
                        _ => Err(unknown()),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                _ => return Err(unknown()),
            };
            if lquery.is_none() && leaf.is_none() && tokens.is_empty() {
                // OPEN (L2c): a compound name with no tokens has no meaning
                // the design settles; the engine leaves out no row for it.
                return Err(NotSupported(format!(
                    "a compound name with no tokens (OPEN L2c): {debug}"
                )));
            }
            Test::Compound {
                lquery,
                leaf,
                tokens,
            }
        }
        "SymbolInstanceIdMixin" => match field("instance_ids") {
            Some(Value::List(ids)) => Test::Instances(
                ids.iter()
                    .map(|v| match v {
                        Value::Int(id) => Ok(*id),
                        _ => Err(unknown()),
                    })
                    .collect::<Result<_, _>>()?,
            ),
            _ => return Err(unknown()),
        },
        _ => return Err(unknown()),
    };
    Ok(test)
}

/// SQL `LIKE` (`ILIKE` when not case sensitive): `%` any run, `_` one
/// character, `\` escapes the next character.
pub(crate) fn like(text: &str, pattern: &str, case_sensitive: bool) -> bool {
    #[derive(Clone, Copy, PartialEq)]
    enum P {
        Any,
        One,
        Lit(char),
    }
    let fold = |c: char| -> char {
        if case_sensitive {
            c
        } else {
            c.to_lowercase().next().unwrap_or(c)
        }
    };
    let mut pieces = Vec::new();
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        pieces.push(match c {
            '%' => P::Any,
            '_' => P::One,
            '\\' => P::Lit(fold(chars.next().unwrap_or('\\'))),
            c => P::Lit(fold(c)),
        });
    }
    let text: Vec<char> = text.chars().map(fold).collect();
    // matched[i][j]: the first i pieces match the first j characters.
    let mut matched = vec![vec![false; text.len() + 1]; pieces.len() + 1];
    matched[0][0] = true;
    for i in 1..=pieces.len() {
        for j in 0..=text.len() {
            matched[i][j] = match pieces[i - 1] {
                P::Any => matched[i - 1][j] || (j > 0 && matched[i][j - 1]),
                P::One => j > 0 && matched[i - 1][j - 1],
                P::Lit(c) => j > 0 && text[j - 1] == c && matched[i - 1][j - 1],
            };
        }
    }
    matched[pieces.len()][text.len()]
}

/// An lquery of plain labels and `*` (any run of labels, also none), the
/// only kind a compound name builds, against a path's labels.
pub(crate) fn lquery_matches(lquery: &str, labels: &[&str]) -> bool {
    let items: Vec<&str> = lquery.split('.').collect();
    let mut matched = vec![vec![false; labels.len() + 1]; items.len() + 1];
    matched[0][0] = true;
    for i in 1..=items.len() {
        for j in 0..=labels.len() {
            matched[i][j] = match items[i - 1] {
                "*" => matched[i - 1][j] || (j > 0 && matched[i][j - 1]),
                label => j > 0 && labels[j - 1] == label && matched[i - 1][j - 1],
            };
        }
    }
    matched[items.len()][labels.len()]
}

// ---------------------------------------------------------------- Debug form

/// A value in Rust's `Debug` form, as far as the leaves print one.
#[derive(Debug, Clone, PartialEq)]
enum Value {
    Struct(String, Vec<(String, Value)>),
    Some(Box<Value>),
    Ident(String),
    Str(String),
    Int(i64),
    Bool(bool),
    List(Vec<Value>),
}

impl Value {
    fn parse(text: &str) -> Option<Value> {
        let chars: Vec<char> = text.chars().collect();
        let mut at = 0;
        let value = parse_value(&chars, &mut at)?;
        skip_space(&chars, &mut at);
        (at == chars.len()).then_some(value)
    }
}

fn skip_space(c: &[char], at: &mut usize) {
    while *at < c.len() && c[*at].is_whitespace() {
        *at += 1;
    }
}

fn eat(c: &[char], at: &mut usize, want: char) -> Option<()> {
    skip_space(c, at);
    (*at < c.len() && c[*at] == want).then(|| *at += 1)
}

fn parse_value(c: &[char], at: &mut usize) -> Option<Value> {
    skip_space(c, at);
    let first = *c.get(*at)?;
    if first == '"' {
        *at += 1;
        let mut s = String::new();
        loop {
            let ch = *c.get(*at)?;
            *at += 1;
            match ch {
                '"' => return Some(Value::Str(s)),
                '\\' => {
                    let e = *c.get(*at)?;
                    *at += 1;
                    match e {
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        'r' => s.push('\r'),
                        '0' => s.push('\0'),
                        '\\' | '"' | '\'' => s.push(e),
                        'u' => {
                            // \u{XXXX}
                            if *c.get(*at)? != '{' {
                                return None;
                            }
                            *at += 1;
                            let mut hex = String::new();
                            while *c.get(*at)? != '}' {
                                hex.push(c[*at]);
                                *at += 1;
                            }
                            *at += 1;
                            s.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                        }
                        _ => return None,
                    }
                }
                ch => s.push(ch),
            }
        }
    }
    if first == '[' {
        *at += 1;
        let mut items = Vec::new();
        loop {
            skip_space(c, at);
            if *c.get(*at)? == ']' {
                *at += 1;
                return Some(Value::List(items));
            }
            items.push(parse_value(c, at)?);
            skip_space(c, at);
            if *c.get(*at)? == ',' {
                *at += 1;
            }
        }
    }
    if first == '-' || first.is_ascii_digit() {
        let start = *at;
        *at += 1;
        while *at < c.len() && c[*at].is_ascii_digit() {
            *at += 1;
        }
        let s: String = c[start..*at].iter().collect();
        return s.parse().ok().map(Value::Int);
    }
    if first.is_alphabetic() || first == '_' {
        let start = *at;
        while *at < c.len() && (c[*at].is_alphanumeric() || c[*at] == '_') {
            *at += 1;
        }
        let ident: String = c[start..*at].iter().collect();
        skip_space(c, at);
        match c.get(*at) {
            Some('{') => {
                *at += 1;
                let mut fields = Vec::new();
                loop {
                    skip_space(c, at);
                    if *c.get(*at)? == '}' {
                        *at += 1;
                        return Some(Value::Struct(ident, fields));
                    }
                    let key_start = *at;
                    while *at < c.len() && (c[*at].is_alphanumeric() || c[*at] == '_') {
                        *at += 1;
                    }
                    let key: String = c[key_start..*at].iter().collect();
                    eat(c, at, ':')?;
                    let value = parse_value(c, at)?;
                    fields.push((key, value));
                    skip_space(c, at);
                    if *c.get(*at)? == ',' {
                        *at += 1;
                    }
                }
            }
            Some('(') => {
                *at += 1;
                let inner = parse_value(c, at)?;
                eat(c, at, ')')?;
                return Some(match ident.as_str() {
                    "Some" => Value::Some(Box::new(inner)),
                    // A newtype prints as its one field (`SymbolInstanceId`
                    // prints the integer already; this is for any other).
                    _ => inner,
                });
            }
            _ => {}
        }
        return Some(match ident.as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => Value::Ident(ident),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_reads_percent_underscore_and_escapes() {
        assert!(like("vfs_read", "vfs\\_%", false));
        assert!(!like("vfsXread", "vfs\\_%", false));
        assert!(like("vfsXread", "vfs_read", true));
        assert!(like("main", "m%n", false));
        assert!(!like("main", "M%N", true));
        assert!(like("MAIN", "m%n", false));
        assert!(like("a_free_b", "%\\_free%", false));
    }

    #[test]
    fn an_lquery_of_labels_and_stars() {
        assert!(lquery_matches("*.a.*.b.*", &["x", "a", "y", "b"]));
        assert!(lquery_matches("*.a.*.b.*", &["a", "b"]));
        assert!(!lquery_matches("*.a.*.b.*", &["b", "a"]));
        assert!(lquery_matches("*.a.*.b", &["a", "q", "b"]));
        assert!(!lquery_matches("*.a.*.b", &["a", "b", "c"]));
    }

    #[test]
    fn a_leaf_is_read_from_its_debug_form() {
        assert_eq!(
            leaf_test(r#"LeafNameMixin { leaf_name: "vfs_read" }"#).unwrap(),
            Test::LeafName("vfs_read".into())
        );
        assert_eq!(
            leaf_test(r#"GlobNameMixin { sql_pattern: "vfs\\_%", case_sensitive: false }"#)
                .unwrap(),
            Test::LeafGlob {
                pattern: "vfs\\_%".into(),
                case_sensitive: false
            }
        );
        assert_eq!(
            leaf_test(
                r#"CompoundNameMixin { lquery: Some("*.a.*.b.*"), leaf_token: None, tokens: ["a", "b"] }"#
            )
            .unwrap(),
            Test::Compound {
                lquery: Some("*.a.*.b.*".into()),
                leaf: None,
                tokens: vec!["a".into(), "b".into()]
            }
        );
        assert_eq!(
            leaf_test(r#"SymbolInstanceIdMixin { instance_ids: [3, 4] }"#).unwrap(),
            Test::Instances(vec![3, 4])
        );
        assert!(leaf_test(r#"SomethingElse { x: 1 }"#).is_err());
    }
}
