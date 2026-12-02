use crate::{
    command::Command,
    relationship::{DrawnLine, Relationship},
    scope::{DefaultScope, Scope},
    span::Span,
    statement::context::{BlockContext, BlockRelationship, Setting},
    statement::Statement,
    verb::{EphemeralOps, UnitVerb, Verb},
};
use anyhow::Result;
use index::edge::Edge;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::Arc,
};

// Re-export symbol type constants from the index crate (single source of truth)
pub use index::db_diesel::{
    INSTANCE_TYPE_BUILD, INSTANCE_TYPE_CONTAINMENT, INSTANCE_TYPE_DECLARATION,
    INSTANCE_TYPE_DEFINITION, INSTANCE_TYPE_EXPANSION, INSTANCE_TYPE_HEADER,
    INSTANCE_TYPE_SENTINEL, INSTANCE_TYPE_SOURCE, SYMBOL_TYPE_DATA, SYMBOL_TYPE_DIRECTORY,
    SYMBOL_TYPE_FIELD, SYMBOL_TYPE_FILE, SYMBOL_TYPE_FUNCTION, SYMBOL_TYPE_MACRO,
    SYMBOL_TYPE_MODULE, SYMBOL_TYPE_TYPE,
};

#[derive(Debug)]
pub enum ScopeFactory {
    Children,
    Empty,
}

impl ScopeFactory {
    pub fn create(&self, statements: Vec<Rc<Statement>>) -> Rc<dyn Scope> {
        let scope = match self {
            Self::Children => DefaultScope::new(statements),
            _ => panic!("Impossible: {:?}", self),
        };

        scope
    }
}

#[derive(Debug)]
pub struct ParserContext {
    source: Arc<String>,
    prev: Option<Weak<ParserContext>>,
    alternative_context: RefCell<Option<Weak<ParserContext>>>,
    scope_factory: Option<ScopeFactory>,
    command: RefCell<Command>,
    /// The record of the block this context's statement is written in: what
    /// it inherits, and the relationship that reaches it from its parent
    /// when it writes none.  Made once, by [`Self::derive`]; a word the
    /// statement writes replaces that relationship in the record its
    /// command is built with ([`Self::command`]).
    context: BlockContext,
    /// The relationship this statement writes, by a word or an expression of
    /// them, and where: how it is reached from its parent.
    relationship: RefCell<Option<Setting<Relationship>>>,
    /// `inherit(relationship)` was written on THIS statement, before the
    /// word it carries or after it.
    carries_relationship: Cell<bool>,
    /// `inherit(type)` was written on THIS statement.
    carries_type: Cell<bool>,
    /// `forced` was written on THIS statement: the line from its parent is
    /// drawn, stating this, and where the word stands.  Never carried.
    forced: RefCell<Option<(DrawnLine, Span)>>,
    /// `quiet` was written on THIS statement, and where.  Never carried.
    quiet: RefCell<Option<Span>>,
    /// Shared ephemeral ops vec for the current layer block.
    /// Set by LayerVerb::update_context(), inherited by derive() so child
    /// contexts push ops to the same vec.
    eph_ops: RefCell<Option<EphemeralOps>>,
    /// The statement this context builds begins with the word `context`:
    /// it is a `context` line ([`Self::open_context_line`]).  Known before
    /// any of its words is built (`crate::statement::parse`).
    context_line: Cell<bool>,
    /// Of the query's context ([`Self::is_global`]): the `context` line
    /// whose words are being installed, by its statement's span.
    open_line: RefCell<Option<Span>>,
    /// Of the query's context: every setting a `context` line installed,
    /// by kind, with the line it came from.  One setting of a kind holds
    /// for the whole query ([`Self::admit`]).
    settings: RefCell<Vec<ContextSetting>>,
}

/// One setting a `context` line installed: its kind as a message says it,
/// its text, the line it stands on and the statement that line is.
#[derive(Debug, Clone)]
struct ContextSetting {
    kind: &'static str,
    text: String,
    line: usize,
    statement: usize,
}

impl ParserContext {
    pub fn new(source: Arc<String>, scope_factory: ScopeFactory) -> Rc<Self> {
        let command = Command::new(Span::entire(source.clone()));
        Rc::new(Self {
            source,
            prev: None,
            alternative_context: RefCell::new(None),
            command: RefCell::new(command),
            scope_factory: Some(scope_factory),
            context: BlockContext::top_level(),
            relationship: RefCell::new(None),
            carries_relationship: Cell::new(false),
            carries_type: Cell::new(false),
            forced: RefCell::new(None),
            quiet: RefCell::new(None),
            eph_ops: RefCell::new(None),
            context_line: Cell::new(false),
            open_line: RefCell::new(None),
            settings: RefCell::new(Vec::new()),
        })
    }

    pub fn derive(from: Rc<Self>, span: Span) -> Rc<Self> {
        // The record of the block is filled where its terms are cloned or
        // skipped, with the relationship `from` gives its braces.
        let mut context = BlockContext::new(from.braces_relationship());
        let command = from.command.borrow().derive(span, &mut context);
        debug_assert_eq!(
            context.describes(&command),
            Ok(0),
            "the record of a block describes exactly what its statements inherit"
        );
        Rc::new(Self {
            source: from.source.clone(),
            prev: Some(Rc::downgrade(&from)),
            alternative_context: RefCell::new(from.alternative_context.borrow().clone()),
            command: RefCell::new(command),
            scope_factory: None,
            context,
            // What a statement says of itself is not said of the next one.
            relationship: RefCell::new(None),
            carries_relationship: Cell::new(false),
            carries_type: Cell::new(false),
            forced: RefCell::new(None),
            quiet: RefCell::new(None),
            eph_ops: RefCell::new(from.get_eph_ops()),
            context_line: Cell::new(false),
            open_line: RefCell::new(None),
            settings: RefCell::new(Vec::new()),
        })
    }

    pub fn set_scope_factory(&mut self, scope_factory: ScopeFactory) {
        self.scope_factory = Some(scope_factory);
    }

    pub fn new_scope(&self, statements: Vec<Rc<Statement>>) -> Rc<dyn Scope> {
        if let Some(factory) = &self.scope_factory {
            return factory.create(statements);
        }

        let factory = self
            .prev
            .as_ref()
            .expect("Should never try uninitialized factory")
            .upgrade()
            .unwrap();
        factory.new_scope(statements)
    }

    pub fn consume(&self, verb: Arc<dyn Verb>) -> Result<Option<Arc<dyn Verb>>> {
        let ctx = if let Some(alternative) = self.alternative_context.borrow().as_ref() {
            &alternative.upgrade().unwrap()
        } else {
            self
        };

        if !verb.update_context(ctx)? {
            Ok(Some(verb))
        } else {
            Ok(None)
        }
    }

    pub fn set_alternative_context(&self, alternative: Weak<ParserContext>) {
        *self.alternative_context.borrow_mut() = Some(alternative);
    }

    /// True once `context` has redirected this line's words to the query's
    /// context ([`Self::open_context_line`]).  A word landing there holds for
    /// every statement of the query rather than joining a statement of its
    /// own, which is why `install_verb` (`crate::verb`) refuses names,
    /// sources and labels at this point.
    pub fn redirects_to_global(&self) -> bool {
        self.alternative_context.borrow().is_some()
    }

    pub fn get_prev(&self) -> Option<Weak<ParserContext>> {
        self.prev.clone()
    }

    /// The query's context, the only one with no predecessor: the record of
    /// the top level, which is the whole query.  Words reach it from a
    /// `context` line and nothing else.
    ///
    /// A `CONTEXT` LINE HOLDS FOR EVERY STATEMENT OF THE QUERY.  A word
    /// belongs to the statement it is written in, and `inherit(kind)` carries
    /// it into the scopes below; a `context` line is no statement and has no
    /// braces, so what it holds is written for every statement, at every
    /// depth, until one writes its own of the kind.  Every `context` line is
    /// installed before any statement is built (`crate::parser`), so a line
    /// holds for the statements before it as for those after it.
    fn is_global(&self) -> bool {
        self.prev.is_none()
    }

    /// The statement this context builds begins with the word `context`.
    pub fn mark_context_line(&self) {
        self.context_line.set(true);
    }

    /// The statement this context builds is a `context` line.
    pub fn is_context_line(&self) -> bool {
        self.context_line.get()
    }

    /// The word `context`, met in this statement: the rest of the line holds
    /// for every statement of the query.  Refused where it cannot mean that:
    /// a second `context` on the line (it is then met in the query's context,
    /// where the first one sent it), a line inside braces, and a word that
    /// does not begin its line (a term before it would be lost).
    pub fn open_context_line(&self) -> anyhow::Result<()> {
        let Some(prev) = self.get_prev() else {
            anyhow::bail!("`context` is written twice on one line: keep one, in front");
        };
        let query = prev
            .upgrade()
            .expect("the enclosing context outlives its statements");
        if !query.is_global() {
            anyhow::bail!(
                "a `context` line inside braces is not supported: a `context` line stands \
                 at the top level of the query, and holds for every statement of it"
            );
        }
        if !self.is_context_line() {
            anyhow::bail!(crate::statement::CONTEXT_BEGINS_ITS_LINE);
        }
        *query.open_line.borrow_mut() = Some(self.command.borrow().span().clone());
        self.set_alternative_context(prev);
        Ok(())
    }

    /// A setting of `kinds`, written as `text` at byte `at` of the query, on
    /// the `context` line now open.  ONE SETTING OF A KIND HOLDS FOR THE
    /// WHOLE QUERY, and position decides nothing: a second `context` line of
    /// a kind is refused, whichever line comes first, with both and the way
    /// to join them.  Two of a kind on one line are two expressions side by
    /// side, which the statement builder refuses once the line is read
    /// (`crate::verb::kind`).  OPEN (L2a): a limit and nesting are counted
    /// as one kind each, so two lines of `limits(…)` are refused even when
    /// they set different fields; the decisions list both among the words of
    /// a `context` line and say "one setting per kind" without naming them.
    fn admit(&self, kinds: &[(&'static str, bool)], text: &str, at: usize) -> Result<(), String> {
        let statement = self
            .open_line
            .borrow()
            .as_ref()
            .map(|line| line.start())
            .expect("a `context` line is open while its words are installed");
        let line = self.source[..at].matches('\n').count() + 1;
        let mut settings = self.settings.borrow_mut();
        for &(kind, joins) in kinds {
            let Some(first) = settings
                .iter()
                .find(|s| s.kind == kind && s.statement != statement)
            else {
                continue;
            };
            let join = if joins {
                format!(
                    ", or join them on one line: `context {} or {text}`",
                    first.text
                )
            } else if kind == "limits" {
                " `limits( … )`, with every field it sets".to_string()
            } else {
                String::new()
            };
            return Err(format!(
                "two `context` lines set the {kind}: `{}` on line {} and `{text}` on line \
                 {line}. One setting of a kind holds for the whole query, wherever its line \
                 stands: keep one{join}",
                first.text, first.line
            ));
        }
        for &(kind, _) in kinds {
            settings.push(ContextSetting {
                kind,
                text: text.to_string(),
                line,
                statement,
            });
        }
        Ok(())
    }

    /// The relationship that reaches a statement of this context's braces
    /// which writes no word of its own.
    ///
    /// A WORD SAYS HOW ITS OWN STATEMENT IS REACHED, so the braces of a
    /// statement are bare (any of the four relationships) unless something
    /// carries a word into them:
    ///
    /// - `inherit(relationship)` on this statement carries the word this
    ///   statement wrote, before `inherit` or after it, to every statement
    ///   below it; a `context` line ([`Self::is_global`]) carries what it
    ///   holds to every statement in braces (`inherit` is transitional: unit
    ///   L2b);
    /// - a word carried to this statement carries on, unless this statement
    ///   wrote its own, which ends the carry below it as it ends it for
    ///   itself.  OPEN (L1c): the decisions are silent on how a carried word
    ///   and a statement's own word meet below that statement; this keeps
    ///   the reading the rewrite `S W { C }` -> `S { W C }` preserves, and
    ///   `context` lines (L2b) replace both carriers.
    fn braces_relationship(&self) -> BlockRelationship {
        let carries = self.carries_relationship.get();
        // The bare braces ask for every relationship, so that parent and
        // child relate whether the edge is containment or a reference.  The
        // top level, which a `context` line holds for, is no braces: a
        // top-level statement relates to nothing.
        let bare = if self.is_global() {
            Edge::EVERY_REFERENCE
        } else {
            Edge::ALL
        };
        if let Some(written) = self.relationship.borrow().as_ref() {
            if carries || self.is_global() {
                return BlockRelationship::written(written.clone(), true);
            }
            return BlockRelationship::bare(bare, false);
        }
        if self.context.relationship().carries() {
            return self.context.relationship().carried();
        }
        BlockRelationship::bare(bare, carries)
    }

    /// The relationship that reaches this context's statement from its
    /// parent: the word it wrote, else what its block gives it.
    fn own_relationship(&self) -> BlockRelationship {
        match self.relationship.borrow().as_ref() {
            // It carries below if `inherit(relationship)` says so
            // ([`Self::braces_relationship`]).
            Some(written) => {
                BlockRelationship::written(written.clone(), self.carries_relationship.get())
            }
            None => self.context.relationship().clone(),
        }
    }

    /// The word this statement wrote, if it wrote one, and where.
    pub fn written_relationship(&self) -> Option<Setting<Relationship>> {
        self.relationship.borrow().clone()
    }

    /// Finalize this context into the command of the statement being built,
    /// with the record of its block.
    ///
    /// A context that redirects to global belongs to a `context` line.  Its
    /// words were installed on the query's context and hold for every
    /// statement, so the line keeps no command of its own — including the
    /// inheritance [`Self::derive`] seeded it with, which carries the words
    /// of the `context` lines built before it.  Dropping it is what makes "a
    /// `context` line is unit-only by construction" true rather than merely
    /// intended: a `context` line is not a statement and must never be held
    /// to the anchor rule (see [`Command::demands_anchoring`]).
    pub fn command(&self, span: Span) -> (Command, BlockContext) {
        let inherited = self.command.take();
        let (mut command, context) = if self.redirects_to_global() {
            (Command::new(span.clone()), self.context.without_terms())
        } else {
            (
                inherited,
                self.context.with_relationship(self.own_relationship()),
            )
        };
        if command.selectors().count() == 0 {
            command.extend(UnitVerb::new(span.clone()));
        }
        (command, context)
    }

    /// Add a term to the statement being built, or, on a `context` line, to
    /// the query's context, refused there when another line set its kind.
    pub fn extend_verb(&self, verb: Arc<dyn Verb>) -> Result<(), String> {
        let ctx = if let Some(alternative) = self.alternative_context.borrow().as_ref() {
            &alternative.upgrade().unwrap()
        } else {
            self
        };

        if ctx.is_global() {
            // One setting of a kind for the whole query; a hiding has no
            // kind and adds up.  What a `context` line holds is carried
            // everywhere.
            let mut kinds: Vec<(&'static str, bool)> = verb
                .kinds()
                .iter()
                .map(|kind| (kind.word(), true))
                .collect();
            if verb.as_limits().is_some() {
                kinds.push(("limits", false));
            }
            if verb.traversal_mode().is_some() {
                kinds.push(("nesting", false));
            }
            ctx.admit(&kinds, verb.span().as_str().trim(), verb.span().start())?;
            ctx.command.borrow_mut().extend(verb);
            ctx.command.borrow_mut().carry_everything();
        } else {
            ctx.command.borrow_mut().extend(verb);
            if ctx.carries_type.get() {
                // `inherit(type)` written before the type it carries.
                ctx.command.borrow_mut().carry_type();
            }
        }
        Ok(())
    }

    pub fn source(&self) -> Arc<String> {
        self.source.clone()
    }

    /// A relationship written on this statement, by a word or an expression
    /// of them, at `place`.  On a `context` line it is a setting of the
    /// query ([`Self::admit`]).
    ///
    /// A WORD SAYS HOW ITS STATEMENT IS REACHED FROM ITS PARENT.  It
    /// replaces, for this statement, whatever an enclosing statement was
    /// carrying down here, and the braces of this statement are bare again.
    /// It reaches the scopes below only if this statement also says
    /// `inherit(relationship)`, before the word or after it -- or if it is
    /// held by a `context` line ([`Self::is_global`]).  A top-level statement
    /// has no parent, and its word is refused where the statement is built
    /// (`crate::statement::parse`).  See [`Self::braces_relationship`].
    pub fn write_relationship(
        &self,
        relationship: Relationship,
        place: Span,
    ) -> anyhow::Result<()> {
        if self.is_global() {
            self.admit(
                &[("relationship", true)],
                place.as_str().trim(),
                place.start(),
            )
            .map_err(anyhow::Error::msg)?;
        }
        *self.relationship.borrow_mut() = Some(Setting::relationship(relationship, place));
        Ok(())
    }

    /// `forced` written on this statement, at `place`.  A statement says it
    /// once; a `context` line is no statement and has no parent to draw
    /// from.
    pub fn write_forced(&self, line: DrawnLine, place: Span) -> anyhow::Result<()> {
        if self.is_global() {
            anyhow::bail!(
                "`forced` draws a line from its parent, and a `context` line is not a statement"
            );
        }
        let mut forced = self.forced.borrow_mut();
        if let Some((_, first)) = forced.as_ref() {
            anyhow::bail!(
                "`forced` is written twice in one statement (first as `{}`): keep one, with \
                 every word it states (`forced(calls and writes)`)",
                first.as_str().trim()
            );
        }
        *forced = Some((line, place));
        Ok(())
    }

    /// The `forced` this statement wrote, if it did, and where.
    pub fn forced(&self) -> Option<(DrawnLine, Span)> {
        self.forced.borrow().clone()
    }

    /// `quiet` written on this statement, at `place`.  A statement says it
    /// once; a `context` line is no statement and draws nothing anyway.
    pub fn write_quiet(&self, place: Span) -> anyhow::Result<()> {
        if self.is_global() {
            anyhow::bail!(
                "`quiet` marks a statement as not drawn, and a `context` line is not a statement"
            );
        }
        let mut quiet = self.quiet.borrow_mut();
        if quiet.is_some() {
            anyhow::bail!("`quiet` is written twice in one statement: keep one, in front");
        }
        *quiet = Some(place);
        Ok(())
    }

    /// The `quiet` this statement wrote, if it did, and where.
    pub fn quiet(&self) -> Option<Span> {
        self.quiet.borrow().clone()
    }

    /// The statement this context builds stands at the top level of the
    /// query: the context of its block is the global one.
    pub fn statement_is_top_level(&self) -> bool {
        self.prev
            .as_ref()
            .and_then(|prev| prev.upgrade())
            .is_some_and(|prev| prev.is_global())
    }

    /// The statement being built stands at the top level of the query:
    /// this is the context of its block, and no block encloses it.
    pub fn is_top_level_block(&self) -> bool {
        self.is_global()
    }

    /// `inherit(relationship)`: the relationship in force for this
    /// statement's braces is carried into every scope below, until a
    /// statement writes its own.  With no word in force that is the bare
    /// scope, which the scopes below are anyway; and the word may be still
    /// to come ([`Self::write_relationship`]).
    pub fn carry_relationship(&self) {
        self.carries_relationship.set(true);
    }

    /// `inherit(type)`: the type this statement writes is carried into every
    /// scope below, until a statement writes its own.  The type may be
    /// written already or still to come ([`Self::extend_verb`]).
    pub fn carry_type(&self) {
        self.carries_type.set(true);
        self.command.borrow_mut().carry_type();
    }

    /// Set the shared ephemeral ops vec (called by LayerVerb::update_context).
    pub(crate) fn set_eph_ops(&self, ops: EphemeralOps) {
        *self.eph_ops.borrow_mut() = Some(ops);
    }

    /// Get the shared ephemeral ops vec (clones the Option<Arc>).
    pub(crate) fn get_eph_ops(&self) -> Option<EphemeralOps> {
        self.eph_ops.borrow().clone()
    }
}
