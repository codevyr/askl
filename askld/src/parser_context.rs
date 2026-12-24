use crate::{
    command::Command,
    relationship::{DrawnLine, Relationship},
    scope::{DefaultScope, Scope},
    span::Span,
    statement::context::{BlockContext, BlockRelationship, Setting},
    statement::{Selects, Statement},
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
    /// The command of this context's statement: what its block holds, and
    /// the words the statement writes itself.  Nothing of it reaches the
    /// statement's braces ([`Self::braces`] does).
    command: RefCell<Command>,
    /// What holds for every statement of this context's braces: what holds
    /// for the block this statement is written in, and the `context` lines
    /// of its braces.  It is what [`Self::derive`] derives a statement of
    /// the braces from, and nothing but a `context` line adds to it: NOTHING
    /// CARRIES BY ITSELF.  Of the query's context it is the block of the
    /// whole query.
    braces: RefCell<Command>,
    /// The record of the block this context's statement is written in: what
    /// holds there, and the relationship that reaches it from its parent
    /// when it writes none.  Made once, by [`Self::derive`]; a word the
    /// statement writes replaces that relationship in the record its
    /// command is built with ([`Self::command`]).
    context: BlockContext,
    /// The relationship this statement writes, by a word or an expression of
    /// them, and where: how it is reached from its parent.
    relationship: RefCell<Option<Setting<Relationship>>>,
    /// The relationship a `context` line of this context's braces sets, and
    /// where: how every statement of the braces, at any depth, is reached
    /// from its parent when it writes no word of its own.
    braces_line_relationship: RefCell<Option<Setting<Relationship>>>,
    /// `forced` was written on THIS statement: the line from its parent is
    /// drawn, stating this, and where the word stands.  Never carried.
    forced: RefCell<Option<(DrawnLine, Span)>>,
    /// `quiet` was written on THIS statement, and where.  Never carried.
    quiet: RefCell<Option<Span>>,
    /// `some` or `no` was written on THIS statement, and where: how it
    /// selects its parent.  Never carried.
    selects: RefCell<Option<(Selects, Span)>>,
    /// `symbol` was written on THIS statement, and where: it stands for
    /// symbols, not instances (`DECISIONS.md` §4h).  Never carried.
    symbol: RefCell<Option<Span>>,
    /// The set expression this statement's head is, once its source term is
    /// built (`crate::verb::source`), and the text it is written in.  Never
    /// carried.
    set_expression: RefCell<Option<(crate::verb::SetExpression, Span)>>,
    /// Shared ephemeral ops vec for the current layer block.
    /// Set by LayerVerb::update_context(), inherited by derive() so child
    /// contexts push ops to the same vec.
    eph_ops: RefCell<Option<EphemeralOps>>,
    /// The statement this context builds begins with the word `context`:
    /// it is a `context` line ([`Self::open_context_line`]).  Known before
    /// any of its words is built (`crate::statement::parse`).
    context_line: Cell<bool>,
    /// The `context` line of this context's braces whose words are being
    /// installed, by its statement's span.
    open_line: RefCell<Option<Span>>,
    /// Every setting a `context` line of this context's braces installed,
    /// by kind, with the line it came from.  One setting of a kind holds
    /// for the block ([`Self::admit`]).
    settings: RefCell<Vec<ContextSetting>>,
    /// How many braces enclose this context's statement: 0 for the query's
    /// context, 1 for a top-level statement.
    depth: usize,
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
        let braces = Command::new(Span::entire(source.clone()));
        Rc::new(Self {
            source,
            prev: None,
            alternative_context: RefCell::new(None),
            command: RefCell::new(command),
            braces: RefCell::new(braces),
            scope_factory: Some(scope_factory),
            context: BlockContext::top_level(),
            relationship: RefCell::new(None),
            braces_line_relationship: RefCell::new(None),
            forced: RefCell::new(None),
            quiet: RefCell::new(None),
            selects: RefCell::new(None),
            symbol: RefCell::new(None),
            set_expression: RefCell::new(None),
            eph_ops: RefCell::new(None),
            context_line: Cell::new(false),
            open_line: RefCell::new(None),
            settings: RefCell::new(Vec::new()),
            depth: 0,
        })
    }

    /// The context of a statement written in the braces of `from`'s
    /// statement (or at the top level, when `from` is the query's context).
    ///
    /// NOTHING CARRIES BY ITSELF.  The statement starts from what holds for
    /// the block it is written in ([`Self::braces`] of `from`): the `context`
    /// lines of that block and of every block around it, the nearer
    /// replacing the farther of a kind.  What `from`'s statement wrote for
    /// itself is not among them.  The statement's braces start from the same,
    /// and the `context` lines written in them are added there.
    pub fn derive(from: Rc<Self>, span: Span) -> Rc<Self> {
        // The record of the block is filled where the terms that hold for it
        // are cloned, with the relationship that holds for it.
        let mut context = BlockContext::new(from.braces_relationship());
        let command = from.braces.borrow().derive(span.clone(), &mut context);
        debug_assert_eq!(
            context.describes(&command),
            Ok(0),
            "the record of a block describes exactly what holds for its statements"
        );
        let mut again = BlockContext::new(from.braces_relationship());
        let braces = from.braces.borrow().derive(span, &mut again);
        Rc::new(Self {
            source: from.source.clone(),
            prev: Some(Rc::downgrade(&from)),
            alternative_context: RefCell::new(from.alternative_context.borrow().clone()),
            command: RefCell::new(command),
            braces: RefCell::new(braces),
            scope_factory: None,
            context,
            // What a statement says of itself is not said of the next one.
            relationship: RefCell::new(None),
            braces_line_relationship: RefCell::new(None),
            forced: RefCell::new(None),
            quiet: RefCell::new(None),
            selects: RefCell::new(None),
            symbol: RefCell::new(None),
            set_expression: RefCell::new(None),
            eph_ops: RefCell::new(from.get_eph_ops()),
            context_line: Cell::new(false),
            open_line: RefCell::new(None),
            settings: RefCell::new(Vec::new()),
            depth: from.depth + 1,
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

    /// Give `verb` to this context: it consumes it (a relationship word,
    /// `context`, `forced`, `quiet`, a layer) or hands it back for the
    /// command.  On a `context` line the words are told so by the context
    /// they are given to ([`Self::block_of_line`]).
    pub fn consume(&self, verb: Arc<dyn Verb>) -> Result<Option<Arc<dyn Verb>>> {
        if !verb.update_context(self)? {
            Ok(Some(verb))
        } else {
            Ok(None)
        }
    }

    pub fn set_alternative_context(&self, alternative: Weak<ParserContext>) {
        *self.alternative_context.borrow_mut() = Some(alternative);
    }

    /// The context of the block whose `context` line this context builds,
    /// once the word `context` has been met ([`Self::open_context_line`]):
    /// the line's words are installed there and hold for every statement of
    /// that block, at any depth.
    fn block_of_line(&self) -> Option<Rc<ParserContext>> {
        self.alternative_context
            .borrow()
            .as_ref()
            .map(|block| block.upgrade().expect("a block outlives its lines"))
    }

    /// True once `context` has redirected this line's words to its block
    /// ([`Self::open_context_line`]).  A word landing there holds for every
    /// statement of the block rather than joining a statement of its own,
    /// which is why `install_verb` (`crate::verb`) refuses names, sources
    /// and labels at this point.
    pub fn redirects_to_block(&self) -> bool {
        self.alternative_context.borrow().is_some()
    }

    pub fn get_prev(&self) -> Option<Weak<ParserContext>> {
        self.prev.clone()
    }

    /// The query's context, the only one with no predecessor: the record of
    /// the top level, which is the whole query.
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

    /// Where the statement this context builds is written, whole.
    pub fn statement_span(&self) -> Span {
        self.command.borrow().span().clone()
    }

    /// The depth a hiding word written in this context's statement holds
    /// at (`crate::verb::Hiding`).  Hiding words apply farther out first,
    /// then as written (`crate::statement::hidden`): on a `context` line,
    /// the depth of the line's block (0 for the whole query); on a
    /// statement, one deeper than the lines of the block it is written in,
    /// so that its own words come after what its block hides.  A
    /// statement's own words and the lines of its braces share a depth and
    /// never meet: the first hold for the statement alone, the second for
    /// the statements of its braces alone.
    pub fn hiding_level(&self) -> usize {
        if self.is_context_line() {
            self.depth - 1
        } else {
            self.depth
        }
    }

    /// The word `context`, met in this statement: the rest of the line holds
    /// for every statement of the block it is written in, at any depth (at
    /// the top level, of the whole query), and not for the statement that
    /// owns the braces.  Refused where it cannot mean that: a second
    /// `context` on the line, and a word that does not begin its line (a
    /// term before it would be lost).
    pub fn open_context_line(&self) -> anyhow::Result<()> {
        if self.redirects_to_block() {
            anyhow::bail!("`context` is written twice on one line: keep one, in front");
        }
        if !self.is_context_line() {
            anyhow::bail!(crate::statement::CONTEXT_BEGINS_ITS_LINE);
        }
        let block = self
            .get_prev()
            .expect("a `context` line is written in a block");
        let owner = block
            .upgrade()
            .expect("the enclosing context outlives its statements");
        *owner.open_line.borrow_mut() = Some(self.command.borrow().span().clone());
        self.set_alternative_context(block);
        Ok(())
    }

    /// What a message calls the block of this context's braces.
    fn block_words(&self) -> &'static str {
        if self.is_global() {
            "the whole query"
        } else {
            "every statement of its braces"
        }
    }

    /// A setting of `kinds`, written as `text` at byte `at` of the query, on
    /// the `context` line of this context's braces now open.  ONE SETTING OF
    /// A KIND HOLDS FOR A BLOCK, and position decides nothing: a second
    /// `context` line of a kind in the same braces is refused, whichever
    /// line comes first, with both and the way to join them.  Two of a kind
    /// on one line are two expressions side by side, which the statement
    /// builder refuses once the line is read (`crate::verb::kind`).  A line
    /// in braces nearer the statement replaces the farther one of its kind
    /// ([`Command::extend`]), and is no second line of the block.  OPEN
    /// (L2a): a limit and nesting are counted as one kind each, so two lines
    /// of `limits(…)` are refused even when they set different fields; the
    /// decisions list both among the words of a `context` line and say "one
    /// setting per kind" without naming them.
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
                 {line}. One setting of a kind holds for {}, wherever its line stands: \
                 keep one{join}",
                first.text,
                first.line,
                self.block_words()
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
    /// A WORD SAYS HOW ITS OWN STATEMENT IS REACHED, and acts on that
    /// statement only, so the braces of a statement are bare (any of the
    /// four relationships) unless a `context` line sets the relationship:
    /// a line of these braces, else the one that holds for the block this
    /// context's statement is written in, to every depth.
    fn braces_relationship(&self) -> BlockRelationship {
        if let Some(line) = self.braces_line_relationship.borrow().as_ref() {
            return BlockRelationship::written(line.clone(), true);
        }
        if self.context.relationship().carries() {
            return self.context.relationship().carried();
        }
        // The bare braces ask for every relationship, so that parent and
        // child relate whether the edge is containment or a reference.  The
        // top level is no braces: a top-level statement relates to nothing.
        let bare = if self.is_global() {
            Edge::EVERY_REFERENCE
        } else {
            Edge::ALL
        };
        BlockRelationship::bare(bare, false)
    }

    /// The relationship that reaches this context's statement from its
    /// parent: the word it wrote, else what its block gives it.
    ///
    /// A FORCED STATEMENT TAKES NO RELATIONSHIP FROM ITS BLOCK
    /// (`DECISIONS.md` §4b): its line is drawn as its `forced( … )` says, so
    /// a `context` relationship of the block does not apply to it, and it is
    /// reached by every relationship, as bare braces are.  (A word written on
    /// it is refused where the statement is built.)  What else of the block
    /// it takes -- project, type, package, hiding, nesting, limits -- it
    /// takes as every statement of the block does: they say what it selects,
    /// and it is selected by its own words.
    fn own_relationship(&self) -> BlockRelationship {
        match self.relationship.borrow().as_ref() {
            Some(written) => BlockRelationship::written(written.clone(), false),
            None if self.forced.borrow().is_some() => BlockRelationship::bare(Edge::ALL, false),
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
    /// A context that redirects to its block belongs to a `context` line.
    /// Its words were installed on the block and hold for its statements, so
    /// the line keeps no command of its own — including what holds for the
    /// block, which [`Self::derive`] seeded it with.  Dropping it is what
    /// makes "a `context` line is unit-only by construction" true rather
    /// than merely intended: a `context` line is not a statement and must
    /// never be held to the top-level refusal (`crate::statement::anchor`).
    ///
    /// The query's context has no statement of its own; its command is what
    /// holds for the whole query.
    pub fn command(&self, span: Span) -> (Command, BlockContext) {
        let (mut command, context) = if self.redirects_to_block() {
            (Command::new(span.clone()), self.context.without_terms())
        } else if self.is_global() {
            (
                self.braces.take(),
                self.context.with_relationship(self.own_relationship()),
            )
        } else {
            (
                self.command.take(),
                self.context.with_relationship(self.own_relationship()),
            )
        };
        if command.selectors().count() == 0 {
            command.extend(UnitVerb::new(span.clone()));
        }
        command.set_set_expression(self.set_expression.take());
        (command, context)
    }

    /// Add a term to the statement being built, or, on a `context` line, to
    /// what holds for its block, refused there when another line of the
    /// block set its kind.
    pub fn extend_verb(&self, verb: Arc<dyn Verb>) -> Result<(), String> {
        let Some(block) = self.block_of_line() else {
            self.command.borrow_mut().extend(verb);
            return Ok(());
        };
        // One setting of a kind for the block; a hiding word has no kind
        // and adds up.  A setting replaces one of its kind that holds for the block
        // from farther out ([`Command::extend`]).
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
        block.admit(&kinds, verb.span().as_str().trim(), verb.span().start())?;
        block.braces.borrow_mut().hold(verb);
        Ok(())
    }

    pub fn source(&self) -> Arc<String> {
        self.source.clone()
    }

    /// A relationship written at `place`, by a word or an expression of
    /// them: on a statement, how that statement is reached from its parent;
    /// on a `context` line, a setting of its block ([`Self::admit`]), how
    /// every statement of the block that writes no word of its own is
    /// reached.
    ///
    /// A WORD SAYS HOW ITS STATEMENT IS REACHED FROM ITS PARENT, and acts on
    /// that statement only: it replaces, for this statement, the relationship
    /// that holds for its block, and the braces of this statement are given
    /// what holds for the block again.  A top-level statement has no parent,
    /// and its word is refused where the statement is built
    /// (`crate::statement::parse`).  See [`Self::braces_relationship`].
    pub fn write_relationship(
        &self,
        relationship: Relationship,
        place: Span,
    ) -> anyhow::Result<()> {
        if let Some(block) = self.block_of_line() {
            block
                .admit(
                    &[("relationship", true)],
                    place.as_str().trim(),
                    place.start(),
                )
                .map_err(anyhow::Error::msg)?;
            *block.braces_line_relationship.borrow_mut() =
                Some(Setting::relationship(relationship, place));
            return Ok(());
        }
        *self.relationship.borrow_mut() = Some(Setting::relationship(relationship, place));
        Ok(())
    }

    /// `forced` written on this statement, at `place`.  A statement says it
    /// once; a `context` line is no statement and has no parent to draw
    /// from.
    pub fn write_forced(&self, line: DrawnLine, place: Span) -> anyhow::Result<()> {
        if self.redirects_to_block() {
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
        if self.redirects_to_block() {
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

    /// `some` or `no` written on this statement, at `place`: the word in
    /// front of a statement in braces that says how it selects its parent.
    /// A statement says one of them, once; a `context` line is no statement
    /// and has no parent to select.  Each refusal begins with the word's own
    /// clause ([`Selects::clause`]).
    pub fn write_selects(&self, selects: Selects, place: Span) -> anyhow::Result<()> {
        let word = selects.word();
        if self.redirects_to_block() {
            anyhow::bail!(
                "`{word}` {}, and a `context` line is not a statement",
                selects.clause()
            );
        }
        let mut written = self.selects.borrow_mut();
        match written.as_ref() {
            Some((first, _)) if *first == selects => {
                anyhow::bail!("`{word}` is written twice in one statement: keep one, in front")
            }
            // The two words select the parent in opposite ways.
            Some(_) => anyhow::bail!(
                "`no` beside `some`: one keeps the parent when the statement finds something, \
                 the other when it finds nothing: keep one"
            ),
            None => {}
        }
        *written = Some((selects, place));
        Ok(())
    }

    /// The `some` or `no` this statement wrote, if it did, and where.
    pub fn selects(&self) -> Option<(Selects, Span)> {
        self.selects.borrow().clone()
    }

    /// `symbol` written on this statement, at `place` (`DECISIONS.md` §4h:
    /// the statement stands for the symbols of its instances).  A statement
    /// says it once; a `context` line is no statement and stands for
    /// nothing.
    pub fn write_symbol(&self, place: Span) -> anyhow::Result<()> {
        if self.redirects_to_block() {
            anyhow::bail!(
                "`symbol` makes a statement stand for symbols, and a `context` line is not a \
                 statement: write `symbol` on each statement that stands for symbols"
            );
        }
        let mut symbol = self.symbol.borrow_mut();
        if symbol.is_some() {
            anyhow::bail!("`symbol` is written twice in one statement: keep one");
        }
        *symbol = Some(place);
        Ok(())
    }

    /// The set expression this statement's head is (`crate::verb::source`),
    /// written at `written`.
    pub(crate) fn write_set_expression(
        &self,
        expression: crate::verb::SetExpression,
        written: Span,
    ) {
        *self.set_expression.borrow_mut() = Some((expression, written));
    }

    /// The `symbol` this statement wrote, if it did, and where.
    pub fn symbol(&self) -> Option<Span> {
        self.symbol.borrow().clone()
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

    /// Set the shared ephemeral ops vec (called by LayerVerb::update_context).
    pub(crate) fn set_eph_ops(&self, ops: EphemeralOps) {
        *self.eph_ops.borrow_mut() = Some(ops);
    }

    /// Get the shared ephemeral ops vec (clones the Option<Arc>).
    pub(crate) fn get_eph_ops(&self) -> Option<EphemeralOps> {
        self.eph_ops.borrow().clone()
    }
}
