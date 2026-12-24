//! What CLIPS 6.30 derives from the arrangement of a rule's conditions: its
//! specificity, and which `test` CEs have a join, and so a basis entry, of
//! their own.
//!
//! CLIPS folds most `test` CEs into a neighbouring pattern or group. The rest
//! stay joins, which count in the specificity and as an absent position in the
//! recency of LEX and MEA. Where a test ends up depends on how `reorder.c` and
//! `rulebld.c` flatten nested negations, including a few accidents of that
//! code, so this module repeats their passes on a rule whose `or`, `forall` and
//! redundant groups are already normalized away.
//!
//! The specificity follows `RuleComplexity`/`ExpressionComplexity` in
//! `rulepsr.c`. It counts generated comparisons rather than source AST nodes:
//! ordinary predicate arguments and field-length checks do not contribute. The
//! reference stores the result in an unsigned 11-bit field.

use std::collections::HashSet;

use ferric_rules_parser::{Constraint, Pattern, RuleConstruct, SExpr};

const COMPLEXITY_MASK: u16 = 0x07ff;

/// The nand depth of a condition outside every negated or existential group.
const OUTER_DEPTH: u32 = 1;

pub(crate) struct RuleShape {
    pub(crate) specificity: u16,
    /// Positions, among the rule-level `test` CEs, of those that start a join
    /// of their own. The following tests of the same join are not listed.
    pub(crate) standalone_tests: Vec<usize>,
}

/// Return the shape of one normalized, CE-OR-expanded rule variant.
///
/// Field disjunctions remain intact: each alternative contributes its tests.
/// Inspect the parsed constraints rather than indexed alpha/beta comparisons:
/// constant folding and predicate lowering can change the number of tests.
pub(crate) fn rule_shape(rule: &RuleConstruct) -> RuleShape {
    let mut bound = HashSet::new();
    let mut tests = 0;
    let conditions = rule
        .patterns
        .iter()
        .flat_map(|pattern| conjuncts(pattern))
        .map(|pattern| Node::new(pattern, &mut bound, &mut tests))
        .collect();
    let mut root = Node::group(Kind::And, conditions);
    root.reorder(Node::splice_conjunctions, OUTER_DEPTH);
    root.reorder(Node::push_down_negation, OUTER_DEPTH);
    let mut conditions = if root.kind == Kind::And {
        root.children
    } else {
        vec![root]
    };
    mark_exists_groups(&mut conditions);
    let conditions = attach_tests(add_initial_patterns(conditions));
    RuleShape {
        specificity: conditions.iter().fold(0_u16, |total, node| {
            total.wrapping_add(1).wrapping_add(node.comparisons) & COMPLEXITY_MASK
        }),
        standalone_tests: standalone_tests(&conditions),
    }
}

/// Members of a possibly nested group. A group of one is that member.
fn conjuncts(pattern: &Pattern) -> Vec<&Pattern> {
    match pattern {
        Pattern::And(children, _) => children.iter().flat_map(conjuncts).collect(),
        pattern => vec![pattern],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Pattern,
    Test,
    And,
    Not,
}

/// An `lhsParseNode` of CLIPS, reduced to what the passes read.
#[derive(Debug)]
struct Node {
    kind: Kind,
    children: Vec<Node>,
    negated: bool,
    exists: bool,
    exists_nand: bool,
    /// Depths of the negated groups open before and after this node.
    begin: u32,
    end: u32,
    /// Comparisons of the pattern itself and of the tests in its join. Tests
    /// that run after a negated join (`secondaryNetworkTest`) do not count.
    comparisons: u16,
    /// The first rule-level `test` CE that became part of this node.
    first_test: Option<usize>,
}

impl Node {
    fn leaf(kind: Kind, comparisons: u16) -> Self {
        Self {
            kind,
            children: Vec::new(),
            negated: false,
            exists: false,
            exists_nand: false,
            begin: OUTER_DEPTH,
            end: OUTER_DEPTH,
            comparisons,
            first_test: None,
        }
    }

    fn group(kind: Kind, children: Vec<Self>) -> Self {
        Self {
            children,
            ..Self::leaf(kind, 0)
        }
    }

    /// The parser keeps no `and` around a single condition.
    fn conjunction(mut members: Vec<Self>) -> Self {
        if members.len() == 1 {
            members.remove(0)
        } else {
            Self::group(Kind::And, members)
        }
    }

    /// `tests` numbers the rule-level `test` CEs.
    fn new(pattern: &Pattern, bound: &mut HashSet<String>, tests: &mut usize) -> Self {
        let node = Self::nested(pattern, bound);
        if node.kind != Kind::Test {
            return node;
        }
        *tests += 1;
        Self {
            first_test: Some(*tests - 1),
            ..node
        }
    }

    fn nested(pattern: &Pattern, bound: &mut HashSet<String>) -> Self {
        match pattern {
            Pattern::Ordered(pattern) => {
                Self::leaf(Kind::Pattern, constraint_list(&pattern.constraints, bound))
            }
            Pattern::Template(pattern) => Self::leaf(
                Kind::Pattern,
                pattern.slot_constraints.iter().fold(0_u16, |cost, slot| {
                    cost.wrapping_add(constraint_list(&slot.constraints, bound)) & COMPLEXITY_MASK
                }),
            ),
            Pattern::Assigned {
                variable, pattern, ..
            } => {
                bound.insert(variable.clone());
                Self::nested(pattern, bound)
            }
            Pattern::Test(expression, _) => {
                Self::leaf(Kind::Test, expression_complexity(expression))
            }
            Pattern::Not(inner, _) => Self::negation(std::slice::from_ref(inner), bound),
            // CLIPS reads `(exists X ...)` as `(not (not (and X ...)))`.
            Pattern::Exists(children, _) => {
                Self::group(Kind::Not, vec![Self::negation(children, bound)])
            }
            Pattern::And(..) | Pattern::Or(..) | Pattern::Forall(..) | Pattern::Logical(..) => {
                unreachable!("normalization removes this conditional element")
            }
        }
    }

    fn negation(operands: &[impl std::borrow::Borrow<Pattern>], bound: &HashSet<String>) -> Self {
        let mut local = bound.clone();
        let members = operands
            .iter()
            .flat_map(|operand| conjuncts(operand.borrow()))
            .map(|operand| Self::nested(operand, &mut local))
            .collect();
        Self::group(Kind::Not, vec![Self::conjunction(members)])
    }

    /// `ReorderDriver`: apply one pass and `CompressCEs` until nothing changes.
    fn reorder(&mut self, pass: fn(&mut Self) -> bool, depth: u32) -> bool {
        let mut changed = false;
        loop {
            let mut again = pass(self);
            again |= self.compress(depth);
            for child in &mut self.children {
                if matches!(child.kind, Kind::And | Kind::Not) {
                    again |= child.reorder(pass, depth + 1);
                }
            }
            if !again {
                return changed;
            }
            changed = true;
        }
    }

    /// First pass: splice an `and` into the `and` around it.
    fn splice_conjunctions(&mut self) -> bool {
        if self.kind != Kind::And || self.children.iter().all(|child| child.kind != Kind::And) {
            return false;
        }
        for child in std::mem::take(&mut self.children) {
            if child.kind == Kind::And {
                self.children.extend(child.children);
            } else {
                self.children.push(child);
            }
        }
        true
    }

    /// Second pass: turn a `not` around a pattern into flags on the pattern, and
    /// a `not` around a group into nand depths on its members.
    fn push_down_negation(&mut self) -> bool {
        let mut changed = false;
        while self.kind == Kind::Not {
            let Some(child) = self.children.first_mut() else {
                break;
            };
            match child.kind {
                Kind::Test => break,
                Kind::Pattern => {
                    *self = Self {
                        negated: true,
                        exists: false,
                        exists_nand: false,
                        ..self.children.remove(0)
                    };
                }
                Kind::Not if child.children[0].kind == Kind::Not => {
                    // `(not (not (not X)))` is `(not X)`.
                    self.children = std::mem::take(&mut child.children[0].children);
                }
                Kind::Not if child.children[0].kind == Kind::Pattern => {
                    *self = Self {
                        negated: true,
                        exists: true,
                        exists_nand: false,
                        ..child.children.remove(0)
                    };
                }
                Kind::And | Kind::Not => {
                    let mut group = self.children.remove(0);
                    increment_nand_depth(&mut group.children, true);
                    *self = group;
                }
            }
            changed = true;
        }
        changed
    }

    /// `CompressCEs`: merge tests with their neighbours and drop groups of one.
    fn compress(&mut self, depth: u32) -> bool {
        let mut changed = self.splice_conjunctions();
        if self.kind == Kind::Not && self.children[0].kind == Kind::Test {
            *self = self.children.remove(0);
            return true;
        }
        if self.kind != Kind::And {
            return changed;
        }
        let count = self.children.len();
        let mut merged: Vec<Self> = Vec::with_capacity(count);
        for node in std::mem::take(&mut self.children) {
            let opens_group = merged.len() == 1;
            let test_follows = |last: &Self| {
                node.kind == Kind::Test && last.begin == last.end && last.end == node.begin
            };
            match merged.last_mut().filter(|last| test_follows(last)) {
                Some(last) if last.kind == Kind::Test => {
                    last.add_test(&node);
                }
                Some(last) if last.kind == Kind::Pattern && !last.negated && !last.exists => {
                    last.add_test(&node);
                    // The test also ends the group that the pattern opened.
                    if opens_group && last.begin == node.end + 1 {
                        last.negated = true;
                        last.begin = node.end;
                        last.end = node.end;
                    }
                }
                _ => merged.push(node),
            }
        }
        changed |= merged.len() < count;
        self.children = merged;
        if let [only] = self.children.as_slice() {
            if only.kind == Kind::Test || (only.kind == Kind::Pattern && depth > OUTER_DEPTH) {
                *self = self.children.remove(0);
                return true;
            }
        }
        changed
    }

    fn add_test(&mut self, test: &Self) {
        self.comparisons = self.comparisons.wrapping_add(test.comparisons) & COMPLEXITY_MASK;
    }
}

/// `IncrementNandDepth`: enclose `nodes` in one more negated group, which ends
/// with the last of them.
fn increment_nand_depth(nodes: &mut [Node], last_group: bool) {
    let count = nodes.len();
    for (index, node) in nodes.iter_mut().enumerate() {
        let ends_group = last_group && index + 1 == count;
        if matches!(node.kind, Kind::And | Kind::Not) {
            increment_nand_depth(&mut node.children, ends_group);
        } else {
            node.begin += 1;
            node.end += u32::from(!ends_group);
        }
    }
}

/// `MarkExistsNands`: two groups that open and close together are an `exists`.
fn mark_exists_groups(nodes: &mut [Node]) {
    let mut current = OUTER_DEPTH;
    for index in 0..nodes.len() {
        let start = nodes[index].begin;
        if start == current + 2 {
            let length = nodes[index..]
                .iter()
                .position(|node| node.end < start)
                .map_or(nodes.len() - index, |last| last + 1);
            let group = &mut nodes[index..index + length];
            if group[length - 1].end <= current {
                group[0].exists_nand = true;
                for node in group {
                    node.begin -= 1;
                    if node.end > current {
                        node.end -= 1;
                    }
                }
            }
        }
        current = nodes[index].end;
    }
}

/// `AddRemainingInitialPatterns`: a pattern opens every group that a test would.
fn add_initial_patterns(nodes: Vec<Node>) -> Vec<Node> {
    let mut result = Vec::with_capacity(nodes.len());
    let mut current = OUTER_DEPTH;
    for mut node in nodes {
        current = {
            if node.kind == Kind::Test && node.begin > current {
                result.push(Node {
                    begin: node.begin,
                    end: node.begin,
                    exists_nand: std::mem::take(&mut node.exists_nand),
                    ..Node::leaf(Kind::Pattern, 0)
                });
            }
            node.end
        };
        result.push(node);
    }
    result
}

/// `AttachTestCEsToPatternCEs`: move each test that follows a condition of its
/// own group into that condition.
fn attach_tests(nodes: Vec<Node>) -> Vec<Node> {
    let mut result: Vec<Node> = Vec::with_capacity(nodes.len());
    for node in nodes {
        let before = result.len().checked_sub(2).map(|index| result[index].end);
        let Some(last) = result.last_mut() else {
            result.push(node);
            continue;
        };
        if node.kind != Kind::Test || node.begin > last.end || last.begin > last.end {
            result.push(node);
            continue;
        }
        if node.begin > node.end && before.map_or(true, |before| before < node.begin) {
            // The group holds only this condition and its tests, so CLIPS makes
            // it one negated or existential join. It leaves an `exists` around
            // an existential pattern alone unless the group starts the rule.
            let collapses = if last.exists_nand {
                !last.negated || (last.exists && before.is_none())
            } else {
                !last.negated
            };
            if collapses {
                last.begin = node.end.max(before.unwrap_or(0));
                if last.exists_nand {
                    last.exists = true;
                }
                last.exists_nand = false;
                if !last.negated {
                    last.negated = true;
                    last.add_test(&node);
                }
            }
        } else if !last.negated {
            last.add_test(&node);
        }
        last.end = node.end;
    }
    result
}

/// The joins that `ConstructJoins` builds for tests outside every group.
fn standalone_tests(nodes: &[Node]) -> Vec<usize> {
    let mut tests = Vec::new();
    let mut index = 0;
    while let Some(node) = nodes.get(index) {
        index += 1;
        if node.end > OUTER_DEPTH {
            // Skip the rest of the group. A test after it joins the group.
            while nodes.get(index).is_some_and(|node| node.end > OUTER_DEPTH) {
                index += 1;
            }
            index += 1;
            if nodes
                .get(index)
                .is_some_and(|node| node.kind == Kind::Test && node.begin >= OUTER_DEPTH)
            {
                index += 1;
            }
        } else if node.begin == OUTER_DEPTH && node.kind == Kind::Test {
            tests.extend(node.first_test);
        }
    }
    tests
}

fn constraint_list(constraints: &[Constraint], bound: &mut HashSet<String>) -> u16 {
    constraints.iter().fold(0_u16, |cost, constraint| {
        cost.wrapping_add(constraint_complexity(constraint, bound, true)) & COMPLEXITY_MASK
    })
}

fn constraint_complexity(
    constraint: &Constraint,
    bound: &mut HashSet<String>,
    can_bind: bool,
) -> u16 {
    match constraint {
        Constraint::Literal(_) | Constraint::ReturnValue(_, _) => 1,
        Constraint::Variable(name, _) | Constraint::MultiVariable(name, _) => {
            u16::from(!can_bind || !bound.insert(name.clone()))
        }
        Constraint::Wildcard(_) | Constraint::MultiWildcard(_) => 0,
        Constraint::Predicate(expression, _) => expression_complexity(expression),
        Constraint::Not(inner, _) => constraint_complexity(inner, bound, false),
        Constraint::And(children, _) => children.iter().fold(0_u16, |cost, child| {
            cost.wrapping_add(constraint_complexity(child, bound, can_bind)) & COMPLEXITY_MASK
        }),
        Constraint::Or(children, _) => children.iter().fold(0_u16, |cost, child| {
            cost.wrapping_add(constraint_complexity(child, bound, false)) & COMPLEXITY_MASK
        }),
    }
}

fn expression_complexity(expression: &SExpr) -> u16 {
    let Some(parts) = expression.as_list() else {
        return 0;
    };
    match parts.first().and_then(SExpr::as_symbol) {
        // CLIPS puts another call around one whose arguments it has to expand.
        Some(_) if parts.iter().any(SExpr::is_expansion) => 1,
        Some("and" | "or" | "not") => parts[1..].iter().fold(0_u16, |cost, child| {
            cost.wrapping_add(expression_complexity(child)) & COMPLEXITY_MASK
        }),
        Some(_) => 1,
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferric_rules_parser::{
        interpret_constructs, parse_sexprs, Construct, FileId, InterpreterConfig,
    };

    // These scores come from CLIPS 6.30's RuleComplexity after CE reordering.
    // Ordering corpus cases additionally pin the observable LEX/MEA behavior.

    fn shape(lhs: &str) -> RuleShape {
        let source = format!("(defrule example {lhs} =>)");
        let parsed = parse_sexprs(&source, FileId(0));
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        let interpreted = interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
        assert!(interpreted.errors.is_empty(), "{:?}", interpreted.errors);
        let Construct::Rule(rule) = &interpreted.constructs[0] else {
            panic!("expected a rule");
        };
        rule_shape(&crate::Engine::normalize_nested_or_ces(rule))
    }

    fn complexity(lhs: &str) -> u16 {
        shape(lhs).specificity
    }

    #[test]
    fn comparisons_count_but_bindings_and_multifield_lengths_do_not() {
        for (lhs, expected) in [
            ("", 0),
            ("(u ?)", 1),
            ("(u 3)", 2),
            ("(u ~1)", 2),
            ("(u 1|2|3)", 4),
            ("(u 3|3)", 3),
            ("(u 3&3)", 3),
            ("(v ?x ?x ?)", 2),
            ("(v $?x $?x $?)", 2),
            ("(v $?a $?b)", 1),
            ("(v ?x&?x ? ?)", 2),
            ("(v ?x&1|?x&2 ?x ?)", 5),
            ("(u ?x) (v ?x|1 ?x|1 ?)", 6),
            ("(u ?x) (v ~?x ~?x ~?x)", 5),
            ("(explicit (x ?))", 1),
            ("(explicit (x 3))", 2),
            ("(explicit (ys $?a $?b))", 1),
        ] {
            assert_eq!(complexity(lhs), expected, "{lhs}");
        }
    }

    #[test]
    fn predicates_count_outer_calls_and_boolean_combinations() {
        for (lhs, expected) in [
            ("(u ?x&:(> (+ ?x 1) 0))", 2),
            ("(u ?x&:(and (> ?x 0) (< ?x 10)))", 3),
            ("(u ?x&:(helper ?x))", 2),
            ("(u ?x&:(gen ?x))", 2),
            ("(u =(+ 1 2))", 2),
            ("(u ?x&:(> ?x 1)&:(> ?x 1))", 3),
            ("(u ?x) (test (> ?x 0))", 2),
            ("(u ?x) (test (> ?x 0)) (test (< ?x 10))", 3),
            ("(u ?x) (not (test (< ?x 0)))", 2),
            // An expansion makes one call of a boolean combination.
            ("(u ?x) (test (and TRUE ?*s*))", 1),
            ("(u ?x) (test (and $?*s* (> ?x 0) (< ?x 5)))", 2),
            ("(u ?x) (test (or (expand$ ?*s*) (> ?x 0) (< ?x 5)))", 2),
            ("(u ?x) (test (not (and $?*s* (> ?x 2) (< ?x 2))))", 2),
            ("(u ?x&:(and (> ?x 1) $?*s*)|1)", 3),
        ] {
            assert_eq!(complexity(lhs), expected, "{lhs}");
        }
    }

    #[test]
    fn test_attachment_matches_primary_secondary_and_ncc_networks() {
        for (lhs, expected) in [
            ("(test (> 1 0))", 2),
            ("(test (> 1 0)) (u ?)", 3),
            ("(test (> 1 0)) (u ?) (test (> 2 0))", 4),
            ("(u ?x) (not (absent)) (test (> ?x 0))", 2),
            ("(u ?x) (exists (b ?)) (test (> ?x 0))", 2),
            ("(u ?x) (not (absent)) (test (> ?x 0)) (test (< ?x 5))", 2),
            ("(u ?x) (not (and (absent) (missing))) (test (> ?x 0))", 5),
            (
                "(u ?x) (not (and (absent) (missing))) (test (> ?x 0)) (test (< ?x 10))",
                6,
            ),
            ("(u ?x) (not (and (absent ?y) (test (> ?y 0))))", 3),
            (
                "(u ?x) (not (and (absent ?y) (missing) (test (> ?y 0))))",
                4,
            ),
            ("(not (and (not (u ?)) (test (> 1 0)))) (test (> 1 0))", 3),
            ("(exists (not (u ?)) (test (> 1 0))) (test (> 1 0))", 3),
        ] {
            assert_eq!(complexity(lhs), expected, "{lhs}");
        }
    }

    /// The basis lengths and specificities are those of CLIPS 6.30 agendas.
    #[test]
    fn tests_after_a_collapsed_group_keep_a_join_of_their_own() {
        for (lhs, basis, specificity, standalone) in [
            (
                "(exists (not (m ?)) (test (> 1 0))) (test (> 2 0))",
                2,
                3,
                &[0][..],
            ),
            (
                "(not (and (exists (m ?)) (test (> 1 0)))) (test (> 2 0))",
                2,
                3,
                &[0],
            ),
            (
                "(not (and (not (u ?)) (test (> 1 0)))) (test (> 2 0))",
                2,
                3,
                &[0],
            ),
            // The same group collapses into a plain `exists` only as the first
            // condition of a rule.
            (
                "(exists (exists (u ?)) (test (> 1 0))) (test (> 2 0))",
                1,
                1,
                &[],
            ),
            (
                "(not (m ?)) (exists (exists (u ?)) (test (> 1 0))) (test (> 2 0))",
                3,
                4,
                &[0],
            ),
            (
                "(not (m ?)) (exists (not (m ?)) (test (> 1 0))) (test (> 2 0))",
                3,
                4,
                &[0],
            ),
            ("(exists (not (m ?))) (test (> 2 0))", 1, 1, &[]),
            // Groups of several patterns take the test into their own join.
            ("(exists (a ?) (b ?)) (test (> 2 0))", 1, 4, &[]),
            ("(not (and (a ?) (m ?))) (test (> 2 0))", 1, 4, &[]),
            (
                "(exists (not (and (a ?) (m ?))) (b ?)) (test (> 2 0))",
                1,
                5,
                &[],
            ),
            (
                "(not (and (test (> 1 0)) (not (u ?)))) (test (> 2 0))",
                1,
                5,
                &[],
            ),
            // Consecutive tests share the first one's join.
            ("(test (> 1 0)) (test (> 2 0)) (u ?)", 2, 4, &[0]),
            (
                "(exists (not (m ?)) (test (> 1 0)))
                 (test (> 2 0)) (test (> 3 0)) (u ?) (test (> 4 0))",
                3,
                6,
                &[0],
            ),
            (
                "(test (> 1 0)) (not (and (not (u ?)) (test (> 2 0)))) (test (> 3 0)) (u ?)",
                4,
                6,
                &[0, 1],
            ),
        ] {
            let shape = shape(lhs);
            assert_eq!(shape.specificity, specificity, "{lhs}");
            assert_eq!(shape.standalone_tests, standalone, "{lhs}");

            let engine = crate::Engine::with_rules(&format!(
                "(defrule example {lhs} =>) (deffacts seed (u 1) (a 1) (b 1))"
            ))
            .unwrap();
            let agenda = engine.agenda_entries();
            assert_eq!(agenda.len(), 1, "{lhs}");
            assert_eq!(agenda[0].basis.len(), basis, "{lhs}");
        }
    }

    #[test]
    fn quantified_patterns_count_inner_tests_without_leaking_bindings() {
        for (lhs, expected) in [
            ("(not (absent)) (u ?)", 2),
            ("(exists (u ?)) (b ?)", 2),
            ("(not (and (absent) (missing))) (u ?)", 3),
            ("(exists (a ?) (b ?)) (u ?)", 3),
            ("(forall (missing) (absent)) (u ?)", 3),
            ("(forall (u ?x) (u ?x)) (b ?)", 4),
            ("(not (not (u ?))) (b ?)", 2),
            ("(u ?x) (not (and (a ?x) (b ?x)))", 5),
            ("(not (not (and (u ?x) (test (> ?x 0)))))", 2),
            ("(exists (test (> 1 0)) (u ?))", 3),
            ("(not (absent ?x)) (u ?x)", 2),
            ("(exists (a ?x)) (b ?x)", 2),
            ("(not (and (absent ?x) (missing ?x))) (u ?x)", 4),
            ("(forall (u ?x) (u ?x)) (b ?x)", 4),
            ("(u ?x) (forall (v ?x) (u ?x))", 5),
            ("(u ?x) (not (and (a ?y) (not (b ?y)))) (v ?y)", 5),
            ("?f <- (u ?x) (v ?f ?x)", 4),
            ("(forall (u ?x) (test (> ?x 0)))", 2),
            ("(forall (u ?x) (and (test (> ?x 0)) (test (< ?x 10))))", 3),
            ("(forall (u ?x) (or (test (> ?x 0)) (test (< ?x -1))))", 3),
            (
                "(forall (u ?x) (exists (and (test (> ?x 0)) (not (test (> ?x 10))))))",
                3,
            ),
            ("(forall (u ?x) (test (> ?x 0))) (test (> 1 0))", 2),
        ] {
            assert_eq!(complexity(lhs), expected, "{lhs}");
        }
    }

    #[test]
    fn complexity_wraps_like_the_reference_eleven_bit_field() {
        for (predicates, expected) in [(2046, 2047), (2047, 0), (2048, 1)] {
            let lhs = format!("(u ?x&:(and {}))", "(> ?x 0) ".repeat(predicates));
            assert_eq!(complexity(&lhs), expected);

            // Compilation may fold these duplicate comparisons, but its saved
            // score must retain the source specificity and the reference wrap.
            let mut engine = crate::Engine::new(crate::EngineConfig::utf8());
            engine
                .load_str(&format!("(defrule wide {lhs} =>)"))
                .unwrap();
            let info = engine.rule_info.iter().flatten().next().unwrap();
            assert_eq!(info.complexity, expected);
        }
    }

    #[test]
    fn compilation_preserves_specificity_before_constraint_optimization() {
        let mut engine = crate::Engine::new(crate::EngineConfig::utf8());
        engine
            .load_str(
                "(defrule duplicate (u 3|3) =>)
                 (defrule comparison (u ?x&:(> ?x 0)) =>)
                 (defrule partition (v $?a $?b) =>)
                 (defrule nested (u ?x&:(> (+ ?x 1) 0)) =>)",
            )
            .unwrap();
        let scores: Vec<_> = engine
            .rule_info
            .iter()
            .flatten()
            .map(|info| (info.name.as_str(), info.complexity))
            .collect();
        assert_eq!(
            scores,
            [
                ("duplicate", 3),
                ("comparison", 2),
                ("partition", 1),
                ("nested", 2),
            ]
        );
    }

    #[test]
    fn normalized_ce_variants_retain_individual_reference_scores() {
        for (lhs, expected) in [
            ("(or (u ?) (u 1&1))", vec![1, 3]),
            ("(or (not (test (eq 1 2))) (test (eq 1 1)))", vec![2, 2]),
            ("(or (exists (test (> 1 0))) (u ?))", vec![2, 1]),
            ("(not (or (a) (b)))", vec![2]),
            ("(not (not (or (a) (b))))", vec![2]),
            ("(forall (u ?x) (test (> ?x 0)))", vec![2]),
            (
                "(forall (u ?x) (or (test (> ?x 0)) (test (< ?x -1))))",
                vec![3],
            ),
            ("(forall (u ?x) (test (> ?x 0))) (test (> 1 0))", vec![2]),
        ] {
            let mut engine = crate::Engine::new(crate::EngineConfig::utf8());
            engine
                .load_str(&format!("(defrule example {lhs} =>)"))
                .unwrap();
            let scores: Vec<_> = engine
                .rule_info
                .iter()
                .flatten()
                .map(|info| info.complexity)
                .collect();
            assert_eq!(scores, expected, "{lhs}");
        }
    }
}
