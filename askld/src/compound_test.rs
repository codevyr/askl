//! Boolean filter expressions: parsing, admission errors, and execution.

use crate::hierarchy::Hierarchy;
use crate::parser::parse;
use crate::test_util::{run_query, TEST_INPUT_A, VERB_TEST};
use index::symbols::SymbolInstanceId;

fn parse_err(query: &str) -> String {
    match parse(query) {
        Ok(_) => panic!("expected `{}` to be rejected", query),
        Err(e) => format!("{}", e),
    }
}

// ---------------------------------------------------------------------------
// Parsing and admission
// ---------------------------------------------------------------------------

#[test]
fn compound_expressions_parse() {
    for q in [
        r#""a" or "b""#,
        r#"func or method"#,
        r#"not func "a""#,
        r#"(func or method) "a""#,
        r#"func and not g"test_*""#,
        r#"project("x") or project("y") { "foo" }"#,
    ] {
        parse(q).unwrap_or_else(|e| panic!("`{}` failed to parse: {}", q, e));
    }
}

#[test]
fn keywords_do_not_split_identifiers() {
    // `order`, `android`, `notation` must stay ordinary (unknown) word
    // idents rather than parse as `or`/`and`/`not` + fragment.
    for q in ["order", "android", "notation"] {
        let err = parse_err(q);
        assert!(
            err.contains(&format!("`{q}` is not a word of the language")),
            "`{}` should be a word the language does not have, got: {}",
            q,
            err
        );
    }
}

#[test]
fn non_predicate_verbs_are_rejected_in_expressions() {
    // (A relationship WORD is an atom of the other kind of expression: see
    // "Relationship expressions" below.  `unnest` is not one.)
    let err = parse_err(r#"not unnest "a""#);
    assert!(err.contains("`unnest` is a traversal mode"), "{}", err);

    let err = parse_err(r#"@l or "a""#);
    assert!(err.contains("`@l` labels its statement"), "{}", err);
}

/// `nested` and `unnest` are traversal modes (the syntax page's "Traversal
/// modes: `nested` and `unnest`"), not relationship words: the refusal
/// calls them what they are, and stands at the word (unit N7).
#[test]
fn a_traversal_mode_in_an_expression_is_called_one() {
    for (query, word, (from, to)) in [
        (r#""ucp_init" { nested or func }"#, "nested", (14, 20)),
        (r#""ucp_init" { func or unnest }"#, "unnest", (22, 28)),
    ] {
        let err = match parse(query) {
            Ok(_) => panic!("`{query}` must be refused"),
            Err(e) => e,
        };
        assert_eq!(
            err.variant.message(),
            format!(
                "`{word}` is a traversal mode and cannot appear in an expression: \
                 write it beside the expression"
            ),
            "{err}"
        );
        assert_eq!(
            err.line_col,
            pest::error::LineColLocation::Span((1, from), (1, to)),
            "{err}"
        );
    }
}

#[test]
fn non_concrete_atoms_are_rejected_in_expressions() {
    let err = parse_err(r#"search("xyz") or "a""#);
    assert!(
        err.contains("`or` joins tests, and `search(\"xyz\")` is a source"),
        "{}",
        err
    );

    let err = parse_err(r#""p" { some or "a" }"#);
    assert!(err.contains("`some` is a word of its statement"), "{}", err);

    let err = parse_err(r#""p" { forced or "b" }"#);
    assert!(err.contains("forced"), "{}", err);
}

#[test]
fn double_negation_is_rejected() {
    // Both spellings: the positivity classification would silently treat a
    // double-negated (i.e. positive) predicate as an exclusion.
    for q in [r#"not not "a" "b""#, r#"not (not "a") "b""#] {
        let err = parse_err(q);
        assert!(err.contains("double negation"), "`{}`: {}", q, err);
    }
}

/// `or` between a name and a type word is accepted (it used to be refused
/// as mixing anchors with filters).  It is no start: a disjunction anchors
/// its statement only when every part does.
#[test]
fn an_or_of_a_name_and_a_type_word_is_accepted_and_starts_nothing() {
    let ast = parse(r#""x" { "a" or func }"#).unwrap();
    let outer: Vec<_> = ast.scope().statements().collect();
    let child: Vec<_> = outer[0].scope().statements().collect();
    assert!(!child[0].command().is_anchored());
    let ast = parse(r#""a" or func("b")"#).unwrap();
    let stmts: Vec<_> = ast.scope().statements().collect();
    assert!(stmts[0].command().is_anchored());
}

/// `or` and `and` across kinds are accepted (they used to be refused as
/// cross-dimension filter expressions).
#[test]
fn cross_kind_expressions_are_accepted() {
    parse(r#"project("x") or func { "a" }"#).unwrap();
    parse(r#"project("x") and func "a""#).unwrap();
}

// ---------------------------------------------------------------------------
// Compounds carried into the braces
// ---------------------------------------------------------------------------

#[test]
fn filter_compound_holds_for_a_block_as_a_unit() {
    let ast = parse(r#""p" { context project("x") or project("y"); "foo" }"#).unwrap();
    let outer_all: Vec<_> = ast.scope().statements().collect();
    let outer = &outer_all[0];
    assert_eq!(outer.command().filters().count(), 0);

    let inner_all: Vec<_> = outer.scope().statements().collect();
    let child = &inner_all[0];
    let filters: Vec<String> = child
        .command()
        .filters()
        .map(|f| format!("{}", f))
        .collect();
    assert_eq!(
        filters.len(),
        1,
        "the or-group must hold for the block as one setting: {:?}",
        filters
    );
    assert!(filters[0].contains("project"), "{:?}", filters);
    // Written on a statement, it is that statement's alone.
    let ast = parse(r#"project("x") or project("y") { "foo" }"#).unwrap();
    let outer = ast.scope().statements().next().unwrap();
    assert_eq!(outer.command().filters().count(), 1);
    let child = outer.scope().statements().next().unwrap();
    assert_eq!(child.command().filters().count(), 0);
}

#[test]
fn child_type_write_replaces_the_compound_its_block_holds() {
    let ast = parse(r#""p" { context func or method; data "x" }"#).unwrap();
    let outer_all: Vec<_> = ast.scope().statements().collect();
    let inner_all: Vec<_> = outer_all[0].scope().statements().collect();
    let filters: Vec<String> = inner_all[0]
        .command()
        .filters()
        .map(|f| format!("{}", f))
        .collect();
    assert_eq!(
        filters,
        vec!["TypeSelector(data)".to_string()],
        "a child type write must evict the whole type group its block holds"
    );
}

// ---------------------------------------------------------------------------
// Execution
// ---------------------------------------------------------------------------

fn union(mut a: Vec<SymbolInstanceId>, b: Vec<SymbolInstanceId>) -> Vec<SymbolInstanceId> {
    a.extend(b);
    a.sort();
    a.dedup();
    a
}

fn sorted(mut v: Vec<SymbolInstanceId>) -> Vec<SymbolInstanceId> {
    v.sort();
    v
}

#[test]
fn or_of_anchors_selects_the_union() {
    let a = run_query(TEST_INPUT_A, r#""a""#).nodes.as_vec();
    let b = run_query(TEST_INPUT_A, r#""b""#).nodes.as_vec();
    let both = run_query(TEST_INPUT_A, r#""a" or "b""#).nodes.as_vec();
    assert_eq!(sorted(both), union(a, b));
}

#[test]
fn grouping_parens_are_transparent() {
    let flat = run_query(TEST_INPUT_A, r#""a" or "b""#).nodes.as_vec();
    let grouped = run_query(TEST_INPUT_A, r#"("a" or "b")"#).nodes.as_vec();
    assert_eq!(sorted(grouped), sorted(flat));
}

#[test]
fn and_binds_tighter_than_or() {
    // "a" or ("b" and data): b is a function, so the right conjunct is
    // empty and the result is exactly "a".  Under the wrong grouping
    // (("a" or "b") and data) the result would be empty.  (It was written
    // with `"b" and "c"`, a conjunction that can never match, which is
    // refused now.)
    let a = run_query(TEST_INPUT_A, r#""a""#).nodes.as_vec();
    let res = run_query(TEST_INPUT_A, r#""a" or "b" and data"#)
        .nodes
        .as_vec();
    assert_eq!(sorted(res), sorted(a));
}

#[test]
fn not_excludes_within_a_branch() {
    let b = run_query(TEST_INPUT_A, r#""b""#).nodes.as_vec();
    let res = run_query(TEST_INPUT_A, r#"("a" or "b") and not "a""#)
        .nodes
        .as_vec();
    assert_eq!(sorted(res), sorted(b));
}

// ---------------------------------------------------------------------------
// Regressions (review findings)
// ---------------------------------------------------------------------------

/// A `context` line holds a type and a hiding for its block; a `not E` there
/// is refused, offering `hide(E)` (an exclusion is a test of the one
/// statement it is written on).
#[test]
fn a_context_line_holds_a_type_and_a_hiding_for_its_block() {
    assert!(parse_err(r#""p" { context func and not g"test_*"; "x" }"#)
        .contains("write `hide(g\"test_*\")`"));
    let ast = parse(r#""p" { context func hide(g"test_*"); "x" }"#).unwrap();
    let outer: Vec<_> = ast.scope().statements().collect();
    assert_eq!(outer[0].command().filters().count(), 0);
    let inner: Vec<_> = outer[0].scope().statements().collect();
    // The type is a filter term; the hiding a term of the hidden set, which
    // the statement compiles into its filter after the block's terms.
    let child: Vec<String> = inner[0]
        .command()
        .filters()
        .map(|f| format!("{}", f))
        .collect();
    assert_eq!(child.len(), 1, "the type: {:?}", child);
    assert!(child[0].contains("function"), "{:?}", child);
    assert_eq!(inner[0].command().hiding_terms().len(), 1);
    let parts: Vec<String> = inner[0]
        .predicate()
        .filter_parts()
        .iter()
        .map(|f| format!("{:?}", f))
        .collect();
    assert_eq!(parts.len(), 2, "the type and the hiding: {:?}", parts);
    assert!(parts[1].starts_with("Not("), "{:?}", parts);
}

/// A later type filter used to conjoin with an anchor group that names
/// types (rather than evict it, which silently dropped the only anchor).
/// The group says a type, so a type word beside it is a second type
/// expression, refused (one expression per kind).
#[test]
fn a_later_filter_does_not_evict_an_anchor_group() {
    let err = parse_err(r#"func("a") or method("a") data"#);
    assert!(err.contains("two type expressions side by side"), "{}", err);
}

/// A trailing operator continues the statement onto the next line; a line
/// STARTING with an operator is still a statement break, and says so.
#[test]
fn operators_continue_across_lines_only_when_trailing() {
    let ast = parse("\"a\" or\n\"b\"").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);

    let err = parse_err("\"a\"\nor \"b\"");
    assert!(
        err.contains("trailing operator"),
        "expected the line-continuation hint, got: {}",
        err
    );
}

/// An or-group of plain names keeps the "did you mean?" token that the
/// equivalent juxtaposition offers.
#[test]
fn anchor_group_forwards_a_suggestion_token() {
    let ast = parse(r#""vfs_rea" or "vfs_write""#).unwrap();
    let stmts: Vec<_> = ast.scope().statements().collect();
    let token = stmts[0]
        .command()
        .selectors()
        .find_map(|s| s.matched_token());
    assert_eq!(token, Some("vfs_rea".to_string()));
}

/// Layer blocks build their ops during construction, so expressions are
/// refused there outright rather than leaving half-built ops behind: an
/// expression is a term the block cannot hold, like any other.
#[test]
fn expressions_are_rejected_inside_layer_blocks() {
    let err = parse_err(r#"layer { ephemeral_symbol(name="a") or ephemeral_symbol(name="b") }"#);
    assert!(
        err.contains(
            "`ephemeral_symbol(name=\"a\") or ephemeral_symbol(n …` cannot stand in a \
             `layer { }` block, which holds only its literals"
        ),
        "{}",
        err
    );
}

// ---------------------------------------------------------------------------
// `not` versus `hide`, and the positive package filter
// ---------------------------------------------------------------------------

/// `not "x"` negates the SAME predicate the positive selector `"x"` uses —
/// a leaf-name match — and `hide("x")` on a statement hides what `"x"`
/// selects, the same leaf.  On one statement the two select the same.
#[test]
fn not_name_and_hide_agree_on_leaf_names() {
    for (with_hide, with_not) in [
        (r#""a" {hide("b")}"#, r#""a" {not "b"}"#),
        (r#""d" {hide("e")}"#, r#""d" {not "e"}"#),
    ] {
        let hidden = run_query(TEST_INPUT_A, with_hide);
        let negated = run_query(TEST_INPUT_A, with_not);
        assert_eq!(
            sorted(hidden.nodes.as_vec()),
            sorted(negated.nodes.as_vec()),
            "`{}` and `{}` must select the same nodes",
            with_hide,
            with_not
        );
    }
}

/// What a name hides is what the name selects: `foo.bar` has the leaf `bar`,
/// so `hide("foo")` and `not "foo"` keep it.  (The label `foo` anywhere in a
/// dotted name was `filter("compound_name", "foo")`, removed in L3 with
/// nothing in its place, decision 6.)
#[test]
fn a_hidden_name_is_its_leaf() {
    for query in [r#""foo.bar" and not "foo""#, r#""foo.bar" hide("foo")"#] {
        assert_eq!(
            run_query(VERB_TEST, query).nodes.as_vec(),
            vec![SymbolInstanceId::new(92)],
            "{query}: a name excludes only symbols whose LEAF is foo"
        );
    }
}

#[test]
fn package_filter_parses_and_holds_its_slot() {
    parse(r#"package("k8s.io/klog") "a""#).unwrap();
    parse(r#""a" and not (g"kl*" and package("k8s.io/klog"))"#).unwrap();

    // package() is a kind of its own: a later write used to replace an
    // earlier one in the same statement; two side by side are refused now.
    let err = parse_err(r#"package("k8s.io/x") package("k8s.io/y") "a""#);
    assert!(
        err.contains("two package expressions side by side"),
        "{}",
        err
    );
    // Held for the braces by a `context` line, it is replaced by the
    // child's own.
    let ast = parse(r#""a" { context package("k8s.io/x"); package("k8s.io/y") "b" }"#).unwrap();
    let outer: Vec<_> = ast.scope().statements().collect();
    let child: Vec<_> = outer[0].scope().statements().collect();
    let filters: Vec<String> = child[0]
        .command()
        .filters()
        .map(|f| format!("{}", f))
        .collect();
    assert_eq!(filters, vec!["PackageFilter(package=k8s.io/y)".to_string()]);
}

// ---------------------------------------------------------------------------
// Relationship expressions
// ---------------------------------------------------------------------------

/// The relationship each top-level statement asks of the statements in its
/// braces, as (edge, the words written).
fn asked(query: &str) -> Vec<(index::edge::Edge, Option<String>)> {
    let ast = parse(query).unwrap_or_else(|e| panic!("`{}` failed to parse: {}", query, e));
    ast.scope()
        .statements()
        .map(|statement| {
            let child = statement
                .children()
                .next()
                .unwrap_or_else(|| panic!("`{}` has no scope", query));
            (child.edge_expr().row_test(), child.relationship().written())
        })
        .collect()
}

#[test]
fn relationship_words_join_with_or() {
    use index::edge::{Edge, RefTest};
    use index::roles::{Relation, Roles};

    let calls = Edge::references(RefTest::stating(Roles::CALL).unwrap());
    let writes = Edge::references(RefTest::stating(Roles::WRITE).unwrap());
    let takes = Edge::references(RefTest::stating(Roles::TAKE).unwrap());
    let holds = Edge::references(RefTest::relation(Relation::Holds));
    let declares = Edge::references(RefTest::relation(Relation::Declares));
    let refs = Edge::references(RefTest::ORDINARY);

    for (q, edge, written) in [
        // One word is the expression of one word.
        (r#"{ calls "x" }"#, calls, "calls"),
        (r#"{ (calls) "x" }"#, calls, "calls"),
        // A PAIR MATCHES IF ANY OF ITS ROWS DOES: the union of the tests.
        (r#"{ calls or has "x" }"#, calls | Edge::HAS, "calls or has"),
        (
            r#""vfs_read" { calls or holds func }"#,
            calls | holds,
            "calls or holds",
        ),
        (
            r#"{ calls or writes or takes "x" }"#,
            calls | writes | takes,
            "calls or writes or takes",
        ),
        (
            r#"{ refs or declares "x" }"#,
            refs | declares,
            "refs or declares",
        ),
        // Parentheses group and change nothing: there is one operator.
        (
            r#"{ (calls or writes) or holds "x" }"#,
            calls | writes | holds,
            "calls or writes or holds",
        ),
        (
            r#"{ has or (refs or (declares)) "x" }"#,
            Edge::HAS | refs | declares,
            "has or refs or declares",
        ),
        // A trailing operator continues the expression on the next line.
        (
            "\"a\" { calls or\n  holds \"x\" }",
            calls | holds,
            "calls or holds",
        ),
        // `reads` is `takes`; each is quoted as it was written, once.
        (r#"{ reads "x" }"#, takes, "reads"),
        (r#"{ takes or reads "x" }"#, takes, "takes or reads"),
        (r#"{ calls or calls "x" }"#, calls, "calls"),
        // A role word narrows `refs`, so `refs` beside it admits them all.
        (r#"{ calls or refs "x" }"#, refs, "calls or refs"),
    ] {
        assert_eq!(asked(q), vec![(edge, Some(written.to_string()))], "{q}");
    }

    // The four relationships are everything: the bare scope's edge.
    let all = asked(r#""a" { has or refs or declares or holds "x" }"#);
    assert_eq!(all[0].0, Edge::ALL);
    assert_eq!(asked(r#""a" { "x" }"#), vec![(Edge::ALL, None)]);

    // LAW 3: `func or data { calls or holds "x" }` is two expressions, a type
    // group for the parent and a relationship group for the child's line.
    let ast = parse(r#"func or data { calls or holds "x" }"#).unwrap();
    let statement = ast.scope().statements().next().unwrap();
    assert!(statement.command().has_suppress_default_type_filter());
    let child = statement.children().next().unwrap();
    assert_eq!(child.edge_expr().row_test(), calls | holds);
    assert_eq!(
        child.relationship().written().as_deref(),
        Some("calls or holds")
    );
}

/// The bytes a value feeds a hasher: what the identity of a relationship
/// (a SHA-256 fed through `Hash`) is made of.
fn hashed_bytes(value: &impl std::hash::Hash) -> Vec<u8> {
    struct Bytes(Vec<u8>);
    impl std::hash::Hasher for Bytes {
        fn write(&mut self, bytes: &[u8]) {
            self.0.extend_from_slice(bytes);
        }
        fn finish(&self) -> u64 {
            unreachable!("only the bytes are read")
        }
    }
    let mut bytes = Bytes(Vec::new());
    value.hash(&mut bytes);
    bytes.0
}

#[test]
fn an_edge_expression_is_the_edge_the_parser_builds() {
    use index::edge::{Edge, EdgeExpr, RefTest};
    use index::roles::{Relation, Roles};

    let calls = Edge::references(RefTest::stating(Roles::CALL).unwrap());
    let writes = Edge::references(RefTest::stating(Roles::WRITE).unwrap());
    let takes = Edge::references(RefTest::stating(Roles::TAKE).unwrap());
    let holds = Edge::references(RefTest::relation(Relation::Holds));
    let declares = Edge::references(RefTest::relation(Relation::Declares));
    let refs = Edge::references(RefTest::ORDINARY);

    // Every statement of `query`, breadth first.
    fn statements(query: &str) -> Vec<std::rc::Rc<crate::statement::Statement>> {
        let ast = parse(query).unwrap_or_else(|e| panic!("`{}` failed to parse: {}", query, e));
        let mut all: Vec<_> = ast.scope().statements().collect();
        let mut i = 0;
        while i < all.len() {
            let below: Vec<_> = all[i].children().collect();
            all.extend(below);
            i += 1;
        }
        all
    }
    let check = |query: &str, edge: Edge| {
        let expr = EdgeExpr::row(edge);
        assert_eq!(expr.row_test(), edge, "{query}");
        assert_eq!(hashed_bytes(&expr), hashed_bytes(&edge), "{query}");
        // The parser's own expression for the scope's statement.
        let child = statements(query)[1].clone();
        assert_eq!(child.edge_expr().row_test(), edge, "{query}");
        assert_eq!(child.edge_expr(), &expr, "{query}");
        assert_eq!(
            hashed_bytes(child.edge_expr()),
            hashed_bytes(&edge),
            "{query}"
        );
    };
    for (query, edge) in [
        (r#""a" { calls "x" }"#, calls),
        (r#""a" { writes "x" }"#, writes),
        (r#""a" { takes "x" }"#, takes),
        (r#""a" { reads "x" }"#, takes),
        (r#""a" { refs "x" }"#, refs),
        (r#""a" { has "x" }"#, Edge::HAS),
        (r#""a" { declares "x" }"#, declares),
        (r#""a" { holds "x" }"#, holds),
        (r#""a" { calls or has "x" }"#, calls | Edge::HAS),
        (
            r#""a" { calls or writes or takes "x" }"#,
            calls | writes | takes,
        ),
        (r#""a" { calls or refs "x" }"#, refs),
        (r#""a" { refs or declares "x" }"#, refs | declares),
        (r#""a" { calls or holds "x" }"#, calls | holds),
        (r#""a" { has or refs or declares or holds "x" }"#, Edge::ALL),
        // The bare `{ }` asks for every relationship.
        (r#""a" { "x" }"#, Edge::ALL),
    ] {
        check(query, edge);
    }

    // The top level relates to nothing: every reference, no containment.
    for statement in [r#""a" { "x" }"#, r#""a""#] {
        let top = statements(statement)[0].clone();
        assert_eq!(top.edge_expr().row_test(), Edge::EVERY_REFERENCE);
        assert_eq!(
            hashed_bytes(top.edge_expr()),
            hashed_bytes(&Edge::EVERY_REFERENCE)
        );
    }

    // A `context` line holds the written expression for its block,
    // unchanged.
    let carried = statements(r#""a" { context calls or holds; "b" { "c" } }"#);
    assert_eq!(carried[1].edge_expr().row_test(), calls | holds);
    assert_eq!(carried[2].edge_expr().row_test(), calls | holds);

    // Joining expressions is joining their row tests.
    assert_eq!(
        EdgeExpr::row(calls).or(EdgeExpr::row(Edge::HAS)).row_test(),
        calls | Edge::HAS
    );
}

/// `and` / `not` BETWEEN RELATIONSHIP WORDS PARSE, AND THE RELATIONSHIP
/// KEEPS ITS EXPRESSION (`DECISIONS.md` "The pair test"): one that is more
/// than a row test is decided on the pair, of the class `EdgeNf::class`
/// gives, and quoted as written; one that is a row test is that row test
/// and runs as one.
#[test]
fn and_and_not_between_relationship_words_are_kept() {
    use index::edge::{Edge, EdgeClass, RefTest};
    use index::roles::Roles;

    // The child statement's relationship in `query`.
    let child = |query: &str| {
        let ast = parse(query).unwrap_or_else(|e| panic!("`{query}` failed to parse: {e}"));
        let top = ast.scope().statements().next().unwrap();
        let child = top.children().next().unwrap_or_else(|| panic!("`{query}`"));
        child.relationship().clone()
    };
    for (q, written, class) in [
        (
            r#""a" { calls and writes "n" }"#,
            "calls and writes",
            EdgeClass::Group,
        ),
        (
            r#""a" { refs and not calls "x" }"#,
            "refs and not calls",
            EdgeClass::Group,
        ),
        (
            r#""a" { has and not refs func }"#,
            "has and not refs",
            EdgeClass::TwoTable,
        ),
        (
            r#""a" { has and refs func }"#,
            "has and refs",
            EdgeClass::TwoTable,
        ),
        (r#""a" { not calls "x" }"#, "not calls", EdgeClass::TwoTable),
        // `and` binds tighter than `or`; parentheses are kept as written.
        (
            r#""a" { has or calls and writes "n" }"#,
            "has or (calls and writes)",
            EdgeClass::Group,
        ),
        (
            r#""a" { (calls or takes) and writes "n" }"#,
            "(calls or takes) and writes",
            EdgeClass::Group,
        ),
        (
            r#""a" { refs and not (calls or writes) }"#,
            "refs and not (calls or writes)",
            EdgeClass::Group,
        ),
    ] {
        let r = child(q);
        let pair = r
            .expr()
            .pair()
            .unwrap_or_else(|| panic!("{q}: a pair expression"));
        assert_eq!(pair.class(), class, "{q}");
        assert_eq!(r.written().as_deref(), Some(written), "{q}");
    }
    // A test of one row runs as that row test: `calls and refs` is `calls`,
    // and nothing changes for words joined with `or`.
    let calls = Edge::references(RefTest::stating(Roles::CALL).unwrap());
    let r = child(r#""a" { calls and refs "x" }"#);
    assert!(r.expr().pair().is_none());
    assert_eq!(r.expr().row_test(), calls);
    assert_eq!(r.written().as_deref(), Some("calls and refs"));
    let r = child(r#""a" { calls or writes "x" }"#);
    assert!(r.expr().pair().is_none());
    assert_eq!(r.written().as_deref(), Some("calls or writes"));
    // A `context` line holds the expression for its block, and a statement's
    // own word replaces it.
    let ast = parse(r#""a" { context refs and not calls; "b" { "c" } ; calls "d" }"#).unwrap();
    let top = ast.scope().statements().next().unwrap();
    let below: Vec<_> = top.children().collect();
    let b = below
        .iter()
        .find(|s| s.command().name() == "\"b\"")
        .unwrap();
    assert_eq!(
        b.relationship().written().as_deref(),
        Some("refs and not calls")
    );
    assert!(b.edge_expr().pair().is_some());
    let c = b.children().next().unwrap();
    assert_eq!(
        c.relationship().written().as_deref(),
        Some("refs and not calls")
    );
    let d = below
        .iter()
        .find(|s| s.command().name().contains("\"d\""))
        .unwrap();
    assert_eq!(d.edge_expr().row_test(), calls);
}

/// A CONJUNCTION NO PAIR CAN MAKE TRUE IS REFUSED, in the owner's texts,
/// also as one disjunct of a larger expression; the reason is the
/// classifier's (`Conj::never_true_because`).
#[test]
fn a_conjunction_no_pair_can_make_true_is_refused_with_its_reason() {
    for (q, expected) in [
        (
            r#"func { calls and not refs "kfree" }"#,
            "`calls and not refs` can never match: a call is a reference. Keep one of them",
        ),
        (
            r#""a" { calls and not calls }"#,
            "`calls and not calls` can never match: no pair has a call between its two and \
             none. Keep one of them",
        ),
        (
            r#""a" { not has and not refs and not declares and not holds }"#,
            "`not has and not refs and not declares and not holds` can never match: these \
             are all the ways two symbols relate. Remove one of them",
        ),
        // The word as written, `reads` for the take bit; one disjunct.
        (
            r#""a" { has or (reads and not refs) }"#,
            "`reads and not refs` can never match: a read is a reference. Keep one of them",
        ),
        (
            r#""a" { writes and not writes }"#,
            "`writes and not writes` can never match: no pair has a write between its two \
             and none. Keep one of them",
        ),
        (
            r#""a" { not (has or refs or declares or holds) }"#,
            "`not (has or refs or declares or holds)` can never match: these are all the ways \
             two symbols relate. Remove one of them",
        ),
        // Under `not`: `not (calls or not calls)` is `not calls and calls`.
        (
            r#""a" { refs and not (calls or not calls) }"#,
            "`calls and not calls` can never match: no pair has a call between its two and \
             none. Keep one of them",
        ),
        // The fourth way, which no text of the owner's names.
        (
            r#""a" { refs and not calls and not writes and not takes }"#,
            "`refs and not calls and not writes and not takes` can never match: a reference \
             states `calls`, `writes` or `takes`, or states none and leaves each of them \
             unknown. Remove one of them",
        ),
    ] {
        let err = parse_err(q);
        assert!(err.contains(expected), "{q}: {err}");
    }
}

/// A conjunction the normal form makes by distributing `and` over `or` is
/// not one written, and is not refused: `(calls or has) and not calls` is
/// `has and not calls`.
#[test]
fn a_conjunction_the_normal_form_makes_is_not_refused() {
    let ast = parse(r#""a" { (calls or has) and not calls }"#).unwrap();
    let top = ast.scope().statements().next().unwrap();
    let child = top.children().next().unwrap();
    assert!(child.edge_expr().pair().is_some());
}

/// `not (not calls)` is refused by the rule in use for `not not`; `not not
/// calls` already was.
#[test]
fn a_double_negation_of_a_relationship_is_refused_as_any_other() {
    for q in [
        r#""a" { refs and not (not calls) }"#,
        r#""a" { not not calls }"#,
    ] {
        let err = parse_err(q);
        assert!(
            err.contains("double negation: `not not` cancels itself — remove both"),
            "{q}: {err}"
        );
    }
}

#[test]
fn a_relationship_and_a_predicate_are_written_side_by_side() {
    // One expression is over predicates or over relationship words.  Joined
    // by `and`, a test and a word are the two side by side.
    for (q, expected) in [
        (
            r#"{ func and has "x" }"#,
            "`func` is a type, `has` a relationship: write them side by side: \
             `has func`",
        ),
        (
            r#"{ func and calls "x" }"#,
            "`func` is a type, `calls` a relationship: write them side by side: \
             `calls func`",
        ),
        // A relationship under `not` keeps it (unit PA1: `not calls` is a
        // relationship expression of its own).
        (
            r#""a" { func and not calls }"#,
            "`func` is a type, `calls` a relationship: write them side by side: \
             `not calls func`",
        ),
        (
            r#""a" { refs and not calls and func }"#,
            "`func` is a type, `refs` a relationship: write them side by side: \
             `refs and not calls func`",
        ),
    ] {
        let err = parse_err(q);
        assert!(err.contains(expected), "{q}: {err}");
    }
    // Joined by `or`, a test on the row (`DECISIONS.md` §4b): not supported
    // yet, offering both spellings, `W T` for a child that is both and two
    // statements for either.
    let or = |expr: &str, tests: &str, words: &str, both: &str, either: &str| {
        format!(
            "`{expr}` joins a test and a relationship word with `or`, which is not supported \
             yet: it would keep a child that `{tests}` selects or that is reached by \
             `{words}`. For a child that is both, write `{both}`; for either, write two \
             statements: `{either}`"
        )
    };
    for (q, expected) in [
        (
            r#"{ func or calls "x" }"#,
            or(
                "func or calls",
                "func",
                "calls",
                r#"calls func "x""#,
                r#"func "x"; calls "x""#,
            ),
        ),
        (
            r#"{ calls or func "x" }"#,
            or(
                "calls or func",
                "func",
                "calls",
                r#"calls func "x""#,
                r#"func "x"; calls "x""#,
            ),
        ),
        (
            r#"{ func or data or calls or holds "x" }"#,
            or(
                "func or data or calls or holds",
                "func or data",
                "calls or holds",
                r#"calls or holds func or data "x""#,
                r#"func or data "x"; calls or holds "x""#,
            ),
        ),
        (
            r#"{ "foo" or calls }"#,
            or(
                r#""foo" or calls"#,
                r#""foo""#,
                "calls",
                r#"calls "foo""#,
                r#""foo"; calls"#,
            ),
        ),
        (
            r#"{ project("p") or holds "x" }"#,
            or(
                r#"project("p") or holds"#,
                r#"project("p")"#,
                "holds",
                r#"holds project("p") "x""#,
                r#"project("p") "x"; holds "x""#,
            ),
        ),
    ] {
        let err = parse_err(q);
        assert!(err.contains(&expected), "{q}: {err}");
    }

    // What is not a predicate either says so itself.
    let err = parse_err(r#"{ unnest or calls "x" }"#);
    assert!(err.contains("`unnest` is a traversal mode"), "{err}");
    let err = parse_err(r#"{ @l or calls "x" }"#);
    assert!(err.contains("`@l` labels its statement"), "{err}");
    // A relationship word takes no arguments, in an expression as outside.
    let err = parse_err(r#"{ calls("x") or has "x" }"#);
    assert!(err.contains("takes no positional arguments"), "{err}");
}

#[test]
fn a_relationship_word_stands_anywhere_in_its_statement() {
    // A term acts on the statement it is written in; where it stands among
    // the other terms means nothing.  (What each order ANSWERS is the same:
    // `a_relationship_word_acts_on_its_statement_wherever_it_stands`.)
    for q in [
        r#"func { calls "x" }"#,
        r#"func { calls "x" }"#,
        r#""a" func { has "x" }"#,
        r#"func "a" { has "x" }"#,
        r#"func or data { calls or holds "x" }"#,
        r#"project("p") func or data { calls or holds "x" }"#,
        r#"@l "a" { has "x" }"#,
        r#"@l "a" { has "x" }"#,
    ] {
        parse(q).unwrap_or_else(|e| panic!("`{}` failed to parse: {}", q, e));
    }
}

/// How each statement below the first top-level one is reached from its
/// parent, outermost first, following first children: the words, or `-`
/// for the bare scope.
fn edges_down(q: &str) -> Vec<String> {
    let ast = parse(q).unwrap_or_else(|e| panic!("`{}` failed to parse: {}", q, e));
    let mut edges = Vec::new();
    let mut statement = ast.scope().statements().next();
    while let Some(s) = statement {
        let child = s.scope().statements().next();
        if let Some(child) = &child {
            edges.push(
                child
                    .relationship()
                    .written()
                    .unwrap_or_else(|| "-".to_string()),
            );
        }
        statement = child;
    }
    edges
}

/// The filters each statement of the first top-level tree runs under,
/// outermost first.
fn filters_down(q: &str) -> Vec<Vec<String>> {
    let ast = parse(q).unwrap_or_else(|e| panic!("`{}` failed to parse: {}", q, e));
    let mut all = Vec::new();
    let mut statement = ast.scope().statements().next();
    while let Some(s) = statement {
        all.push(s.command().filters().map(|f| format!("{}", f)).collect());
        statement = s.scope().statements().next();
    }
    all
}

#[test]
fn a_relationship_word_governs_the_statement_it_is_written_in() {
    // A WORD SAYS HOW ITS STATEMENT IS REACHED FROM ITS PARENT.  The
    // statements below wrote none, so each is reached by the bare scope.
    for word in [
        "has", "refs", "declares", "holds", "calls", "writes", "takes", "reads",
    ] {
        assert_eq!(
            edges_down(&format!(r#""a" {{ {word} "b" {{ "c" {{ "d" }} }} }}"#)),
            vec![word, "-", "-"],
            "{word}"
        );
    }
    assert_eq!(
        edges_down(r#""a" { calls or holds "b" { "c" } }"#),
        vec!["calls or holds", "-"]
    );
}

#[test]
fn a_context_line_holds_a_relationship_for_its_block() {
    // A `context` LINE HOLDS ITS RELATIONSHIP FOR EVERY STATEMENT OF ITS
    // BLOCK, at any depth, wherever it stands among the block's statements...
    for q in [
        r#""a" { context calls; "b" { "c" { "d" } } }"#,
        r#""a" { "b" { "c" { "d" } }; context calls }"#,
    ] {
        assert_eq!(edges_down(q), vec!["calls", "calls", "calls"], "{q}");
    }
    assert_eq!(
        edges_down(r#""a" { context calls or holds; "b" { "c" } }"#),
        vec!["calls or holds", "calls or holds"]
    );
    // ...A STATEMENT'S OWN WORD REPLACES IT FOR THAT STATEMENT ONLY...
    assert_eq!(
        edges_down(r#""a" { context calls; "b" { "c" { holds "d" { "e" } } } }"#),
        vec!["calls", "calls", "holds", "calls"]
    );
    // ...AND A NEARER LINE FOR ITS BLOCK.
    assert_eq!(
        edges_down(r#""a" { context calls; "b" { context holds; "c" { "d" } } }"#),
        vec!["calls", "holds", "holds"]
    );
    // It is not the owner's: the owner of the braces is reached as it says.
    assert_eq!(
        edges_down(r#""p" { has "a" { context calls; "b" } }"#),
        vec!["has", "calls"]
    );
    // Braces that hold only `context` lines are empty braces.
    assert_eq!(edges_down(r#""a" { context calls }"#), vec!["calls"]);
}

#[test]
fn a_context_line_holds_a_type_filter_for_its_block() {
    // A `context` LINE HOLDS ITS TYPE FILTER FOR EVERY STATEMENT OF ITS
    // BLOCK, wherever it stands among them; a statement's own type replaces
    // it for that statement only.  (Each row: the filters of every statement
    // from the first down.)
    let data = "TypeSelector(data)";
    let func = "TypeSelector(function)";
    let either = "Compound((func or field))";
    for (query, expected) in [
        (
            r#"data { context data; { "x" } }"#,
            vec![vec![data], vec![data], vec![data]],
        ),
        (
            r#"data { { "x" }; context data }"#,
            vec![vec![data], vec![data], vec![data]],
        ),
        (
            r#"func "foo" { context func; data { "x" } }"#,
            vec![vec![func], vec![data], vec![func]],
        ),
        (
            r#"func or method { context func or method; { "x" } }"#,
            vec![vec![either], vec![either], vec![either]],
        ),
        // Not for the owner of the braces.
        (
            r#""foo" { context data; { "x" } }"#,
            vec![vec![], vec![data], vec![data]],
        ),
        // A nearer line replaces it for its block.
        (
            r#""foo" { context func; data { context data; { "x" } } }"#,
            vec![vec![], vec![data], vec![data], vec![data]],
        ),
    ] {
        let expected: Vec<Vec<String>> = expected
            .into_iter()
            .map(|filters| filters.into_iter().map(str::to_string).collect())
            .collect();
        assert_eq!(filters_down(query), expected, "{query}");
    }
    // Without the line a type word stays in its statement.
    assert_eq!(
        filters_down(r#"data { { "x" } }"#)[1..],
        [Vec::<String>::new(), Vec::new()]
    );
    // A relationship and a type on one line, each its own kind.
    let both = r#""a" { context has data; { "x" } }"#;
    assert_eq!(edges_down(both), vec!["has", "has"]);
    assert_eq!(
        filters_down(both)[1..],
        [vec![data.to_string()], vec![data.to_string()]]
    );
    // A named type is a name, and a name cannot be put in a context.
    assert!(parse_err(r#""p" { context func("a"); { "x" } }"#)
        .contains("a name cannot be put in a context"));
}

/// `inherit` is no word of the language: what it once spelled is a `context`
/// line, and the words it was spelled with stay what they are everywhere
/// else.
#[test]
fn inherit_is_no_word() {
    for q in [
        r#""a" inherit { has "b" }"#,
        r#""a" { calls inherit(relationship) "b" }"#,
        r#"data inherit(type) { "b" }"#,
    ] {
        let err = parse_err(q);
        assert!(
            err.contains("`inherit` is not a word of the language"),
            "{q}: {err}"
        );
    }
    for q in [
        r#"type("relationship") { "x" }"#,
        r#""inherit" { "x" }"#,
        r#"@inherit "a"; #inherit { "x" }"#,
    ] {
        parse(q).unwrap_or_else(|e| panic!("`{}` failed to parse: {}", q, e));
    }
}

#[test]
fn two_relationship_words_are_joined_with_or() {
    // Two relationship expressions side by side are refused, with both ways
    // to join them (one expression per kind).
    for (q, and, or) in [
        (
            r#"field("slot") { has holds }"#,
            "`has and holds`",
            "`has or holds`",
        ),
        (
            r#""caller" { calls writes }"#,
            "`calls and writes`",
            "`calls or writes`",
        ),
        (
            r#""caller" { calls or has (holds) }"#,
            "`(calls or has) and (holds)`",
            "`calls or has or (holds)`",
        ),
        // Apart, they are still two.
        (r#"{ has "a" refs }"#, "`has and refs`", "`has or refs`"),
    ] {
        let err = parse_err(q);
        assert!(
            err.contains("two relationship expressions side by side")
                && err.contains(and)
                && err.contains(or),
            "{q}: {err}"
        );
    }
}

// ---------------------------------------------------------------------------
// What is carried, and what is not
// ---------------------------------------------------------------------------

#[test]
fn a_relationship_reaches_below_only_from_a_context_line() {
    // A WORD SAYS HOW ITS STATEMENT IS REACHED; A `context` LINE SAYS IT FOR
    // EVERY STATEMENT OF ITS BLOCK.  The same wherever the words stand.
    for (query, edges) in [
        (r#""a" { has "b" { "c" } }"#, vec!["has", "-"]),
        (r#""a" { "b" has { "c" } }"#, vec!["has", "-"]),
        (
            r#""a" { refs or has "b" { "c" } }"#,
            vec!["refs or has", "-"],
        ),
        (r#""a" { context has; "b" { "c" } }"#, vec!["has", "has"]),
        (r#""a" { "b" { "c" }; context has }"#, vec!["has", "has"]),
        (
            r#""a" { context refs or has; "b" { "c" } }"#,
            vec!["refs or has", "refs or has"],
        ),
        (
            r#""a" { has "b" { context refs; "c" } }"#,
            vec!["has", "refs"],
        ),
    ] {
        assert_eq!(edges_down(query), edges, "{query}");
    }
    // A `CONTEXT` LINE AT THE TOP LEVEL HOLDS FOR EVERY STATEMENT OF THE
    // QUERY.
    parse(r#"context has; "a" { "b" { "c" } }"#).unwrap();
    parse(r#"context func; "a" { "b" }"#).unwrap();
}

#[test]
fn a_type_reaches_below_only_from_a_context_line() {
    for q in [
        r#"func { context func; { "x" } }"#,
        r#"data(g"a*", match="contains") { context data; { "x" } }"#,
    ] {
        let carried = filters_down(q);
        assert!(!carried[2].is_empty(), "{q}: {carried:?}");
    }
    for q in [r#"data { { "x" } }"#, r#"func("a") { { "x" } }"#] {
        let carried = filters_down(q);
        assert!(carried[2].is_empty(), "{q}: {carried:?}");
    }

    // A relationship is a word and a type word takes no argument that
    // carries it: neither has a parameterised spelling.
    for q in [
        r#""a" derive(type="has") { "b" }"#,
        r#"func(inherit=true) { "x" }"#,
        r#"func("a", inherit=false) { "x" }"#,
        r#"has(inherit=true) { "x" }"#,
    ] {
        assert!(parse(q).is_err(), "`{q}` must not parse");
    }
}
