use crate::parser::parse;

#[test]
fn parse_query() {
    const QUERY: &str = r#""a""#;
    let ast = parse(QUERY).unwrap();

    let statements: Vec<_> = ast.scope().statements().collect();
    assert_eq!(statements.len(), 1);
    let statement = &statements[0];

    let _verb = statement.command();
    let scope = statement.scope();

    let statements: Vec<_> = scope.statements().collect();
    assert_eq!(statements.len(), 0);

    println!("{:?}", ast);
    // assert_eq!(
    //     format!("{:?}", ast),
    //     r#"GlobalStatement { command: Command { verbs: [UnitVerb] }, scope: DefaultScope(RefCell { value: [DefaultStatement { command: Command { verbs: [UnitVerb, ChildrenVerb, NameSelector { name: "a" }] }, scope: EmptyScope }] }) }"#
    // );
}

#[test]
fn parse_parent_query() {
    const QUERY: &str = r#"{"a"}"#;
    let ast = parse(QUERY).unwrap();
    println!("{:?}", ast);
    // assert_eq!(
    //     format!("{:?}", ast),
    //     r#"GlobalStatement { command: Command { verbs: [UnitVerb] }, scope: DefaultScope(RefCell { value: [DefaultStatement { command: Command { verbs: [UnitVerb, ChildrenVerb] }, scope: DefaultScope(RefCell { value: [DefaultStatement { command: Command { verbs: [UnitVerb, ChildrenVerb, NameSelector { name: "a" }] }, scope: EmptyScope }] }) }] }) }"#
    // );
}

#[test]
fn parse_child_query() {
    const QUERY: &str = r#""a"{}"#;
    let ast = parse(QUERY).unwrap();
    println!("{:?}", ast);
    // assert_eq!(
    //     format!("{:?}", ast),
    //     r#"GlobalStatement { command: Command { verbs: [UnitVerb] }, scope: DefaultScope(RefCell { value: [DefaultStatement { command: Command { verbs: [UnitVerb, ChildrenVerb, NameSelector { name: "a" }] }, scope: DefaultScope(RefCell { value: [DefaultStatement { command: Command { verbs: [UnitVerb, ChildrenVerb] }, scope: EmptyScope }] }) }] }) }"#
    // );
}

#[test]
fn parse_unit_verb() {
    const QUERY: &str = r#"ignore(package="k8s.io/klog");; "a""#;
    let ast = parse(QUERY).unwrap();
    println!("{:?}", ast);
}

// === Newline-as-separator tests ===

#[test]
fn newline_separates_statements() {
    let ast = parse("\"a\"\n\"b\"").unwrap();
    assert_eq!(ast.scope().statements().count(), 2);
}

#[test]
fn same_line_is_single_statement() {
    let ast = parse("\"a\" func").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn scope_on_same_line_attaches() {
    let ast = parse("\"a\" {\n\"b\"\n}").unwrap();
    let stmts: Vec<_> = ast.scope().statements().collect();
    assert_eq!(stmts.len(), 1);
    assert_eq!(stmts[0].scope().statements().count(), 1);
}

#[test]
fn newline_before_scope_splits() {
    let ast = parse("\"a\"\n{\"b\"}").unwrap();
    assert_eq!(ast.scope().statements().count(), 2);
}

#[test]
fn newlines_in_parens() {
    let ast = parse("func(\n\"name\"\n)").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn windows_line_endings() {
    let ast = parse("\"a\"\r\n\"b\"").unwrap();
    assert_eq!(ast.scope().statements().count(), 2);
}

#[test]
fn carriage_return_only() {
    let ast = parse("\"a\"\r\"b\"").unwrap();
    assert_eq!(ast.scope().statements().count(), 2);
}

#[test]
fn multiple_empty_lines() {
    let ast = parse("\"a\"\n\n\n\"b\"").unwrap();
    assert_eq!(ast.scope().statements().count(), 2);
}

#[test]
fn semicolons_still_work() {
    let ast = parse("\"a\";\"b\"").unwrap();
    assert_eq!(ast.scope().statements().count(), 2);
}

#[test]
fn mixed_separators() {
    let ast = parse("\"a\";\n\"b\"\n\"c\"").unwrap();
    assert_eq!(ast.scope().statements().count(), 3);
}

#[test]
fn leading_trailing_newlines() {
    let ast = parse("\n\n\"a\"\n\n").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn multiline_comment_does_not_separate() {
    let ast = parse("\"a\" /* comment\nstill comment */ func").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

// === preamble scope syntax parsing tests ===

#[test]
fn preamble_scope_parses() {
    let ast = parse("preamble {\nignore(package=\"foo\")\n}\n\"bar\"").unwrap();
    assert_eq!(ast.scope().statements().count(), 2);
}

#[test]
fn preamble_inline_parses() {
    let ast = parse("preamble ignore(package=\"foo\")\n\"bar\"").unwrap();
    assert_eq!(ast.scope().statements().count(), 2);
}

#[test]
fn preamble_scope_multiple_verbs() {
    let ast = parse("preamble {\nignore(package=\"foo\")\nignore(package=\"bar\")\n}").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn preamble_scope_single_line() {
    let ast = parse("preamble { ignore(package=\"foo\") }\n\"bar\"").unwrap();
    assert_eq!(ast.scope().statements().count(), 2);
}

#[test]
fn preamble_alone_is_noop() {
    let ast = parse("preamble\n\"bar\"").unwrap();
    assert_eq!(ast.scope().statements().count(), 2);
}

#[test]
fn preamble_scope_with_semicolons() {
    let ast =
        parse("preamble { ignore(package=\"foo\"); ignore(package=\"bar\") }\n\"baz\"").unwrap();
    assert_eq!(ast.scope().statements().count(), 2);
}

#[test]
fn preamble_rejects_a_selector() {
    // Issue #19: the name used to be swallowed — redirected into the global
    // context, where it selects nothing — and the query ran as though it had
    // never been written.
    let err = parse("preamble project(\"p\") \"main\"\n\"bar\"").unwrap_err();
    let msg = format!("{}", err);
    assert!(
        msg.contains("preamble cannot select"),
        "expected a preamble-selector error, got: {msg}"
    );
}

#[test]
fn preamble_scope_rejects_a_selector() {
    // Same rule inside the scope form: `derive` carries the redirection down.
    let err = parse("preamble {\nignore(package=\"foo\")\nsearch(\"xyz\")\n}").unwrap_err();
    let msg = format!("{}", err);
    assert!(
        msg.contains("preamble cannot select"),
        "expected a preamble-selector error, got: {msg}"
    );
}

#[test]
fn preamble_keeps_constraints_and_directives() {
    // What a preamble is FOR must keep parsing: filters — including the NAME
    // filters, which scope every statement instead of selecting on their own
    // — a bare type selector, and the modifier verbs, which are selectors
    // that never originate a row.
    for query in [
        "preamble project(\"p\") ignore(\"builtin\")\n\"bar\"",
        "preamble filter(\"type\", \"func\")\n\"bar\"",
        "preamble filter(\"compound_name\", \"test\", inherit=true)\n\"bar\"",
        "preamble filter(\"exact_name\", \"foo\")\n\"bar\"",
        "preamble func\n\"bar\"",
        "preamble unnest\n\"bar\"",
    ] {
        assert!(parse(query).is_ok(), "must still parse: {query}");
    }
}

#[test]
fn preamble_rejects_every_selecting_form() {
    // The rule is one rule, not a list of special cases: a verb that both
    // selects and anchors is a statement's reason to exist, and a preamble is
    // not a statement.  Every spelling of "originates rows" is refused.
    for query in [
        "preamble all\n\"bar\"",
        "preamble g\"foo*\"\n\"bar\"",
        "preamble func(\"foo\")\n\"bar\"",
        "preamble loc(\"/main.c\", 1)\n\"bar\"",
        "preamble layer { }\n\"bar\"",
    ] {
        let msg = format!("{}", parse(query).unwrap_err());
        assert!(
            msg.contains("preamble cannot select"),
            "expected a preamble-selector error for {query}, got: {msg}"
        );
    }
}

#[test]
fn preamble_rejects_a_selecting_expression() {
    // The compound-expression builder carries the same guard, keyed on the
    // expression's own anchor rather than on any single atom.
    let msg = format!(
        "{}",
        parse("preamble (\"a\" or \"b\")\n\"bar\"").unwrap_err()
    );
    assert!(
        msg.contains("this expression selects, and a preamble cannot select"),
        "expected an expression-selector error, got: {msg}"
    );
}

#[test]
fn preamble_rejects_label_plumbing() {
    // A label names ONE statement's result set, and "every statement" is not
    // one result set — so neither half of the plumbing has a reading here.
    // `use` is a selector but not an anchor and `label` is neither, so the
    // selector test above misses both; what rules them out is their class.
    // Until that check existed they were swallowed exactly as the selectors
    // once were: `preamble #x` ran as though it had never been written,
    // undefined label and all.
    for query in [
        "preamble @x\n\"bar\"",
        "preamble @@x\n\"bar\"",
        "preamble #x\n\"bar\"",
        "preamble label(\"x\")\n\"bar\"",
        "preamble use(\"x\")\n\"bar\"",
        "preamble { @x }\n\"bar\"",
    ] {
        let msg = format!("{}", parse(query).unwrap_err());
        assert!(
            msg.contains("label plumbing"),
            "expected a binding error for {query}, got: {msg}"
        );
    }
}

#[test]
fn preamble_may_repeat_at_any_top_level_position() {
    // A preamble is a directive, not a header: nothing caps how many a query
    // opens or where they sit among the top-level statements.  Each one
    // configures the statements that follow it.
    for query in [
        // Two directives, then a statement.
        "preamble project(\"p\")\npreamble ignore(package=\"q\")\n\"bar\"",
        // A directive between statements — the shape that used to be
        // rejected outright as "this component selects nothing".
        "\"bar\"\npreamble project(\"p\")\n\"baz\"",
        // A trailing directive, configuring nothing.
        "\"bar\"\npreamble project(\"p\")",
        // Both spellings, repeated and mixed.
        "preamble { ignore(package=\"f\") }\npreamble { ignore(package=\"g\") }\n\"bar\"",
        "preamble project(\"p\")\npreamble { ignore(package=\"g\") }\n\"bar\"",
        // The same dimension written twice — the later write replaces.
        "preamble filter(\"type\", \"func\")\npreamble filter(\"compound_name\", \"x\")\n\"bar\"",
    ] {
        assert!(parse(query).is_ok(), "must parse: {query}");
    }
}

#[test]
fn preamble_must_be_a_top_level_statement() {
    // Inside a scope, "applies to every statement" has no reading — so the
    // directive is refused rather than silently narrowed to the block.
    for query in [
        "\"a\" { preamble project(\"p\") }",
        "\"a\" { \"b\" { preamble } }",
        "{ preamble }",
    ] {
        let msg = format!("{}", parse(query).unwrap_err());
        assert!(
            msg.contains("must be a top-level statement"),
            "expected a placement error for {query}, got: {msg}"
        );
    }
}

#[test]
fn preamble_cannot_nest_inside_a_preamble() {
    // Once a preamble is in effect its verbs are redirected to the global
    // context, so a second `preamble` is handed that context and finds no
    // predecessor.  That case used to `panic!("Expected to have global
    // context")` — parsing untrusted input must never abort the process.
    for query in [
        "preamble preamble",
        "preamble { preamble }",
        "preamble ignore(package=\"f\") preamble",
        "preamble { ignore(package=\"f\")\npreamble }",
    ] {
        let msg = format!("{}", parse(query).unwrap_err());
        assert!(
            msg.contains("cannot appear inside another"),
            "expected a nesting error for {query}, got: {msg}"
        );
    }
}

// === Multi-line argument list tests ===

#[test]
fn multiline_positional_args() {
    // `filter`, not `func`: this is about the argument LIST spanning lines,
    // and `func` reads exactly one name — a second positional is now a verb
    // error, which would test the wrong thing.
    let ast = parse("filter(\n\"exact_name\",\n\"a\"\n)").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn multiline_named_args() {
    let ast = parse("ignore(\npackage=\"foo\"\n)").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn label_shortcut_parses() {
    let ast = parse("@foo").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn inherit_label_shortcut_parses() {
    let ast = parse("@@foo").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn use_shortcut_parses() {
    let ast = parse("#foo").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn label_shortcut_with_scope() {
    let ast = parse(r#"@foo "a" { "b" }"#).unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn bare_verb_with_args() {
    let ast = parse(r#"func("main")"#).unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn bare_verb_no_args() {
    let ast = parse("preamble").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn line_comment() {
    let ast = parse("\"a\" // this is a comment\n\"b\"").unwrap();
    assert_eq!(ast.scope().statements().count(), 2);
}

#[test]
fn line_comment_at_end() {
    let ast = parse("\"a\" // trailing comment").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

// === Underscore as UnitVerb tests ===

#[test]
fn underscore_is_unit_verb() {
    let ast = parse(r#""foo" { _ {} }"#).unwrap();
    let stmts: Vec<_> = ast.scope().statements().collect();
    assert_eq!(stmts.len(), 1);
    assert_eq!(stmts[0].scope().statements().count(), 1);
}

#[test]
fn underscore_alone() {
    let ast = parse("_").unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn underscore_with_verbs() {
    let ast = parse(r#"_ "bar""#).unwrap();
    assert_eq!(ast.scope().statements().count(), 1);
}

#[test]
fn underscore_equivalent_to_bare_scope() {
    // Both `_ {}` and `{}` parse as a single top-level statement with an empty scope
    let with_underscore = parse("_ {}").unwrap();
    let bare_scope = parse("{}").unwrap();
    let us: Vec<_> = with_underscore.scope().statements().collect();
    let bs: Vec<_> = bare_scope.scope().statements().collect();
    assert_eq!(us.len(), 1);
    assert_eq!(bs.len(), 1);
}

#[test]
fn extra_semicolons_do_not_create_statements() {
    let ast = parse(r#""foo" { "bar" ; ; ; ; ; }"#).unwrap();
    let stmts: Vec<_> = ast.scope().statements().collect();
    assert_eq!(stmts.len(), 1); // just "foo" + scope
    assert_eq!(stmts[0].scope().statements().count(), 1); // just "bar"
}

/// Anchor classification: parse a one-statement query and report whether its
/// command is anchored (eligible to drive execution).
#[cfg(test)]
fn first_statement_anchored(query: &str) -> bool {
    let ast = parse(query).unwrap();
    let statements: Vec<_> = ast.scope().statements().collect();
    assert!(!statements.is_empty(), "query must parse to a statement");
    statements[0].command().is_anchored()
}

#[test]
fn anchor_classification_table() {
    // Anchored: name predicates in any form.
    assert!(first_statement_anchored(r#""foo""#));
    assert!(first_statement_anchored(r#"g"foo*""#));
    assert!(first_statement_anchored(r#"func("foo")"#));
    assert!(first_statement_anchored(
        r#"all where filter("exact_name", "foo")"#
    ));
    assert!(first_statement_anchored(
        r#"filter("compound_name", "a::b")"#
    ));
    // Anchored: `select`, the bindness verb, carries the All anchor.
    assert!(first_statement_anchored("all"));
    assert!(first_statement_anchored("all where func"));
    // Anchored: content and location predicates.
    assert!(first_statement_anchored(r#"search("needle")"#));
    assert!(first_statement_anchored(r#"loc("main.c", 1)"#));
    // Pure constraints: type predicates, project, bare select.
    assert!(!first_statement_anchored("func"));
    assert!(!first_statement_anchored(r#"project("linux")"#));
    assert!(!first_statement_anchored(r#"func project("linux")"#));
    assert!(!first_statement_anchored(r#"filter("type", "func")"#));
    // An anchor anywhere in the verb bag anchors the whole statement.
    assert!(first_statement_anchored(r#"func "foo""#));
    assert!(first_statement_anchored(r#"project("linux") "foo""#));
}

// === Primitive literals: integers and booleans ===

#[test]
fn bare_literals_are_not_selectors() {
    // Literals live in argument position only.  A bare `42` or `true` in
    // statement position is a mistake, not a name — `"42"` is how you name a
    // symbol called 42 — so `plain_filter` takes a string, never a `value`.
    for query in ["42", "-7", "true", "false", "!42", "!true"] {
        assert!(
            parse(query).is_err(),
            "a bare literal must not parse as a selector: {query}"
        );
    }
}

#[test]
fn boolean_keywords_do_not_split_longer_words() {
    // `true`/`false` are keywords only where the word ends, mirroring the
    // !XID_CONTINUE guard on or/and/not.  `truthy` is not `true` followed by
    // garbage; it is not a value at all.
    for query in [
        r#"filter("type", "func", inherit=truthy)"#,
        r#"filter("type", "func", inherit=falsey)"#,
    ] {
        assert!(parse(query).is_err(), "must not parse: {query}");
    }
}

#[test]
fn integer_literals_must_fit_in_64_bits() {
    // Both signs go through the same `integer` rule, so both overflow the
    // same way — and the message says which literal, not "expected ...".
    for query in [
        r#"search("abc", limit=99999999999999999999)"#,
        r#"search("abc", limit=-99999999999999999999)"#,
    ] {
        let err = parse(query).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("does not fit in a 64-bit integer"),
            "expected an out-of-range error for {query}, got: {msg}"
        );
    }
}

#[test]
fn a_bare_word_in_value_position_names_every_value_type() {
    // pest lists the rules that could have matched, and a SILENT rule never
    // appears there.  With `quoted_string` silent, `case=smart` was told it
    // could write a glob string, an integer or a boolean — everything except
    // the plain string it meant.
    let err = parse(r#"search("x", case=smart)"#).unwrap_err();
    let msg = format!("{err}");
    for want in ["a quoted string", "an integer", "a boolean"] {
        assert!(msg.contains(want), "expected {want:?} in: {msg}");
    }
}

#[test]
fn whitespace_may_surround_a_named_argument_equals() {
    // `named_argument` was compound-atomic, so `limit = 5` was a parse error.
    // Quoted values hid that; a bare integer invites the spacing.
    for query in [
        r#"search("abc", limit = 5)"#,
        r#"search("abc", limit =5)"#,
        r#"search("abc", limit= 5)"#,
        r#"filter("type", "func", inherit = true)"#,
        r#"ignore("a", package = "p")"#,
        r#"func limits(symbols=200)"#,
        r#"func limits(symbols = 200, listing = 50)"#,
        r#"mod("amdgpu") { func limits(listing=100, inherit=false) }"#,
    ] {
        assert!(parse(query).is_ok(), "must parse: {query}");
    }
}

#[test]
fn unknown_arguments_are_rejected_not_swallowed() {
    // Every verb declares its signature.  A typo used to run as though it had
    // never been written, so the query quietly answered a different question.
    for (query, needle) in [
        (r#"func("a", bogus=1)"#, "unknown argument 'bogus'"),
        (r#"project("p", bogus=1)"#, "takes no named arguments"),
        (r#"ignore("a", bogus=1)"#, "unknown argument 'bogus'"),
        (
            r#"filter("exact_name", "a", bogus=1)"#,
            "unknown argument 'bogus'",
        ),
        (r#"search("abc", limt=1)"#, "unknown argument 'limt'"),
        (r#"unnest(bogus=1)"#, "takes no named arguments"),
        // Surplus positionals are swallowed the same way and are rejected too.
        (r#"func("a", "b")"#, "takes at most 1 positional"),
        (r#"project("a", "b")"#, "takes at most 1 positional"),
        (r#"all("a")"#, "takes no positional arguments"),
        (r#"limits(symbol=1)"#, "unknown argument 'symbol'"),
        (r#"limits(symbols=1, bogus=2)"#, "unknown argument 'bogus'"),
        (
            r#"limits(inherit=true)"#,
            "at least one of 'symbols' or 'listing'",
        ),
    ] {
        let err = parse(query).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains(needle),
            "expected {needle:?} for {query}: {msg}"
        );
    }
}

#[test]
fn a_name_argument_type_error_names_the_verb() {
    // Name arguments are a plain string OR a `g"..."` glob, so they bypass
    // the string accessor — but they still go through `Args`, so the error
    // identifies the verb and slot like every other one.
    let err = parse(r#"func(42)"#).unwrap_err();
    let msg = format!("{err}");
    assert!(
        msg.contains("func: argument 1 (name) expects a string, found the integer 42"),
        "got: {msg}"
    );

    // A glob that fails validation keeps its own explanation, prefixed.
    let err = parse(r#"file(g"*")"#).unwrap_err();
    let msg = format!("{err}");
    assert!(msg.contains("file: argument 1 (name):"), "got: {msg}");
    assert!(msg.contains("literal"), "got: {msg}");
}

// === Nesting depth ===
//
// A query nested deeper than `MAX_NESTING_DEPTH` is a parse error.  Before
// the limit it was a stack overflow, in pest's parser or in the tree builder
// behind it, and a stack overflow aborts the process: every "huge" case below
// killed the whole test binary (`thread ... has overflowed its stack`), which
// is how they were seen to fail.

use crate::parser::MAX_NESTING_DEPTH;

/// `open` written `depth` times, `inside`, `close` written `depth` times.
fn nested(open: &str, inside: &str, close: &str, depth: usize) -> String {
    format!("{}{}{}", open.repeat(depth), inside, close.repeat(depth))
}

/// The error of a query that must be refused for its depth, and nothing else.
fn nesting_error(query: &str) -> pest::error::Error<crate::parser::Rule> {
    let shown: String = query.chars().take(40).collect();
    let err = match parse(query) {
        Ok(_) => panic!("must be refused for its depth: {shown}..."),
        Err(err) => err,
    };
    let message = err.variant.message().to_string();
    assert!(
        message.contains("nested too deeply")
            && message.contains(&format!("at most {MAX_NESTING_DEPTH} levels")),
        "must say the limit, for {shown}...: {message}"
    );
    err
}

#[test]
fn the_grammar_and_the_constant_agree() {
    // The grammar spells the limit itself (`PEEK[63..64]` in askl.pest); this
    // is what ties it to the constant the error message quotes.
    for (open, inside, close) in [("{", "", "}"), ("(", "\"a\"", ")")] {
        let at_the_limit = nested(open, inside, close, MAX_NESTING_DEPTH);
        assert!(
            parse(&at_the_limit).is_ok(),
            "{MAX_NESTING_DEPTH} levels of `{open}` must parse"
        );
        nesting_error(&nested(open, inside, close, MAX_NESTING_DEPTH + 1));
    }
}

#[test]
fn thirty_levels_of_braces_parse() {
    let ast = parse(&nested("\"a\" {", "", "}", 30)).unwrap();
    let mut depth = 0;
    let mut statement = ast.scope().statements().next();
    while let Some(s) = statement {
        depth += 1;
        statement = s.scope().statements().next();
    }
    // Thirty written, and the empty innermost scope holds one statement.
    assert_eq!(depth, 31);
}

#[test]
fn scopes_and_groups_are_counted_together() {
    let half = MAX_NESTING_DEPTH / 2;
    let query = |groups: usize| {
        format!(
            "{}{}{}",
            "\"a\" {".repeat(half),
            nested("(", "\"b\"", ")", groups),
            "}".repeat(half)
        )
    };
    assert!(parse(&query(MAX_NESTING_DEPTH - half)).is_ok());
    nesting_error(&query(MAX_NESTING_DEPTH - half + 1));
}

#[test]
fn a_huge_nest_of_any_kind_is_refused_not_a_crash() {
    // 100 000 levels: far past where each of these overflowed a 2 MiB stack
    // (226 levels of braces, 837 of parentheses, in a debug build).
    const HUGE: usize = 100_000;
    for query in [
        // Closed, and left open: the overflow is on the way down.
        nested("{", "", "}", HUGE),
        "{".repeat(HUGE),
        nested("\"a\" {", "", "}", HUGE),
        "\"a\" {".repeat(HUGE),
        nested("(", "\"a\"", ")", HUGE),
        "(".repeat(HUGE),
        nested("not (", "\"a\"", ")", HUGE),
        nested("\"a\" or (", "\"b\"", ")", HUGE),
        // A group behind a verb's name, which the grammar first tries as the
        // verb's argument list.
        format!(
            "{}func (\n{}",
            "{".repeat(MAX_NESTING_DEPTH),
            nested("(", "\"a\"", ")", HUGE)
        ),
    ] {
        nesting_error(&query);
    }
}

#[test]
fn the_refusal_points_behind_the_bracket_that_went_too_deep() {
    let err = nesting_error(&nested("{", "", "}", MAX_NESTING_DEPTH + 1));
    assert_eq!(
        err.line_col,
        pest::error::LineColLocation::Pos((1, MAX_NESTING_DEPTH + 2))
    );
}

#[test]
fn brackets_that_open_nothing_are_not_counted() {
    // In a string, in a comment, and around a verb's arguments.
    let brackets = "{([".repeat(1000);
    for inside in [
        format!("\"{brackets}\""),
        format!("\"a\" /* {brackets} */"),
        format!("\"a\" // {brackets}\n"),
        "file(\"a\")".to_string(),
    ] {
        let query = nested("{", &inside, "}", MAX_NESTING_DEPTH);
        assert!(parse(&query).is_ok(), "must parse: ...{inside:.40}...");
    }
}

#[test]
fn the_parser_counts_the_brackets_it_opens_not_the_ones_in_the_text() {
    // Why the count is the grammar's own and not a scan of the text ahead of
    // it.  `"/*"*/"` is ONE string, empty, with a comment inside the quotes;
    // read as strings by their quotes alone it is `"/*"`, then `*/`, then a
    // string that opens at the third quote and swallows the `{` behind it.
    // So in the text below such a scan sees no open brace at all, and the
    // parser opens one per repetition.
    let level = "\"/*\"*/\"{";
    assert!(parse(&nested(level, "", "}", MAX_NESTING_DEPTH)).is_ok());
    nesting_error(&nested(level, "", "}", MAX_NESTING_DEPTH + 1));
    nesting_error(&level.repeat(100_000));
}

#[test]
fn a_long_run_of_not_is_refused_not_a_crash() {
    // No nesting in the grammar (`not_kw*` is a repetition), but pest's Pratt
    // parser descended once per `not`: 1 482 of them overflowed a 2 MiB
    // stack in a debug build.
    for query in [
        format!("{}\"a\"", "not ".repeat(100_000)),
        format!("\"a\" and {}\"b\"", "not ".repeat(100_000)),
        format!("({}\"a\")", "not ".repeat(100_000)),
    ] {
        let msg = format!("{}", parse(&query).unwrap_err().variant.message());
        assert!(msg.contains("double negation"), "got: {msg}");
    }
}

#[test]
fn an_error_under_many_levels_is_reported_at_once() {
    // Forty levels, well inside the limit, and the last scope never closed.
    // The grammar used to try a scope that did not parse two or three times
    // per level, each attempt repeating every attempt below it: 2^40 and 3^40
    // steps here, which is never.  A parse that is still running after the
    // wait below has gone back to that.
    for query in ["{".repeat(40), "\"a\" {".repeat(40), "\"a\"\n{".repeat(40)] {
        let (done, outcome) = std::sync::mpsc::channel();
        let text = query.clone();
        std::thread::spawn(move || {
            let err = parse(&text).map(|_| ()).unwrap_err();
            let _ = done.send((err.line_col.clone(), err.variant.message().to_string()));
        });
        let (line_col, message) = outcome
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("the parser did not answer for {:.12}...", query));
        // The error is the missing brace, at the end of the text.
        let (line, col) = match line_col {
            pest::error::LineColLocation::Pos(at) => at,
            other => panic!("expected a position, got {other:?}"),
        };
        let last_line = query.lines().last().unwrap();
        assert_eq!(
            (line, col),
            (query.lines().count(), last_line.len() + 1),
            "{message}"
        );
        assert!(!message.contains("nested too deeply"), "{message}");
    }
}

// === Statement length ===
//
// A statement holds at most `MAX_STATEMENT_TERMS` terms; the next one is a
// parse error.  Before the limit a long flat statement was parsed and built
// without complaint (nothing here recursed) and then overflowed the stack
// where its predicates were folded into SQL, which aborts the process: see
// `a_statement_at_the_term_limit_runs` and `a_fold_of_a_long_list_is_shallow`.

use crate::parser::MAX_STATEMENT_TERMS;

/// `term` written `count` times, `joiner` between them.
fn terms(term: &str, joiner: &str, count: usize) -> String {
    vec![term; count].join(joiner)
}

/// The error of a statement that must be refused for its length.
fn length_error(query: &str) -> pest::error::Error<crate::parser::Rule> {
    let shown: String = query.chars().take(40).collect();
    let err = match parse(query) {
        Ok(_) => panic!("must be refused for its length: {shown}..."),
        Err(err) => err,
    };
    let message = err.variant.message().to_string();
    assert!(
        message.contains("too many terms")
            && message.contains(&format!("at most {MAX_STATEMENT_TERMS} terms")),
        "must say the limit, for {shown}...: {message}"
    );
    err
}

/// Every way a statement grows by one term: `(term, joiner)`.
// Side by side, one statement holds one expression of each kind; what
// stands beside anything is a hiding (`ignore`) or a statement word (a
// label), so those are the terms side by side.
const WAYS_TO_ADD_A_TERM: [(&str, &str); 9] = [
    ("\"a\"", " or "),
    ("\"a\"", " and "),
    ("ignore(\"a\")", " "),
    // Side by side needs no space at all: two bytes a term.
    ("@l", ""),
    ("not \"a\"", " and "),
    ("(\"a\")", " or "),
    ("func(\"a\")", " or "),
    ("calls", " or "),
    ("@l", " "),
];

#[test]
fn a_statement_holds_the_limit_and_not_one_term_more() {
    for (term, joiner) in WAYS_TO_ADD_A_TERM {
        // A relationship word says how its statement is reached from its
        // parent, so the statement of words stands in braces.
        let placed = |statement: String| match term {
            "calls" => format!("{{ {statement} }}"),
            _ => statement,
        };
        let at_the_limit = placed(terms(term, joiner, MAX_STATEMENT_TERMS));
        if let Err(err) = parse(&at_the_limit) {
            panic!(
                "{MAX_STATEMENT_TERMS} terms of `{term}{joiner}` must parse: {}",
                err.variant.message()
            );
        }
        length_error(&placed(terms(term, joiner, MAX_STATEMENT_TERMS + 1)));
    }
}

#[test]
fn terms_are_counted_wherever_they_stand() {
    // Half the limit joined with `or` inside one group, the other half side
    // by side behind it: one statement, one count.
    let half = MAX_STATEMENT_TERMS / 2;
    let statement = |side_by_side: usize| {
        format!(
            "({}) {}",
            terms("\"a\"", " or ", half),
            terms("ignore(\"b\")", " ", side_by_side)
        )
    };
    assert!(parse(&statement(MAX_STATEMENT_TERMS - half)).is_ok());
    length_error(&statement(MAX_STATEMENT_TERMS - half + 1));

    // Groups in groups, a term a level.
    let levels = MAX_NESTING_DEPTH;
    let nested = |outside: usize| {
        format!(
            "{}\"a\"{} or {}",
            "(\"a\" or ".repeat(levels),
            ")".repeat(levels),
            terms("\"a\"", " or ", outside)
        )
    };
    assert!(parse(&nested(MAX_STATEMENT_TERMS - levels - 1)).is_ok());
    length_error(&nested(MAX_STATEMENT_TERMS - levels));
}

#[test]
fn terms_are_counted_per_statement() {
    // The statements in the braces, and the statements behind a `;`, each
    // have their own count: a query of many full statements is not long.
    let full = terms("\"a\"", " or ", MAX_STATEMENT_TERMS);
    for query in [
        format!("{full}; {full}; {full}"),
        format!("{full}\n{full}"),
        format!("{full} {{ {full} {{ {full} }}; {full} }}"),
    ] {
        if let Err(err) = parse(&query) {
            panic!("full statements must parse: {}", err.variant.message());
        }
    }
    // And the one too long is found wherever it is.
    let long = terms("\"a\"", " or ", MAX_STATEMENT_TERMS + 1);
    length_error(&format!("{full}; {long}"));
    length_error(&format!("{full} {{ {full}; {long} }}"));
}

#[test]
fn what_is_not_a_term_is_not_counted() {
    // An argument, a `not`, an operator, a word inside a string or a comment.
    let wordy = "a or b and not c ( d ) ".repeat(100);
    for term in [
        "func(match=\"a\")".to_string(),
        "filter(\"compound_name\", \"a\", inherit=true)".to_string(),
        format!("\"{wordy}\""),
        format!("\"a\" /* {wordy} */"),
    ] {
        let query = terms(&term, " or ", MAX_STATEMENT_TERMS);
        if let Err(err) = parse(&query) {
            panic!("must parse: {:.40}...: {}", term, err.variant.message());
        }
    }
}

#[test]
fn the_refusal_points_at_the_term_past_the_limit() {
    let query = terms("\"a\"", " or ", MAX_STATEMENT_TERMS + 5);
    let err = length_error(&query);
    // `"a" or ` is seven bytes; the first term the statement may not hold
    // starts behind `MAX_STATEMENT_TERMS` of them.
    let start = 7 * MAX_STATEMENT_TERMS + 1;
    assert_eq!(
        err.line_col,
        pest::error::LineColLocation::Span((1, start), (1, start + 3))
    );
}

#[test]
fn a_huge_statement_of_any_kind_is_refused_not_a_crash() {
    // 30 000 terms: every one of these fits the 262 144 bytes a request body
    // may have, and is far past where the fold of its predicates overflowed
    // a 2 MiB stack (2 331 terms in a debug build, 11 881 in a release one).
    const HUGE: usize = 30_000;
    for (term, joiner) in WAYS_TO_ADD_A_TERM {
        length_error(&terms(term, joiner, HUGE));
    }
    // In a scope, where the statement is built on the way down.
    length_error(&format!("\"a\" {{ {} }}", terms("\"b\"", " or ", HUGE)));
}

#[test]
fn a_huge_argument_list_is_refused_by_its_verb() {
    // An argument list is a list the query controls too, but no verb keeps
    // one: each declares how many arguments it takes (`Args::accepts`), so a
    // long list is the error it always was and never reaches a fold.
    const HUGE: usize = 30_000;
    for (query, said) in [
        (
            format!("func({})", terms("\"a\"", ", ", HUGE)),
            "takes at most 1 positional arguments",
        ),
        (
            format!("ignore({})", terms("\"a\"", ", ", HUGE)),
            "takes at most 1 positional arguments",
        ),
        (
            format!("func(\"a\", {})", terms("bogus=\"a\"", ", ", HUGE)),
            "unknown argument 'bogus'",
        ),
        (
            format!("func inherit({}) {{ }}", terms("type", ", ", HUGE)),
            "`inherit` carries one kind",
        ),
    ] {
        let msg = format!("{}", parse(&query).unwrap_err().variant.message());
        assert!(msg.contains(said), "got: {msg:.300}");
    }
}
