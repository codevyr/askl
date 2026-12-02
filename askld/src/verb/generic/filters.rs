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

use super::super::{AnchorKind, Dimension, Filter, Kind, Verb, VerbClass};
use super::selectors::TypeSelector;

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
/// form `hide(package("p"))` takes to leave a package out.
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
}

impl GenericFilter {
    pub const NAME: &'static str = "filter";

    pub(in crate::verb) fn new(span: Span, args: &Args) -> Result<Arc<dyn Verb>> {
        args.accepts(2, &[])?;
        if args.no_positional() {
            bail!("filter requires a kind as first argument");
        }
        if args.count() < 2 {
            bail!("filter requires a value as second argument");
        }
        let kind = FilterKind::parse(args.str_at(0, "filter kind")?, args)?;

        Ok(Arc::new(Self { span, kind }))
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
