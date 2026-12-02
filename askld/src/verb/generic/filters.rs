use crate::name_pattern::NamePattern;
use crate::parser_context::{
    SYMBOL_TYPE_DATA, SYMBOL_TYPE_DIRECTORY, SYMBOL_TYPE_FIELD, SYMBOL_TYPE_FILE,
    SYMBOL_TYPE_FUNCTION, SYMBOL_TYPE_MACRO, SYMBOL_TYPE_MODULE, SYMBOL_TYPE_TYPE,
};
use crate::span::Span;
use crate::verb::Args;
use anyhow::{anyhow, bail, Result};
use index::db_diesel::{
    CompositeFilter, CompoundNameMixin, DefaultSymbolTypeMixin, ExactNameMixin,
    PackageDescendantLeaf, ProjectFilterMixin, SymbolTypeMixin,
};
use std::fmt::Display;
use std::sync::Arc;

use super::super::{AnchorKind, DeriveMethod, Dimension, Filter, Kind, Verb, VerbClass};
use super::selectors::TypeSelector;

#[derive(Debug)]
pub(in crate::verb) struct IgnoreVerb {
    span: Span,
    name: Option<NamePattern>,
    /// The VALIDATED package leaf, not the raw string: whether this verb can
    /// produce a predicate at all must be answerable without an EphContext,
    /// because `compound_admission` promises exactly that (a package that
    /// normalises to no ltree labels yields none).
    package: Option<PackageDescendantLeaf>,
}

impl IgnoreVerb {
    pub(in crate::verb) const NAME: &'static str = "ignore";

    pub(in crate::verb) fn new(span: Span, args: &Args) -> Result<Arc<dyn Verb>> {
        args.accepts(1, &["package"])?;

        let mut verb = Self {
            span,
            name: None,
            package: None,
        };
        let mut empty = true;

        if let Some(name) = args.name_at(0, "name")? {
            verb.name = Some(name);
            empty = false;
        }

        if let Some(package) = args.named_str("package")? {
            // A package that normalises to nothing stays a no-op filter, as
            // before — `compound_admission` is what keeps it out of
            // expressions, where a no-op would break the compiler's totality.
            verb.package = PackageDescendantLeaf::new(package);
            empty = false;
        }

        if empty {
            bail!("Expected at least one argument");
        }

        Ok(Arc::new(verb))
    }
}

impl Verb for IgnoreVerb {
    fn name(&self) -> &str {
        IgnoreVerb::NAME
    }

    fn span(&self) -> pest::Span<'_> {
        self.span.as_pest_span()
    }

    fn class(&self) -> VerbClass {
        VerbClass::Predicate
    }

    fn compound_admission(&self) -> Result<(), String> {
        if self.name.is_some() || self.package.is_some() {
            Ok(())
        } else {
            Err("this `ignore` excludes nothing (its package path names no \
                 package), so it constrains nothing and cannot appear in a \
                 filter expression"
                .to_string())
        }
    }

    fn as_filter<'a>(&'a self) -> Option<&'a dyn Filter> {
        Some(self)
    }

    fn derive_method(&self) -> DeriveMethod {
        DeriveMethod::Clone
    }

    /// `ignore("b")` is `hide("b")`, `ignore(package="p")` is
    /// `hide(package("p"))`, and both together are the two joined with
    /// `and`, each argument as written.
    fn written_as_hide(&self) -> Option<String> {
        let written = self.span.as_str().trim();
        let inside = written
            .strip_prefix(IgnoreVerb::NAME)?
            .trim()
            .strip_prefix('(')?
            .strip_suffix(')')?;
        // The arguments, split at the commas outside a string.
        let mut arguments: Vec<String> = vec![String::new()];
        let mut quoted = false;
        let mut escaped = false;
        for c in inside.chars() {
            match c {
                ',' if !quoted => arguments.push(String::new()),
                _ => {
                    if quoted && !escaped && c == '"' {
                        quoted = false;
                    } else if !quoted && c == '"' {
                        quoted = true;
                    }
                    escaped = quoted && !escaped && c == '\\';
                    arguments.last_mut().expect("one argument").push(c);
                }
            }
        }
        let tests: Vec<String> = arguments
            .iter()
            .map(|argument| argument.trim())
            .filter(|argument| !argument.is_empty())
            .map(|argument| match argument.split_once('=') {
                Some((name, value)) if !name.contains('"') => {
                    format!("{}({})", name.trim(), value.trim())
                }
                _ => argument.to_string(),
            })
            .collect();
        Some(format!("hide({})", tests.join(" and ")))
    }
}

impl Filter for IgnoreVerb {
    fn get_composite_filter(&self) -> Option<CompositeFilter> {
        let mut parts = vec![];
        match &self.name {
            // Same CompoundNameMixin the positive name filter uses — replaces
            // the old in-memory partial_name_match with an equivalent SQL lquery.
            Some(NamePattern::Exact(name)) => {
                parts.push(CompositeFilter::leaf(CompoundNameMixin::new(name)));
            }
            // Same glob semantics the positive name filter uses.
            Some(NamePattern::Glob(glob)) => parts.push(glob.filter(true, true)),
            None => {}
        }
        if let Some(ref leaf) = self.package {
            parts.push(CompositeFilter::leaf(leaf.clone()));
        }
        if parts.is_empty() {
            return None;
        }
        Some(CompositeFilter::not(CompositeFilter::and(parts)))
    }
}

impl Display for IgnoreVerb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "IgnoreVerb(name={:?}, package={:?})",
            self.name, self.package
        )
    }
}

#[derive(Debug)]
pub(in crate::verb) struct ProjectFilter {
    span: Span,
    project: String,
}

impl ProjectFilter {
    pub(in crate::verb) const NAME: &'static str = "project";

    pub(in crate::verb) fn new(span: Span, args: &Args) -> Result<Arc<dyn Verb>> {
        args.accepts(1, &[])?;
        if args.no_positional() {
            bail!("Expected a positional argument");
        }
        Ok(Arc::new(Self {
            span,
            project: args.str_at(0, "project name")?.to_string(),
        }))
    }
}

impl Verb for ProjectFilter {
    fn name(&self) -> &str {
        ProjectFilter::NAME
    }

    fn span(&self) -> pest::Span<'_> {
        self.span.as_pest_span()
    }

    fn class(&self) -> VerbClass {
        VerbClass::Predicate
    }

    fn compound_admission(&self) -> Result<(), String> {
        Ok(())
    }

    fn as_filter<'a>(&'a self) -> Option<&'a dyn Filter> {
        Some(self)
    }

    fn derive_method(&self) -> DeriveMethod {
        DeriveMethod::Clone
    }

    fn dimension(&self) -> Option<Dimension> {
        Some(Dimension::Project)
    }

    fn kinds(&self) -> Vec<Kind> {
        vec![Kind::Project]
    }
}

impl Filter for ProjectFilter {
    fn get_composite_filter(&self) -> Option<CompositeFilter> {
        Some(CompositeFilter::leaf(ProjectFilterMixin::new(
            &self.project,
        )))
    }
}

impl Display for ProjectFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ProjectFilter(project={})", self.project)
    }
}

/// PackageFilter — keep only symbols strictly under a package path: the
/// positive form of `ignore(package=...)`.  With `not`, the old
/// `ignore("f", package="p")` is expressible as `not (g"f" and
/// package("p"))`; `ignore` remains for compatibility.
#[derive(Debug)]
pub(in crate::verb) struct PackageFilter {
    span: Span,
    /// Kept for diagnostics only — the predicate comes from `leaf`.
    package: String,
    /// The VALIDATED leaf: constructing it here (and failing the parse if it
    /// cannot be built) makes "this verb always compiles to a predicate" a
    /// structural property rather than a comment, which is exactly what the
    /// compound admission gate promises.
    leaf: PackageDescendantLeaf,
}

impl PackageFilter {
    pub(in crate::verb) const NAME: &'static str = "package";

    pub(in crate::verb) fn new(span: Span, args: &Args) -> Result<Arc<dyn Verb>> {
        args.accepts(1, &[])?;
        if args.count() != 1 {
            bail!("package requires exactly one positional argument: the package path");
        }
        let package = args.str_at(0, "package path")?.to_string();
        let Some(leaf) = PackageDescendantLeaf::new(&package) else {
            bail!("'{}' does not name a package path", package);
        };
        Ok(Arc::new(Self {
            span,
            package,
            leaf,
        }))
    }
}

impl Verb for PackageFilter {
    fn name(&self) -> &str {
        PackageFilter::NAME
    }

    fn span(&self) -> pest::Span<'_> {
        self.span.as_pest_span()
    }

    fn class(&self) -> VerbClass {
        VerbClass::Predicate
    }

    fn compound_admission(&self) -> Result<(), String> {
        Ok(())
    }

    fn as_filter<'a>(&'a self) -> Option<&'a dyn Filter> {
        Some(self)
    }

    fn derive_method(&self) -> DeriveMethod {
        DeriveMethod::Clone
    }

    fn dimension(&self) -> Option<Dimension> {
        Some(Dimension::Package)
    }

    fn kinds(&self) -> Vec<Kind> {
        vec![Kind::Package]
    }
}

impl Filter for PackageFilter {
    fn get_composite_filter(&self) -> Option<CompositeFilter> {
        Some(CompositeFilter::leaf(self.leaf.clone()))
    }
}

impl Display for PackageFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PackageFilter(package={})", self.package)
    }
}

// ============================================================================
// GenericFilter — filter
// ============================================================================

pub(in crate::verb) fn parse_symbol_types(s: &str) -> Result<Vec<i32>> {
    s.split(',')
        .map(|part| {
            let part = part.trim();
            match part {
                "func" => Ok(SYMBOL_TYPE_FUNCTION),
                "mod" => Ok(SYMBOL_TYPE_MODULE),
                "file" => Ok(SYMBOL_TYPE_FILE),
                "dir" => Ok(SYMBOL_TYPE_DIRECTORY),
                "type" => Ok(SYMBOL_TYPE_TYPE),
                "data" => Ok(SYMBOL_TYPE_DATA),
                "macro" => Ok(SYMBOL_TYPE_MACRO),
                TypeSelector::NAME_FIELD | TypeSelector::NAME_METHOD => Ok(SYMBOL_TYPE_FIELD),
                other => bail!("Unknown symbol type: '{}'", other),
            }
        })
        .collect()
}

#[derive(Debug, Clone)]
pub(in crate::verb) enum FilterKind {
    Type { symbol_type_ids: Vec<i32> },
    ExactName { pattern: NamePattern },
    CompoundName { pattern: NamePattern },
}

impl FilterKind {
    /// Reads the filter's VALUE (positional 1) through `args`, so a wrong
    /// type there is reported like any other argument.
    fn parse(kind: &str, args: &Args) -> Result<Self> {
        let name = || -> Result<NamePattern> {
            args.name_at(1, "filter value")?
                .ok_or_else(|| anyhow!("filter requires a value as second argument"))
        };
        match kind {
            "type" => Ok(FilterKind::Type {
                symbol_type_ids: parse_symbol_types(args.str_at(1, "filter value")?)?,
            }),
            "exact_name" => Ok(FilterKind::ExactName { pattern: name()? }),
            "compound_name" => Ok(FilterKind::CompoundName { pattern: name()? }),
            other => bail!(
                "Unknown filter kind: '{}'. Expected 'type', 'exact_name', or 'compound_name'",
                other
            ),
        }
    }

    fn has_name_constraint(&self) -> bool {
        match self {
            FilterKind::Type { .. } => false,
            FilterKind::ExactName { .. } | FilterKind::CompoundName { .. } => true,
        }
    }

    fn suppresses_default_type_filter(&self) -> bool {
        matches!(self, FilterKind::Type { .. })
    }

    fn get_composite_filter(&self) -> Option<CompositeFilter> {
        match self {
            FilterKind::Type { symbol_type_ids } => {
                if symbol_type_ids.len() == 1 {
                    Some(CompositeFilter::leaf(SymbolTypeMixin::new(
                        symbol_type_ids[0],
                    )))
                } else {
                    Some(CompositeFilter::leaf(DefaultSymbolTypeMixin::new(
                        symbol_type_ids.clone(),
                    )))
                }
            }
            FilterKind::ExactName { pattern } => match pattern {
                NamePattern::Exact(value) => {
                    Some(CompositeFilter::leaf(ExactNameMixin::new(value)))
                }
                // Anchored full-name glob: the whole name must match.
                NamePattern::Glob(glob) => Some(glob.full_name_filter()),
            },
            FilterKind::CompoundName { pattern } => match pattern {
                NamePattern::Exact(value) => {
                    Some(CompositeFilter::leaf(CompoundNameMixin::new(value)))
                }
                NamePattern::Glob(glob) => Some(glob.filter(true, true)),
            },
        }
    }
}

impl std::fmt::Display for FilterKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FilterKind::Type { symbol_type_ids } => write!(f, "type={:?}", symbol_type_ids),
            FilterKind::ExactName { pattern } => write!(f, "exact_name={}", pattern),
            FilterKind::CompoundName { pattern } => write!(f, "compound_name={}", pattern),
        }
    }
}

#[derive(Debug)]
pub struct GenericFilter {
    span: Span,
    kind: FilterKind,
    inherit: bool,
}

impl GenericFilter {
    pub const NAME: &'static str = "filter";

    pub(in crate::verb) fn new(span: Span, args: &Args) -> Result<Arc<dyn Verb>> {
        args.accepts(2, &["inherit"])?;
        if args.no_positional() {
            bail!("filter requires a kind as first argument");
        }
        if args.count() < 2 {
            bail!("filter requires a value as second argument");
        }
        let kind = FilterKind::parse(args.str_at(0, "filter kind")?, args)?;

        let inherit = args.named_bool("inherit")?.unwrap_or(false);

        Ok(Arc::new(Self {
            span,
            kind,
            inherit,
        }))
    }
}

impl Verb for GenericFilter {
    fn name(&self) -> &str {
        GenericFilter::NAME
    }

    fn span(&self) -> pest::Span<'_> {
        self.span.as_pest_span()
    }

    fn class(&self) -> VerbClass {
        VerbClass::Predicate
    }

    fn compound_admission(&self) -> Result<(), String> {
        Ok(())
    }

    fn as_filter<'a>(&'a self) -> Option<&'a dyn Filter> {
        Some(self)
    }

    /// `filter("exact_name"/"compound_name", ...)` anchors by name — it
    /// constrains the whole statement to a name, unlike a type filter.
    fn anchor_kind(&self) -> Option<AnchorKind> {
        self.kind.has_name_constraint().then_some(AnchorKind::Name)
    }

    fn has_name_constraint(&self) -> bool {
        self.kind.has_name_constraint()
    }

    fn derive_method(&self) -> DeriveMethod {
        if self.inherit {
            DeriveMethod::Clone
        } else {
            DeriveMethod::Skip
        }
    }

    fn derive_new_instance(&self) -> Option<Arc<dyn Verb>> {
        if self.inherit {
            Some(Arc::new(GenericFilter {
                span: self.span.clone(),
                kind: self.kind.clone(),
                inherit: self.inherit,
            }))
        } else {
            None
        }
    }

    /// `inherit(type)` is `inherit=true` written beside the filter.
    fn carried_below(&self) -> Option<Arc<dyn Verb>> {
        Some(Arc::new(GenericFilter {
            span: self.span.clone(),
            kind: self.kind.clone(),
            inherit: true,
        }))
    }

    fn dimension(&self) -> Option<Dimension> {
        Some(match self.kind {
            FilterKind::Type { .. } => Dimension::Type,
            FilterKind::ExactName { .. } => Dimension::FilterExactName,
            FilterKind::CompoundName { .. } => Dimension::FilterCompoundName,
        })
    }

    fn suppresses_default_type_filter(&self) -> bool {
        self.kind.suppresses_default_type_filter()
    }

    fn kinds(&self) -> Vec<Kind> {
        match self.kind {
            FilterKind::Type { .. } => vec![Kind::Type],
            FilterKind::ExactName { .. } | FilterKind::CompoundName { .. } => vec![Kind::Name],
        }
    }
}

impl Filter for GenericFilter {
    fn get_composite_filter(&self) -> Option<CompositeFilter> {
        self.kind.get_composite_filter()
    }
}

impl Display for GenericFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GenericFilter({})", self.kind)
    }
}
