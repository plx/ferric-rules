//! CLIPS's pattern network, kept for the order in which it finds matches.
//!
//! CLIPS 6.30 sorts the facts of one relation through a tree of pattern nodes,
//! one level per field constraint. A new node goes in front of its siblings and
//! a fact walks the tree depth first, so what a fact matches first depends on
//! the shape of the tree and on the age of its branches. Each node that ends a
//! pattern enters its joins, newest first, before the walk goes on, and the
//! fact is not yet a match of any pattern that the walk reaches later.
//!
//! Matching itself stays with the [alpha network](crate::alpha): a pattern node
//! here only has a position. Its path lists the nodes that lead to it by number.
//! Numbers are never reused, so at the first difference the larger one is the
//! sibling in front, and a node comes before the nodes below it. The position
//! never changes when rules are added.

use std::cmp::Reverse;

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use smallvec::SmallVec;

use crate::alpha::{AlphaEntryType, AlphaMemoryId};
use crate::fact::{Relation, TemplateId, Timestamp};
use crate::sequence::SequencePattern;
use crate::symbol::Symbol;
use crate::token::NodeId;
use crate::value::AtomKey;

/// Where CLIPS reads a value from the fact that is being matched.
///
/// Slots count from 0 in declaration order; an ordered fact is one multifield
/// slot. CLIPS compares these positions, not the values they yield.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FieldAccess {
    /// The value of a single-field slot.
    Slot(usize),
    /// Fields at a fixed distance from the ends of a multifield slot: one field
    /// if a single end is given, all fields between both ends otherwise.
    Offset {
        slot: usize,
        begin: Option<usize>,
        end: Option<usize>,
    },
    /// What the `field`-th constraint of a multifield slot matched, from 1.
    Constraint { slot: usize, field: usize },
}

/// One token of an [`ExpressionKey`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ExpressionToken {
    Constant(AtomKey),
    /// A field of the fact that is being matched.
    Field(FieldAccess),
    /// A variable that some condition of the rule binds, by its name. The compiler
    /// replaces it by one of the next two or, if the pattern itself binds it, by a
    /// [`Self::Field`].
    Variable(Symbol),
    /// What an earlier condition binds, whatever the rule calls it: a field of the
    /// fact that a join matches, or `None` for the address of that fact.
    Bound {
        join: NodeId,
        field: Option<FieldAccess>,
    },
    /// The address of the fact that is being matched.
    Address,
    /// A global variable, named with its module.
    Global(String),
    /// A variable that a query or loop inside the expression binds, by its place
    /// among those that are visible there. CLIPS does not compare its name.
    Local(usize),
    /// A call and the number of argument expressions after it. A function
    /// that is not built in is named with its module.
    Call {
        function: String,
        arguments: usize,
    },
    /// A list that is not a call, such as the templates of a query member.
    List(usize),
    /// A template that a query names.
    Template(TemplateId),
    /// A relation that a query names.
    Relation(Relation),
    /// The constraint `1` or `~1` on a field with a fixed position.
    FieldConstant {
        field: FieldAccess,
        constant: AtomKey,
        negated: bool,
    },
    /// The constraint `?x` or `~?x` between two single-field slots.
    SlotComparison {
        slot: usize,
        other: usize,
        negated: bool,
    },
    /// The number of fields a multifield slot must have.
    FieldCount {
        slot: usize,
        minimum: usize,
        exact: bool,
    },
}

/// Snapshots hold the tests of every node that rules can share, token by token. Without
/// the names of variants and fields, that is a small part of what they hold of a rule.
#[cfg(feature = "serde")]
mod stored {
    use serde::de::{Deserialize, Deserializer, Error, IgnoredAny, SeqAccess, Visitor};
    use serde::ser::{Serialize, Serializer};

    use super::{AtomKey, ExpressionToken, FieldAccess, Relation};

    impl Serialize for FieldAccess {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            match *self {
                Self::Slot(slot) => (0, slot).serialize(serializer),
                Self::Offset { slot, begin, end } => (1, slot, begin, end).serialize(serializer),
                Self::Constraint { slot, field } => (2, slot, field).serialize(serializer),
            }
        }
    }

    impl Serialize for ExpressionToken {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            match self {
                // Most constants are of this type.
                Self::Constant(AtomKey::Integer(number)) => (13, number).serialize(serializer),
                Self::Constant(constant) => (0, constant).serialize(serializer),
                Self::Field(field) => (1, field).serialize(serializer),
                Self::Variable(name) => (2, name).serialize(serializer),
                Self::Bound { join, field } => (3, join, field).serialize(serializer),
                Self::Address => (4,).serialize(serializer),
                Self::Global(name) => (5, name).serialize(serializer),
                Self::Local(place) => (6, place).serialize(serializer),
                Self::Call {
                    function,
                    arguments,
                } => (7, function, arguments).serialize(serializer),
                Self::List(items) => (8, items).serialize(serializer),
                Self::Template(template) => (9, template).serialize(serializer),
                Self::Relation(Relation { name, module }) => {
                    (14, name, module).serialize(serializer)
                }
                Self::FieldConstant {
                    field,
                    constant,
                    negated,
                } => (10, field, constant, negated).serialize(serializer),
                Self::SlotComparison {
                    slot,
                    other,
                    negated,
                } => (11, slot, other, negated).serialize(serializer),
                Self::FieldCount {
                    slot,
                    minimum,
                    exact,
                } => (12, slot, minimum, exact).serialize(serializer),
            }
        }
    }

    /// The parts of a list after the number that tells what they are.
    struct Parts<A>(A);

    impl<'de, A: SeqAccess<'de>> Parts<A> {
        fn next<T: Deserialize<'de>>(&mut self) -> Result<T, A::Error> {
            let part = self.0.next_element()?;
            part.ok_or_else(|| A::Error::custom("a test lacks a part"))
        }

        fn end<T>(mut self, value: T) -> Result<T, A::Error> {
            match self.0.next_element::<IgnoredAny>()? {
                None => Ok(value),
                Some(_) => Err(A::Error::custom("a test has too many parts")),
            }
        }
    }

    impl<'de> Deserialize<'de> for FieldAccess {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct Access;

            impl<'de> Visitor<'de> for Access {
                type Value = FieldAccess;

                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a field")
                }

                fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<FieldAccess, A::Error> {
                    let mut parts = Parts(seq);
                    let access = match parts.next::<u8>()? {
                        0 => FieldAccess::Slot(parts.next()?),
                        1 => FieldAccess::Offset {
                            slot: parts.next()?,
                            begin: parts.next()?,
                            end: parts.next()?,
                        },
                        2 => FieldAccess::Constraint {
                            slot: parts.next()?,
                            field: parts.next()?,
                        },
                        _ => return Err(A::Error::custom("unknown kind of field")),
                    };
                    parts.end(access)
                }
            }

            deserializer.deserialize_seq(Access)
        }
    }

    impl<'de> Deserialize<'de> for ExpressionToken {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct Token;

            impl<'de> Visitor<'de> for Token {
                type Value = ExpressionToken;

                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a part of a test")
                }

                fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<ExpressionToken, A::Error> {
                    let mut parts = Parts(seq);
                    let token = match parts.next::<u8>()? {
                        0 => ExpressionToken::Constant(parts.next()?),
                        13 => ExpressionToken::Constant(AtomKey::Integer(parts.next()?)),
                        1 => ExpressionToken::Field(parts.next()?),
                        2 => ExpressionToken::Variable(parts.next()?),
                        3 => ExpressionToken::Bound {
                            join: parts.next()?,
                            field: parts.next()?,
                        },
                        4 => ExpressionToken::Address,
                        5 => ExpressionToken::Global(parts.next()?),
                        6 => ExpressionToken::Local(parts.next()?),
                        7 => ExpressionToken::Call {
                            function: parts.next()?,
                            arguments: parts.next()?,
                        },
                        8 => ExpressionToken::List(parts.next()?),
                        9 => ExpressionToken::Template(parts.next()?),
                        14 => ExpressionToken::Relation(Relation {
                            name: parts.next()?,
                            module: parts.next()?,
                        }),
                        10 => ExpressionToken::FieldConstant {
                            field: parts.next()?,
                            constant: parts.next()?,
                            negated: parts.next()?,
                        },
                        11 => ExpressionToken::SlotComparison {
                            slot: parts.next()?,
                            other: parts.next()?,
                            negated: parts.next()?,
                        },
                        12 => ExpressionToken::FieldCount {
                            slot: parts.next()?,
                            minimum: parts.next()?,
                            exact: parts.next()?,
                        },
                        _ => return Err(A::Error::custom("unknown part of a test")),
                    };
                    parts.end(token)
                }
            }

            deserializer.deserialize_seq(Token)
        }
    }
}

/// What CLIPS compares to decide whether two network expressions are the same.
///
/// Variables stand as the positions they refer to, calls and globals as the
/// constructs they name, and constants with their type. Nothing is evaluated,
/// so `=(+ 1 0)` differs from `1`. The tokens are in prefix order, which keeps
/// a key flat however deep its expression nests.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ExpressionKey(pub(crate) Vec<ExpressionToken>);

const CONJUNCTION: &str = "and";
/// The primitives for the constraints `?x` and `~?x` with a variable of an earlier
/// pattern. No function can have these names, so they differ from calls of `eq` and
/// `neq`.
const SAME: &str = "?";
const OTHER: &str = "~?";

/// A field with a variable, as CLIPS compares it with one of another pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JoinedField {
    pub access: FieldAccess,
    /// Whether CLIPS has a primitive for the comparison. It needs two single fields,
    /// each at a fixed distance from an end of its slot (`FactJNVariableComparison`
    /// in `factgen.c`). Otherwise the constraint is a call of `eq` or `neq`.
    pub fixed: bool,
}

impl ExpressionKey {
    #[must_use]
    pub fn new(token: ExpressionToken) -> Self {
        Self(vec![token])
    }

    #[must_use]
    pub fn call(function: &str, arguments: Vec<Self>) -> Self {
        let mut tokens = vec![ExpressionToken::Call {
            function: function.to_owned(),
            arguments: arguments.len(),
        }];
        tokens.extend(arguments.into_iter().flat_map(|argument| argument.0));
        Self(tokens)
    }

    /// The members of a query and other lists that are not calls.
    #[must_use]
    pub fn list(items: Vec<Self>) -> Self {
        let mut tokens = vec![ExpressionToken::List(items.len())];
        tokens.extend(items.into_iter().flat_map(|item| item.0));
        Self(tokens)
    }

    /// The constraint `?x`, or `~?x` if `negated`, on a field with a variable that an
    /// earlier condition binds.
    #[must_use]
    pub fn comparison(field: JoinedField, variable: Symbol, negated: bool) -> Self {
        let function = match (field.fixed, negated) {
            (true, false) => SAME,
            (true, true) => OTHER,
            (false, false) => "eq",
            (false, true) => "neq",
        };
        let fields = [
            ExpressionToken::Field(field.access),
            ExpressionToken::Variable(variable),
        ];
        Self::call(function, fields.map(Self::new).into())
    }

    /// The expressions that CLIPS adds to those of other tests: the arguments of an
    /// `and` call, whatever they are, or the expression itself.
    #[must_use]
    pub fn conjuncts(self) -> Vec<Self> {
        let Some(ExpressionToken::Call { function, .. }) = self.0.first() else {
            return vec![self];
        };
        if function != CONJUNCTION {
            return vec![self];
        }
        let mut conjuncts = Vec::new();
        let mut open = 0;
        for token in self.0.into_iter().skip(1) {
            if open == 0 {
                conjuncts.push(Self(Vec::new()));
                open = 1;
            }
            open -= 1;
            if let ExpressionToken::Call { arguments, .. } | ExpressionToken::List(arguments) =
                &token
            {
                open += arguments;
            }
            if let Some(conjunct) = conjuncts.last_mut() {
                conjunct.0.push(token);
            }
        }
        conjuncts
    }

    /// One expression for the [conjuncts](Self::conjuncts) of all tests at one place.
    pub(crate) fn all(mut conjuncts: Vec<Self>) -> Option<Self> {
        if conjuncts.len() > 1 {
            return Some(Self::call(CONJUNCTION, conjuncts));
        }
        conjuncts.pop()
    }

    /// Join expressions as CLIPS does (`CombineExpressions`): one `and` call
    /// takes over the arguments of those that are `and` calls. There is no key
    /// for no expression, and a single one stays as it is.
    #[must_use]
    pub fn conjunction(expressions: impl IntoIterator<Item = Self>) -> Option<Self> {
        let mut expressions = expressions.into_iter();
        let first = expressions.next()?;
        let Some(second) = expressions.next() else {
            return Some(first);
        };
        let all = [first, second].into_iter().chain(expressions);
        Self::all(all.flat_map(Self::conjuncts).collect())
    }

    /// The variables that conditions of the rule bind, in the order in which CLIPS
    /// replaces them: from the last one to the first (`GetvarReplace`).
    pub fn variables(&self) -> impl Iterator<Item = Symbol> + '_ {
        self.0.iter().rev().filter_map(|token| match token {
            ExpressionToken::Variable(name) => Some(*name),
            _ => None,
        })
    }

    /// Replace the variables that conditions of the rule bind, unless one of them is
    /// unknown. Also tells whether CLIPS can compare what stands for a variable by a
    /// primitive.
    pub(crate) fn resolve(
        &self,
        mut variable: impl FnMut(Symbol) -> Option<(ExpressionToken, bool)>,
    ) -> Option<Self> {
        let mut tokens = Vec::with_capacity(self.0.len());
        for token in &self.0 {
            let ExpressionToken::Variable(name) = token else {
                tokens.push(token.clone());
                continue;
            };
            let (found, fixed) = variable(*name)?;
            let compared = tokens.len().checked_sub(2);
            if let Some(ExpressionToken::Call { function, .. }) = compared
                .and_then(|call| tokens.get_mut(call))
                .filter(|_| !fixed)
            {
                match function.as_str() {
                    SAME => "eq".clone_into(function),
                    OTHER => "neq".clone_into(function),
                    _ => {}
                }
            }
            tokens.push(found);
        }
        Some(Self(tokens))
    }

    /// The constants in the expression.
    pub(crate) fn constants(&self) -> impl Iterator<Item = &AtomKey> {
        self.0.iter().filter_map(|token| match token {
            ExpressionToken::Constant(constant)
            | ExpressionToken::FieldConstant { constant, .. } => Some(constant),
            _ => None,
        })
    }

    /// The joins that match what the expression reads of earlier conditions.
    pub(crate) fn bound_joins(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.0.iter().filter_map(|token| match token {
            ExpressionToken::Bound { join, .. } => Some(*join),
            _ => None,
        })
    }

    /// The templates and relations that queries in the expression name.
    pub(crate) fn queried(&self) -> impl Iterator<Item = AlphaEntryType> + '_ {
        self.0.iter().filter_map(|token| match token {
            ExpressionToken::Template(template) => Some(AlphaEntryType::Template(*template)),
            ExpressionToken::Relation(relation) => Some(AlphaEntryType::OrderedRelation(*relation)),
            _ => None,
        })
    }
}

/// What makes two pattern nodes under one parent the same in CLIPS.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PatternNodeKey {
    pub slot: usize,
    /// The constraint's position in a multifield slot, from 1. A single-field
    /// slot has 0.
    pub field: usize,
    /// For a node that matches any number of fields, how many single fields
    /// must follow them.
    pub multifield: Option<usize>,
    /// Whether the node is the last one of a multifield slot.
    pub ends_slot: bool,
    /// The tests on the field: none, one expression, or the field to look up
    /// among the constants below the node and the length test that goes first.
    pub tests: Vec<ExpressionKey>,
    /// On the last node of a pattern, the fields that CLIPS hashes its matches
    /// by, which are those compared with variables of earlier patterns.
    pub joined: Vec<FieldAccess>,
}

impl PatternNodeKey {
    /// A node that accepts every fact of its relation.
    #[must_use]
    pub fn relation() -> Self {
        Self {
            slot: 0,
            field: 0,
            multifield: None,
            ends_slot: false,
            tests: Vec::new(),
            joined: Vec::new(),
        }
    }

    /// The constraint whose length the walk chooses here, longest first. The
    /// last multifield of a slot takes what the others leave.
    fn choice(&self) -> Option<Choice> {
        (self.multifield.is_some() && !self.ends_slot).then_some(Choice {
            slot: self.slot,
            field: self.field,
        })
    }
}

/// The pattern nodes that a source pattern asks for, root first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternPath {
    /// The nodes without their hashed fields. A pattern that accepts every fact
    /// of its relation has none and ends at [`PatternNodeKey::relation`].
    pub nodes: Vec<PatternNodeKey>,
    /// The variables that start fields of the pattern.
    pub variables: Vec<PathVariable>,
    /// Whether other patterns can reuse the nodes. CLIPS never finds the node
    /// of an ordered pattern that any fact of its relation matches again.
    pub shared: bool,
}

/// A variable of a [`PatternPath`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathVariable {
    pub name: Symbol,
    /// The first field that it starts. If an earlier pattern binds the variable, CLIPS
    /// compares this field with that pattern's and hashes the matches by it. Otherwise
    /// all test CEs refer to this one.
    pub first: JoinedField,
    /// The last field that it starts. The constraints of later patterns refer to it.
    pub last: JoinedField,
}

impl PatternPath {
    /// See [`Choice::order_captures_of`].
    pub(crate) fn orders_captures_of(&self, sequence: Option<&SequencePattern>) -> bool {
        Choice::order_captures_of(
            self.nodes.iter().filter_map(PatternNodeKey::choice),
            sequence,
        )
    }
}

/// Identifies a pattern node by the number of the last node on its path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PatternNodeId(pub(crate) u64);

/// How a beta node is entered from a fact: the alpha memory that holds the
/// facts and the pattern node that decides when they arrive.
#[derive(Clone, Copy, Debug)]
pub struct PatternEntry {
    pub(crate) memory: AlphaMemoryId,
    pub(crate) node: Option<PatternNodeId>,
}

impl PatternEntry {
    pub(crate) const fn new(memory: AlphaMemoryId, node: PatternNodeId) -> Self {
        Self {
            memory,
            node: Some(node),
        }
    }
}

/// An alpha memory without a source pattern has one pattern node to itself.
impl From<AlphaMemoryId> for PatternEntry {
    fn from(memory: AlphaMemoryId) -> Self {
        Self { memory, node: None }
    }
}

/// A multifield constraint for which the walk tries every length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct Choice {
    pub(crate) slot: usize,
    pub(crate) field: usize,
}

impl Choice {
    /// Whether the choices of a path, if it has any, put the splits of a fact
    /// in the order in which the plan's search finds them: they are captures of
    /// the plan in its order, and leave out none but those that take what the
    /// others of their slot leave. No two splits then have the same place.
    fn order_captures_of(
        choices: impl Iterator<Item = Self>,
        sequence: Option<&SequencePattern>,
    ) -> bool {
        let mut choices = choices.peekable();
        if choices.peek().is_none() {
            return true;
        }
        let mut captures = sequence.into_iter().flat_map(SequencePattern::captures);
        for choice in choices {
            loop {
                match captures.next() {
                    Some((capture, _)) if capture == choice => break,
                    Some((_, last)) if last => {}
                    _ => return false,
                }
            }
        }
        captures.all(|(_, last)| last)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct PathStep {
    pub(crate) number: u64,
    pub(crate) choice: Option<Choice>,
}

/// A node that ends one or more patterns.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct PatternNode {
    /// The nodes from the root of the relation's tree to this one.
    pub(crate) path: Box<[PathStep]>,
    /// The beta nodes entered from here, oldest first.
    pub(crate) subscribers: Vec<NodeId>,
    /// The alpha memories those nodes read. There are several only if Ferric
    /// tells patterns apart that CLIPS does not, such as `1` and `1&~2`.
    pub(crate) memories: SmallVec<[AlphaMemoryId; 1]>,
    /// Set if there were facts when the node was new.
    pub(crate) late: Option<LatePattern>,
}

/// What a node that came after some facts needs to know about them. A fact finds
/// its matches there later than all those from its assertion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct LatePattern {
    /// The first fact that came later.
    pub(crate) before: Timestamp,
    /// Greater for nodes that came later, and the same for those of one rule.
    pub(crate) installation: u32,
}

/// Where one match comes on the walk of its fact: the numbers on the path, and
/// after each node that chooses a length the number of fields it took. Smaller
/// places come first. The empty place comes before every match.
pub(crate) type Place = SmallVec<[Reverse<u64>; 8]>;

impl PatternNode {
    /// Whether one fact can match here in several ways.
    pub(crate) fn has_choices(&self) -> bool {
        self.path.iter().any(|step| step.choice.is_some())
    }

    /// Orders the matches of a fact with this timestamp by the installations that
    /// found them, before their [`Place`]s.
    pub(crate) fn installation_for(&self, fact: Option<Timestamp>) -> u32 {
        let late = self
            .late
            .filter(|late| fact.is_some_and(|fact| fact < late.before));
        late.map_or(0, |late| late.installation)
    }

    /// See [`Choice::order_captures_of`].
    pub(crate) fn orders_captures_of(&self, sequence: Option<&SequencePattern>) -> bool {
        Choice::order_captures_of(self.path.iter().filter_map(|step| step.choice), sequence)
    }

    /// The parts of the [`Place`] of a match with the given capture lengths.
    pub(crate) fn place<'a>(
        &'a self,
        sequence: Option<&'a SequencePattern>,
        lengths: &'a [usize],
    ) -> impl Iterator<Item = Reverse<u64>> + 'a {
        // The choices follow the order of the captures.
        let mut captures = sequence
            .into_iter()
            .flat_map(SequencePattern::captures)
            .zip(lengths);
        self.path.iter().flat_map(move |step| {
            let length = step.choice.map(|choice| {
                let taken = captures.find(|((capture, _), _)| *capture == choice);
                Reverse(taken.map_or(0, |(_, &length)| length as u64))
            });
            std::iter::once(Reverse(step.number)).chain(length)
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) enum TreeParent {
    Relation(AlphaEntryType),
    Node(u64),
}

/// Where a tree node hangs and what it matches there.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct TreeEdge {
    pub(crate) parent: TreeParent,
    pub(crate) key: PatternNodeKey,
}

/// All pattern nodes of a network and the trees they belong to.
#[derive(Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct PatternNetwork {
    /// The number of each shareable tree node.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) tree: HashMap<TreeEdge, u64>,
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) nodes: HashMap<PatternNodeId, PatternNode>,
    /// The pattern nodes whose subscribers read each alpha memory.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) by_memory: HashMap<AlphaMemoryId, SmallVec<[PatternNodeId; 2]>>,
    pub(crate) next_number: u64,
}

impl PatternNetwork {
    /// Restored numbers stay below this, so that none can run out.
    pub(crate) const MAX_RESTORED_NUMBER: u64 = u64::MAX / 2;

    fn allocate_number(&mut self) -> u64 {
        let number = self.next_number;
        self.next_number = number
            .checked_add(1)
            .expect("pattern node numbers cannot run out");
        number
    }

    /// Find or add the nodes of `path`, whose matches are hashed by `joined`,
    /// and return the one that ends it.
    pub(crate) fn place_pattern(
        &mut self,
        relation: &AlphaEntryType,
        path: &PatternPath,
        joined: &[FieldAccess],
    ) -> PatternNodeId {
        let any_fact = [PatternNodeKey::relation()];
        let nodes = match path.nodes.as_slice() {
            [] => &any_fact,
            nodes => nodes,
        };
        let last = &nodes[nodes.len() - 1];
        let mut parent = TreeParent::Relation(*relation);
        let mut steps = Vec::with_capacity(nodes.len());
        for key in nodes {
            let mut key = key.clone();
            // The lookup node and the value node of a constant are one field.
            if (key.slot, key.field) == (last.slot, last.field) {
                key.joined = joined.to_vec();
            }
            let choice = key.choice();
            let edge = TreeEdge { parent, key };
            let known = self.tree.get(&edge).copied().filter(|_| path.shared);
            let number = known.unwrap_or_else(|| {
                let number = self.allocate_number();
                if path.shared {
                    self.tree.insert(edge, number);
                }
                number
            });
            parent = TreeParent::Node(number);
            steps.push(PathStep { number, choice });
        }
        let id = PatternNodeId(steps[steps.len() - 1].number);
        self.insert(id, steps);
        id
    }

    fn insert(&mut self, id: PatternNodeId, path: Vec<PathStep>) {
        self.nodes.entry(id).or_insert_with(|| PatternNode {
            path: path.into(),
            subscribers: Vec::new(),
            memories: SmallVec::new(),
            late: None,
        });
    }

    /// The node for patterns that only an alpha memory describes. A fact enters
    /// them once, so they cannot share a node where it enters match by match.
    pub(crate) fn default_node(&mut self, memory: AlphaMemoryId) -> PatternNodeId {
        let mut nodes = self.nodes_for_memory(memory).iter();
        if let Some(&id) = nodes.find(|&&id| !self.node(id).has_choices()) {
            return id;
        }
        let number = self.allocate_number();
        let id = PatternNodeId(number);
        let choice = None;
        self.insert(id, vec![PathStep { number, choice }]);
        id
    }

    /// Enter `subscriber`, the newest beta node, from a pattern node.
    pub(crate) fn subscribe(&mut self, entry: PatternEntry, subscriber: NodeId) -> PatternNodeId {
        let PatternEntry { memory, node } = entry;
        let id = node.unwrap_or_else(|| self.default_node(memory));
        self.link(id, memory, subscriber);
        id
    }

    fn link(&mut self, id: PatternNodeId, memory: AlphaMemoryId, subscriber: NodeId) {
        let node = self
            .nodes
            .get_mut(&id)
            .expect("a subscribed pattern node must exist");
        node.subscribers.push(subscriber);
        if !node.memories.contains(&memory) {
            node.memories.push(memory);
            self.by_memory.entry(memory).or_default().push(id);
        }
    }

    /// Forget which nodes came after some facts.
    pub(crate) fn forget_facts(&mut self) {
        for node in self.nodes.values_mut() {
            node.late = None;
        }
    }

    /// Forget all subscriptions but `live`, which are in creation order, and
    /// drop the nodes that no pattern uses any more.
    pub(crate) fn retain(
        &mut self,
        live: impl IntoIterator<Item = (NodeId, PatternNodeId, AlphaMemoryId)>,
    ) {
        self.by_memory.clear();
        for node in self.nodes.values_mut() {
            node.subscribers.clear();
            node.memories.clear();
        }
        for (subscriber, id, memory) in live {
            self.link(id, memory, subscriber);
        }
        self.nodes.retain(|_, node| !node.subscribers.is_empty());
        let used: HashSet<u64> = self
            .nodes
            .values()
            .flat_map(|node| node.path.iter().map(|step| step.number))
            .collect();
        self.tree.retain(|_, number| used.contains(number));
    }

    /// Check every position and subscription. `live` lists the beta nodes that
    /// facts enter, in creation order, with the alpha memories they read.
    pub(crate) fn validate(
        &self,
        live: &[(NodeId, PatternNodeId, AlphaMemoryId)],
    ) -> Result<(), String> {
        crate::snapshot::require!(
            self.next_number <= Self::MAX_RESTORED_NUMBER,
            "pattern node numbers are nearly exhausted"
        );
        let mut rebuilt = Self {
            nodes: self.nodes.clone(),
            ..Self::default()
        };
        for (subscriber, id, _) in live {
            crate::snapshot::require!(
                rebuilt.nodes.contains_key(id),
                "node {subscriber:?} is entered from a missing pattern node"
            );
        }
        rebuilt.retain(live.iter().copied());
        crate::snapshot::require!(
            rebuilt.nodes == self.nodes && rebuilt.by_memory == self.by_memory,
            "pattern node subscriptions do not match the network"
        );

        let mut edges = HashMap::default();
        for (edge, number) in &self.tree {
            crate::snapshot::require!(
                edges.insert(*number, edge).is_none(),
                "two pattern nodes have one number"
            );
        }
        let mut used = HashSet::default();
        for (id, node) in &self.nodes {
            crate::snapshot::require!(
                node.path.last().is_some_and(|last| last.number == id.0),
                "pattern path ends at another node"
            );
            let mut above: Option<u64> = None;
            for step in node.path.iter() {
                crate::snapshot::require!(
                    step.number < self.next_number && above.map_or(true, |n| n < step.number),
                    "invalid pattern node allocation order"
                );
                let known = match edges.get(&step.number) {
                    Some(edge) => {
                        step.choice == edge.key.choice()
                            && match (&edge.parent, above) {
                                (TreeParent::Relation(_), None) => true,
                                (TreeParent::Node(parent), Some(above)) => *parent == above,
                                _ => false,
                            }
                    }
                    // Only a pattern that accepts its whole relation, or an
                    // alpha memory without a pattern, is kept off the tree.
                    None => node.path.len() == 1 && step.choice.is_none(),
                };
                crate::snapshot::require!(known, "pattern path does not follow the tree");
                used.insert(step.number);
                above = Some(step.number);
            }
        }
        crate::snapshot::require!(
            edges.keys().all(|number| used.contains(number)),
            "unused pattern tree node"
        );
        Ok(())
    }

    pub(crate) fn node(&self, id: PatternNodeId) -> &PatternNode {
        self.nodes
            .get(&id)
            .expect("a subscriber's pattern node must exist")
    }

    /// The pattern nodes with subscribers that read `memory`.
    pub(crate) fn nodes_for_memory(&self, memory: AlphaMemoryId) -> &[PatternNodeId] {
        self.by_memory
            .get(&memory)
            .map_or(&[], |nodes| nodes.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fact::ModuleId;
    use crate::sequence::{SequenceField, SequenceSegment, SequenceSource};
    use crate::symbol::SymbolId;

    const RELATION: AlphaEntryType =
        AlphaEntryType::OrderedRelation(Relation::of_main(Symbol(SymbolId::Ascii(0))));

    fn constant(value: i64) -> ExpressionKey {
        ExpressionKey::new(ExpressionToken::Constant(AtomKey::Integer(value)))
    }

    fn key(field: usize, tests: Vec<ExpressionKey>) -> PatternNodeKey {
        PatternNodeKey {
            field,
            tests,
            ..PatternNodeKey::relation()
        }
    }

    fn path(nodes: Vec<PatternNodeKey>) -> PatternPath {
        PatternPath {
            nodes,
            variables: Vec::new(),
            shared: true,
        }
    }

    fn in_order(network: &PatternNetwork, mut nodes: Vec<PatternNodeId>) -> Vec<PatternNodeId> {
        nodes.sort_by_key(|&id| network.node(id).place(None, &[]).collect::<Place>());
        nodes
    }

    #[test]
    fn newer_siblings_come_first_and_parents_before_children() {
        let mut network = PatternNetwork::default();
        let mut place = |nodes| network.place_pattern(&RELATION, &path(nodes), &[]);
        let one = || key(1, vec![constant(1)]);
        let two = || key(2, vec![constant(2)]);
        let both = place(vec![one(), two()]);
        let any = place(vec![key(1, vec![])]);
        let first = place(vec![one()]);
        let other = place(vec![one(), key(2, vec![constant(3)])]);
        assert_eq!(place(vec![one(), two()]), both, "equal paths are shared");
        assert_eq!(
            in_order(&network, vec![both, any, first, other]),
            [any, first, other, both]
        );
    }

    #[test]
    fn joined_fields_and_unshared_patterns_make_separate_nodes() {
        let mut network = PatternNetwork::default();
        let any = path(vec![key(1, vec![])]);
        let joined = [FieldAccess::Slot(0)];
        let plain = network.place_pattern(&RELATION, &any, &[]);
        let hashed = network.place_pattern(&RELATION, &any, &joined);
        assert_ne!(plain, hashed);
        assert_eq!(network.place_pattern(&RELATION, &any, &joined), hashed);

        let lone = PatternPath {
            shared: false,
            ..path(vec![])
        };
        let first = network.place_pattern(&RELATION, &lone, &[]);
        assert_ne!(network.place_pattern(&RELATION, &lone, &[]), first);

        let template = AlphaEntryType::Template(TemplateId::default());
        assert_ne!(network.place_pattern(&template, &any, &[]), plain);
    }

    #[test]
    fn a_relation_differs_from_one_of_its_name_in_another_module() {
        let name = Symbol(SymbolId::Ascii(1));
        let main = Relation::of_main(name);
        let other = Relation {
            module: ModuleId(1),
            ..main
        };
        let test = |token| path(vec![key(1, vec![ExpressionKey::new(token)])]);
        let queries = |relation| test(ExpressionToken::Relation(relation));
        let mut network = PatternNetwork::default();
        let mut place = |entry, path| network.place_pattern(&entry, &path, &[]);
        let node = place(RELATION, queries(main));
        assert_eq!(place(RELATION, queries(main)), node);
        assert_ne!(place(RELATION, queries(other)), node);
        let symbol = AtomKey::Symbol(name);
        assert_ne!(
            place(RELATION, test(ExpressionToken::Constant(symbol))),
            node
        );

        let entries = [main, other].map(AlphaEntryType::OrderedRelation);
        let nodes = entries.map(|entry| place(entry, path(vec![key(1, vec![])])));
        assert_ne!(nodes[0], nodes[1]);

        let query = [main, other].map(ExpressionToken::Relation);
        let query = ExpressionKey::list(query.map(ExpressionKey::new).into());
        assert_eq!(query.queried().collect::<Vec<_>>(), entries);
    }

    #[test]
    fn unused_nodes_are_dropped_and_come_back_as_new_ones() {
        let mut network = PatternNetwork::default();
        let one = || key(1, vec![constant(1)]);
        let long = path(vec![one(), key(2, vec![constant(2)])]);
        let short = path(vec![one()]);
        let memories = [AlphaMemoryId(0), AlphaMemoryId(1)];
        let subscribe = |network: &mut PatternNetwork, path, memory, subscriber| {
            let node = network.place_pattern(&RELATION, path, &[]);
            network.subscribe(PatternEntry::new(memory, node), NodeId(subscriber))
        };
        let removed = subscribe(&mut network, &long, memories[0], 1);
        let kept = subscribe(&mut network, &short, memories[1], 2);
        network.retain([(NodeId(2), kept, memories[0])]);
        assert_eq!(network.nodes_for_memory(memories[0]), [kept]);
        assert_eq!(network.nodes.len(), 1);
        assert_eq!(network.tree.len(), 1);

        assert_eq!(network.place_pattern(&RELATION, &short, &[]), kept);
        assert_ne!(network.place_pattern(&RELATION, &long, &[]), removed);
    }

    #[test]
    fn an_alpha_memory_without_a_pattern_has_one_node() {
        let mut network = PatternNetwork::default();
        let first = network.subscribe(AlphaMemoryId(0).into(), NodeId(1));
        let second = network.subscribe(AlphaMemoryId(1).into(), NodeId(2));
        assert_eq!(network.subscribe(AlphaMemoryId(0).into(), NodeId(3)), first);
        assert_eq!(network.node(first).subscribers, [NodeId(1), NodeId(3)]);
        assert_eq!(in_order(&network, vec![first, second]), [second, first]);
    }

    #[test]
    fn matches_with_longer_captures_come_first() {
        // ($?a ?x $?b), of which only the first capture has a choice.
        let sequence = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: vec![
                    SequenceField::Multi,
                    SequenceField::Single,
                    SequenceField::Multi,
                ],
            }],
            tests: vec![],
        };
        let mut network = PatternNetwork::default();
        let capture = |field, ends_slot| PatternNodeKey {
            multifield: Some(1),
            ends_slot,
            ..key(field, vec![])
        };
        let id = network.place_pattern(
            &RELATION,
            &path(vec![capture(1, false), capture(3, true)]),
            &[],
        );
        let node = network.node(id);
        assert!(node.has_choices());
        let place = |lengths: [usize; 2]| node.place(Some(&sequence), &lengths).collect::<Place>();
        assert!(place([2, 0]) < place([1, 1]));
        assert!(place([1, 1]) < place([0, 2]));
        assert!(Place::new() < place([2, 0]));
    }

    #[test]
    fn a_path_orders_every_capture_with_a_choice_as_the_search_does() {
        // Two captures of slot 1 have a choice. The third one and that of slot 0
        // take what is left.
        let multi = |count| vec![SequenceField::Multi; count];
        let sequence = SequencePattern {
            segments: vec![
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(1),
                    fields: multi(3),
                },
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(0),
                    fields: multi(1),
                },
            ],
            tests: vec![],
        };
        let orders = |choices: &[(usize, usize)]| {
            let choices = choices.iter().map(|&(slot, field)| Choice { slot, field });
            Choice::order_captures_of(choices, Some(&sequence))
        };
        assert!(orders(&[(1, 1), (1, 2)]));
        assert!(orders(&[(1, 1), (1, 2), (1, 3), (0, 1)]));
        // A path without choices does not take the matches one by one.
        assert!(orders(&[]));
        assert!(!orders(&[(1, 1)]));
        assert!(!orders(&[(1, 2)]));
        assert!(!orders(&[(1, 2), (1, 1)]));
        assert!(!orders(&[(0, 1), (1, 1), (1, 2)]));
        assert!(!orders(&[(1, 1), (1, 2), (0, 2)]));
        assert!(!Choice::order_captures_of(
            [Choice { slot: 0, field: 1 }].into_iter(),
            None
        ));
    }

    #[test]
    fn a_pattern_without_a_path_avoids_nodes_with_choices() {
        let mut network = PatternNetwork::default();
        let memory = AlphaMemoryId(0);
        let subscribe = |network: &mut PatternNetwork, key, subscriber| {
            let node = network.place_pattern(&RELATION, &path(vec![key]), &[]);
            network.subscribe(PatternEntry::new(memory, node), NodeId(subscriber))
        };
        let split = PatternNodeKey {
            multifield: Some(1),
            ..key(1, vec![])
        };
        let split = subscribe(&mut network, split, 1);
        let default = network.subscribe(memory.into(), NodeId(2));
        assert_ne!(default, split);
        assert_eq!(network.default_node(memory), default);

        let single = subscribe(&mut network, key(1, vec![constant(1)]), 3);
        assert_ne!(single, default);
        network.retain([(NodeId(1), split, memory), (NodeId(3), single, memory)]);
        assert_eq!(network.default_node(memory), single);
    }

    #[test]
    fn conjunctions_take_over_the_arguments_of_and_calls() {
        let [a, b, c, d] = [1, 2, 3, 4].map(constant);
        let and = |arguments| ExpressionKey::call("and", arguments);
        let conjunction = |tests: &[&ExpressionKey]| {
            ExpressionKey::conjunction(tests.iter().copied().cloned()).unwrap()
        };
        let [ab, cd] = [[&a, &b], [&c, &d]].map(|pair| and(pair.map(Clone::clone).into()));
        let all = and(vec![a.clone(), b.clone(), c.clone(), d.clone()]);
        assert_eq!(conjunction(&[&a, &b, &c, &d]), all);
        assert_eq!(conjunction(&[&ab, &c, &d]), all);
        assert_eq!(conjunction(&[&a, &b, &cd]), all);
        assert_eq!(conjunction(&[&ab, &cd]), all);
        assert_eq!(conjunction(&[&a]), a);
        assert_eq!(conjunction(&[&ab]), ab);
        assert_eq!(ExpressionKey::conjunction([]), None);

        // Only the outermost call is taken apart.
        let nested = and(vec![
            ab.clone(),
            ExpressionKey::call("not", vec![cd.clone()]),
        ]);
        let arguments = vec![ab.clone(), ExpressionKey::call("not", vec![cd])];
        assert_eq!(nested.clone().conjuncts(), arguments);
        assert_eq!(arguments[1].clone().conjuncts(), arguments[1..]);
        let loop_in_and = and(vec![ExpressionKey::list(vec![a.clone(), ab]), b.clone()]);
        assert_eq!(loop_in_and.clone().conjuncts().len(), 2);
        assert_eq!(
            ExpressionKey::all(loop_in_and.clone().conjuncts()),
            Some(loop_in_and)
        );
        assert_eq!(ExpressionKey::all(vec![]), None);
    }

    #[test]
    fn references_decide_whether_a_comparison_is_a_primitive() {
        let mut symbols = crate::SymbolTable::new();
        let mut symbol = |name| {
            let symbol = symbols.intern_symbol(name, crate::StringEncoding::Utf8);
            symbol.unwrap()
        };
        let (x, unknown) = (symbol("x"), symbol("unknown"));
        let earlier = ExpressionToken::Bound {
            join: NodeId(1),
            field: Some(FieldAccess::Slot(0)),
        };
        let access = FieldAccess::Slot(2);
        let resolved = |fixed, negated, fixed_reference| {
            let key = ExpressionKey::comparison(JoinedField { access, fixed }, x, negated);
            key.resolve(|name| (name == x).then(|| (earlier.clone(), fixed_reference)))
        };
        let call = |function: &str| {
            let arguments = [ExpressionToken::Field(access), earlier.clone()];
            ExpressionKey::call(function, arguments.map(ExpressionKey::new).into())
        };
        for (negated, function) in [(false, "eq"), (true, "neq")] {
            let primitive = resolved(true, negated, true).unwrap();
            assert_ne!(primitive, call(function));
            assert_eq!(resolved(false, negated, true), Some(call(function)));
            assert_eq!(resolved(true, negated, false), Some(call(function)));
        }
        assert_ne!(resolved(true, false, true), resolved(true, true, true));

        // A call that has a place of its own for each variable keeps its name.
        let variables =
            [x, unknown, x].map(|name| ExpressionKey::new(ExpressionToken::Variable(name)));
        let key = ExpressionKey::call("neq", variables.into());
        assert_eq!(
            key.resolve(|name| (name == x).then(|| (earlier.clone(), false))),
            None
        );
        assert_eq!(key.variables().collect::<Vec<_>>(), [x, unknown, x]);
    }
}
