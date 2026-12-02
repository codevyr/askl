use crate::span::Span;
use crate::verb::Args;
use anyhow::{bail, Result};
use index::db_diesel::{CompositeFilter, PackageDescendantLeaf, ProjectFilterMixin};
use std::fmt::Display;
use std::sync::Arc;

use super::super::{Dimension, Filter, Kind, Verb, VerbClass};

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
