use crate::test_util::{format_edges, run_query, run_query_err, TEST_INPUT_A};
use index::symbols::SymbolInstanceId;

#[test]
fn label_use_syntax_check() {
    const QUERY: &str = r#""b" or "a" {label("foo")}; use("foo")"#;
    let res = run_query(TEST_INPUT_A, QUERY);

    println!("{:#?}", res.nodes);
    println!("{:#?}", res.edges);

    assert_eq!(
        res.nodes.as_vec(),
        vec![SymbolInstanceId::new(91), SymbolInstanceId::new(92),]
    );
    let edges = format_edges(res.edges);
    assert_eq!(edges, vec!["91-92", "91-92"]);
}

#[test]
fn label_use() {
    const QUERY: &str = r#"label("foo") "a"; use("foo") {}"#;
    let res = run_query(TEST_INPUT_A, QUERY);

    println!("{:#?}", res.nodes);
    println!("{:#?}", res.edges);

    assert_eq!(
        res.nodes.as_vec(),
        vec![SymbolInstanceId::new(91), SymbolInstanceId::new(92),]
    );
    let edges = format_edges(res.edges);
    assert_eq!(edges, vec!["91-92", "91-92"]);
}

#[test]
fn label_use_shortcut_syntax() {
    // Shortcut syntax: @foo = label("foo"), #foo = use("foo")
    const QUERY: &str = r#"@foo "a"; #foo {}"#;
    let res = run_query(TEST_INPUT_A, QUERY);

    println!("{:#?}", res.nodes);
    println!("{:#?}", res.edges);

    // Should behave identically to label("foo") "a"; use("foo") {}
    assert_eq!(
        res.nodes.as_vec(),
        vec![SymbolInstanceId::new(91), SymbolInstanceId::new(92),]
    );
    let edges = format_edges(res.edges);
    assert_eq!(edges, vec!["91-92", "91-92"]);
}

#[test]
fn label_use_with_selector() {
    const QUERY: &str = r#"label("foo") "a"; quiet @d "d"; use("foo") union #d {}"#;
    let res = run_query(TEST_INPUT_A, QUERY);

    println!("{:#?}", res.nodes);
    println!("{:#?}", res.edges);

    assert_eq!(
        res.nodes.as_vec(),
        vec![
            SymbolInstanceId::new(91),
            SymbolInstanceId::new(92),
            SymbolInstanceId::new(94),
            SymbolInstanceId::new(95),
            SymbolInstanceId::new(96),
        ]
    );
    let edges = format_edges(res.edges);
    assert_eq!(edges, vec!["91-92", "91-92", "94-95", "94-96"]);
}

#[test]
fn label_use_with_selector_2() {
    const QUERY: &str = r#"label("foo") "a"; quiet @d "d"; #d union use("foo")  {}"#;
    let res = run_query(TEST_INPUT_A, QUERY);

    println!("{:#?}", res.nodes);
    println!("{:#?}", res.edges);

    assert_eq!(
        res.nodes.as_vec(),
        vec![
            SymbolInstanceId::new(91),
            SymbolInstanceId::new(92),
            SymbolInstanceId::new(94),
            SymbolInstanceId::new(95),
            SymbolInstanceId::new(96),
        ]
    );
    let edges = format_edges(res.edges);
    assert_eq!(edges, vec!["91-92", "91-92", "94-95", "94-96"]);
}

#[test]
fn multiple_label_use() {
    const QUERY: &str = r#"label("main") "main"; label("b") "b"; use("main"){{use("b")}}"#;
    let res = run_query(TEST_INPUT_A, QUERY);

    println!("{:#?}", res.nodes);
    println!("{:#?}", res.edges);

    assert_eq!(
        res.nodes.as_vec(),
        vec![
            SymbolInstanceId::new(91),
            SymbolInstanceId::new(92),
            SymbolInstanceId::new(942),
        ]
    );
    let edges = format_edges(res.edges);
    assert_eq!(edges, vec!["91-92", "91-92", "942-91", "942-92"]);
}

#[test]
fn label_use_forced() {
    const QUERY: &str = r#""main" label("foo") {}; "b" { forced #foo }"#;
    let res = run_query(TEST_INPUT_A, QUERY);

    println!("{:#?}", res.nodes);
    println!("{:#?}", res.edges);

    assert_eq!(
        res.nodes.as_vec(),
        vec![
            SymbolInstanceId::new(91),
            SymbolInstanceId::new(92),
            SymbolInstanceId::new(942)
        ]
    );
    let edges = format_edges(res.edges);
    assert_eq!(edges, vec!["91-92", "91-92", "92-942", "942-91", "942-92"]);
}

/// A loop of labels across top-level statements uses a label a later
/// statement defines, and is refused for it (the label order, L3).  It used
/// to run and return nothing.
#[test]
fn three_statement_label_use_loop_is_refused() {
    const QUERY: &str = r#"
        quiet @a "a"; quiet @b "b"; quiet @c "c";
        label("alpha") #a union use("gamma");
        label("beta") #b union use("alpha");
        label("gamma") #c union use("beta")
    "#;
    let err = run_query_err(TEST_INPUT_A, QUERY)
        .err()
        .expect("the loop is refused")
        .to_string();
    assert!(
        err.contains("label `gamma` is defined by a later statement"),
        "{err}"
    );
}

#[test]
fn mutual_label_use_loop_is_refused() {
    const QUERY: &str = r#"
        quiet @a "a"; quiet @b "b";
        label("alpha") #a union use("beta");
        label("beta") #b union use("alpha")
    "#;
    let err = run_query_err(TEST_INPUT_A, QUERY)
        .err()
        .expect("the loop is refused")
        .to_string();
    assert!(
        err.contains("label `beta` is defined by a later statement"),
        "{err}"
    );
}

#[test]
fn nested_label_use_loop_returns_no_results() {
    const QUERY: &str = r#"
        quiet @b "b"; quiet @c "c";
        "a" label("outer") {
            label("branch") #b union use("leaf");
            label("leaf") #c union use("outer");
            use("branch")
        }
    "#;
    let result = run_query_err(TEST_INPUT_A, QUERY);

    let err = result.err().expect("the loop is refused").to_string();
    assert!(err.contains("not executable yet"), "{err}");
}

#[test]
fn sibling_label_use_loop_returns_no_results() {
    const QUERY: &str = r#"
        quiet @a "a"; quiet @b "b";
        "root" {
            label("left") use("right") union #a;
            label("right") use("left") union #b
        }
    "#;
    let result = run_query_err(TEST_INPUT_A, QUERY);

    let err = result.err().expect("the loop is refused").to_string();
    assert!(err.contains("not executable yet"), "{err}");
}

#[test]
fn label_use_reports_error_instead_of_panic() {
    const QUERY: &str = r#"
        label("A") "main" {
        };
        {use("a")}
    "#;

    let result = run_query_err(TEST_INPUT_A, QUERY);

    assert!(result.is_err());
}

#[test]
fn forced_label_use_loop_is_refused_at_top_level() {
    // The loop of two top-level statements that draw to each other's label
    // is refused before it runs: a top-level statement has no parent to draw
    // a line from.
    const QUERY: &str = r#"
        quiet @a "a"; quiet @b "b";
        label("foo") forced #a union #bar;
        label("bar") forced #b union #foo
    "#;
    let err = run_query_err(TEST_INPUT_A, QUERY).err().expect("refused");
    assert!(
        err.to_string()
            .contains("`forced` draws a line from its parent"),
        "{err}"
    );
}
