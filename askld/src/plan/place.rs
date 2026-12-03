//! `place_reads`: WHERE SQL ENDS (`7-ir.md` §4 and §10; decisions 10 to 12).
//!
//! A pure function of the IR, the bounded counts and the budgets: no
//! database, no clock, no cache state, no global.  The IR is built unfused
//! (each instruction a read of its own); this decides, instruction by
//! instruction, whether it stays a read of its own -- its result whole,
//! combined in the engine (bound as ids, or an operand of a set step) -- or
//! whether it would generate too much and is FUSED INTO ITS CONSUMER AS A
//! TEST in the consumer's SQL (the user, 2026-11-30: "we can fuse if
//! individual instructions generate too much results").
//!
//! How one core is placed (`2-algebra.md` §5: "root the core at its
//! smallest whole statement and plan outward"):
//!
//! - THE ROOT is the statement with the smallest exact count of those read
//!   whole by themselves (their wave-0 probe resolved).  With none whole, it
//!   is the statement whose words or sources name a start with the smallest
//!   count (an exact count before "more than"; a lower "more than" before a
//!   higher; an uncounted one last).  TIES GO TO THE STATEMENT WRITTEN
//!   FIRST (the lower number): the choice reads no hash order.  With
//!   nothing that names a start, the core stops ([`Stop::NothingAnchors`]).
//!   OPEN (A3): with no whole statement and more than two statements, "the
//!   smaller extent drives" (`7-ir.md` §10.3) is read as the smallest count
//!   of a statement's own rows; the alternative, the smallest walk of its
//!   lines by the count read, needs counts per line that nothing makes yet.
//! - FROM THE ROOT OUTWARD, line by line (lines in number order): a line
//!   from a statement read whole is a read of its own, walking from that
//!   statement's ids; the statement at the other end is read by itself when
//!   it is whole (its ids bound into the line's read as a test) and fused
//!   into the line's read as a test when it is not.  A line from a fused
//!   statement, or from a root that was not read whole, is fused into the
//!   same read one level deeper, and so is the statement beyond it unless
//!   it is whole.
//! - LISTINGS are read after their core, each from what the core kept of
//!   its parent, or for a listing at top level, of its child in the core
//!   (`2-algebra.md` §5: "a listing is an outer step run after
//!   the core, and may be cut"; the input of a listing may be cut, modes
//!   table of §2).  A listing is never fused and never narrows.
//! - OPERANDS: a label whose value was whole and a materialised source are
//!   read by themselves, before the statement that combines them; a label
//!   that was cut (or whose value is not known) and `all` are fused into
//!   the statement's read (`7-ir.md` §10.4).
//!
//! THE RULES, each held by a test of `super::tests`:
//!
//! 1. Never split across a cut value: a value that is not whole is never a
//!    read whose rows another read is driven by or binds; it is fused
//!    (`never_split_across_a_cut_value`).
//! 2. A read before every set operand: a whole operand is read by itself
//!    before the statement that combines it; a cut one is fused into that
//!    statement's read (`a_read_before_every_set_operand`).
//! 3. The budget is the driver's extent: a walk from a target reads at most
//!    [`Budgets::target_walk`] references, an extent walk (and a root's own
//!    rows) at most [`Budgets::extent_walk`] rows of the type it visits; a
//!    read counted past its budget is [`ReadMode::Cut`], a lower bound
//!    (decision 12), one counted within it [`ReadMode::Whole`], one not
//!    counted to its budget [`ReadMode::AtRunTime`]; at most
//!    [`Budgets::tests`] tests and [`Budgets::depth`] levels in one read,
//!    else a stop (`a_walk_is_whole_to_its_budget_and_cut_past_it`,
//!    `one_read_holds_at_most_k_tests`, `one_read_nests_at_most_d_deep`).
//! 4. Staging only from a whole stage: ids are bound into a later read only
//!    from a read that is whole; a root that is not read whole has its
//!    lines fused into its own read (`staging_only_from_a_whole_stage`).
//! 5. A fence on every walk from a target and on every bound id array that
//!    is not the read's sole anchor (`a_fence_on_every_walk_from_a_target`,
//!    `a_fence_on_every_bound_id_array_that_is_not_the_sole_anchor`).  A
//!    fused line is a test of each row of its read (a lookup, `LIMIT 1`),
//!    not a walk, and has no fence.
//!
//! (`7-ir.md` §4 rule 6, `where` in the reads of the sources of its
//! statement, is the engine's already: a source reads its statement's
//! filter.  Its last sentence, a label never fused, is replaced by §10.4.)
//!
//! And the sentence that stops the list from growing (`7-ir.md` §4, kept by
//! §10.5): A RULE OF `place_reads` EXISTS ONLY TO KEEP A READ EXACT OR
//! WITHIN ITS BUDGET; A RULE THAT ONLY MAKES A CORRECT PLAN FASTER BELONGS
//! IN THAT RELATION'S SQL VARIANT, PROVED BY `EXPLAIN ANALYZE`.
//!
//! OPEN (A3), each the conservative reading:
//! - K counts every instruction fused into a read and every id array bound
//!   into it that does not drive it (a fused line and the statement beyond
//!   it are two tests); `7-ir.md` says only "K = 16 tests".
//! - D is the depth of the deepest fused instruction (a test of the read's
//!   own rows is depth 1); its default is in [`super::budgets::DEPTH`].
//! - A walk from a child along containment (what holds the child) is
//!   counted as an extent walk, unfenced: rule 5 names walks from a target,
//!   and a target is what references name.
//! - A `some` statement and one between two that start have no read of
//!   their own words (they name nothing), so they are never whole by
//!   themselves and never a root: they are fused.
//! - A `quiet` statement is placed as any other: it is computed.
//! - A drawn statement is a core of its own (it has no condition).
//! - The stop texts are not in the design; they are written here.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use super::{
    Arm, Budgets, ConditionOp, Count, Counts, End, Ir, RowType, Source, StatementOp, Value, Walk,
};
use crate::statement::Role;
/// The plan placed: the reads, where every instruction went, the cores and
/// their roots, and the stops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub budgets: Budgets,
    pub cores: Vec<CorePlan>,
    pub reads: Vec<Read>,
    pub placement: BTreeMap<Value, Placement>,
    pub stops: Vec<Stop>,
}

/// One core: its statements and lines, and the statement it is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorePlan {
    pub tree: usize,
    /// Its statements, in order.
    pub statements: Vec<Value>,
    /// Its lines, in order.
    pub conditions: Vec<Value>,
    pub root: Option<Value>,
    pub why: RootWhy,
}

/// Why a core's root is the statement it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootWhy {
    /// The smallest statement read whole by itself, with its count.
    SmallestWhole(u64),
    /// No statement was read whole: the smallest side that names a start,
    /// with its count when one was made.
    NoneWhole(Option<Count>),
    /// Nothing in the core names where to start.
    Nothing,
}

/// Where one instruction went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Read by itself: the read at this position of [`Placed::reads`].
    Read(usize),
    /// Fused into that read as a test, `depth` levels down.
    Fused { read: usize, depth: usize },
}

/// When a read runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// A set operand, read before the statement that combines it.
    Operand,
    /// A read of a core.
    Core,
    /// A listing, read after its core from what the core kept.
    Listing,
}

/// One read: one SQL statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    /// The instruction it computes.
    pub of: Value,
    pub stage: Stage,
    pub driver: Driver,
    /// Whole values bound into it as id arrays that do not drive it, each
    /// fenced or not.
    pub bound: Vec<Bound>,
    /// The instructions fused into it, each with its depth (1: a test of
    /// the read's own rows).
    pub tests: Vec<(Value, usize)>,
    pub mode: ReadMode,
}

/// What leads to a read's rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Driver {
    /// The statement's own words, by the index.
    Own,
    /// The whole value of an earlier statement (a label's definition), as
    /// it was read.
    Given(Value),
    /// The rows a source materialised into its layer.
    Materialised,
    /// The statement's operands: one, bound as ids, or their `union`,
    /// combined in the engine and bound as one array.
    Operands(Vec<Value>),
    /// A walk from a whole value along a line.
    Walk { from: Value, arms: Vec<WalkArm> },
    /// What was kept of the listing's neighbour: its parent, or, for a
    /// listing at top level, the first of its children in the core (else
    /// its first child).
    Kept(Value),
}

/// One relation a walk reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkArm {
    pub walk: Walk,
    pub kind: WalkKind,
    /// The row type the walk visits, which its budget counts.
    pub rows: RowType,
    pub budget: u64,
    /// `MATERIALIZED`, read no further than the budget (rule 5).
    pub fenced: bool,
    pub count: Option<Count>,
}

/// The two budgets a walk is under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkKind {
    /// From a target: references to a set of symbols.
    Target,
    /// An extent: what a set of instances holds or refers to, or what holds
    /// them.
    Extent,
}

/// A whole value bound into a read that it does not drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bound {
    pub value: Value,
    pub fenced: bool,
}

/// What a read returns, as far as the counts say before it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadMode {
    /// Its driver fits its budget: the read is exact.
    Whole,
    /// Its driver is past its budget: the read keeps what it reached, a
    /// lower bound (decision 12).
    Cut,
    /// Not counted to its budget: its fence decides when it runs.
    AtRunTime,
}

/// Where no placement keeps the reads within the rules and the budgets.
/// Each names the statement the refusal is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// Nothing in a core names where to start (`7-ir.md` §10.4: "the
    /// refusal remains only where nothing anchors the fused read").
    NothingAnchors { statement: Value },
    /// One read would hold more tests than K.
    TooManyTests {
        statement: Value,
        read: usize,
        tests: usize,
    },
    /// One read would nest its tests deeper than D.
    TooDeep {
        statement: Value,
        read: usize,
        depth: usize,
    },
}

impl Stop {
    /// The text of the refusal.  OPEN (A3): the design gives no words.
    pub fn sentence(&self, ir: &Ir, placed: &Placed) -> String {
        let text = |v: Value| {
            ir.statement(v)
                .map(|s| s.text.clone())
                .unwrap_or_else(|| format!("%{v}"))
        };
        match *self {
            Stop::NothingAnchors { statement } => format!(
                "`{}` cannot be read: nothing in it or in the statements it is \
                 matched with names where to start (a name, a glob or a source \
                 that is not `all`)",
                text(statement)
            ),
            Stop::TooManyTests {
                statement, tests, ..
            } => format!(
                "`{}` cannot be read within the budgets: one of its reads would \
                 hold {tests} tests, more than the {} a read may hold",
                text(statement),
                placed.budgets.tests
            ),
            Stop::TooDeep {
                statement, depth, ..
            } => format!(
                "`{}` cannot be read within the budgets: one of its reads would \
                 nest its tests {depth} deep, more than the {} a read may nest",
                text(statement),
                placed.budgets.depth
            ),
        }
    }
}

/// Where a statement's rows are, once placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Host {
    /// Read whole by itself: its ids can drive a later read.
    Staged,
    /// Inside that read, `depth` levels down (0: the read's own rows).
    In { read: usize, depth: usize },
}

struct Placer<'a> {
    ir: &'a Ir,
    counts: &'a Counts,
    budgets: &'a Budgets,
    reads: Vec<Read>,
    /// For each read, the statement a stop about it names.
    about: Vec<Value>,
    placement: BTreeMap<Value, Placement>,
    cores: Vec<CorePlan>,
    stops: Vec<Stop>,
}

/// Place the reads of `ir`, given what was counted, within `budgets`.
pub fn place_reads(ir: &Ir, counts: &Counts, budgets: &Budgets) -> Placed {
    let mut placer = Placer {
        ir,
        counts,
        budgets,
        reads: Vec::new(),
        about: Vec::new(),
        placement: BTreeMap::new(),
        cores: Vec::new(),
        stops: Vec::new(),
    };
    let trees: BTreeSet<usize> = ir.statements().map(|(_, s)| s.tree).collect();
    for tree in trees {
        placer.tree(tree);
    }
    placer.order_reads();
    placer.check_budgets();
    Placed {
        budgets: *budgets,
        cores: placer.cores,
        reads: placer.reads,
        placement: placer.placement,
        stops: placer.stops,
    }
}

impl Placer<'_> {
    fn statement(&self, v: Value) -> &StatementOp {
        self.ir.statement(v).expect("a statement")
    }

    fn count(&self, v: Value) -> Option<Count> {
        self.counts.own.get(&v).copied()
    }

    /// Read whole by itself: an exact count within the extent budget.
    fn whole(&self, v: Value) -> bool {
        matches!(self.count(v), Some(c @ Count::Exact(_)) if c.fits(self.budgets.extent_walk) == Some(true))
    }

    /// A read of a statement's own rows (or an operand's): whole within the
    /// extent budget, cut past it, else decided at run time.
    fn own_mode(&self, v: Value) -> ReadMode {
        match self.count(v).and_then(|c| c.fits(self.budgets.extent_walk)) {
            Some(true) => ReadMode::Whole,
            Some(false) => ReadMode::Cut,
            None => ReadMode::AtRunTime,
        }
    }

    /// Whether the statement's words or sources name where to start.
    fn anchored(&self, s: &StatementOp) -> bool {
        s.tests_name
            || s.operands.iter().any(|o| {
                !matches!(
                    self.ir.operand(*o).map(|o| o.source),
                    Some(Source::All) | None
                )
            })
    }

    fn push(&mut self, read: Read, about: Value) -> usize {
        self.reads.push(read);
        self.about.push(about);
        self.reads.len() - 1
    }

    fn fuse(&mut self, v: Value, read: usize, depth: usize) {
        self.placement.insert(v, Placement::Fused { read, depth });
        self.reads[read].tests.push((v, depth));
    }

    fn tree(&mut self, tree: usize) {
        let statements: Vec<Value> = self
            .ir
            .statements()
            .filter(|(_, s)| s.tree == tree)
            .map(|(v, _)| v)
            .collect();

        // The operands read by themselves come first: a read before every
        // set operand (rule 2).
        for &v in &statements {
            for &o in &self.statement(v).operands.clone() {
                let Some(operand) = self.ir.operand(o) else {
                    continue;
                };
                let driver = match operand.source {
                    Source::Label { provider: Some(p) } if self.whole(o) => Driver::Given(p),
                    Source::Materialised => Driver::Materialised,
                    _ => continue,
                };
                let mode = self.own_mode(o);
                let at = self.push(
                    Read {
                        of: o,
                        stage: Stage::Operand,
                        driver,
                        bound: Vec::new(),
                        tests: Vec::new(),
                        mode,
                    },
                    v,
                );
                self.placement.insert(o, Placement::Read(at));
            }
        }

        // The cores: the statements in the core joined by their lines; a
        // drawn statement is not joined to its parent.
        let in_core: BTreeSet<Value> = statements
            .iter()
            .copied()
            .filter(|v| self.statement(*v).role == Role::Core)
            .collect();
        let lines: Vec<(Value, ConditionOp)> = self
            .ir
            .conditions()
            .filter(|(_, c)| in_core.contains(&c.child) && in_core.contains(&c.parent))
            .map(|(v, c)| (v, *c))
            .collect();
        let mut component: BTreeMap<Value, Value> = in_core.iter().map(|v| (*v, *v)).collect();
        fn find(component: &mut BTreeMap<Value, Value>, v: Value) -> Value {
            let p = component[&v];
            if p == v {
                return v;
            }
            let r = find(component, p);
            component.insert(v, r);
            r
        }
        for (_, c) in &lines {
            let (a, b) = (
                find(&mut component, c.parent),
                find(&mut component, c.child),
            );
            let (lo, hi) = (a.min(b), a.max(b));
            component.insert(hi, lo);
        }
        let mut cores: BTreeMap<Value, Vec<Value>> = BTreeMap::new();
        for &v in &in_core {
            let r = find(&mut component, v);
            cores.entry(r).or_default().push(v);
        }
        for (_, members) in cores {
            let set: BTreeSet<Value> = members.iter().copied().collect();
            let core_lines: Vec<(Value, ConditionOp)> = lines
                .iter()
                .filter(|(_, c)| set.contains(&c.child))
                .copied()
                .collect();
            self.core(tree, members, core_lines);
        }

        // The listings, after their cores, in order.
        for &v in &statements {
            let s = self.statement(v);
            if s.role != Role::Listing {
                continue;
            }
            let children: Vec<Value> = statements
                .iter()
                .copied()
                .filter(|c| self.statement(*c).parent == Some(v))
                .collect();
            let neighbour = s.parent.or_else(|| {
                children
                    .iter()
                    .copied()
                    .find(|c| self.statement(*c).role == Role::Core)
                    .or_else(|| children.first().copied())
            });
            let driver = match neighbour {
                Some(n) => Driver::Kept(n),
                None => Driver::Own,
            };
            let at = self.push(
                Read {
                    of: v,
                    stage: Stage::Listing,
                    driver,
                    bound: Vec::new(),
                    tests: Vec::new(),
                    mode: ReadMode::AtRunTime,
                },
                v,
            );
            self.placement.insert(v, Placement::Read(at));
        }
    }

    /// The root of a core, and why.
    fn root(&self, members: &[Value]) -> (Option<Value>, RootWhy) {
        let smallest_whole = members
            .iter()
            .filter_map(|&v| match self.count(v) {
                Some(Count::Exact(n)) => Some((n, v)),
                _ => None,
            })
            .min();
        if let Some((n, v)) = smallest_whole {
            return (Some(v), RootWhy::SmallestWhole(n));
        }
        let smallest_side = members
            .iter()
            .copied()
            .filter(|&v| self.anchored(self.statement(v)))
            .min_by_key(|&v| {
                let count = self.count(v);
                (count.is_none(), count.map(Count::rank), v)
            });
        match smallest_side {
            Some(v) => (Some(v), RootWhy::NoneWhole(self.count(v))),
            None => (None, RootWhy::Nothing),
        }
    }

    /// A statement's own read: from its sources when it has any that name
    /// a start, else from its words.  Its operands that are not read by
    /// themselves are fused into it.
    fn read_statement(&mut self, v: Value, stage: Stage, about: Value) -> usize {
        let s = self.statement(v).clone();
        let anchoring: Vec<Value> = s
            .operands
            .iter()
            .copied()
            .filter(|o| !matches!(self.ir.operand(*o).map(|o| o.source), Some(Source::All)))
            .collect();
        let driver = if anchoring.is_empty() {
            Driver::Own
        } else {
            Driver::Operands(anchoring)
        };
        let mode = self.own_mode(v);
        let at = self.push(
            Read {
                of: v,
                stage,
                driver,
                bound: Vec::new(),
                tests: Vec::new(),
                mode,
            },
            about,
        );
        self.placement.insert(v, Placement::Read(at));
        for &o in &s.operands {
            if !self.placement.contains_key(&o) {
                self.fuse(o, at, 1);
            }
        }
        at
    }

    /// A statement fused into `read` at `depth`: its whole operands bound
    /// into that read (fenced: they do not drive it), the rest fused there.
    fn fuse_statement(&mut self, v: Value, read: usize, depth: usize) {
        self.fuse(v, read, depth);
        for o in self.statement(v).operands.clone() {
            if matches!(self.placement.get(&o), Some(Placement::Read(_))) {
                self.reads[read].bound.push(Bound {
                    value: o,
                    fenced: true,
                });
            } else {
                self.fuse(o, read, depth);
            }
        }
    }

    /// The arms of a walk along `line` from its `from` end.
    fn arms(&self, value: Value, line: &ConditionOp, from: End) -> Vec<WalkArm> {
        let mut arms = Vec::new();
        let mut arm = |walk_arm: Arm, rows: RowType| {
            let walk = Walk {
                from,
                arm: walk_arm,
            };
            let kind = match (from, walk_arm) {
                (End::Child, Arm::References) => WalkKind::Target,
                _ => WalkKind::Extent,
            };
            let budget = match kind {
                WalkKind::Target => self.budgets.target_walk,
                WalkKind::Extent => self.budgets.extent_walk,
            };
            arms.push(WalkArm {
                walk,
                kind,
                rows,
                budget,
                fenced: kind == WalkKind::Target,
                count: self.counts.walks.get(&(value, walk)).copied(),
            });
        };
        if line.edge.refs().is_some() {
            arm(Arm::References, RowType::Reference);
        }
        if line.edge.has() {
            arm(Arm::Containment, RowType::Instance);
        }
        arms
    }

    fn core(&mut self, tree: usize, members: Vec<Value>, lines: Vec<(Value, ConditionOp)>) {
        let (root, why) = self.root(&members);
        self.cores.push(CorePlan {
            tree,
            statements: members.clone(),
            conditions: lines.iter().map(|(v, _)| *v).collect(),
            root,
            why,
        });
        let Some(root) = root else {
            self.stops.push(Stop::NothingAnchors {
                statement: members[0],
            });
            return;
        };

        let r = self.read_statement(root, Stage::Core, root);
        let mut host: HashMap<Value, Host> = HashMap::new();
        host.insert(
            root,
            if self.reads[r].mode == ReadMode::Whole {
                Host::Staged
            } else {
                Host::In { read: r, depth: 0 }
            },
        );
        let mut queue = VecDeque::from([root]);
        while let Some(x) = queue.pop_front() {
            // The lines at x, in number order, with the statement beyond.
            let at_x: Vec<(Value, ConditionOp, End, Value)> = lines
                .iter()
                .filter_map(|(v, c)| {
                    if c.parent == x {
                        Some((*v, *c, End::Parent, c.child))
                    } else if c.child == x {
                        Some((*v, *c, End::Child, c.parent))
                    } else {
                        None
                    }
                })
                .collect();
            for (value, line, from, y) in at_x {
                if host.contains_key(&y) {
                    continue;
                }
                match host[&x] {
                    Host::Staged => {
                        let arms = self.arms(value, &line, from);
                        let mode = walk_mode(&arms);
                        let at = self.push(
                            Read {
                                of: value,
                                stage: Stage::Core,
                                driver: Driver::Walk { from: x, arms },
                                bound: Vec::new(),
                                tests: Vec::new(),
                                mode,
                            },
                            root,
                        );
                        self.placement.insert(value, Placement::Read(at));
                        if self.whole(y) {
                            self.read_statement(y, Stage::Core, root);
                            self.reads[at].bound.push(Bound {
                                value: y,
                                fenced: true,
                            });
                            host.insert(y, Host::Staged);
                        } else {
                            self.fuse_statement(y, at, 1);
                            host.insert(y, Host::In { read: at, depth: 1 });
                        }
                    }
                    Host::In { read, depth } => {
                        self.fuse(value, read, depth + 1);
                        if self.whole(y) {
                            self.read_statement(y, Stage::Core, root);
                            self.reads[read].bound.push(Bound {
                                value: y,
                                fenced: true,
                            });
                            host.insert(y, Host::Staged);
                        } else {
                            self.fuse_statement(y, read, depth + 1);
                            host.insert(
                                y,
                                Host::In {
                                    read,
                                    depth: depth + 1,
                                },
                            );
                        }
                    }
                }
                queue.push_back(y);
            }
        }
    }

    /// Put every read after the reads whose rows it is driven by or binds,
    /// otherwise in the order placed (the lowest position first).
    fn order_reads(&mut self) {
        let host = |v: &Value| match self.placement.get(v) {
            Some(Placement::Read(r)) => Some(*r),
            Some(Placement::Fused { read, .. }) => Some(*read),
            None => None,
        };
        let needs: Vec<Vec<usize>> = self
            .reads
            .iter()
            .enumerate()
            .map(|(at, read)| {
                let mut values: Vec<Value> = read.bound.iter().map(|b| b.value).collect();
                match &read.driver {
                    Driver::Walk { from, .. } | Driver::Kept(from) => values.push(*from),
                    Driver::Operands(operands) => values.extend(operands.iter().copied()),
                    Driver::Own | Driver::Given(_) | Driver::Materialised => {}
                }
                values
                    .iter()
                    .filter_map(host)
                    .filter(|r| *r != at)
                    .collect()
            })
            .collect();
        let n = self.reads.len();
        let mut done = vec![false; n];
        let mut order: Vec<usize> = Vec::with_capacity(n);
        while order.len() < n {
            let next = (0..n)
                .find(|&r| !done[r] && needs[r].iter().all(|d| done[*d]))
                // A cycle cannot be built; should one be, keep the order placed.
                .unwrap_or_else(|| (0..n).find(|&r| !done[r]).expect("a read left"));
            done[next] = true;
            order.push(next);
        }
        let mut position = vec![0; n];
        for (new, old) in order.iter().enumerate() {
            position[*old] = new;
        }
        let reads = std::mem::take(&mut self.reads);
        let about = std::mem::take(&mut self.about);
        let mut slots: Vec<Option<(Read, Value)>> =
            reads.into_iter().zip(about).map(Some).collect();
        for old in &order {
            let (read, about) = slots[*old].take().expect("each read once");
            self.reads.push(read);
            self.about.push(about);
        }
        for placement in self.placement.values_mut() {
            match placement {
                Placement::Read(r) => *r = position[*r],
                Placement::Fused { read, .. } => *read = position[*read],
            }
        }
    }

    /// K and D, read by read.
    fn check_budgets(&mut self) {
        for (at, read) in self.reads.iter().enumerate() {
            let tests = read.tests.len() + read.bound.len();
            if tests > self.budgets.tests {
                self.stops.push(Stop::TooManyTests {
                    statement: self.about[at],
                    read: at,
                    tests,
                });
            }
            let depth = read.tests.iter().map(|(_, d)| *d).max().unwrap_or(0);
            if depth > self.budgets.depth {
                self.stops.push(Stop::TooDeep {
                    statement: self.about[at],
                    read: at,
                    depth,
                });
            }
        }
    }
}

/// A walk's mode: cut when an arm is counted past its budget, whole when
/// every arm is counted within it, else decided at run time.
fn walk_mode(arms: &[WalkArm]) -> ReadMode {
    let fits: Vec<Option<bool>> = arms
        .iter()
        .map(|a| a.count.and_then(|c| c.fits(a.budget)))
        .collect();
    if fits.contains(&Some(false)) {
        ReadMode::Cut
    } else if fits.iter().all(|f| *f == Some(true)) {
        ReadMode::Whole
    } else {
        ReadMode::AtRunTime
    }
}
