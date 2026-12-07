use index::symbols::SymbolInstanceId;

use crate::{
    cfg::ControlFlowGraph,
    parser::Value,
    span::Span,
    test_util::{get_shared_index, run_query, VERB_TEST},
    verb::*,
};

#[tokio::test(flavor = "current_thread")]
async fn test_select_matching_name() {
    let index = get_shared_index(VERB_TEST).await;
    let cfg = ControlFlowGraph::from_symbols(index);

    let test_cases = vec![
        ("sort.Sort", vec![96]),
        ("sort.IsSorted", vec![95]),
        ("foo", vec![91]),
        ("bar", vec![92]),
        ("foo.bar", vec![92]),
        ("FOO.bar", vec![]),
        ("FOO", vec![]),
    ];

    for (name, expected_ids) in test_cases {
        let fake_span = Span::synthetic(name);
        let args = Args::of("_name_select").with_named("name", Value::plain(name));
        let selector = NameSelector::new(fake_span, &args).unwrap();

        let eph = index::db_diesel::EphContext::rooted(cfg.index.load_root_layers().await.unwrap());
        let result = selector
            .as_selector()
            .unwrap()
            .select_from_all_impl(
                &cfg,
                index::db_diesel::CompositeFilter::And(vec![]),
                index::db_diesel::ScopeContext::Absent,
                index::db_diesel::ScopeContext::Absent,
                index::db_diesel::FamilyDemands::default(),
                index::db_diesel::ReadBound::of(&eph, true),
                &eph,
            )
            .await
            .unwrap();

        let mut got_symbol_instances: Vec<SymbolInstanceId> = result
            .unwrap()
            .nodes
            .into_iter()
            .map(|s| SymbolInstanceId::new(s.symbol_instance.id))
            .collect();
        got_symbol_instances.sort();

        let expected_symbol_instances: Vec<SymbolInstanceId> = expected_ids
            .into_iter()
            .map(|i| SymbolInstanceId::new(i))
            .collect();

        assert_eq!(
            got_symbol_instances, expected_symbol_instances,
            "Failed for name: {}",
            name
        );
    }
}

#[test]
fn test_glob_name_selector_construction() {
    use crate::parser::StringKind;

    let named = |name: &str, kind| {
        Args::of("_name_select").with_named(
            "name",
            Value::Str {
                kind,
                text: name.to_string(),
            },
        )
    };

    // Globs are opt-in via g"..."; compound globs are valid too.
    for pattern in ["*ab*", "a.*b", "(*Kubelet).Run", "/src/*"] {
        NameSelector::new(Span::synthetic(pattern), &named(pattern, StringKind::Glob)).unwrap();
    }

    // A glob without any literal would select every symbol.
    let err = NameSelector::new(Span::synthetic("*"), &named("*", StringKind::Glob)).unwrap_err();
    assert!(
        err.to_string().contains("literal"),
        "unexpected error: {err}"
    );

    // Plain strings are never globs — '*' passes through to exact matching
    // (stripped by normalization, restoring pre-glob behavior).
    NameSelector::new(
        Span::synthetic("(*Kubelet).Run"),
        &named("(*Kubelet).Run", StringKind::Plain),
    )
    .unwrap();
}

#[test]
fn test_glob_type_selector_construction() {
    use crate::parser::StringKind;
    use crate::parser_context::SYMBOL_TYPE_FILE;
    use crate::verb::generic::TypeSelector;

    let build = |name: &str, kind, symbol_type_id| {
        TypeSelector::new(
            Span::synthetic(name),
            &Args::of("func").with(Value::Str {
                kind,
                text: name.to_string(),
            }),
            symbol_type_id,
        )
    };

    build("*.go", StringKind::Glob, Some(SYMBOL_TYPE_FILE)).unwrap();
    build("/src/*", StringKind::Glob, Some(SYMBOL_TYPE_FILE)).unwrap();
    assert!(build("*", StringKind::Glob, Some(SYMBOL_TYPE_FILE)).is_err());
    // `any` shares the guard: a glob with no literal is rejected there too.
    assert!(build("*", StringKind::Glob, None).is_err());
    build("ibv_*", StringKind::Glob, None).unwrap();
}

#[test]
fn test_hide_package_filter() {
    let query = r#"context hide(package("foo"))
"foo"
"foo.bar"
"foobar"
"tar"
"#;

    let res = run_query("verb_test.sql", query);

    assert_eq!(
        res.nodes.as_vec(),
        vec![
            SymbolInstanceId::new(91),
            SymbolInstanceId::new(93),
            SymbolInstanceId::new(94),
        ]
    );
}

#[test]
fn test_hide_compound_name_filter() {
    // A hiding is where the compound-name predicate is negated:
    // CompoundNameMixin now contributes a token containment beside its
    // lquery, so the exclusion is NOT(containment AND lquery).  That is only
    // equivalent to the old NOT(lquery) because an ordered-subset match
    // implies the containment -- exercise it directly.
    let query = r#"context hide("foo.bar")
"foo"
"foo.bar"
"foobar"
"tar"
"#;

    let res = run_query("verb_test.sql", query);

    assert_eq!(
        res.nodes.as_vec(),
        vec![
            SymbolInstanceId::new(91),
            SymbolInstanceId::new(93),
            SymbolInstanceId::new(94),
        ]
    );
}

#[test]
fn test_hide_compound_name_respects_token_order() {
    // Compound names match by ORDERED subset, so "bar.foo" excludes nothing:
    // `foo.bar` has both labels, in the wrong order.
    //
    // This is the negated counterpart of the "run.kubelet" guard in
    // index/src/symbols_test.rs.  The token containment alone cannot tell
    // these apart -- {bar,foo} is a subset of {foo,bar} -- so if the lquery
    // recheck is ever dropped as redundant, this test starts wrongly
    // excluding foo.bar.
    let query = r#"context hide("bar.foo")
"foo"
"foo.bar"
"foobar"
"tar"
"#;

    let res = run_query("verb_test.sql", query);

    assert_eq!(
        res.nodes.as_vec(),
        vec![
            SymbolInstanceId::new(91),
            SymbolInstanceId::new(92),
            SymbolInstanceId::new(93),
            SymbolInstanceId::new(94),
        ]
    );
}

#[test]
fn test_glob_smart_case_insensitive() {
    // All-lowercase glob matches case-insensitively: g"is*" finds sort.IsSorted.
    let res = run_query("verb_test.sql", r#"g"is*""#);
    assert_eq!(res.nodes.as_vec(), vec![SymbolInstanceId::new(95)]);
}

#[test]
fn test_glob_compound_anchored() {
    // Compound globs match the full symbol name, anchored: g"sort.*" requires
    // the name to start with "sort." — "contains" needs explicit wildcards.
    let res = run_query("verb_test.sql", r#"g"sort.*""#);
    assert_eq!(
        res.nodes.as_vec(),
        vec![SymbolInstanceId::new(95), SymbolInstanceId::new(96)]
    );

    // A trailing literal without a leading wildcard does not match names that
    // merely contain it: g"ort.*" is anchored and matches nothing.
    let res = run_query("verb_test.sql", r#"g"ort.*""#);
    assert_eq!(res.nodes.as_vec(), vec![]);
}

#[test]
fn test_glob_contains_match_mode() {
    // match="contains" wraps a leaf glob in implicit wildcards.
    let res = run_query("verb_test.sql", r#"func(g"oo*", match="contains")"#);
    // Matches foo(91), foo.bar(92 leaf bar? no), foobar(93): leaves foo, bar,
    // foobar — "%oo%" matches foo and foobar.
    assert_eq!(
        res.nodes.as_vec(),
        vec![SymbolInstanceId::new(91), SymbolInstanceId::new(93)]
    );
}

#[test]
fn test_typed_leaf_glob_is_anchored() {
    // A leaf glob on a typed selector anchors to the whole leaf name, exactly
    // like a bare glob: `func(g"oo*")` must not match foo or foobar, which
    // merely contain "oo".  The compound-name default for code symbols
    // (ordered subset at any depth) is a rule about exact names and must not
    // leak into globs; `match="contains"` is the only way to wrap the pattern.
    let res = run_query("verb_test.sql", r#"func(g"oo*")"#);
    assert_eq!(res.nodes.as_vec(), vec![]);

    // Anchored at both ends: foo(91) and foobar(93) start with "foo"...
    let res = run_query("verb_test.sql", r#"func(g"foo*")"#);
    assert_eq!(
        res.nodes.as_vec(),
        vec![SymbolInstanceId::new(91), SymbolInstanceId::new(93)]
    );
    // ...and only foo ends with "oo".
    let res = run_query("verb_test.sql", r#"func(g"*oo")"#);
    assert_eq!(res.nodes.as_vec(), vec![SymbolInstanceId::new(91)]);
}

#[test]
fn test_glob_hide_filter() {
    // hide() shares glob semantics with selectors.
    let query = r#"context hide(g"foob*")
"foo"
"foobar"
"#;
    let res = run_query("verb_test.sql", query);
    assert_eq!(res.nodes.as_vec(), vec![SymbolInstanceId::new(91)]);
}

#[test]
fn test_glob_filter_mode_namespace() {
    // A compound glob g"sort.*" constrains the selection to symbols under
    // sort.  (It was written `filter("compound_name", g"sort.*")` before
    // L3: the same predicate, the glob over the dotted name.)
    let query = r#"g"sort.*" and "IsSorted""#;
    let res = run_query("verb_test.sql", query);
    assert_eq!(res.nodes.as_vec(), vec![SymbolInstanceId::new(95)]);

    let query = r#"g"nomatch.*" and "IsSorted""#;
    let res = run_query("verb_test.sql", query);
    assert_eq!(res.nodes.as_vec(), vec![]);
}

#[test]
fn test_data_verb() {
    let res = run_query("verb_test.sql", r#"data "Debug";"#);
    assert_eq!(res.nodes.as_vec(), vec![SymbolInstanceId::new(97)]);
}

#[test]
fn test_data_verb_full_name() {
    let res = run_query("verb_test.sql", r#"data "config.Debug";"#);
    assert_eq!(res.nodes.as_vec(), vec![SymbolInstanceId::new(97)]);
}

#[test]
fn test_hide_package_filter_after_the_statements() {
    // A `context` line holds for the statements before it as for those after
    // it.
    let query = r#""foo"
"foo.bar"
"foobar"
"tar"
context hide(package("foo"))
"#;

    let res = run_query("verb_test.sql", query);

    assert_eq!(
        res.nodes.as_vec(),
        vec![
            SymbolInstanceId::new(91),
            SymbolInstanceId::new(93),
            SymbolInstanceId::new(94),
        ]
    );
}

#[test]
fn test_context_line_multiple_hides() {
    // Several hidings on one `context` line add up.
    let query = r#"context hide(package("foo")) hide(package("bar"))
"foo"
"foo.bar"
"foobar"
"tar"
"#;

    let res = run_query("verb_test.sql", query);

    assert_eq!(
        res.nodes.as_vec(),
        vec![
            SymbolInstanceId::new(91),
            SymbolInstanceId::new(93),
            SymbolInstanceId::new(94),
        ]
    );
}

#[test]
fn test_context_line_with_semicolons() {
    // Semicolons separate a `context` line from the statements as they
    // separate statements.
    let query = r#"context hide(package("foo")); "foo"; "foo.bar"; "foobar"; "tar"
"#;

    let res = run_query("verb_test.sql", query);

    assert_eq!(
        res.nodes.as_vec(),
        vec![
            SymbolInstanceId::new(91),
            SymbolInstanceId::new(93),
            SymbolInstanceId::new(94),
        ]
    );
}

#[test]
fn test_empty_context_line() {
    // A `context` line that holds nothing is a no-op — should not panic
    let query = r#"context
"foo"
"tar"
"#;

    let res = run_query("verb_test.sql", query);
    assert!(!res.nodes.as_vec().is_empty());
}

#[test]
fn verb_classes_are_declared_per_aspect() {
    use super::context::ContextVerb;
    use super::generic::{ProjectFilter, RelationshipVerb, TypeSelector, UnnestModifier};
    use super::labels::{LabelVerb, UserVerb};
    use crate::parser_context::SYMBOL_TYPE_FUNCTION;
    use crate::relationship::Word;

    let span = || Span::synthetic("v");
    let bare = |verb: &str| Args::of(verb);
    let one = |verb: &str, value: &str| Args::of(verb).with(Value::plain(value));

    let name = NameSelector::new(
        span(),
        &Args::of("_name_select").with_named("name", Value::plain("foo")),
    )
    .unwrap();
    assert_eq!(name.class(), VerbClass::Predicate);

    let func = TypeSelector::new(span(), &bare("func"), Some(SYMBOL_TYPE_FUNCTION)).unwrap();
    assert_eq!(func.class(), VerbClass::Predicate);
    // A bare inherited type selector is filter-only: the selector role is
    // instance-conditional, the class is not.
    assert!(func.as_filter().is_some());
    assert!(func.as_selector().is_none());

    let project = ProjectFilter::new(span(), &one("project", "p")).unwrap();
    assert_eq!(project.class(), VerbClass::Predicate);

    let unnest = UnnestModifier::new(span(), &bare("unnest")).unwrap();
    assert_eq!(unnest.class(), VerbClass::Relationship);
    let has = RelationshipVerb::word(span(), &bare("has"), Word::named("has").unwrap()).unwrap();
    assert_eq!(has.class(), VerbClass::Relationship);

    let label = LabelVerb::new(span(), &one("label", "l")).unwrap();
    assert_eq!(label.class(), VerbClass::Binding);
    let user = UserVerb::new(span(), &one("use", "l")).unwrap();
    assert_eq!(user.class(), VerbClass::Binding);

    let context = ContextVerb::new(span(), &bare("context")).unwrap();
    assert_eq!(context.class(), VerbClass::Env);
}

/// A statement of a block for which `first` holds (a `context` line's
/// term), that writes `second` itself.
fn carried_then_own(first: Arc<dyn Verb>, second: Arc<dyn Verb>) -> crate::command::Command {
    use crate::statement::context::{BlockContext, BlockRelationship};
    let span = Span::synthetic("v");
    let mut parent = crate::command::Command::new(span.clone());
    parent.extend(first);
    let mut context = BlockContext::new(BlockRelationship::bare(index::edge::Edge::ALL, false));
    let mut child = parent.derive(span, &mut context);
    child.extend(second);
    child
}

/// What a term replaces, at the Command level.  A statement's own terms
/// never replace each other (two of one kind side by side are refused by the
/// parser before they get here); a statement's own term replaces one of its
/// dimension that holds for its block wholesale; dimensionless verbs
/// accumulate either way.
#[test]
fn slot_cascade_replaces_within_a_dimension() {
    use super::generic::{ProjectFilter, TypeSelector};
    use crate::command::Command;
    use crate::parser_context::{SYMBOL_TYPE_DATA, SYMBOL_TYPE_FUNCTION};

    let span = || Span::synthetic("v");
    let one = |verb: &str, value: &str| Args::of(verb).with(Value::plain(value));

    // A statement's own: project(a) project(b) -> both held.
    let mut cmd = Command::new(span());
    cmd.extend(ProjectFilter::new(span(), &one("project", "a")).unwrap());
    cmd.extend(ProjectFilter::new(span(), &one("project", "b")).unwrap());
    assert_eq!(cmd.filters().count(), 2);

    // Carried project(a), own project(b) -> b holds the project slot alone.
    let cmd = carried_then_own(
        ProjectFilter::new(span(), &one("project", "a")).unwrap(),
        ProjectFilter::new(span(), &one("project", "b")).unwrap(),
    );
    let filters: Vec<String> = cmd.filters().map(|f| format!("{}", f)).collect();
    assert_eq!(filters, vec!["ProjectFilter(project=b)".to_string()]);

    // Carried func, own data -> data holds the type slot alone.
    let cmd = carried_then_own(
        TypeSelector::new(span(), &Args::of("func"), Some(SYMBOL_TYPE_FUNCTION)).unwrap(),
        TypeSelector::new(span(), &Args::of("data"), Some(SYMBOL_TYPE_DATA)).unwrap(),
    );
    let filters: Vec<String> = cmd.filters().map(|f| format!("{}", f)).collect();
    assert_eq!(filters, vec!["TypeSelector(data)".to_string()]);

    // Hidings have no dimension: hide("a") hide("b") both survive, as two
    // terms of the hidden set and two terms of the filter.
    let ast = crate::parser::parse(r#""x" hide("a") hide("b")"#).unwrap();
    let x = ast.scope().statements().next().unwrap();
    assert_eq!(x.command().hiding_terms().len(), 2);
    assert_eq!(x.predicate().filter_parts().len(), 2);
}

/// The type words share the type dimension, so where one replaces the other
/// (a statement's own term over a carried one) they replace each other
/// SYMMETRICALLY.  (Before L3 this was shown with `filter("type", …)`, the
/// other type-dimension word, removed with `filter`.)  Written side by side
/// in one statement, both orders are refused (`one_expression_test`).
#[test]
fn slot_cascade_type_dimension_is_symmetric() {
    use super::generic::TypeSelector;
    use crate::parser_context::{SYMBOL_TYPE_DATA, SYMBOL_TYPE_FUNCTION};

    let span = || Span::synthetic("v");
    let data = || TypeSelector::new(span(), &Args::of("data"), Some(SYMBOL_TYPE_DATA)).unwrap();
    let func = || TypeSelector::new(span(), &Args::of("func"), Some(SYMBOL_TYPE_FUNCTION)).unwrap();

    let cmd = carried_then_own(data(), func());
    let filters: Vec<String> = cmd.filters().map(|f| format!("{}", f)).collect();
    assert_eq!(filters, vec!["TypeSelector(function)".to_string()]);

    let cmd = carried_then_own(func(), data());
    let filters: Vec<String> = cmd.filters().map(|f| format!("{}", f)).collect();
    assert_eq!(filters, vec!["TypeSelector(data)".to_string()]);
}

/// A type verb no longer evicts layer-backed anchors: `search`/`loc`/`layer`
/// suppress the DEFAULT type filter (a parse-time injection question) but do
/// not occupy the type dimension.  Under the old hooks `search("x") func`
/// silently dropped the search anchor.
#[test]
fn slot_cascade_type_write_keeps_layer_backed_anchors() {
    use super::generic::{SearchSelector, TypeSelector};
    use crate::command::Command;
    use crate::parser_context::SYMBOL_TYPE_FUNCTION;

    let span = || Span::synthetic("v");

    let mut cmd = Command::new(span());
    cmd.extend(SearchSelector::new(span(), &Args::of("search").with(Value::plain("xyz"))).unwrap());
    cmd.extend(TypeSelector::new(span(), &Args::of("func"), Some(SYMBOL_TYPE_FUNCTION)).unwrap());
    assert!(
        cmd.has_layer_spec(),
        "the search anchor must survive a type-dimension write"
    );
    assert_eq!(cmd.filters().count(), 1);
}
