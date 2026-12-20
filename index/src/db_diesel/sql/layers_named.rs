//! EVERY READ NAMES ITS LAYERS.
//!
//! Every occurrence of a layered table (`symbols`, `symbol_instances`,
//! `symbol_refs`, `objects`) in a read carries a condition on its own
//! `layer`, so no row is read from a layer the read did not name, whatever
//! row reached it by id.  What each condition admits is
//! `mixins::EphVisibility`'s rule (one row per table).
//!
//! This test reads every SQL text the suite issues (`askld/golden/sql.dict`,
//! the texts the golden files cite) and the fetch-more reads, which no
//! funnel runs, and fails if an occurrence has no such condition, except the
//! statements listed in [`ALLOWED`], each with how many occurrences and why.
//! An allowed statement that is no longer issued, or no longer lacks the
//! condition, fails the test too, so the list stays what is true.
//!
//! What is matched, with explicit token predicates (no regex), on the SQL as
//! this engine renders it:
//!
//! - the text is cut into tokens: names (quoted or not, qualified names
//!   joined by `.` into one token), `$N` parameters, numbers, strings and
//!   single punctuation;
//! - a QUERY BLOCK is one `SELECT … ` up to the `)` that closes the
//!   parenthesis it opened in, or a `UNION`/`INTERSECT`/`EXCEPT`; a
//!   parenthesis followed by `SELECT` or `WITH` opens a block of its own,
//!   and a block's own tokens are those of no inner block;
//! - an OCCURRENCE is a two-part name `index.<layered table>` among a
//!   block's own tokens; its alias is the name after it (after `AS`, or
//!   directly when that name is not a keyword), or the table itself;
//! - a CONDITION on it is, among the same block's own tokens, `<alias>.layer`
//!   (`index.<table>.layer` or `<table>.layer` for an unaliased table)
//!   followed by `= ANY ( $N`, or by a comparison with a parameter or a
//!   number.  A condition in an inner block does not count for an outer
//!   occurrence, and `contained_symbols.layer` is not `symbols.layer`.
//!
//! What it does not see: a statement the suite does not issue (the reads of
//! a layer's populate transaction, which golden leaves out; reads outside
//! the funnels), and the truth of a condition under `OR` (none is rendered
//! so).

use std::collections::BTreeMap;

const LAYERED: [&str; 4] = ["symbols", "symbol_instances", "symbol_refs", "objects"];

/// Words after a table that are not its alias.
const KEYWORDS: [&str; 26] = [
    "ON",
    "WHERE",
    "JOIN",
    "INNER",
    "LEFT",
    "RIGHT",
    "FULL",
    "CROSS",
    "LATERAL",
    "GROUP",
    "ORDER",
    "LIMIT",
    "USING",
    "UNION",
    "WINDOW",
    "HAVING",
    "AND",
    "OR",
    "SELECT",
    "FROM",
    "WITH",
    "AS",
    "OFFSET",
    "EXCEPT",
    "INTERSECT",
    "NATURAL",
];

const COMPOUND: [&str; 3] = ["UNION", "INTERSECT", "EXCEPT"];

/// A statement that may read a layered table without a layer condition: its
/// exact text, how many occurrences, and why.
struct Allowed {
    sql: &'static str,
    occurrences: usize,
    why: &'static str,
}

const ALLOWED: &[Allowed] = &[
    Allowed {
        sql: "SELECT \"index\".\"objects\".\"id\", \"index\".\"objects\".\"project_id\" \
          FROM \"index\".\"objects\" WHERE (\"index\".\"objects\".\"id\" = ANY($1))",
        occurrences: 1,
        why: "`Index::load_object_projects`, the validation of a `layer { }` block: it \
          looks up the objects the user named by id to refuse one that does not exist \
          and, by name, one of a project the request does not see; restricted to the \
          visible layers it could no longer tell the second from the first",
    },
    Allowed {
        sql: "SELECT \"index\".\"symbols\".\"id\" FROM \"index\".\"symbols\" \
              WHERE (\"index\".\"symbols\".\"id\" = ANY($1))",
        occurrences: 1,
        why: "`Index::load_existing_symbols`, the validation of a `layer { }` block: it \
              looks up the symbol ids the user wrote to refuse, at the literal, one that \
              does not exist; the insert's foreign key, which it stands in front of, \
              reads by id in every layer, and a layer condition would refuse ids the \
              insert accepts",
    },
];

/// The occurrences of layered tables in `sql` that have no layer condition,
/// as `table alias`.
pub(crate) fn unnamed_layers(sql: &str) -> Vec<String> {
    let tokens = tokens(sql);
    let mut missing = Vec::new();
    for own in blocks(&tokens) {
        let own: Vec<&str> = own.iter().map(|&i| tokens[i].as_str()).collect();
        for (k, token) in own.iter().enumerate() {
            let Some(table) = layered_table(token) else {
                continue;
            };
            let alias = alias_after(&own, k);
            let names: Vec<String> = match alias {
                Some(alias) => vec![format!("{alias}.layer")],
                None => vec![format!("index.{table}.layer"), format!("{table}.layer")],
            };
            let named = own
                .iter()
                .enumerate()
                .any(|(j, t)| names.iter().any(|n| n == t) && is_bound(&own, j + 1));
            if !named {
                missing.push(format!("{table} {}", alias.unwrap_or(table)));
            }
        }
    }
    missing
}

/// `index.<table>` for a layered table: the table.
fn layered_table(token: &str) -> Option<&'static str> {
    let table = token.strip_prefix("index.")?;
    LAYERED.iter().copied().find(|t| *t == table)
}

/// The alias of the table at `k`, if it has one.
fn alias_after<'a>(own: &[&'a str], k: usize) -> Option<&'a str> {
    let next = *own.get(k + 1)?;
    if next.eq_ignore_ascii_case("AS") {
        return own.get(k + 2).copied();
    }
    let is_name = next
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && !next.contains('.');
    let is_keyword = KEYWORDS.iter().any(|kw| next.eq_ignore_ascii_case(kw));
    (is_name && !is_keyword).then_some(next)
}

/// The tokens from `j` compare `X.layer` with a parameter or a number.
fn is_bound(own: &[&str], j: usize) -> bool {
    let at = |i: usize| own.get(i).copied().unwrap_or("");
    let value =
        |t: &str| t.starts_with('$') || t.chars().all(|c| c.is_ascii_digit()) && !t.is_empty();
    match at(j) {
        "=" if at(j + 1).eq_ignore_ascii_case("ANY") && at(j + 2) == "(" => value(at(j + 3)),
        "=" | "<" | ">" | "<=" | ">=" | "<>" | "!=" => value(at(j + 1)),
        _ => false,
    }
}

/// Cut `sql` into tokens (see the module doc).
fn tokens(sql: &str) -> Vec<String> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let is_name_start = |c: char| c.is_ascii_alphabetic() || c == '_' || c == '"';
    let is_name_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '\'' {
            let mut j = i + 1;
            while j < chars.len() {
                if chars[j] == '\'' && chars.get(j + 1) == Some(&'\'') {
                    j += 2;
                } else if chars[j] == '\'' {
                    break;
                } else {
                    j += 1;
                }
            }
            out.push(chars[i..=j.min(chars.len() - 1)].iter().collect());
            i = j + 1;
        } else if is_name_start(c) {
            let mut parts: Vec<String> = Vec::new();
            loop {
                if chars.get(i) == Some(&'"') {
                    let mut j = i + 1;
                    while j < chars.len() && chars[j] != '"' {
                        j += 1;
                    }
                    parts.push(chars[i + 1..j].iter().collect());
                    i = j + 1;
                } else {
                    let mut j = i;
                    while j < chars.len() && is_name_char(chars[j]) {
                        j += 1;
                    }
                    parts.push(chars[i..j].iter().collect());
                    i = j;
                }
                if chars.get(i) == Some(&'.') && chars.get(i + 1).is_some_and(|c| is_name_start(*c))
                {
                    i += 1;
                    continue;
                }
                break;
            }
            out.push(parts.join("."));
        } else if c == '$' || c.is_ascii_digit() {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            out.push(chars[i..j].iter().collect());
            i = j;
        } else {
            let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
            if ["<>", "<=", ">=", "!=", "::", "@>", "<@", "&&"].contains(&two.as_str()) {
                out.push(two);
                i += 2;
            } else {
                out.push(c.to_string());
                i += 1;
            }
        }
    }
    out
}

/// The query blocks of `tokens`, each as the indices of its own tokens.
fn blocks(tokens: &[String]) -> Vec<Vec<usize>> {
    fn parse(tokens: &[String], start: usize, out: &mut Vec<Vec<usize>>) -> usize {
        out.push(Vec::new());
        let mut own = out.len() - 1;
        let mut depth = 0usize;
        let mut i = start;
        while i < tokens.len() {
            let t = tokens[i].as_str();
            let opens_block = t == "("
                && tokens.get(i + 1).is_some_and(|n| {
                    n.eq_ignore_ascii_case("SELECT") || n.eq_ignore_ascii_case("WITH")
                });
            if opens_block {
                i = parse(tokens, i + 1, out);
                continue;
            }
            if t == "(" {
                depth += 1;
            } else if t == ")" {
                if depth == 0 {
                    return i + 1;
                }
                depth -= 1;
            } else if depth == 0 && COMPOUND.iter().any(|c| t.eq_ignore_ascii_case(c)) {
                out.push(Vec::new());
                own = out.len() - 1;
            }
            out[own].push(i);
            i += 1;
        }
        i
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        i = parse(tokens, i, &mut out);
    }
    out
}

/// The SQL texts of `sql.dict`, by hash.
fn dictionary(text: &str) -> BTreeMap<String, String> {
    let mut texts = BTreeMap::new();
    let mut key: Option<String> = None;
    for line in text.split_inclusive('\n') {
        if let Some(hash) = line.strip_prefix("## ") {
            key = Some(hash.trim().to_string());
            texts.insert(hash.trim().to_string(), String::new());
        } else if let Some(k) = &key {
            texts.get_mut(k).expect("inserted").push_str(line);
        }
    }
    texts
}

/// The fetch-more reads: no funnel runs them, so `sql.dict` does not hold
/// them.
fn fetch_more() -> Vec<(&'static str, String)> {
    use super::{containment, references_in};
    vec![
        (
            "occurrences_page_sql",
            references_in::occurrences_page_sql(),
        ),
        (
            "occurrences_count_sql",
            references_in::occurrences_count_sql(),
        ),
        (
            "edge_occurrences_page_sql",
            references_in::edge_occurrences_page_sql(),
        ),
        ("contained_page_sql", containment::contained_page_sql()),
        ("contained_count_sql", containment::contained_count_sql()),
        (
            "instances_under_page_sql",
            containment::instances_under_page_sql(),
        ),
    ]
}

fn squeezed(sql: &str) -> String {
    sql.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn every_read_names_the_layers_of_every_table_it_reads() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../askld/golden/sql.dict");
    let dict = std::fs::read_to_string(path).expect("askld/golden/sql.dict");
    let mut texts: Vec<(String, String)> = dictionary(&dict).into_iter().collect();
    assert!(texts.len() > 300, "the dictionary is read: {}", texts.len());
    texts.extend(
        fetch_more()
            .into_iter()
            .map(|(name, sql)| (name.to_string(), sql)),
    );

    let mut allowed_seen = vec![0usize; ALLOWED.len()];
    let mut failures = Vec::new();
    for (key, sql) in &texts {
        let missing = unnamed_layers(sql);
        if missing.is_empty() {
            continue;
        }
        match ALLOWED
            .iter()
            .position(|a| squeezed(a.sql) == squeezed(sql))
        {
            Some(i) if ALLOWED[i].occurrences == missing.len() => allowed_seen[i] += 1,
            _ => failures.push(format!(
                "{key}: {missing:?}\n    {}",
                squeezed(sql).chars().take(240).collect::<String>()
            )),
        }
    }
    for (allowed, seen) in ALLOWED.iter().zip(&allowed_seen) {
        if *seen != 1 {
            failures.push(format!(
                "allowed statement seen {seen} times, not once (no longer issued, or \
                 no longer lacking the condition: take it off the list): {} ({})",
                allowed.sql, allowed.why
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} statements read a layered table without naming its layers:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn the_check_sees_an_occurrence_by_its_own_block_and_its_own_alias() {
    // Named, under an alias, by a parameter.
    assert!(unnamed_layers(
        "SELECT 1 FROM index.symbols s JOIN index.objects AS o ON o.id = 1 \
         WHERE s.layer = ANY($1) AND o.layer = ANY($2)"
    )
    .is_empty());
    // Diesel's quoting, unaliased.
    assert!(unnamed_layers(
        "SELECT \"index\".\"objects\".\"id\" FROM \"index\".\"objects\" \
         WHERE \"index\".\"objects\".\"layer\" = ANY($1)"
    )
    .is_empty());
    // An alias that ends like a table is not the table.
    assert_eq!(
        unnamed_layers(
            "SELECT 1 FROM index.symbols INNER JOIN index.symbols AS contained_symbols \
             ON (contained_symbols.id = symbols.id) WHERE contained_symbols.layer = ANY($1)"
        ),
        vec!["symbols symbols".to_string()]
    );
    // A condition in an inner block is not the outer occurrence's.
    assert_eq!(
        unnamed_layers(
            "SELECT 1 FROM index.objects o WHERE o.id IN \
             (SELECT o.id FROM index.objects o WHERE o.layer = ANY($1))"
        ),
        vec!["objects o".to_string()]
    );
    // An arm of a union is a block of its own.
    assert_eq!(
        unnamed_layers(
            "(SELECT 1 FROM index.symbol_refs sr WHERE sr.layer = ANY($1)) UNION ALL \
             (SELECT 1 FROM index.symbol_refs sr WHERE sr.id = $2) LIMIT $3"
        ),
        vec!["symbol_refs sr".to_string()]
    );
    // A comparison with another column names no layer.
    assert_eq!(
        unnamed_layers("SELECT 1 FROM index.symbols s, index.objects o WHERE s.layer = o.layer"),
        vec!["symbols s".to_string(), "objects o".to_string()]
    );
}
