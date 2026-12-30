# Ferric Compatibility with CLIPS

This document details Ferric's compatibility with CLIPS (C Language Integrated
Production System). Each section covers a major CLIPS language area and
documents supported features, behavioral differences, and any restrictions.

Ferric targets semantic compatibility with the CLIPS Basic Programming Guide
for the supported subset. "Supported" means that the language area is
implemented, not that every rule set in that area has been proven equivalent.
Exact CLIPS compatibility claims are limited to the reviewed differential
policy cases and the granular corpus programs, and are qualified by the known
gaps below.

[Where CLIPS compatibility constrains optimization](compatibility-tradeoffs.md)
examines possible future tradeoffs. The behavior documented here remains the
current contract.

## Reviewed Compatibility Evidence

The blocking pinned-CLIPS lane requires equivalent observations for every
reviewed policy case and rejects unexplained divergences. The LEX and MEA
`FR-RETE-009` cases now match the canonical recency ordering verified in
[#412](https://github.com/plx/ferric-rules/issues/412).

The reviewed differential policy covers 57 scenarios: the existing 22 cases
and 35 distinct rehabilitation scenarios, plus a generated-harness control.
All 57 cases are equivalent. This does not turn undeclared corpus fixtures
into compatibility claims; those remain unassessed
until they receive a structured oracle and reviewed policy entry. See
[Compatibility assessment oracles](compatibility-assessment.md) for the exact
evidence boundary.

### Granular corpus

The broadest evidence for the language behavior in this document is
[`tests/clips_compat/corpus/`](../tests/clips_compat/corpus/README.md): 1923
small programs, each with the exact output of CLIPS 6.30 as its golden.
`bazel test //crates/ferric-rules:compat_corpus` runs all of them. A conforming
program must reproduce its golden byte for byte, and again after a CBOR snapshot
round trip (and a JSON one, unless it holds a non-finite float). When its deffacts
precede its rules, it must also print the same lines with the rules loaded after
`reset`, in any order, since CLIPS orders those activations differently. A program
that CLIPS rejects must fail in Ferric at the same stage (load or run).
`bazel test //tests/compat:gate_test` rechecks every golden against the pinned
CLIPS 6.30. The comparison reports of pull requests lead with the
manifest's declared case, conformance (including expected-error), and known-gap
counts. They separately show whether matching Ferric and reference runs
verified that revision; a manifest declaration or historical verification
stamp alone is not a passed run. CI verifies the goldens automatically.

A known difference is recorded on its case as a `gap` entry holding Ferric's
exact current output, so the test fails if the behavior changes in either
direction. Four cases record the output/format differences accepted as
permanent in [#394](https://github.com/plx/ferric-rules/issues/394) (see
[Accepted UTF-8 and format divergences](#accepted-utf-8-and-format-divergences)),
seventeen record CLIPS defects that Ferric does not copy (see
[CLIPS 6.30 condition defects](#clips-630-condition-defects)), two record
[expansions](#multifield-functions) that CLIPS handles wrongly, one records what an
[evaluation error](#rhs-evaluation-errors) leaves behind, one records an order of
activations (see [Activation Ordering Contract](#activation-ordering-contract)), and
one a focus change during a reset (see
[Clearing working memory](#clearing-working-memory)):

| Area | Difference from CLIPS 6.30 | Cases |
|------|----------------------------|-------|
| Output that is not UTF-8 | CLIPS emits raw bytes for `%c` of a byte of 128 or more, for `%.Ns` that cuts a multibyte character, and for a scanned string that ends in an escaped end of input. Ferric strings are always UTF-8 and hold U+FFFD instead. | `stdlib/121_format_character_nul_and_bytes`, `stdlib/116_format_unicode_width_and_precision`, `io/read-unterminated-terminal-backslash` |
| Malformed `format` directives | CLIPS adds its `ll` length modifier and passes a directive such as `%5-3d` to `printf`, which on glibc prints it back as `%5-3lld`; Ferric reports a format error. | `stdlib/120_format_repeated_and_misordered_modifiers` |
| Actions with an evaluation error | CLIPS completes the `assert`, `modify`, `duplicate` or `bind` of one value around the error with `FALSE` or no fields; Ferric leaves the facts and globals as they were. | `procedural/546_gap_action_with_an_error` |
| Nested `expand$` and `$?*name*` | If an operand of a call or fact query is expanded, CLIPS expands those nested in its other operands, condition and actions once, before it runs; Ferric expands them each time their own call runs. | `stdlib/546_gap_nested_sequence` |
| Fact queries with an empty expansion | CLIPS takes a template for a condition that expands to nothing, and drops a member whose templates do; Ferric finds no fact. | `queries/546_gap_empty_sequence_in_a_query` |

One CLIPS-valid form is rejected at load instead of running differently: more
than four nested quantifiers (see
[Pattern Nesting Restrictions](#pattern-nesting-restrictions)). The `gap` case
`patterns/483_gap_five_nested_groups` holds Ferric's exact, located load error.

### CLIPS 6.30 condition defects

CLIPS 6.30 decides some conditions wrongly, and Ferric evaluates them logically.
By the decision for [#484](https://github.com/plx/ferric-rules/issues/484) this
difference is permanent, and a `gap` case records each form:

| Condition | CLIPS 6.30 | Cases |
|-----------|------------|-------|
| An `exists` or a double negation that holds two or more nested groups sharing a variable of an earlier pattern, such as `(p ?x) (exists (a ?x) (or (b ?x) (c ?x)))`, where the `or` makes two groups | Also fires for an `?x` whose condition is false. | `patterns/484_gap_exists_or_*`, `patterns/484_gap_double_not_two_groups` |
| Two `(not (and ...))` or `(exists ... ...)` groups in one rule that share a variable of an earlier pattern | Ties only the first group to the variable, so facts for another value satisfy or block the second one. | `patterns/484_gap_second_group_not_joined` |
| A literal joined with other tests of its field by `&`, such as `?x&5&:(> ?x 10)` | Tests only the literal. A field that joins two equal literals, such as `1&1`, never matches. | `patterns/484_gap_literal_drops_field_tests` |
| A return-value constraint on a multifield variable, or on a field after a `$?`, such as `$?y&=(create$ 3 2)` and `(m $? ~=(+ 1 2) ?)` | Can compare the result with another part of the fact, so the constraint and its `~` give the opposite answer. It decides the predicate `:(eq ?y (create$ 3 2))` correctly. | `patterns/484_gap_return_value_of_multifield`, `patterns/484_gap_return_value_after_multifield` |
| A pattern with two multislots that each hold two multifields, such as `(n $?a $?b) (m $?c $?d 2)` | Ignores the fields that follow the last one in the second slot, so `(m $?c $?d 2)` also matches `5 2 1`. With one multifield in either slot it does not. | `patterns/522_gap_two_multislots_with_two_multifields` |
| A rule that starts with `(not (and (test ...) (not ...)))`, which `(forall (test ...) (P))` stands for, or whose first group starts with such a group, as in `(exists (exists (test ...) (not ...)) (a))` | A reset does not see that the group of the `test` holds. The first rule therefore fires, and the second one does not. If a fact ends the group before the rule has fired, the activation is as old as the reset and so older than those of the fact: under the default depth strategy the rule fires after them, where Ferric takes it for one of them. | `patterns/484_gap_leading_test_in_group`, `patterns/484_gap_leading_test_in_inner_group`, `patterns/484_gap_order_after_leading_test_in_group` |
| A group that holds a nested group, if both depend on a variable of an earlier pattern and what comes before the nested group reads it only by `~?x`, in a constraint with a call or in a test CE, such as `(p ?x) (not (and (a ~?x) (not (and (q ?x) (b ?)))))` or `(p ?x) (forall (a ~?x) (q ?x) (b ?))` | Does not tie the nested group to the variable, so facts for any other value satisfy it too. | `patterns/484_gap_nested_group_compared_by_inequality` |
| A rule that starts with a negation or negated group, if a [global initializer](#reset-behavior) has asserted a fact that blocks it | Activates the rule at the reset nevertheless, also if the initializers assert two such facts and retract one of them. | `lifecycle/529_gap_initializer_blocks_leading_negation` |
| A rule added over existing facts that starts with a negated pattern and a test CE, such as `(not (and (p ?x) (test (> ?x 1))))`, if an older rule has the pattern | Lets the first match of the pattern block the rule without running the test. | `patterns/480_gap_late_tested_negation_of_known_pattern` |
| A rule added over existing facts whose `(not (and ...))` or `(exists ... ...)` group and the conditions before it both occur in older rules | Leaves out what the group already holds, so the `not` passes and the `exists` does not. | `patterns/480_gap_late_group_on_shared_subnetwork` |
| A rule added over existing facts with a pattern that goes on where an older one ends, such as `(t (a 1) (b ?))` after `(t (a 1))` | Stores the matches of the older pattern once more, so that another rule added later fires twice for one fact. | `patterns/480_gap_late_pattern_extends_another` |

Any other single nested group, and groups without a shared variable, agree
(`patterns/484_double_not_one_group`, `patterns/484_exists_or_ground`).

### Accepted UTF-8 and format divergences

The decision for [#394](https://github.com/plx/ferric-rules/issues/394) is to
retain UTF-8 strings, symbols, and output, and to reject malformed `format`
directives. The four output/format cases in the table above are **accepted
permanent compatibility differences**. They remain active characterizations so
changes to these behaviors still require review.

The three byte-output cases preserve valid UTF-8 by producing U+FFFD when
CLIPS stores or emits invalid byte sequences. Reproducing those bytes would
require a byte-lexeme model and byte-oriented interfaces throughout the parser,
runtime, C ABI, and language bindings. The earlier implementation is preserved
in the `archive/compat-final-integration` tag; this project keeps its existing
text interfaces.

The same decision applies to input. Source files read by `ferric run`, `load`,
or `Engine::load_file`, and fact files read by `load-facts`, must be valid
UTF-8, while CLIPS reads such files byte for byte. Ferric does not load a file
that is not: `ferric run` exits with an invalid-UTF-8 error, `Engine::load_file`
returns an I/O error, and `load-facts` and `load` report that they cannot open
the file and return FALSE. As a top-level command, `load` stops `ferric run`
with the same invalid-UTF-8 error. Invalid UTF-8 on `ferric run` standard
input reads as end of input (see
[Command-line evaluation and inspection](#command-line-evaluation-and-inspection)).
Corpus programs must be UTF-8, so Rust tests cover these cases, not corpus gap
entries.

For malformed directives such as `%5-3d`, CLIPS delegates to C `printf`, whose
behavior depends on the libc implementation. Ferric keeps its checked format
grammar and reports a format error. Valid supported directives retain their
existing differential coverage. This decision changes no engine behavior or
CLIPS goldens and does not reclassify the four cases as conformance.

---

## 16.1 Facts

Ferric supports both ordered (positional) and template (slot-based) facts with
the same value types and working-memory semantics as CLIPS.

### Value Types

| Type | Description |
|------|-------------|
| `INTEGER` | 64-bit signed integer |
| `FLOAT` | 64-bit IEEE 754 double |
| `SYMBOL` | Interned identifier (e.g., `red`, `TRUE`) |
| `STRING` | Quoted string (e.g., `"hello"`) |
| `INSTANCE-NAME` | Bracketed name (e.g., `[widget]`), distinct from SYMBOL |
| `MULTIFIELD` | Ordered sequence of values |
| `FACT-ADDRESS` | Opaque fact identity, displayed as `<Fact-N>` or `<Dummy Fact>` |

Instance names are values only: Ferric has no object system, so `[widget]`
names no instance. They match, compare, print and round-trip through
`explode$`/`implode$` as in CLIPS, and a template slot may declare
`(type INSTANCE-NAME)` (derived default `[nil]`). Hosts create them with
`Engine::instance_name_value`; the bindings expose an `InstanceName` type and
the C ABI uses value type `7` with the spelling (without brackets) in
`string_ptr`.

### Ordered Facts

Ordered facts are positional sequences of values:

```clp
(assert (color red))
(assert (data 10 20 30))
```

Top-level assertions in source, the REPL, and string-assert binding APIs
evaluate expressions and globals, just as rule actions do. For example,
`(assert (data (+ 1 2) (create$ a b)))` asserts `(data 3 a b)`. An invalid
field reports an error instead of being silently omitted. Ordered fields and
multislots splice multifield results; single slots reject them even when the
multifield contains exactly one value. `load-facts` accepts literal fact data
only, and stops at an invalid fact while retaining earlier valid facts.

As in CLIPS, a `=` may introduce the call of a field in every asserted fact and
slot, `modify` and `duplicate` included: `(data =(+ 1 2))` and `(data (+ 1 2))` are
the same fact. A `=` before anything else is an error, and so is one in a
`load-facts` file. A list in an ordered fact is a call, so that in
`(data (str-cat =(+ 1 2)))` the `=` is an argument, and the field is `"=3"`.

The slots of a deftemplate may have any name: `(assert (task (if 1) (while 2)))`
sets the slots `if` and `while` where the deftemplate `task` is visible. Where it
is not, because it is in a module whose constructs are not imported, a fact of
that name is an ordered one.

As in CLIPS, neither a relation nor a deftemplate can be named `and`, `or`, `not`,
`test`, `exists`, `forall`, `logical` or `object` (`[PATTERN1]`), and the relation of
an ordered fact takes no module qualifier: `(assert (MAIN::item 9))` is refused in
facts and patterns (`[MODULDEF1]`). Which module's relation is meant follows from
[Facts and Modules](#facts-and-modules). Both errors reject the construct and stop
`load-facts`, while [`assert-string`](#dynamic-source-randomness-and-time) prints the
notice and returns `FALSE`. The same goes for the qualified name of a deftemplate that the
module cannot see, except that the error for a construct or a fact file says so
instead of `[MODULDEF1]`.

As in CLIPS, every fact of an `assert` command is parsed before any is
asserted. A statically invalid field (an unknown function, an unknown slot, or
a static multifield in a single slot) rejects the whole command, and so does an
`assert` without a fact (`[PRNTUTIL2]`) or a `bind` of an undefined global
(`[GLOBLPSR1]`). An evaluation error, such as `(/ 1 0)` or a read of an unbound
local variable or an undefined global, stops the command and keeps the facts it
completed earlier. CLIPS 6.30 also asserts what is left of the failing fact
([known difference](#rhs-evaluation-errors)). Each top-level assertion runs
[in source order](#source-order), in the module current at its position. Void
results, such as those of `printout`, are omitted from ordered fields and
multislots, and a void result for a single-field slot is stored as `nil`.
Template slot expressions are evaluated in the
template's slot declaration order, not the order the source writes them.

Ordered patterns consume every field: `?` and `?name` match one field, while
`$?` and `$?name` match zero or more fields at any position. For example,
`(row head $?values tail)` captures `(a b)` from `(row head a b tail)` and an
empty multifield from `(row head tail)`. Multiple multifield fields produce a
separate match for each valid partition. Named captures are available to later
patterns, test conditions, and rule actions.

### Template Facts

Template facts use named slots defined by `deftemplate`:

```clp
(deftemplate person (slot name) (slot age (default 0)))
(assert (person (name Alice) (age 30)))
```

Each constrained multislot matches its complete sequence using the same field
and multifield rules as ordered patterns. `(tags ?value)` requires exactly one
value and binds a scalar; `(tags $?values)` binds the entire multifield, and
`(tags head $?values tail)` captures the values between the fixed fields.
An explicit `(tags)` requires an empty multislot; omitting `tags` leaves it
unconstrained. A restriction with only fixed fields whose count violates the
slot's `cardinality` rejects the rule (`[CSTRNCHK1]`). As in CLIPS 6.30, an
empty `(tags)` still loads when the minimum cardinality is above zero; it can
never match a valid fact, so its `(not ...)` form is always satisfied. Ambiguous splits in multiple multislots produce every valid
combination, in written slot-constraint order. Single-valued slots require one
field constraint, which cannot start with a `$?` variable (`[TMPLTDEF2]` in
CLIPS), but can compare with one, as described
[below](#constraint-connectives).

RHS assertions resolve declared templates in the rule's module, evaluate supplied
values and missing dynamic defaults in template slot declaration order, and
propagate template matches. `modify` and `duplicate` evaluate their overrides in
written order instead, as CLIPS does. Multislots splice supplied
multifield values; both `?items` and `$?items` read the same bound value. Invalid
slot names, repeated slots and statically invalid cardinality reject the rule
before installation. A dynamic single-slot cardinality error stops that RHS
without asserting a partial fact. Void expression results are omitted from
multislots while their output effects remain observable.

Pre-1.0 migration: template metadata now records slot cardinality. Unversioned
(legacy raw) engine snapshots are rejected; persist engines with the versioned
CBOR snapshot envelope described in [Snapshots](snapshots.md), and keep
application facts/rule source if older data must be rebuilt.

### Fact Identity

Each successfully asserted fact receives a unique fact index. Fact addresses
can be captured via pattern-binding variables (`?f <- (pattern)`), used in
`retract`, `modify`, and `duplicate` actions, and compared in the rest of the LHS
(see [Fact addresses](#fact-addresses)).

### Fact Duplication

Like CLIPS, Ferric disables fact duplication by default. With duplication
disabled, an assertion is rejected if an equivalent active fact exists; it
creates no new fact ID, RETE token, activation, or existential support.

Structural equality is defined as follows:

- Ordered facts compare their relation and every positional field. Relations of one
  name in two modules are different.
- Template facts compare their template identity and every slot value in the
  template's canonical slot order.
- Nested multifields compare recursively. Floats compare by IEEE-754 bit
  representation, including distinct signed-zero and NaN representations.
- Fact IDs and assertion timestamps are never part of structural equality.

`(get-fact-duplication)` reports the current policy.
`(set-fact-duplication TRUE|FALSE)` changes it immediately and returns the
previous setting. Existing duplicate facts are not collapsed when duplication
is disabled. The setting survives `reset`, `clear`, and engine snapshot
round-trips.

### Source Order

As in CLIPS, each top-level form takes effect before the next one is read,
whether one `load_str` call supplies them all or each has its own. An assertion
runs before the next form, a rule is installed before the next form, and a
rejected form does not stop the ones after it. Static slot defaults, defglobal initializers and
salience expressions therefore see exactly what precedes them, including the
effects of earlier assertions, and an assertion, deffacts definition,
initializer, default or salience expression that calls a function defined later
is a load error (`[EXPRNPSR3]`). So is naming a defglobal that is defined later,
except to read it in a deffacts field or a dynamic default, which happens only
when a fact is made. Each form belongs to the module that is current at its
position, which a `defmodule` or a
[module-qualified construct name](#module-qualified-names) selects.

Of a rejected form, what comes before the first error counts, as in CLIPS, also if
it is a syntax error. The ordered relations named there stay declared, so that a
later fact query can name them, the globals stay defined, and the salience of a
rule and the static defaults of a deftemplate have been evaluated, except a default
with the error among its values. Known difference: CLIPS reads all patterns of a
`not` that has more than one, and all values of a default for a single-field slot,
before it rejects them; Ferric takes in only the first pattern and none of the
values. An unbalanced parenthesis or an invalid character rejects the whole source
instead.

Known difference: CLIPS 6.30 also rejects a deffunction, defmethod or defrule
that calls a function defined later. Ferric accepts it if a later form of the
same load defines that function: it sets the caller aside and defines it right
after that form, as if it had been written there. Nothing evaluated in between
can use the caller, or a relation that only the caller names after the missing
function, but a `defmodule` can import it by name. A previous deffunction of its name is dropped at once as for a
[rejected body](#rejected-redefinitions), and a rule set aside this way is
installed after the rules it was written before. If another form defines the
same deffunction, defrule or method while one is set aside, the newer definition
stands, as in CLIPS. `ferric run` scripts and the REPL load each form
separately, so there it is an error. Source for both engines should declare the
function first with an empty body, `(deffunction name (?x))`, and define it
later.

### initial-fact

On `(reset)`, Ferric evaluates the [defglobal initializers](#reset-behavior),
then asserts the protected `(initial-fact)` and then the registered `deffacts`,
the same order as CLIPS. The fact supports explicit `(initial-fact)` patterns in
`MAIN` and in modules that import `initial-fact` from it; rules with no patterns or a
leading negation match without it. Host fact queries do not return it, and it cannot
be retracted, modified, or duplicated, except that `(retract *)` removes it with every
other fact until the next reset, as in CLIPS. Its fact index is 0, or higher after
facts that defglobal initializers assert, and, as for CLIPS's slotless `initial-fact`
deftemplate, `fact-slot-names` and `deftemplate-slot-names` of it are `()`. A pattern
or fact that gives it a field, such as `(initial-fact 1)`, is therefore rejected. In a
module that does not import it, the name is free for an
[ordered relation or deftemplate](#facts-and-modules) of that module, without these
rules. An `initial-fact` the host asserts through the engine API as a relation of
`MAIN` is an ordinary user fact with an ordinary index; CLIPS gives it index 0.

### Behavioral Notes

- Duplicate fact detection: asserting an identical fact to one already in
  working memory is rejected by default (no new fact created).
- Refraction: a rule fires at most once per unique token (set of matching
  facts). Retracting and re-asserting the same content creates a new fact
  identity, allowing re-firing.

---

## 16.2 Rules

Ferric implements `defrule` with the same syntax and semantics as CLIPS,
including all commonly used conditional elements and RHS actions.

### defrule Syntax

```clp
(defrule rule-name
    "optional comment"
    ;; salience is evaluated once, when the rule is defined
    (declare (salience <integer-expression>) (auto-focus TRUE|FALSE))
    ;; LHS patterns
    (pattern-1)
    ?var <- (pattern-2)
    (test (> ?x 10))
    =>
    ;; RHS actions
    (printout t "fired" crlf))
```

### Conditional Elements

| CE | Syntax | Notes |
|----|--------|-------|
| Ordered pattern | `(fact-name ?x ?y)` | Positional field matching |
| Template pattern | `(template (slot-name ?v))` | Slot-based matching |
| test | `(test (expr))` | Boolean guard expression: exactly one function call |
| not | `(not (pattern))` | Single-pattern negation |
| exists | `(exists (pattern))` | Fires once when any match exists |
| forall | `(forall (P) (Q))` | Universal quantification |
| NCC | `(not (and (P) (Q)))` | Negated conjunction |

### Variable Binding

- Variables bind on first occurrence and must be consistent across all
  patterns in the rule. Only a variable that starts its field binds: in
  `?x&~?y`, `5&?y` or `?y|5`, `?y` has to be bound already.
- As in CLIPS, a variable name may contain colons: `?x:n`, `?x:n:m` and `?x:1` are
  variables of that whole name. Unlike CLIPS, Ferric rejects such a name for a
  query member.
- Fact-address variables (`?f <- (pattern)`) capture the fact identity for
  use in `retract`/`modify`/`duplicate` and in later conditions.
- As in CLIPS, fields spell a variable either `?x` or `$?x` in all patterns that
  share it (`[ANALYSIS3]`). An address counts as `?x`. Expressions may use either
  spelling.
- The RHS may read the variables of positive patterns and every local that it
  binds anywhere, even above the `bind`; a read that runs before the `bind` is a
  run-time error. A loop variable is visible only in its loop body, which cannot
  bind it (`[PRCDRPSR1]`, `[MULTIFUN2]`). In a `progn$` or `foreach` over `?x`,
  `?x-index` reads the loop's index, while `(bind ?x-index ...)` sets a local that
  can be read after the loop. Any other read is rejected at load (`[PRCCODE3]`). See
  [Pattern Nesting Restrictions](#pattern-nesting-restrictions) for reads in
  conditions.

### Constraint Connectives

| Connective | Meaning | Example |
|------------|---------|---------|
| `~` | Negation of one literal, variable, `:` or `=` constraint | `(color ~red)` |
| `\|` | Disjunction | `(color red\|blue)` |
| `&` | Conjunction | `(value ?x&~0)` |

Precedence is `~` > `&` > `|`, except that a leading `?x&` binds over the
rest of the field: `?x&a|b` means `?x&(a|b)`. Variables used inside
alternatives must already be bound. As in CLIPS, the wildcards `?` and `$?` are
whole fields, so `?&~1`, `~?` and `?x&?` are errors, and so is a second `~`.

A field is one value or a multifield. As in CLIPS, `$?x&1`, `$?x&~?y` and
`?x&=(create$ 1)` are rejected (`[PATTERN2]`). A return-value constraint counts as
the declared result of its built-in function; one whose result can be either,
such as `nth$` or `if`, and every deffunction and generic agree with both. A field
whose literals leave it no value is rejected too, in every kind of condition
(`[RULECSTR1]`): `1&2`, `1&1.0`, `?x&a&~a`, or `~a&~b` in a slot that allows only
`a` and `b`. With alternatives, as in `a&b|c`, every one has to conflict.

As in CLIPS, the first term of a field decides which of the two it is. A field that
starts with `$?y` or `~$?y` is a multifield: `(o ~$?y)` matches any number of values
that are not those of `$?y`. A field that starts with a test, also after a `~`, is one
value, but may compare it with a `$?` variable of an earlier pattern, as in
`:(> ?n 1)&~$?y`:

- In a multislot or an ordered pattern that has no multifield, the value equals a
  multifield that holds just this value.
- Next to a multifield, no value equals a multifield, so that this `~$?y` always
  holds.

In a single-valued slot, every field is one value and equals no multifield. There
`~$?y` always holds, and `$?y` is rejected, also with `&` after it. As the first of
several alternatives it is accepted and never holds: `$?y|:(> ?n 1)` matches where
the test does. A field that would have to equal a multifield, as in
`:(> ?n 1)&$?y`, is rejected too (`[RULECSTR1]`) where a multislot has bound the
variable: not if the multislot is only in another branch of an `or`, or inside an
earlier `not`, `exists` or `forall`.

### Predicate and return-value constraints

A field may be tested by any function call: a predicate constraint
`:(call)` holds when the call is not FALSE, and a return-value constraint
`=(call)` when the field is `eq` to its result. Both work in every fact
pattern, including one inside `not`, `exists` or `forall`, as an alternative
of a `|` field, and after `~`, which holds when the constraint does not:

```clp
(anchor ?min)
(not (data ?x&:(> (* ?x ?x) (* ?min ?min))))
```

The call is part of the match. A `data` fact that fails it neither blocks a
`not` nor supports an `exists`, and asserting or retracting a fact that passes
it updates the agenda at once (`patterns/446_*`). CLIPS can test the wrong value
with an `=(call)` at or after a `$?`; see
[CLIPS 6.30 condition defects](#clips-630-condition-defects).

As in CLIPS, a constraint that reads only variables of its own pattern is
evaluated once for each fact, when the fact is asserted or when the rule is built
over it, and once for each way to split a multislot. The result is kept: it sees
the globals and the other facts of that moment, and a later change to them or a
later partial match does not evaluate it again. Rules that have the same
constraint in the same place share its evaluation. A constraint that reads a
variable of an earlier pattern is evaluated when the partial match and the fact
meet (`patterns/488_*`), once for all rules that share the join.

Ferric runs simple comparisons as native tests, with the result that calling
the function would give. A native test replaces one call of `eq`, `neq`, `<>`,
`!=`, `<`, `>`, `<=` or `>=` between the constrained field and a literal or a
variable, or, in a constraint or a test CE, between any field of the pattern and a
variable of an earlier one. Either variable may have one INTEGER literal above 0 added
or subtracted, as in `(> (+ ?x 1) ?min)`, and a return-value constraint such as
`=(- ?min 1)` is an `eq` of that kind. Every other expression is evaluated as a call,
and so is a comparison with an earlier pattern behind such a call in the same join.

As in CLIPS, `eq`, `neq` and `=(...)` distinguish the types, so
`(eq (+ ?x 1) ?y)` is FALSE for `1` and `2.0`; `<>` and the orderings compare
numbers of either type; and an INTEGER sum wraps at the 64-bit limits
(`patterns/499_*`). A comparison that is an error in CLIPS, such as `(<> ?x 2)`
for a SYMBOL, is one here too, as the next section describes.

### Errors in conditions

A constraint or test CE that cannot be evaluated, such as `(> ?x 0)` for a SYMBOL
or a division by zero, has the effects that it has in CLIPS (`patterns/445_*`,
`lifecycle/445_*`):

- The tests of a field run from left to right, and an error ends the field. An
  alternative after it does not count: `?x&:(> ?x 0)|b` does not match `b`, while
  `?x&b|:(> ?x 0)` does. Tests of a pattern run only for facts with the number of
  fields that it needs.
- The fact does not match. If the test reads an earlier pattern, or is a test CE
  in the group, the error blocks a `not` as a match would, unless the `not` is the
  first condition of its rule. It does not support an `exists`.
- A `not` or `exists` of one pattern, also inside another group, stops at the
  match that decides, so a later fact cannot be an error there. Only the first
  condition of a rule tests every fact.
- When the match that blocks a `not` or supports an `exists` is retracted, a
  later fact can take its place, and there an error counts as a match for both.
- The error ends what led to it. The rest of the actions does not run, with the
  loops, queries and callables that they are in, which give FALSE even through a
  `break` or `return`, and `run()` returns `HaltReason::ActionError`. The calls
  around them still go on with that value (`patterns/530_*`): if the body of `f` is
  stopped, `(assert (found (f a)))` asserts `(found FALSE)`, and
  `(if (f a) then 1 else (assert (b)))` asserts `(b)`, because that is a single
  action. In the same way, a deffunction or method whose argument has led to the
  error runs only if its body is a single action (`generics/530_*`). No other
  function or method starts there. A loop or query that starts there gets as far as
  its first condition, and `progn$` as far as its first action. `printout` writes
  nothing more, and neither do `facts`, `rules` and `agenda`, except that a listing of
  all modules has the headings up to the first module with an item (`io/530_*`). CLIPS
  also leaves that module, or the one that the listing names, as the current one for the
  rest of the action; Ferric does not. `read` and `readline` give the STRING
  `"*** READ ERROR ***"`, and `load` defines nothing. An `expand$` whose operand is no
  multifield ends this state if the call around it does not evaluate the argument, as in
  `(and FALSE (expand$ (f a)))`. Then everything goes on as if there had been no error.
  A `run` or `clear` there does nothing, and neither does a `reset` in a rule or
  callable. An `assert` of several facts stops after the first with an error. An
  asserted fact stays, a retracted one is gone, and the next `run()` goes on with the
  agenda. A reset stops after the fact that it asserted; `reset()` succeeds, and the
  facts that would have followed are missing. Building a rule with `build` is the
  exception: the actions go on.
- In the rest of the assertion, retraction or reset, comparisons are still
  evaluated, but a call to a deffunction or generic function in a condition gives
  FALSE without running it, and so does a query, a loop, a `progn` or a `switch`.
  The same applies to the conditions that a `retract` leads to when it
  [goes on after an error](#fact-addresses) in one of its targets.

The error is added to `action_diagnostics()` as `ActionError::Condition`, with
the rules whose condition it is, for example ``condition of rule `r`: expression
evaluation error: type error in `>`: expected INTEGER or FLOAT, got SYMBOL``.
The error of a call that is evaluated also has its location in the source; that
of a comparison that runs as a native test does not, whether it stands in a
constraint or in a test CE. CLIPS prints its message with the location in the
pattern or join network instead. A host's `assert`, `retract`, `load_str` or
`reset` does not fail for it: the diagnostics are the only sign. The next `run()`
or `step()` keeps them, so they can also be read after it.

A condition that Ferric gives up on where CLIPS has no error, because it calls for
a change of the engine such as `(assert ...)` or reaches the limit of recursion,
nesting or loop iterations, just fails: its diagnostic is recorded, and the
actions, the run or the reset go on.

These cases differ from CLIPS:

- While a reset removes the old facts, CLIPS can evaluate conditions again, and an
  error in one ends the reset. Ferric evaluates none then; see
  [Clearing working memory](#clearing-working-memory).
- In a field that reads an earlier pattern, an alternative can itself be a call of
  a deffunction or generic function. If the error is in the body of that function,
  CLIPS goes on to the next alternative: a variable can still match, and another
  such call counts as FALSE and makes CLIPS forget the error, so that a `not` is
  not blocked. In Ferric the error ends the field there too.

### Test CEs after a negated or existential condition

A test CE that follows a `not` or `exists` belongs to that condition, as in
CLIPS. It is evaluated for a partial match whenever

- the partial match arrives and nothing blocks it, or the last fact or result that
  blocked it goes away, or
- there is a fact or a result of a group that could block it or support it, and
  none does yet.

If the test is FALSE or an error at that moment, the fact or result neither
blocks nor supports the partial match, whose activation stays if it has one. It is
not offered again when the test changes, but a later fact or result is. If that
one blocks the partial match and then goes away, the partial match is free,
although the older one is still there (`patterns/479_test_after_*`).

While the test fails, it is evaluated for each partial match with each result, or
once for each way in which a fact matches it, so its cost grows with their product. A
fact can match `(not (l $? ?x $?))` in as many ways as it has fields. Ferric leaves out
evaluations that cannot make a difference: those of a test that has been FALSE and
that only computes a value from literals and variables, without a global, a fact query
or a deffunction, if the same fact matches in another way or if the test follows a
group of conditions. A constraint with a function call or a comparison, such as
`?x&:(> ?x ?k)`, is still evaluated for each way. CLIPS can also evaluate the test once
more for a partial match that the same retraction is about to remove. Ferric does so only
for what a group of conditions releases
(see the [Activation Ordering Contract](#activation-ordering-contract)).

A `not`, `(not (and ...))` or `forall` that starts a rule is different in two ways
(`lifecycle/479_*`, `lifecycle/529_test_*`). The test is evaluated for every match or
result that could block the condition, also if one does already. And if the test is
FALSE when a `(reset)` comes to the rule, that settles the matter: until the next reset
nothing blocks the rule or releases it, although the test can have become TRUE. For a
rule that is added later, a FALSE test only means that the facts which are there do not
block it.

### Conflict Resolution Strategies

The host API supports CLIPS depth, breadth, LEX, and MEA ordering. Salience
takes precedence in every strategy:

| Strategy | Description |
|----------|-------------|
| **Depth** | Most recent activation fires first (default) |
| **Breadth** | Oldest activation fires first |
| **LEX** | Sorted fact recencies, then specificity, then older activations |
| **MEA** | First-pattern recency, then the LEX comparison |

LEX sorts each activation's fact recencies from newest to oldest. Negated and
existential conditions contribute absence entries, which are older than every
real fact. A `test` CE adds one only where CLIPS keeps a join for it: at the
start of a rule, and after a group that holds only one negated or existential
pattern and a test, as in `(exists (not (P)) (test ...)) (test ...)`
(`agenda/486_*`). If one recency vector is a prefix of another, the longer
vector wins. Equal vectors compare rule specificity, then prefer the older
activation. Specificity counts source patterns and comparisons separately for
each expanded OR branch, after nested negations and their tests are folded as
CLIPS folds them (`agenda/487_*`). Each predicate or return-value call counts
once and its ordinary arguments add nothing, but each call nested in `and`,
`or`, or `not` counts separately (`agenda/412_predicate_call_complexity_*`). MEA
first compares the first outer pattern's recency, including a leading absence,
then uses the same LEX comparison. These rules also order multiple partitions of
one multifield fact.

`Simplicity`, `Complexity`, and `Random` are not implemented.
`(get-strategy)` returns the current strategy symbol. `(set-strategy breadth)`
returns the previous strategy and reorders pending activations without changing
their identity or creation order. The supported names are `depth`, `breadth`,
`lex`, and `mea`; the setting survives reset, clear, and snapshots. Changing it
from a match condition is rejected. `complexity`, `simplicity`, and `random` are
rejected when the call is loaded, or with an error at run time. As in CLIPS, any
other symbol writes an `[ARGACCES5]` notice, keeps the current strategy, and
returns it, and evaluation continues. Bindings reject unknown enum/name values.

For equal salience, activation creation order breaks ties: depth selects the
newest activation and breadth the oldest. A fact enters the patterns it matches
in the order of CLIPS's pattern network. At each pattern, and behind each
partial match, the newest join, `not` or `exists` is visited first. Retraction
handles the fact's matches in the reverse order. For each match, the positive
cascade unblocks NCC matches first. Then come the partial matches that it blocks at a
`not` or supports at an `exists`, the last attached first, each of which moves to the
next fact that matches or is released. See the
[activation ordering contract](#activation-ordering-contract) for the details.

### Salience

Rules may declare one integer or expression salience. Expressions evaluate once
when the rule is defined, in its owning module, using the globals, callables and
rules defined before it in the source. The result must be an integer in
-10000 through 10000. Later global changes, activations, and reset do not
reevaluate it; OR branches share the single resolved value. Higher salience
fires first within the chosen conflict resolution strategy:

```clp
(defrule high-priority
    (declare (salience 100))
    (go) => (printout t "high" crlf))

(defrule low-priority
    (declare (salience 10))
    (go) => (printout t "low" crlf))
```

For example, `(declare (salience (+ ?*BASE* 5)))` uses the value of `BASE`
at definition time. Local bindings in a salience expression have a fresh scope
and do not bind RHS variables. Evaluation preserves prior expression effects
and output if a later operation or the final result is invalid; the invalid
rule is not installed. Failed replacements retain the previous rule.

`(declare (auto-focus TRUE))` pushes the rule's owning module whenever a new
activation is created, including during reset, assertion, retraction, or online
rule installation. `FALSE` is the default; only these two literal symbols are
accepted. Removing an activation does not undo its focus change. A reset in CLIPS can
also push a module while it removes the old facts, which Ferric does not do (see
[Clearing working memory](#clearing-working-memory)). Both explicit
`focus` and auto-focus skip a push when that module is already on top, while a
module deeper in the stack may appear again. Predicate and NCC evaluation
follow depth-first traversal order whether or not auto-focus is used, so
declaring auto-focus on one rule does not reorder unrelated rules. A rule
guarded by a pure double negation, `(exists (and ...))` or the equivalent
`(not (and (not (and ...))))`, pushes its module only once the conjunction holds,
even when the conjunction's first join is shared with an older rule. An outer
`(not (and ...))` with more conditions after its nested one, such as
`(not (and (not (and (a) (b))) (c)))`, keeps CLIPS's transient admission and
focus push before those conditions block it. So does an `exists` of several
conditions that is the first condition of another group.
A `(not (and ...))` whose first join is shared with an older rule also makes
CLIPS's transient admission, and focus push, before that join blocks it.
Snapshots preserve the focus stack without replaying notices for existing
activations.

A rule that is added over existing facts goes through the same transient
activations as in CLIPS. Its new conditions first receive the matches that older
rules share with them. Then the facts go through the rule's new patterns one by
one, in the order in which they were asserted. A `(not (and ...))` whose
conjunction is new therefore admits its matches, and pushes the focus, before the
facts that block it arrive. If older rules share the whole conjunction, it is
blocked from the start.

Assertion, reset, and blocker-retraction focus behavior has conforming
coverage.

`when-activated` and `every-cycle` salience evaluation, `set-salience-evaluation`,
and `refresh-agenda` remain unsupported. Invalid or duplicate declarations
reject the construct; they never silently become salience zero.

### Fact-query expressions

`do-for-fact`, `do-for-all-facts` and `delayed-do-for-all-facts` work in RHS
actions, expressions, deffunctions, and methods. Each member accepts one or
more restriction expressions naming unqualified deftemplates or ordered relations
that the module sees. A symbol literal resolves at load time; other expressions
evaluate once when the query starts and must return a symbol or a nonempty
multifield of symbols. Restrictions evaluate in source order
before traversal, including for an empty query or an early `any-factp` result.
Alternatives retain their order and duplicates. Each alternative visits live
facts in assertion order, with the last member varying fastest. An immediate
query sees facts its bodies assert and skips facts they retract. As in CLIPS 6.30,
it goes on from a retracted fact to the one that followed it when it was
retracted. A body that retracts or modifies the last fact of its template
therefore ends that template's part of the query, even if it asserts another
fact afterwards, while a fact it asserts before the retraction is still visited.
`delayed-do-for-all-facts` selects every tuple before it runs a body, and its
members keep their slot values after a body retracts them. Predicates and
bodies can read `?f:slot`, and bodies can `retract`, `modify` or `duplicate`
query members. As in CLIPS 6.30, `?f:slot` outside a query of `?f` is an ordinary
variable of that whole name, not a slot of the fact that `?f` holds, and so it is
inside a loop within the query whose variable is `?f:slot`: in
`(do-for-all-facts ((?f item)) TRUE (progn$ (?f:n (create$ a b)) ...))`, the loop
body reads `a` and `b`. `any-factp`, `find-fact` and `find-all-facts` work in RHS
expressions, deffunctions and methods; the find forms return a multifield of
[fact addresses](#fact-addresses).

Queries, `if`, `switch`, `progn` and the loops `while`, `loop-for-count`,
`progn$` and `foreach` also work in LHS test CEs and in
predicate/return-value constraints. As in CLIPS, a `bind` there returns its value
but no later read in the condition sees it, since the variables of a condition
are the matched ones. As in CLIPS, a test CE observes facts when
the matching token reaches the test, which is during the `assert`, `retract`,
`reset` or rule installation that completes the partial match: a fact being
asserted is already visible and one being retracted is already gone. A later
change to a queried relation does not independently reevaluate an existing
token. A test CE after a `not` or `exists` can be
[evaluated several times](#test-ces-after-a-negated-or-existential-condition).
Queries can compare members with fact addresses bound by
earlier patterns. Unbound or later-bound variable references in these queries
are load errors. Match-time expressions cannot mutate the engine, except that
`undeffacts` can remove a definition (see [Prompt commands](#prompt-commands)).
[Predicate and return-value constraints](#predicate-and-return-value-constraints)
describes when a constraint is evaluated.

Each visited query member costs one iteration of the action-loop budget
(`EngineConfig::max_action_loop_iterations`), as does each delayed body.
`halt` in a query body lets the current call and RHS finish. `reset` takes
effect immediately and the current body continues, retaining its locals and
member slot values. Its old fact addresses become stale. Immediate traversal
stops reading the current alternative's old fact list, then visits later
alternatives against the reset facts. Outer query members retain their selected
payloads while inner alternatives advance. A delayed query still visits the
tuples it captured before reset. A query returns its last body
value, `FALSE` if no body ran, or no value after `break`.

Literal names follow source declaration order, including within one rule or
function. An ordered assertion declares its relation before its initializer
expressions. Dynamic names use the [current module](#current-module), in LHS
expressions the one that is current when the match runs, and remain fixed for
that query invocation. Resolved targets remain in use until the query finishes,
even if its body retracts every matching fact.

Query members are scoped to their predicate and body. Restriction expressions
can read caller locals and bind locals; nested query and iterator bindings can
shadow member names. Unshadowed reads of the current query's own members in its
restrictions are rejected explicitly: those forms crash pinned CLIPS 6.30.
Binding a query member in its body, or binding a local in its predicate, is a
load error. Qualified target names remain unsupported. Ferric retains owned
candidate payloads across delayed query resets instead of reproducing CLIPS's
stale-pointer reuse behavior.

### Activation Ordering Contract

Depth and breadth follow CLIPS 6.30 for the reference-verified shared-positive,
mixed-subscription, empty-LHS, OR-variant, test CE, and blocker-retraction cases
in the corpus. Creation order follows network traversal, rather than rule name
or source order alone. Traversal is depth first, and a test CE is evaluated
where a partial match reaches it: a match that passes continues to its
activation before the match's other successors are visited. A partial match that
facts block at a `not` or support at an `exists` is attached to the first of them.

Rules share the joins of their leading conditions as in CLIPS, up to the first
condition in which they differ. That applies to positive, `not` and `exists`
patterns and to groups of conditions such as `(not (and ...))`. A join consists
of a pattern, its comparisons with earlier patterns and the test CEs that follow
it, so rules that differ only in a test have joins of their own. The names of
variables, which fields are bound to variables at all, and the slots that a template
pattern names only for that, make no difference. `(f ?y)` in two modules that each
define their own `f` is not the same. Of the rules that share a join, the newest is
visited first.

The tests of a join are one list, and rules have to write each of them alike and in the
same order (`patterns/479_*`):

- The fields come first, one after the other, each with the comparison for a variable
  that an earlier pattern binds and then its constraints, and the test CEs come last. A
  constraint `(b ?y&:(> ?y ?x))` is the same as `(b ?y) (test (> ?y ?x))`, on whichever
  field of the pattern it stands. `(b ?y&:(> ?y ?w) ?x)` is not the same as
  `(b ?y ?x) (test (> ?y ?w))`, where `?x` comes first.
- `:(and A B)`, `:A&:B` and test CEs for `A` and `B` are the same, and so are `:(or A B)`
  and `:A|:B`. `(> ?y ?x)` and `(< ?x ?y)` are different tests.
- `?y&~?x` is not the same as `?y&:(neq ?y ?x)`, unless one of the two is a multifield,
  the address of a fact, or a field with multifields on both sides, as in `$? ?y $?`, or
  `?y` comes after two of them.
- If several patterns start a field with `?x`, a constraint means the last of these
  fields before it and a test CE the first one, so there the two differ.
- A constraint that reads only its own pattern belongs to the pattern, not to the join,
  and differs from a test CE.
- Rules share a group only if its conditions refer to the variables before the group in
  the same order. CLIPS goes from condition to condition, through the constraints of a
  pattern one after the other and then through its test CEs, but in each of these from
  the last variable to the first. `(exists (k) (m ?y&:(> ?y ?x)&:(> ?y ?w)))` therefore
  differs from the same with `:(and (> ?y ?x) (> ?y ?w))`.
- If the first condition of a group is a group too, the inner one counts as referring to
  whatever the outer one refers to. `(not (and (a) (b)))` alone is therefore not the same
  as in `(exists (not (and (a) (b))) (c ?x))`, where `?x` comes from an earlier pattern.

A group that starts a rule is not shared if its own first condition is a test CE, as in
`(not (and (test ...) (a)))`, `(exists (test ...) (a))` or `(forall (test ...) (a))`, or
a group of this kind. CLIPS shares the conditions in it, but looks for the group itself
in the wrong place, so each rule has a group of its own and what follows.

There is one exception to all this. If a slot has a single `$?` or `$?x`, CLIPS does not see
where it stands among fields without a constraint, so `(a ? $?)` and `(a $? ?x)`
are one pattern. Rules that place it differently share a join in Ferric only if the
later one binds no variable in the pattern, unless it only says `not` or `exists` of
it, has no test CE for it, and constrains no field except by constants before the
`$?`. Otherwise that rule has a join of its own and takes its own turn, not that of
the older rule
(`patterns/479_gap_join_shared_across_places_of_a_multifield_breadth`).

`(exists (a) (b))` and the double negation `(not (not (and (a) (b))))` are one
condition, which the first result of the conjunction satisfies and the loss of
the last one ends. A group of conditions holds for all partial matches that
agree on the variables which the group reads, and if it is the first condition of
another group, on those which that one reads
(`patterns/479_group_that_starts_a_group`): its first result is offered to all
of them, newest first, and when it goes away the next result takes them over in
the opposite order, or they are released in that order. If the conditions inside
a group start with a join that older rules have too, a partial match can reach
the group before that join. The group then admits the match for a moment.

A fact reaches the patterns it matches in the order of CLIPS's pattern network.
The network tells the facts of a relation apart field by field, with template
slots in the order in which the pattern names them. Two patterns take the same
branch as long as their constraints on each field are written alike, apart from
the names of the variables that the patterns, or queries and loops inside them,
bind: `1` and `=(+ 1 0)` differ, and so do `~1` and `?x&:(neq ?x 1)`. Fields
that accept anything make no branch of their own. A pattern that compares a
field with a variable of an earlier pattern is different from one that does not,
and an ordered pattern whose only field is `$?` or `$?x` is different from every
other. A newer branch comes before an older one, and a pattern comes before
those that go on from where it ends. The fact enters all joins, `not` and
`exists` conditions of one pattern, newest first, before it moves on, so a later
rule that reuses an older pattern takes the turn of that pattern. Until then,
partial matches that reach the pattern do not see the fact.

A pattern with several `$?` or `$?x` in one slot can match a fact in several
ways. These matches go one at a time, with the longest first multifield first,
and all patterns that begin with the same multifield take turns for each of its
lengths.

Retracting a fact processes its pattern matches in the reverse order, and for each match
the positive cascade (NCC unblocks) before the partial matches that are attached to it,
newest attachment first. As in CLIPS, those of all `not` and `exists` conditions that
the match enters are in one list (`patterns/531_*`). Each of them looks for the next
match behind the retracted one, in the order of assertion, and becomes the newest one
attached to that, or it is released if there is none. If a fact matches in several ways,
a partial match is attached to the first way that passes all tests, and goes in its
turn, also if a function call or a test CE decides which one that is
(`patterns/479_split_that_a_call_decides_on`). In the cascade, each join that a partial
match has entered counts as a copy of its own, and the copy made last goes first, with
what extends it. If one rule has the group `(not (and (a ?) (b ?)))` and a newer one
`(not (and (a ?) (b ?) (c ?)))`, `(a ?) (b ?)` has entered the join of `(c ?)` first,
unless the newer rule came after the facts. A result of a group can also go before that,
once a condition in it that an earlier turn concerns does not hold any more. A partial
match that goes for such a reason, and not because it has the retracted fact itself,
still takes what a group releases and passes it on until its own turn comes, so a rule
that has fired can be activated again (`patterns/479_match_passes_on_until_its_turn`).
This history survives snapshots and is cleared on reset.

Reset matches the rules that need no fact before it asserts the deffacts, in two
passes as CLIPS does: first the rules with an empty LHS or leading test CEs,
then the rules that start with a negation (`not`, `(not (and ...))` or
`forall`). Each pass goes from the newest leading condition to the oldest. Rules
with an empty LHS, with the same leading test CEs, or with the same leading
negation (including the test CEs that follow it) share one condition, whose age
counts from the first of those rules until none is left, and are visited newest
first among themselves. A leading `exists` over negations or test CEs matches
with its first condition.

A rule that is added over existing facts continues from the matches that older
rules share with it. It receives the matches of a shared join newest first and
keeps them in the opposite order, so a fact that arrives later meets the newer
matches first and then these, oldest first. The next late rule that shares the
join takes over this order in the same way. All matches of a pattern that an older
rule has are there by then, and none of its constraints runs again. Then the facts
go through the new patterns of the rule one by one, in the order in which they were
asserted. When
such a fact is retracted, its matches with the patterns of late rules are handled
first. Snapshots preserve all of this.

CLIPS keeps the matches of some joins in hash tables. A late rule that continues
from such a join receives them in the order of the table, which depends on the
values and on the size of the table; Ferric keeps to newest first. Equal-salience
ties in network topologies the corpus does not cover are not a promise of
replay-identical order across engines or versions.

LEX and MEA first compare sorted fact recency and rule specificity, as described
under [Conflict Resolution Strategies](#conflict-resolution-strategies).
Activations equal in both fall back to creation order, oldest first.

For application semantics that require precedence independently of network
construction, use salience, `focus`, or phase facts. Within an engine, the
agenda maintains a total order and restoring a snapshot preserves pending
activation order and the blocker history used for future activations.

### RHS Actions

| Action | Notes |
|--------|-------|
| `assert` | Assert ordered or template facts; return the last address, or `FALSE` if that assertion is a duplicate |
| `retract` | Retract by address or public index, or every fact with `*`; return no value |
| `modify` | Retract the original template fact and assert its replacement; return the new address, or `FALSE` for a duplicate or an ordered fact |
| `duplicate` | Assert a template copy with slot overrides; return its address, or `FALSE` for a duplicate or an ordered fact |
| `printout` | Write to a channel named by any expression (`t` for stdout) |
| `halt` | Stop the run once the current RHS finishes (loops and queries in it run to completion) |
| `focus` | Push one or more modules onto the focus stack, skipping a module already on top; return `TRUE`, or `FALSE` with a `[PRNTUTIL1]` notice for a missing module |
| `bind` | Bind a variable or update a global |
| `list-focus-stack`, `agenda`, `rules`, `facts`, `run`, `load`, `undefrule`, `undeffacts`, `ppdefrule` | See [Prompt commands](#prompt-commands) |
| `reset` | Reset working memory and globals immediately, preserving current execution and printed output; return no value |
| `clear` | During execution, retract all facts and refuse construct removal; continue execution and return no value |
| `if`/`then`/`else` | Conditional execution; an unmatched condition without `else` returns `FALSE`. As in every condition, only the symbol `FALSE` is false: a void result is true |
| `while` | Conditional loop with `do`, which is optional if a function call follows; returns `FALSE` and shares the configured per-activation action-loop budget |
| `loop-for-count` | Inclusive count loop with a bare literal, variable, or expression bound, or `(?i end)` / `(?i start end)`, and a `do` as for `while`; returns `FALSE` and shares the configured per-activation action-loop budget |
| `progn$` / `foreach` | Multifield iteration with element and index binding, or without either as `(progn$ <expression> <action>*)`; there is no `do` keyword, so that a `do` before the actions is a SYMBOL without effect; returns the last body value, `FALSE` for an empty collection, or no value after `break`; a value that is not a multifield is an error |
| `switch`/`case`/`default` | Multi-branch dispatch; an unmatched value without `default` returns `FALSE`, and so does a `case` or `default` without actions. The `default` has to come last. Two cases with the same expression, such as `1` and `01` but not `1` and `1.0`, are rejected at load (`[PRCDRPSR3]`). To CLIPS, an asserted fact that omits a slot is the same as one that spells out its default; Ferric does not see this if the default is dynamic or empty |
| `break` | Exit the nearest enclosing loop or action fact query and continue after it |
| `do-for-fact` | Iterate first matching fact |
| `do-for-all-facts` | Iterate all matching facts |
| `delayed-do-for-all-facts` | Deferred all-facts iteration |
| `any-factp` | Boolean fact existence check |
| `find-fact` | Find first matching fact |
| `find-all-facts` | Find all matching facts |

An action can also be a constant or a variable, as in the body of a callable. It
has no effect, but an undefined variable is an error.

`assert`, `retract`, `modify`, `duplicate`, `halt`, `focus`, `reset`, and
`clear` also work as expressions and in deffunction/method bodies. Effects
happen as their expressions are evaluated. `focus` evaluates and pushes its
module operands from right to left, stopping at a missing module while keeping
modules already pushed. `modify` creates a new fact identity even
when slot values are unchanged; if its replacement is a duplicate, the
original is still retracted. Earlier assertions in a multi-fact `assert`
remain when its last assertion returns `FALSE`.

Reset preserves active parameters, local bindings, loop iterators, and output
already written. It can repopulate the agenda, so a rule that resets must
arrange to terminate. A halt requested earlier in the same RHS, directly or in
a callable, survives the reset: the RHS finishes and the run stops. A nested
reset during reset-time initialization is ignored. Clear during active
execution emits a recoverable refusal (`[CONSTRCT1]`), retains constructs and
refraction, removes facts, and restarts public fact indices at zero. During
fact initialization, while the running top-level expression or `eval`
source names a template or ordered relation (in a fact assertion or as a
literal fact-query restriction; a computed restriction names nothing until it
runs) or calls a deffunction or generic function, or while a callable runs
outside any rule, it refuses before removing facts. Later actions and eligible
activations continue. At an ordinary expression root with no constructs in
use, clear removes constructs, restores `initial-fact` as f-0, and selects
MAIN; the next user assertion is f-1. As in CLIPS, a top-level expression
follows the [current module](#current-module) while it runs, also for its
defglobal reads: after a root clear or reset, including one inside `eval` source
or a loop body, a later `build` defines into MAIN. The expression's own function
and template references, literal query restrictions and `bind` targets stay
bound to the module it was parsed in; after a root clear deletes that module,
`bind` also uses the new MAIN. Source
clear preserves queued input, printed output, and watch settings. Unlike CLIPS, a fact asserted earlier by
the same expression through `assert-string` does not keep its relation in use.

`break` is valid only inside the body of `while`, `loop-for-count`,
`progn$`, `foreach`, or an action fact query. Loop conditions, count bounds,
multifield collection expressions, and query predicates cannot contain
`break`, even when the construct is nested inside another loop. Invalid
placement is rejected at load, including a `break` outside a loop in a rule's
`test` CE or `:`/`=` pattern constraint (`[PRCDRPSR2]`). So is a `bind` of the
variable of a surrounding `loop-for-count` (`[PRCDRPSR1]`), `progn$` or `foreach`
(`[MULTIFUN2]`), or of a member in the body of its fact query
(`[FACTQPSR3]`), in conditions too. `while` and `loop-for-count` return `FALSE`
after `break` as well as after normal completion.

### Prompt commands

These commands of the CLIPS prompt also work in rules, deffunctions, methods,
expressions, `eval` source and `funcall`. Except for `load` they return no value.

| Command | Behavior |
|---------|----------|
| `list-focus-stack` | Print the focused modules, current one first |
| `agenda [module]` | Print a module's activations as CLIPS rows with fact bases (`*` for a negated condition or an empty LHS) and a tally |
| `rules [module]`, `list-defrules [module]` | Print a module's rule names in definition order and a tally |
| `facts [module] [start [end [maximum]]]` | Print the facts whose template is visible in a module, by fact index, with a tally |
| `run [limit]` | Run rules; do nothing while a run is in progress |
| `load file` | Load constructs from a file; return `TRUE` if all of them loaded |
| `undefrule rule`, `undeffacts name` | Remove a construct, or all of the current module's with `*` |
| `ppdefrule rule` | Print the rule's source text |

The module defaults to the [current one](#current-module). `*` as the module
prints every module's items, for all but `facts` under a heading per module,
including modules without any. An empty listing of one module prints nothing.
The name of a rule or deffacts is looked up in the current module and then in
the modules it imports; `MODULE::name` looks only there.

As in CLIPS, a missing construct, an argument that names no module or construct,
and a file that cannot be opened print a notice and evaluation continues, except
that an unknown module, a negative number or an argument of the wrong type in
`facts`, and a non-numeric limit of `run`, stop it. `load` prints the diagnostics
of the constructs that fail, loads the others and returns `FALSE`. Like `build`,
it does not replace a rule or callable that is executing.

In a test CE the listings show the facts and activations that exist when the
match reaches it. As in CLIPS, `undefrule` refuses there with `[PRNTUTIL4]`, as
does `undeffacts` while a reset asserts facts. `load` and a `run` that would
start firing rules are errors there, and while a source file or construct is
loading.

A `run` in an expression at the prompt, or in a callable that it calls, fires its
rules before the expression continues. An action error in one of them stops that
expression with the error. Because a host cannot interrupt an evaluation, each
rule fired this way costs the expression one iteration of its action-loop budget
(`EngineConfig::max_action_loop_iterations`); the rules have their own budget
each. A top-level `(run)` command and `Engine::run` have no such limit.

Differences from CLIPS: `ppdefrule` prints the rule as it was written instead of
CLIPS's standard layout; `undefrule` can remove the executing rule; and
`undeffacts` protects the built-in `initial-fact`: naming it is an error, and `*`
keeps it.

### RHS evaluation errors

Ferric matches CLIPS when evaluating an RHS action fails:

- actions before the failure keep their effects;
- the first failure is retained in `action_diagnostics()` with its original
  evaluator category and cause;
- later actions in that activation do not run;
- the failing activation is consumed and the current `run()` returns
  `HaltReason::ActionError`; and
- lower-priority activations remain on the agenda. A subsequent `run()` clears
  the previous diagnostic and continues that work. `reset()` instead rebuilds
  the original agenda, so the failing activation can be encountered again.

An action that exceeds the [limit on partial matches](#limit-on-partial-matches) or
[that on split attempts](#limit-on-split-attempts), if
the host has set one, is the exception: it empties the agenda, and the engine must be
reset or cleared.

An action error does not set the engine's persistent halt flag. `step()` still
returns the processed activation and exposes the diagnostic without consuming
the next activation.

An error in a condition that an action leads to, as by asserting a fact, ends the
actions in the same way (see [Errors in conditions](#errors-in-conditions)). It
adds two diagnostics: the error itself, and that the actions stopped.

Known difference: the actions stop in both engines, but CLIPS 6.30 first completes the
one with the error. With `(deffunction half (?x) (/ ?x 2))`:

| Action | CLIPS 6.30 | Ferric |
|--------|------------|--------|
| `(assert (total 1 (half x)))` | asserts `(total)` | asserts nothing |
| `(modify ?f (a (half x)))` | replaces the fact with one that has `(a FALSE)` | keeps the fact |
| `(modify ?f (tags (delete$ ?tags 1 5)))`, two tags | empties the slot | keeps the fact |
| `(bind ?*g* (half x))` | sets the global to `FALSE` | keeps its value |
| `(while (assert (turn (gensym*))) do (retract none))` | looks at the condition once more, which asserts a second fact | stops at once |

In CLIPS, an ordered fact or multislot loses all of its fields if one of them is an
error, and later multislots of the fact can lose theirs. A single-field slot or global
gets what the failed call returned: `FALSE` from a deffunction, but `1.0` from
`(/ 1 0)`. Ferric keeps such values out of the facts and globals because nothing
computed them, and the next `run` would match them like any others. The same goes for
`duplicate`, and for facts that a top-level command, `assert-string` or a `deffacts`
asserts. Facts that the same `assert` completed before the error stay in both engines.
A `bind` with several values replaces the old value with an empty multifield in both. The case
`procedural/546_gap_action_with_an_error` records the difference
([#546](https://github.com/plx/ferric-rules/issues/546)).

**Example -- modify and retract:**

```clp
(deftemplate person (slot name) (slot age (default 0)))

(defrule birthday
    ?ctrl <- (do-birthday)
    ?p <- (person (name ?n) (age ?a))
    =>
    (retract ?ctrl)
    (modify ?p (age (+ ?a 1)))
    (printout t ?n " is now " (+ ?a 1) crlf))
```

---

## 16.3 Deftemplates

Ferric supports named single slots and multislots, primitive type restrictions,
allowed-value lists, numeric ranges, cardinality bounds, and static or dynamic
defaults.

```clp
(deftemplate person
    (slot name)
    (slot age (default 0))
    (multislot hobbies))
```

### Slots

- **slot**: Single-valued field. A multifield result is invalid even when it
  contains exactly one value.
- **multislot**: Multi-valued field. Supplied and default expressions splice
  multifield results before cardinality is checked.

The supported constraint attributes are `type`, `allowed-symbols`,
`allowed-strings`, `allowed-lexemes`, `allowed-integers`, `allowed-floats`,
`allowed-numbers`, `allowed-values`, `range`, and multislot `cardinality`.
Category-specific lists restrict their named value kinds; other kinds remain
permitted unless `type` excludes them. Membership distinguishes integers from
floats and positive from negative floating zero. `allowed-values` also covers
instance-name literals; fact addresses are outside its literal whitelist.
Overlapping attributes, incompatible types, reversed bounds, and invalid
literal values are rejected. `?VARIABLE` removes the corresponding value or
bound restriction, while duplicate and overlapping attributes remain invalid. A
`type` cannot name a kind of value twice, also not through `NUMBER` or `LEXEME`; a
value may be repeated in an allowed list.

As in CLIPS, loading checks what an `assert` in any construct, a `deffacts` or a
`default-dynamic` attribute shows of a slot's value (`[CSTRNCHK1]`): its
constants, the declared result types of its built-in calls, and the number of
its fields. A call that returns a multifield, such as `create$`, may supply any
number of fields of any value, so `(tags (create$ z))` loads even if the slot
excludes `z`; in a single-field slot it is rejected (`[TMPLTDEF2]`, or `[DEFAULT1]`
for a default). With a variable, or a call of unknown result, only the known fields
count, so `(tags a b ?x)` cannot fit `(cardinality 0 1)`. A call with an `expand$`
among its arguments is one of unknown result: a single-field slot with
`(default-dynamic (create$ (expand$ ?*values*)))` loads, and a fact that needs this
default is an error (`[TMPLTFUN2]`). That also goes for `assert-string`, where CLIPS
6.30 stores the multifield in the single-field slot and may crash later.

Ferric checks every complete value again when a fact is asserted, modified or
duplicated. CLIPS 6.30 does so only after `(set-dynamic-constraint-checking
TRUE)`, so it stores the `z` above, where Ferric stops the rule. A `deffacts`
with such a value loads, and then fails each `(reset)` as an
[evaluation error](#semantics) does.

`(default <expression> ...)` evaluates once when the template is registered. As in
CLIPS 6.30, a fact that leaves out a slot whose static default is a fact address,
or a multifield with one, is refused in some places: a `deffacts` with it does not
load (`[PRNTUTIL6]`), `assert-string` (`[PRNTUTIL6]`) and `eval` (`[STRNGFUN2]`)
stop the evaluation, and `load-facts` takes it for the end of the file. This
includes the `<Dummy Fact>` that a `(type FACT-ADDRESS)` slot has by default.
Supply the slot, use `default-dynamic`, or assert the fact from a rule.
`(default-dynamic <expression> ...)` evaluates whenever an assertion omits that
slot. Supplying a slot suppresses its dynamic default; `modify` and `duplicate`
preserve unmodified source values. Function calls in a dynamic default resolve
in the template's definition module, while a direct global reference uses the
module of the rule or callable that asserts the fact, or else the
[current module](#current-module). A global read inside a called function
follows that function's module. Ordinary local variable reads are invalid in defaults;
lexical loop and fact-query bindings are supported. Direct `return` expressions
in defaults are rejected; a called function may return normally. A static void
default is invalid, including a void element of a static multislot default
(CLIPS 6.30 reports `[CSTRNCHK1]` after evaluating every element). A dynamic
scalar void result fills the slot with `nil`, and dynamic multislot defaults
omit void elements. A supplied value, in an assertion, `deffacts`, `modify` or
`duplicate`, follows the same rule: a void single-field value is stored as
`nil`, even when the slot has another default or `(default ?NONE)`. CLIPS 6.30
does not check that `nil` against the slot; Ferric does, so a slot whose
constraints exclude the symbol `nil` rejects the void value.
CLIPS 6.30 removes a template's old definition before it parses a redefinition's
body, so a default there that asserts the replaced template with slot syntax
(`[EXPRNPSR3]`) or queries it (`[PRNTUTIL1]`) is rejected at load in both
engines. An ordered-form `(assert (item))` is different: CLIPS creates a second,
implied `item` deftemplate, a state Ferric does not model, so Ferric rejects any
assertion or query of the template being redefined. For the same reason, Ferric
rejects a new template whose `default-dynamic` asserts its own name in ordered
form, which CLIPS accepts by adding the shadowing implied template. Ferric
checks each slot's default before evaluating it; static defaults of earlier
slots have already run, as in CLIPS. Ferric keeps the previous definition installed and redefinable,
where CLIPS has already removed it.

Without an explicit default, or with `(default ?DERIVE)`, Ferric derives a value
from the constraints. Allowed lists retain their order within a value kind;
primitive type priority selects symbols before strings, integers, and floats.
Numeric ranges prefer the lower finite endpoint, then the upper endpoint.
Multislot defaults repeat the derived element up to the minimum cardinality,
or are empty when the minimum is zero. `(default ?NONE)` requires the caller to
supply the slot.
Derived multislot allocation is limited to one million fields and 32 MiB;
larger requested defaults fail before allocation.

Ferric always validates constraints before publishing a fact, including values
computed at runtime and host assertions. CLIPS 6.30 disables dynamic checking
by default, so it can accept computed violations that Ferric rejects. Ferric
also keeps derived defaults valid in two CLIPS edge cases: a `NUMBER` range
with fractional endpoints selects an in-range integer or float, and an
untyped `allowed-values` list containing only instance names derives an allowed
instance name. CLIPS may instead derive an out-of-range truncated integer or
`nil`, respectively.

`allowed-classes`, `allowed-instance-names`, and the `deftemplate-slot-*`
introspection functions remain unsupported.

### Behavioral Notes

- Templates must be defined before use in patterns or assertions. A new
  explicit template is rejected while facts, seed definitions or constructs use the
  ordered relation of that name of the same module, in that module or through an import.
  Earlier ordered uses in the same load count as well. A relation that the module does
  not see does not matter, as in CLIPS. `initial-fact` of `MAIN` cannot be replaced.
- Template names are module-scoped and follow import/export visibility rules.
- Asserting a template fact with missing slots uses declared defaults.
- Template facts can be matched with partial slot patterns (unmentioned
  slots match anything).

---

## 16.4 Deffacts

`deffacts` groups define facts that are asserted automatically during
`(reset)`.

```clp
(deffacts startup
    (color red)
    (color blue)
    (person (name Alice) (age 30)))
```

### Semantics

- All `deffacts` groups are processed during `(reset)`, after
  `(initial-fact)` is asserted (as in CLIPS): modules in creation order, then
  definition order within each module. Replacing a named `deffacts` moves it
  to the end of its module's order.
- Multiple `deffacts` groups may exist; all are processed.
- `deffacts` groups are module-scoped. Use `MODULE::name` syntax to define
  deffacts in a specific module context.
- On each `(reset)`, existing user facts are retracted and deffacts are
  reasserted. The old facts go [all at once](#clearing-working-memory), unlike in
  CLIPS.
- Field expressions and globals are evaluated on every reset, after the
  defglobal initializers, in the definition's module. Loading a definition does not
  execute its expressions. A global may be defined after the deffacts, and
  replacing a called function affects the next reset. Template slot
  expressions run in slot declaration order, as for `assert`. Local variables,
  unknown calls and `return` (`[PRCDRPSR2]`) are rejected during loading.
- As in CLIPS, a definition cannot be replaced while a reset is running. When an
  expression that the reset evaluates tries to, with `build` or `load`, the
  definition stays and `[CSTRCPSR4]` is printed.
- An evaluation error during reset stops the reset at that fact. Facts already
  asserted, including those of earlier definitions, remain; later facts and
  definitions are not asserted. CLIPS 6.30 behaves the same, except that it also
  asserts what is left of the failing fact
  ([known difference](#rhs-evaluation-errors)). Rust `reset()`
  returns `EngineError::FactInitialization { definition, reason }`; Python and
  Node raise `FerricRuntimeError`; C (and Go through it) returns
  `FERRIC_ERROR_RUNTIME_ERROR`.
- An error in a condition that a fact is matched against also stops the reset,
  after that fact, but it is no failure of the reset (see
  [Errors in conditions](#errors-in-conditions)).

### Clearing working memory

Known difference: CLIPS retracts the facts one at a time, oldest first, when it
resets or clears, and goes on matching meanwhile. In `(p ?x) (not (q ?x))`, the `not`
holds for a moment if `(q 1)` goes before `(p 1)`, and the rule is active until
`(p 1)` goes too. Ferric drops all facts and matches at once, so this never happens.
There are three consequences:

- **Focus stack.** In CLIPS, such an activation pushes the module of an auto-focus
  rule, and the push outlasts it. After the reset, the next run starts with the rules
  of that module, or fires rules that would otherwise wait for a `focus`. In Ferric,
  only the new facts can push a module
  (`lifecycle/529_gap_reset_pushes_a_transient_focus`).
- **Conditions.** CLIPS evaluates the test CEs and constraints behind the `not` or
  `exists` again, with their output. An [error](#errors-in-conditions) in one of them
  ends the reset, which then leaves no facts at all. Ferric evaluates nothing, so the
  reset goes on.
- **Random stream.** Each activation takes a
  [draw](#dynamic-source-randomness-and-time), so `random` can return other numbers
  after the reset or clear.

A negation that starts a rule only takes part in a clear, not in a reset.

---

## 16.5 Defrules

This section covers the full `defrule` syntax reference. See Section 16.2 for
high-level rule semantics.

### LHS Conditional Element Coverage

All of the following are supported:

- **Ordered patterns**: `(fact-name ?x ?y)`
- **Template patterns**: `(template (slot ?v))`
- **Fact-address binding**: `?f <- (pattern)`, including positive `and`/`or` operands
- **test CE**: `(test (> ?x 10))`
- **not CE**: `(not (pattern))`
- **exists CE**: `(exists (pattern) ...)`, including negated operands such as
  `(exists (not (P)))`. A body containing `or` is one condition:
  `(exists (or (P) (Q)))` fires once however many branches hold. CLIPS agrees
  except where the branches share a variable with an earlier pattern (see
  [CLIPS 6.30 condition defects](#clips-630-condition-defects)).
- **forall CE**: `(forall (P) (Q) ...)`, with any conditional elements as
  operands and in any position (see [forall Semantics](#forall-semantics))
- **Negated conjunction**: `(not (and (P) (Q)))`, and its double negation
  `(not (not (and (P) (Q))))`
- **Negated disjunction**: `(not (or (P) (Q)))`
- **Nested groups**: `and` and `or` nest to any depth, inside each other and
  inside `not` and `exists`, e.g. `(or (and (or (P) (Q)) (R)) (S))` or
  `(not (exists (P) (or (Q) (R))))`. Like CLIPS, Ferric flattens `and` groups
  and turns every positive `or` into rule-level alternatives, so each true
  branch of a positive `or` is its own activation.
- **Constraint connectives**: `&`, `|`, `~`

### Source and compiled network limits

Source loading rejects input above 16 MiB before parsing. A source, a
`load-facts` file, or the form that `eval`, `build` or `assert-string` reads can
have at most 2,097,152 tokens, because a token takes far more memory than its
text. A parenthesis, a constraint connective, and each symbol, number, string or
variable is one token, so generated fact data can reach the limit at 4 to 6 MiB
and commented rules at about 12 MiB. A source past it is rejected before any of
its constructs load or facts are asserted. For invalid characters, unbalanced parentheses and the like, at
most 1,000 errors are reported for one source, followed by a final
`too many syntax errors` diagnostic.

Rule normalization and disjunction expansion use checked, conservative work
estimates: at most 256 CE alternatives, 16,384 expanded pattern/constraint
nodes, and 8 MiB of expanded source per rule. Both normalization passes also share a per-load
budget of 1,048,576 estimated nodes and 32 MiB of expanded source. The estimate
does not count field-level `|` constraints, which compile to one test on
their field rather than to rule alternatives. The estimate may reject an
unusually redundant `or` CE expression that could be optimized to less work;
Ferric does not perform that optimization implicitly.

Each compiled rule allows at most 64 conditions, counting groups and what is in
them. Test CEs after a positive pattern belong to it and do not count, but all others
do. Each alpha path allows at most 64 constant tests, including the children of
compound field tests. When a pattern's field disjunctions would take it past that
alpha budget, the widest ones are evaluated as calls instead. These bounds keep
recursive propagation practical without adding a resumable execution subsystem.
Boundary regressions exercise combined alpha
and beta depth, assertion, run, reset, and retraction on a 512 KiB native stack.
Over-limit constructs fail before installation; previously installed rules and
facts remain usable. Loading multiple constructs remains incremental, so a
later failure does not roll back earlier successful constructs.

These are implementation limits for the current pre-1.0 engine, not CLIPS
language limits or a guarantee that arbitrary large fact populations fit a
host's memory. The recommended snapshot envelope applies its own input and
restored-graph validation limits.

A pattern can have any number of multifields that these limits admit. The search
for the ways in which a fact splits among them keeps its place in a list rather
than on the native stack, and lets each match enter the network before it looks
for many more.

### Limit on partial matches

A small program can need more memory than there is. A fact with 32 fields matches
`(seq $? $? $? $? $? $? $? $?)` in 15,380,937 ways, and 1,000 facts for each of
three patterns that share no variable match in a billion. CLIPS 6.30 sets no limit
and runs out of memory. Ferric does the same by default.

`EngineConfig::max_partial_matches` sets one, for hosts that let others write the
rules or the facts. It counts what the match network holds at a time:

- one for each condition that a partial match has passed, and one for each
  activation on the agenda, so that an activation of a rule with two patterns takes
  three. Rules that share conditions share what these take, and a test CE takes
  nothing of its own behind another condition;
- one for each partial match that a fact blocks at a `not` or supports at an `exists`.
  As in CLIPS, the first fact that matches decides and the others take nothing, so
  1,000 `(a)` and 1,000 `(b)` facts take 2,000 at `(a ?) (not (b ?))`;
- at a `not` or `exists` over several conditions, such as `(not (and (b ?x) (c ?x)))`,
  one for each partial match that reaches it, whether or not it passes, and one for
  each combination of facts that matches all these conditions. The conditions also
  take what they would take elsewhere. Rules whose test CEs after the `not` or
  `exists` differ share those conditions, but not the rest;
- one more for a partial match that ends with a fact which matches a later condition of a
  rule as well, as with `(a ?) (b ?) (b ?)` if other rules go on from `(a ?) (b ?)` in
  another way;
- one for each way in which a fact matches a pattern with multifields, if one of these
  tests the ways one by one. Ferric keeps them like CLIPS, also while no other
  condition of the rule holds. An `and` counts as the tests in it, and so does an
  `or` in a constraint that reads no earlier pattern:
  - a constraint that calls a function with the pattern's own fields only, such as
    `?y&:(evenp ?y)` or `?y&:(= ?y 1)`;
  - a comparison that is an error for some values: `<`, `<=`, `>`, `>=`, `<>` or `!=`,
    or `eq`, `neq` or `=(...)` with a sum such as `(+ ?x 1)`. It counts in a constraint
    and, if it compares a field with a variable of an earlier pattern, in a test CE
    after the pattern, as in `(p ?x) (seq $? ?y $?) (test (> ?y ?x))`. `=` with an
    earlier variable does not count, nor do `eq` and `neq` on their own, nor a
    comparison with an earlier variable behind a test CE or constraint that calls a
    function with one;
  - a test CE or any constraint that calls a function, if the pattern stands in a `not`
    or `exists`.

An operation that needs more than the limit stops there, whether it asserts or
retracts a fact, defines a rule, resets the engine or fires a rule:

- `Engine` methods return `EngineError::PartialMatchLimit`. Loading returns
  `LoadError::PartialMatchLimit` for a rule that exceeds the limit with the present
  facts, and wraps the engine error in anything else, such as an assertion or a
  function that an initializer calls. This error comes first, even if the load
  collected others before. The load does not go on to the forms after that.
- In an RHS, the action fails with `EvalError::PartialMatchLimit`, and the run ends
  with `HaltReason::ActionError`.
- The engine discards all its partial matches, so the agenda is empty. Facts and
  constructs stay as the operation left them: an asserted fact is in working memory
  and a retracted one is not. A rule that exceeded the limit is not defined, and
  neither is one that it was to replace.
- From then on, the engine reports the same error instead of asserting, retracting,
  loading, running or saving a snapshot. Facts, constructs, globals and output can
  be read, and constructs removed. `reset` and `clear` make the engine usable again,
  unless the reset exceeds the limit too.

The limit does not count the facts themselves. It does not bound the time that
matching takes either: a pattern can try and reject any number of ways to split a
fact without a partial match. The next limit does that.

### Limit on split attempts

A pattern with several multifields can keep one assertion busy for longer than
anyone will wait. `(seq $?a $?b $?c $?d $?e $?f $?g $?h x $?a z)` does not match a
fact with 32 equal fields followed by `x y z`, but that is known only after `$?a`
to `$?h` have shared the fields in every possible way, and each further multifield
multiplies them. CLIPS 6.30 tries the same splits and sets no limit. Ferric does
the same by default, and the limit on partial matches does not help, as there are
none.

`EngineConfig::max_split_attempts` limits this work, for hosts that let others write
the rules or the facts. These count, for patterns of all kinds, negated and
existential ones included:

- one for each length that a multifield tries, whether the rest of the pattern then
  matches or not. In `(seq $?a x $?b)`, `$?a` tries every length that leaves a field
  for the `x`. `$?b` takes what is left and tries nothing, so one multifield for
  each slot does not count. After the first way in which a fact matches a `not` or
  `exists` condition, lengths are tried only if a test CE behind the condition has
  failed and can pass for the next way;
- if the pattern keeps the ways in which facts match it, as described for the limit
  on partial matches, one for each of them, each time that it is tried with a partial
  match, or as the first condition of a rule. Constraints that read earlier patterns
  call their functions then. A `not` or `exists` condition tries them up to the first
  one that decides. A rule that is added later can copy what an older rule with the
  same pattern keeps. Then each way counts once as well. If the older rule keeps
  nothing, the new one tries the lengths again.

It does not matter what makes a pattern search: a new fact, a partial match that
arrives at the pattern, a retraction that lets one through or that takes the fact which
decided about a `not` or `exists`, so that the condition looks for the next one, or a
rule that is added when the facts are there already. One pattern can search a fact more
than once:
for a first match when it compares fields with constants or with one another, and
for each partial match on its left. Rules that share a join in the match network
search once for all of them, and so do rules that have a join each there because
they differ in a test CE.

The count starts anew with each operation, and one operation is:

- a call of the host that asserts, retracts, loads, evaluates or resets, with
  everything it does. All forms of a load and all `deffacts` of a reset count
  together, and so do the functions that they call. The limit therefore bounds the
  whole call, except for the rules that a `run` command in it fires, and has to
  leave room for the size of the program;
- in a run, the firing of one rule with all its actions. This holds for `run` and
  `step` of the host and for the `run` command. A long run thus never adds up to an
  error. This limit does not bound how many rules fire, so source that calls `run`
  can make any number of attempts in one call of the host, though no firing can
  make more than the limit.

The count depends on the program, its facts and the order of the operations alone,
and never on time or on the machine. It is not part of the compatibility contract:
another version of Ferric can count more or less for the same program.

An operation that needs more attempts stops at once, and everything else is as for
the limit on partial matches. The errors are `EngineError::SplitAttemptLimit`,
`LoadError::SplitAttemptLimit` for the rule at which a load ran out of attempts, and
`EvalError::SplitAttemptLimit`. The engine discards its partial matches, and matches
and runs again after a successful `reset` or a `clear`. With both limits set, the
error names the one that was exceeded first.

The limit does not count comparisons between facts that split in one way only, nor
what the functions in conditions do. Their loops have a limit of their own,
`EngineConfig::max_action_loop_iterations`.

The snapshot validator allows compiled NCC dependency depth up to eight. An
`exists` compiles to at most a double negation, so this covers every rule within the
four-level source nesting limit: for example `(exists (exists (exists (a))))`,
`(exists (a) (exists (b) (exists (c) (d))))`, `exists` over `or` inside further
nesting, and an `exists` at the bottom of a deep `not (and ...)` chain all
serialize and restore. Restoration also checks partner ancestry and rejects
cyclic NCC callback dependencies.

### Pattern Nesting Restrictions

Ferric accepts up to four nested `not`, `exists`, and `forall` operators along
each source pattern path, and rejects a deeper one with `E0001` at its position.
`and` and `or` do not add a level. Two of three directly nested `not`s cancel, as
in CLIPS, so a chain of them counts as at most two levels. Compiled condition
limits still apply after normalization. CLIPS has no such limit
(`patterns/483_gap_five_nested_groups`).

Fact-address bindings must target fact patterns. They may occur inside positive
`and`/`or` groups, but not inside `not`, `exists`, or `forall`, or around an
entire conditional element. CLIPS 6.30 rejects the same placements
(`[RULELHS2]` inside `not`/`exists`/`forall`, `[PRNTUTIL2]` around a group), so
these are not Ferric restrictions; see the `patterns/405_assigned_*_rejected`
corpus cases. An address bound in only some branches of an `or` may be used
only where every alternative binds it: like CLIPS, Ferric rejects a RHS that
uses it (`[PRCCODE3]`). Pure-test `not`/`exists` wrappers are boolean
conditions and do not introduce fact bindings.

The name of an address has to be new in its scope. As in CLIPS, a second pattern
with the same address name is rejected at load (`[ANALYSIS1]`), and so is one
whose name an earlier pattern field binds (`[ANALYSIS2]`), even if only one branch
of an earlier `or` does either. A name that is local to an earlier `not`, `exists`
or `forall` is free again after it (`patterns/463_address_names`).

A variable first bound inside `not`, `exists`, or `forall`, including inside
an `or` or `and` beneath them, is local to that conditional element. A `test`,
at rule level or nested inside `not`, `exists`, or `forall`, may read only
variables bound before it in its own scope: by an earlier positive pattern at
its level or in an enclosing group, by its `forall` antecedent, or by every
branch of an earlier `or`. A field constraint may also read the variables that
its own pattern binds earlier, and its pattern's fact address. Like CLIPS
(`[ANALYSIS4]`), Ferric rejects at load a `test`, predicate, return-value or
connected constraint that reads a variable local to an earlier negation or
quantifier, a variable bound nowhere before it, or one bound in only some `or`
branches. It also rejects a RHS reference unless a positive pattern or the RHS
itself binds it (`[PRCCODE3]`).

### Logical support

Every `logical` CE is rejected during rule loading, including nested and
disjunctive positions. Ferric does not track the support that CLIPS uses to
retract derived facts automatically. A rejected replacement preserves the
previous installed rule. Use ordinary stated facts and explicit retraction
when the application owns that lifecycle.

### forall Semantics

`(forall P Q ...)` is read as CLIPS 6.30 reads it, as
`(not (and P (not (and Q ...))))`: for every match of the condition P, all the
requirements Q hold together. It needs at least two operands. Each one may be any
conditional element, including `and`, `or`, `not`, `exists`, `test` and another
`forall`, and a `forall` may stand wherever a condition may, also below `not`,
`exists` and `or` (`patterns/483_*`). Variables bound by P are available to the
requirements and do not escape the `forall`.

Vacuous truth: when no facts match P, the forall condition holds:

```clp
;; Fires because no (task ?x) facts exist
(defrule all-tasks-done
    (ready)
    (forall (task ?x) (done ?x))
    =>
    (printout t "all done" crlf))
```

For example, `(forall (task ?p) (test (> ?p 0)))` holds when every matching
task has positive priority, including when there are no tasks.

### Module Scoping

- Rules are scoped to the module in which they are defined.
- Only rules in the current focus-stack module are eligible to fire.
- Module-qualified syntax: `(defrule MODULE::rule-name ...)`
- Focus stack controls module execution order via `(focus MODULE)` action.

**Example:**

```clp
(defmodule A)
(defmodule B)

(defrule MAIN::start
    (go) => (focus A) (printout t "MAIN" crlf))

(defrule A::do-a
    => (focus B) (printout t "A" crlf))

(defrule B::do-b
    => (printout t "B" crlf))
```

### Pattern Restriction Diagnostics

Unsupported constructs produce diagnostics with the restriction and source
location. `ferric run` and `ferric check` retain this detail in both ordinary
stderr and the `message` field of `--json` diagnostics. Ferric does not silently
ignore invalid patterns.

---

## 16.6 Defglobals

Ferric supports `defglobal` with the `?*name*` naming convention.

Each named global is installed after its initializer succeeds. Earlier names in
one `defglobal` group remain available to later initializers, and so do the
local variables that their initializers `bind`. If an initializer fails,
including when a query in it names an unknown deftemplate, its name and later
names in that group are not installed; earlier globals and following top-level
constructs retain their incremental load behavior. An initializer that calls an
unknown or rejected callable, or asserts a fact that cannot suit its
[template](#slots), is itself rejected before any of it runs, even if it would
not have reached the fault.

Defining an existing global again replaces its value and its initializer; it
keeps its place in the definition order. If the new initializer fails, the
previous definition stays.

A rule, deffunction or defmethod that names a defglobal its module cannot see,
because it is undefined, defined later or not imported, is rejected at load
(`[GLOBLPSR1]`). Deffacts fields and dynamic slot defaults may read a defglobal
that is defined later, since they are evaluated later, but a `bind` in one needs
its defglobal to exist already. So does a `bind` in a top-level command, which is
refused before any of it runs.

```clp
(defglobal ?*count* = 0)
(defglobal ?*label* = "default")
```

In a call, `$?*name*` supplies the fields of the global
[one by one](#multifield-functions).

### Module Scoping

- Globals are scoped to the module in which they are defined: the one that is
  current once the initializer has run. An initializer that calls `reset`
  therefore defines its global in MAIN.
- Cross-module access requires `import`/`export` declarations.
  An imported global is read and bound by its plain name:

```clp
(defmodule CONFIG (export defglobal ?ALL))
(defglobal ?*base-value* = 10)

(defmodule MAIN (import CONFIG defglobal ?ALL))

(deffacts MAIN::start (run-it))

(defrule MAIN::update
    (run-it)
    =>
    (bind ?*base-value* (* ?*base-value* 3))
    (printout t "value: " ?*base-value* crlf))
```

- Ferric also resolves `?*CONFIG::base-value*`, in reads and as a `bind` target.
  This is an extension. CLIPS 6.30 takes the qualifier for a part of the name and
  rejects the construct (`[GLOBLPSR1]`), even for an exported global.

### Mutation via bind

- `(bind ?*name* <value>)` updates an existing global variable. As in CLIPS,
  `(bind ?*name* <value> <value> ...)` stores all fields of the values as one
  multifield, and `(bind ?*name*)` evaluates the initializer again, with its
  output, and stores the result. Each returns what it stored. An error among
  several values leaves an empty multifield, and one in the initializer `FALSE`.
- A global target must already exist; global `bind` does not create a new global.
- Globals are accessible from rule RHS actions and function bodies.

### Reset Behavior

As in CLIPS, `(reset)` evaluates every initializer again, with its output,
queries and engine effects: a `(gensym*)` initializer gives a new symbol, and
`(defglobal ?*f* = (assert (p)))` asserts `(p)` again and holds its new address.

- Initializers run module by module in creation order, and in definition order
  within a module, which is current meanwhile. One that reads another global sees
  its new value if that one ran before, and otherwise the value it has kept.
- They run after the facts and the focus stack are cleared and before the initial
  fact and the deffacts are asserted. Facts that they assert come first, from
  f-0, and match the rules that start with a pattern at once. Rules that start
  with a negation or a test CE, or have no conditions, match only once all
  initializers have run.
- An error stops the reset. That global becomes `FALSE`, the later ones keep
  their current values. The initial fact and the deffacts are not asserted, and
  the rules that need no fact do not match until the next reset. Rust `reset()`
  returns
  `EngineError::GlobalInitialization { global, reason }`; the bindings report it
  as they do a [failed deffacts field](#164-deffacts).

Known differences from CLIPS 6.30:

- CLIPS activates a rule that starts with a negation at that point even if facts
  from the initializers make the negation false. Ferric activates it only if the
  negation holds (see
  [CLIPS 6.30 condition defects](#clips-630-condition-defects)).
- What an initializer defines during the reset, through `build`, takes effect
  once. CLIPS evaluates such a global again if its place in the order comes
  later, and activates such a rule twice if it needs no fact. CLIPS also asserts
  a new deffacts that a deffacts field defines, which Ferric does only from the
  next reset on.

---

## 16.7 Deffunctions

Ferric supports user-defined functions via `deffunction`.

Within a deffunction or method, `(bind ?name <value>)` creates or updates a
local that lasts for the rest of the call, and can rebind a parameter; each
call has its own locals. `(bind ?name)` removes the local, so a parameter reads
its argument again. Loop iterators cannot be rebound. As in a
[rule's RHS](#variable-binding), a body that reads a name which is neither a
parameter nor bound anywhere in it is rejected at load (`[PRCCODE3]`).

```clp
(deffunction double (?x) (* ?x 2))
(deffunction greet (?name)
    (str-cat "Hello, " ?name "!"))
```

### Parameters

- **Regular parameters**: `?x`, `?y`
- **Wildcard parameter**: `$?rest` (collects remaining arguments as a
  multifield; must be the last parameter)
- Each name may appear once (`[PRCCODE7]`), also in a method

A wildcard flattens multifield arguments into its collected sequence. A fixed
parameter preserves a supplied multifield as one argument. For example,
`(?first $?rest)` called with `(create$ 1 2) 3 (create$ 4 5)` binds `?first`
to `(1 2)` and `?rest` to `(3 4 5)`. An empty multifield adds no elements to
the wildcard binding.

### Evaluation

Function bodies are expression sequences. The value of the last expression is
the return value; an empty body returns `FALSE`. `(return)` and
`(return <expression>)` immediately unwind the current deffunction or
generic-method call; an inner callable's return does not
unwind its caller. A top-level return is an evaluation error. On a rule RHS,
`return`, with or without one value, skips the remaining actions and, as in CLIPS,
removes the topmost entry of the rule's module from the
[focus stack](#focus-stack).

Loop bodies support `break`, which exits their nearest loop and continues the
current call. Unknown function calls in deffunction and method bodies are
load errors; see [Source Order](#source-order) for calls to a function that is
defined later.

The number of arguments of a deffunction call is checked when the call is
loaded, in every construct and in `eval` and `assert-string` source, and a wrong
one rejects the construct (`[ARGACCES4]`). A call with an `expand$` argument is
checked when it runs.

Bodies evaluate ordinary expressions and engine effects, including assertions,
retraction, modification, duplication, action fact queries, halt, focus, and
reset. Effects act on the calling engine immediately and return their CLIPS
values. Read-only matching contexts do not permit engine mutation.

### Module Scoping

- Functions are registered in their defining module.
- Calls from another module require `import`/`export`. As in CLIPS, a call with a
  qualified name, such as `(UTILS::square 5)`, requires only the export. Without
  it, the construct is rejected at load (`[EXPRNPSR3]`):

```clp
(defmodule UTILS (export deffunction ?ALL))
(deffunction square (?x) (* ?x ?x))

(defmodule MAIN (import UTILS deffunction ?ALL))
(defrule MAIN::compute
    (compute) => (printout t "result: " (square 5) crlf))
```

### Recursive Calls

Recursive calls are supported with a requested maximum call depth, capped at
32 effective callable frames in every build profile. Active expression evaluation
is bounded at 64 frames across nested bodies and calls; expression translation
and cloning accept trees up to 16 levels. Limit violations report an execution
or load diagnostic before continuing recursive evaluation.

Known difference: match conditions and deffacts or defglobal initializers
evaluated by an engine effect (`assert`, `retract`, `modify`, `duplicate`,
`reset`), or by the source loading of `build`, continue that call's depth
rather than starting from zero. An effect run from deep inside nested calls can therefore push such
a condition or initializer past these limits. Ferric reports that as a
diagnostic, and an affected match condition does not match; CLIPS 6.30 has no
such limit and evaluates them normally.

Embedding note: release recursion regressions run on 512 KiB native stacks;
unoptimized development regressions use 2 MiB. These are supported test
baselines, not a promise for arbitrarily small host stacks. Larger requested
call limits remain readable and persistable but cannot raise the enforced
ceiling. This pre-1.0 change replaces unsafe high-depth behavior with explicit
execution errors.

### Rejected Redefinitions

As in CLIPS, a deffunction whose new body is rejected does not keep its
previous body. If a rule (its salience expression included), callable, deffacts,
defglobal initializer, dynamic default or running expression calls it, an empty
function with the new parameters remains, which returns `FALSE`; otherwise the
function is gone and later callers are rejected. An invalid name or parameter list leaves the previous
function untouched, and a rejected `defmethod` leaves the generic and its methods
as they were.

Known differences from CLIPS 6.30:

- A caller that passes the old number of arguments gets `FALSE` in CLIPS. Ferric
  checks the argument count of a deffunction call when it runs, so with a
  different new parameter list the call is an error and stops the run.
- CLIPS also removes an existing defrule, deffacts or deftemplate before parsing
  its redefinition, so a replacement that is rejected leaves nothing of that
  name. Ferric keeps the previous definition: the old rule still fires.

### Reserved Names

As in CLIPS, a deffunction cannot take the name of a construct type such as
`defrule` or `defclass` (`[DFFNXPSR1]`), or of a system function such as `time`
or `if` (`[DFFNXPSR2]`). A deffunction named after a CLIPS function that Ferric
does not implement loads, so it can supply the missing one.

`atan2`, `ceiling`, `floor` and `println` are not CLIPS 6.30 functions but Ferric
additions. A deffunction or defgeneric with one of these names replaces the
built-in wherever it is visible.

### Conflict with defgeneric

Defining a `deffunction` and `defgeneric` with the same name in the same
module is a compile error with a diagnostic message.

A module can still see one of each from two other modules. A call then runs the
generic function, as in CLIPS. CLIPS decides this when it loads the call, but Ferric
when the call runs. A generic function that is defined after a rule therefore takes
over its calls, and also those of rules in other modules that share a test with it,
even if they see only the deffunction.

---

## 16.8 Generic Functions and Methods

Ferric supports generic function dispatch via `defgeneric` and `defmethod`.

### Syntax

```clp
(defgeneric describe)
(defmethod describe ((?x INTEGER)) (str-cat "integer: " ?x))
(defmethod describe ((?x STRING)) (str-cat "string: " ?x))
(defmethod describe ((?x NUMBER)) (str-cat "number: " ?x))
(defmethod describe ((?x SYMBOL (eq ?x special))) "special symbol")
(defmethod describe (($?items SYMBOL)) (length$ ?items))
```

### Method Specificity

Methods are ranked by type specificity. More specific types win:
`INTEGER` > `NUMBER`, `FLOAT` > `NUMBER`, etc. When multiple methods could
match, the most specific applicable method is selected. Restrictions are
compared left to right, with a wildcard counting as its method's last
restriction. A wildcard loses at once to a regular parameter in the same
position when that parameter's method has no wildcard. Otherwise, as in
CLIPS 6.30, the two type lists are compared in written order:

- Any type list outranks an unrestricted parameter, so a type restriction
  outranks an otherwise unrestricted parameter with a query.
- At the first position where one listed type is a subclass of the other in
  the CLIPS class hierarchy, the subclass wins: `INTEGER` and `FLOAT` under
  `NUMBER`, and `SYMBOL` and `STRING` under `LEXEME`. `INSTANCE-NAME` is not
  a subclass of `SYMBOL`. So
  `((?x INTEGER SYMBOL))` outranks `((?x NUMBER))`, although it covers more
  types.
- Otherwise the shorter list wins: `((?x INTEGER))` outranks
  `((?x INTEGER SYMBOL))`.
- Lists of the same length that differ anywhere, such as `(INTEGER SYMBOL)`
  and `(INTEGER STRING)`, or `(INTEGER SYMBOL)` and `(SYMBOL INTEGER)`, leave
  the two methods unranked: neither outranks the other, and their queries and
  later restrictions are not compared.

A query adds specificity only when the type lists are identical. When every
shared position ties, the method with more fixed parameters wins, then a method
without a wildcard. For example, `(($?xs INTEGER))` outranks `(?x $?xs)`, while
`(?x ?y)` outranks `(($?xs INTEGER))` and `(?x)` outranks `(?x $?xs)`.

This ranking can be cyclic: `(($?x INTEGER))` outranks `((?x NUMBER) $?y)`,
which outranks `(?x)`, which outranks `(($?x INTEGER))`. As in CLIPS 6.30,
methods are not sorted. Each method is inserted before the first existing
method it outranks, or after all of them, so the final order can depend on
definition order, both for cyclic rankings and for unranked methods. Indices
have no influence on it.

Known difference: only `INTEGER`, `FLOAT`, `NUMBER`, `SYMBOL`, `STRING`,
`LEXEME`, `INSTANCE-NAME`, `MULTIFIELD`, `EXTERNAL-ADDRESS` and `FACT-ADDRESS`
match as type restrictions. Other CLIPS class names, such as `PRIMITIVE`,
`OBJECT`, `ADDRESS`, `INSTANCE` and `INSTANCE-ADDRESS`, load as method
restrictions but never match, so a restriction that names only such classes
makes its method never applicable. In particular, an `ADDRESS`, `PRIMITIVE`
or `OBJECT` restriction does not match a fact address in Ferric, although
CLIPS 6.30 matches it.

As in CLIPS, a restriction rejects its method at load if it names anything but a
system class (`[GENRCPSR14]`), a class twice (`[GENRCPSR11]`), or a class together
with one of its superclasses, in either order (`[GENRCPSR15]`). Class names are
case-sensitive.

A parameter query follows its optional type restrictions. It is a function
call or a global variable such as `((?x INTEGER ?*enabled*))`; a global is
read again at each dispatch. A query can reference any method parameter,
including later ones: all arguments are bound before queries run. In a query,
`?current-argument` is the argument being tested, as in
`((?x INTEGER (> ?current-argument 1)))`; for a wildcard it is each single argument
in turn. Elsewhere that name is an ordinary variable. Queries
use CLIPS truthiness and are evaluated only as dispatch searches for the next
applicable method. For each candidate, dispatch walks
the arguments left to right: it checks the argument's type and then runs its
restriction's query, stopping at the first failure. A query therefore runs,
with its side effects, even when a later argument's type rules the method
out. Excess arguments share the wildcard restriction, so a wildcard query
runs once per excess argument and not at all when there are none.
Lower-priority method queries are not evaluated after a match is found. A
query error stops dispatch instead of trying a fallback. Queries may bind
globals, but cannot bind local variables or parameters. `return` anywhere in
a query is rejected at load (`[PRCDRPSR2]`). Undefined variables, defglobals
that are not visible, and templates unavailable when the method is defined are
load errors.

```clp
(defgeneric classify)
(defmethod classify ((?x NUMBER)) (str-cat "number"))
(defmethod classify ((?x INTEGER)) (str-cat "integer"))
;; (classify 5) => "integer" (INTEGER is more specific than NUMBER)
```

### Method Redefinition

As in CLIPS 6.30, a method whose restrictions are identical to those of an
existing method replaces it and keeps its index and place. Restrictions are
identical when their type lists and queries are; the names of parameters, and
of loop variables and fact-query members in queries, do not matter, nor does
qualifying the name of a deffunction or generic that a query calls. An explicit
index other than the existing method's is rejected with `[GENRCPSR2]`. The
search for an identical method stops at the first method that the new one
outranks, so with cyclic or unranked restrictions a repeated definition can add
a second method.

A method with other restrictions but an explicit index that is already in use
replaces the method that has it, and is placed like a new method. Repeating a
`defgeneric` keeps its methods. While a method of the generic is executing,
`build` refuses to change the generic (`[GENRCFUN1]`).

Known differences: Ferric treats `foreach` and `progn$` in a query as the same
function. Two methods whose queries differ only in that are identical in Ferric
and distinct in CLIPS 6.30. Conversely, Ferric compares a template fact that a
query asserts as written, and in CLIPS 6.30 its slots may be in another order or
left out when they have their default value.

### call-next-method

Within a method body, `(call-next-method)` invokes the next less-specific
applicable method in the dispatch chain. Each invocation searches again and
reevaluates candidate queries, including their side effects:

```clp
(defgeneric annotate)
(defmethod annotate ((?x NUMBER)) (str-cat "num(" ?x ")"))
(defmethod annotate ((?x INTEGER)) (str-cat "int+" (call-next-method)))
;; (annotate 7) => "int+num(7)"
```

`(next-methodp)` tests for another applicable method without advancing the
current chain; its parameter queries can have side effects.
`(override-next-method <args>...)` searches less-specific methods using replacement
arguments. `(call-specific-method <generic> <index> <args>...)` invokes the
selected method when its restrictions match. Nested calls restore the caller's
method-chain context afterward.

### Wildcard Parameters

Methods support wildcard parameters for variable-arity dispatch, with the
same flattening behavior as deffunction wildcards. Optional type restrictions
apply to each original supplied argument before flattening; an `INTEGER`
wildcard therefore rejects a multifield argument containing integers. A call
with no remaining arguments satisfies the type restriction vacuously, while
an explicitly supplied empty multifield still has type `MULTIFIELD`. The
wildcard query and method body receive the flattened binding.

### Auto-indexing

A method's index may follow the generic's name, and a comment string may follow
the index or, without one, the name. An index below 1 or above 2147483647 is
rejected with `[GENRCPSR6]`. A method without an index gets one more than the
highest index used so far, or the lowest unused one after index 2147483647.

Known differences: CLIPS 6.30 keeps only the low 32 bits of an index before that
check, so it accepts 4294967297 as 1, and stores the low 16 bits, so
`(call-specific-method g 40000 1)` cannot find method 40000. Ferric rejects the
first and keeps the second as written.

### Module Scoping

Generic functions are module-scoped and follow the same import/export
visibility rules as deffunctions, including which names
[conflict](#exportimport).

### Interaction with deffunction

A `defgeneric` and `deffunction` with the same name in the same module
is a compile error with a diagnostic message.

### Names of system functions

A defgeneric or defmethod cannot take the name of a construct type
(`[GENRCPSR3]`) or of a function that CLIPS does not let methods overload, such
as `progn`, `if` or `assert` (`[GENRCPSR16]`). CLIPS lets methods extend the other
system functions, such as `+` or `str-cat`. Ferric does not: it accepts the
`defgeneric`, which changes no call, and rejects the `defmethod`.

### Method Bodies

Method bodies use the same evaluator expression model as deffunction bodies,
including empty bodies returning `FALSE` and load validation of function calls.
Fact mutation and execution/focus control are available directly in the body.

---

## 16.9 Modules

Ferric supports the CLIPS module system with `defmodule`, import/export
visibility, and focus-stack-driven execution.

### defmodule Syntax

```clp
(defmodule SENSORS (export deftemplate reading))
(deftemplate reading (slot value))
(defmodule MAIN (import SENSORS deftemplate reading))
```

### Export/Import

- `(export <construct-type> ?ALL)` -- export all constructs of a type
- `(export <construct-type> <name>)` -- export a specific construct
- `(import <module> <construct-type> ?ALL)` -- import all exports of a type
- `(import <module> <construct-type> <name>)` -- import a specific construct

Supported construct types for import/export: `deftemplate`, `deffunction`,
`defglobal`, `defgeneric`. Ferric has no classes, but accepts `defclass` there, as
CLIPS does. `?NONE` stands for no construct. Another type, a type without a name,
`?ALL` or `?NONE`, and anything beside `?ALL` or `?NONE` reject the `defmodule`,
which then does not become current.

As in CLIPS, an import by name needs the construct to exist and to be exported when
the `defmodule` is loaded (`[MODULPSR1]`), so define the exporting module's
constructs first. CLIPS checks only the last name of a list against the exports, and
Ferric does the same: `(import A deftemplate hidden shown)` loads if A defines both
and exports `shown`. The module still does not see `hidden`.

As in CLIPS, a module can be defined only once: a second `defmodule` for it is
rejected (`[CSTRCPSR4]`) and changes neither the module nor the current one. Only
`MAIN` can be defined again, until it has an import or export list, and once more
after `clear`. It can then import from itself what it exports or imports before
that, as in `(defmodule MAIN (export ?ALL) (import MAIN ?ALL))`, which changes
nothing.

No module may see two definitions of one name and kind, whether it defines one of
them, imports them from two modules, or exports one to a module that has the
other. As in CLIPS, the later definition is rejected (`[CSTRCPSR3]`) and leaves
nothing behind:

```clp
(defmodule A (export ?ALL))
(deffunction A::f () a)
(defmodule B (import A ?ALL))
(deffunction B::f () b) ; [CSTRCPSR3] Cannot define deffunction f ...
```

- The order does not matter: `A::f` is rejected if `B::f` came first, even if
  nothing calls either.
- Each variable of a `defglobal` is checked in turn. Those before the conflict
  stay defined.
- A `defmethod` creates or extends the generic function of its own module, so it
  cannot extend an imported one.
- A `defmodule` whose imports reach two definitions of a name is rejected as a
  whole. If there are several such names, Ferric may report another one than CLIPS.
- An ordered relation is a deftemplate of the module that first uses it in a
  pattern or fact without seeing one of that name. After a fact `(p 1)` in the
  importing module B, a pattern `(p ?x)` in A is rejected. Let one module declare
  such relations, by using them before the modules that import them do. A rejected
  construct still declares the relations that CLIPS reads before the error; an
  unbound variable is an error only once all is read.
- Only defining `MAIN` again can import a name that `MAIN` itself has. Neither
  definition can then be replaced. In `MAIN`, the plain name goes on meaning its
  own one; CLIPS rejects it as ambiguous, and takes the imported one if a query
  computes the name.
- A module cannot define a deffunction named after a defgeneric that it imports
  (`[DFFNXPSR5]`), nor a defgeneric named after a deffunction (`[GENRCPSR4]`). It
  may come to see both in other ways. A call then runs the defgeneric, while
  `funcall` and `sort` choose the deffunction.

### Module-Qualified Names

Constructs can be defined and referenced with `MODULE::name` syntax:

```clp
(deffacts MAIN::startup (go))
(defrule MAIN::start (go) => (printout t "started" crlf))
```

As in CLIPS, defining any construct with a qualified name makes that module
current for the forms after it, as `defmodule` does, even if the construct is
then rejected. A `defglobal` names its module before its variables:
`(defglobal CONFIG ?*base-value* = 10)`. An unknown module (`[PRNTUTIL1]`) or a
malformed name (`[PRNTUTIL2]`) rejects the construct. The qualifier is not part
of the name: after `(deffunction LIB::twice (?x) (* 2 ?x))`, code that can see
LIB calls `(twice 3)` or `(LIB::twice 3)`.

Two uses of qualified names are extensions, which CLIPS 6.30 rejects:

- the name of a visible deftemplate in facts and patterns, such as
  `(assert (SENSORS::reading (value 1)))` (`[MODULDEF1]` in CLIPS);
- a defglobal such as `?*CONFIG::base-value*` (`[GLOBLPSR1]` in CLIPS).

A portable program imports the construct and writes `reading` and `?*base-value*`.

### Focus Stack

- `MAIN` is the default focus module after `(reset)`.
- `(focus MODULE)` pushes a module onto the focus stack. Pushing the module
  already at the top leaves the stack unchanged; a module deeper in the stack
  may be pushed again. The host `push_focus`/`pushFocus` APIs behave the same.
- Only rules in the current focus-stack module are eligible to fire.
- When a module's agenda is empty, it is popped and the next module resumes. A
  run that stops early, `step` included, has popped such modules too.
- A `return` on the RHS of a rule removes the topmost entry of the rule's own
  module, even below another one. If the actions leave the stack empty, the run
  focuses on `MAIN` again before it looks for the next rule.

### Current Module

As in CLIPS, one module is current at any time (`Engine::current_module()`).
Constructs loaded without a module, dynamic source (`build`, `eval`,
`assert-string`, source and fact files), construct lookups by a computed name
(`funcall`, `sort`, fact-query restrictions), construct lists and the
[prompt commands](#prompt-commands) use it. What a rule or callable names itself,
its defglobals included, stays bound to the module that defines it.

- `defmodule` selects its module, and so does a construct with a module-qualified
  name; `reset` and `clear` select `MAIN`. `set-current-module` selects any.
- `focus`, an auto-focus push and the host focus APIs select the focused module,
  even if it is already on top. Popping a focus selects the one below it, and a
  run that stops with modules left in the focus stack selects the top one.
- A rule, deffunction or method body starts in its own module and restores its
  caller's when it ends, whatever it focused, built, loaded or reset.
- `reset` makes each module current while it evaluates that module's defglobal
  initializers, and again while it asserts that module's `deffacts`, until something in them
  selects another one. The initial fact is the first of the `deffacts` of `MAIN`.
- The salience of a rule can leave another module current. The rule and the relations that
  it names then belong to that module. Two things differ after such a salience. CLIPS removes
  a rule of that name from the module in which the definition began and keeps one in the new
  module; Ferric does the reverse. And to find out whether a construct is in use, Ferric looks
  up the names in the salience in the new module, CLIPS in the first one.
- A static default of a deftemplate can do the same. CLIPS then defines the deftemplate, and
  the relations that later defaults name, in the new module. Ferric defines them where the
  definition began.
- A condition does not change the current module. While it is matched, that is
  the module of the rule, callable or `deffacts` that changed the fact.

### Template declaration spellings across modules

CLIPS 6.30 accepts the same unqualified template declaration name in different
modules. Ferric currently requires distinct public declaration spellings: after
`(defmodule A) (deftemplate item ...)`, declare a second identity as
`(defmodule B) (deftemplate B::item ...)`. Unqualified references inside module B
still resolve its local template. A second conflicting unqualified declaration
is rejected before installing metadata; previously it could overwrite the
public name index and make snapshots invalid. This is an explicit module support
limitation, not a claim of CLIPS equivalence. Existing qualified identities and
same-module unused-template replacement retain their behavior.

### Facts and Modules

All facts are in one working memory, but a module sees only those whose deftemplate or
ordered relation it sees. As in CLIPS, an ordered relation belongs to the module that
first names it in a pattern or fact. Another module sees it only through an import, and
otherwise gets a relation of its own with that name, which has other facts:

```clp
(defmodule A)
(deffacts A::d (p a))
(defrule A::ra (p ?x) => (printout t "A sees " ?x crlf))
(defmodule B)
(deffacts B::d (p b))
(defrule B::rb (p ?x) => (printout t "B sees " ?x crlf))
```

After `(reset) (focus A B) (run)`, this prints `A sees a` and `B sees b`. A fact of one
relation is no duplicate of the same fact of the other, and queries, `(facts A)` and
`save-facts` find only facts of deftemplates and relations that the module sees.

- A name in a rule, function or `deffacts` means what the module of that construct sees,
  whichever module is current. A `deffacts` without a module in its name and a top-level
  `assert` belong to the [current module](#current-module): after `(defmodule A)`, that is
  A, even if the facts are meant for rules of `MAIN`. Write `(deffacts MAIN::start ...)`
  for those.
- `initial-fact` belongs to `MAIN`. A pattern `(initial-fact)` matches the initial fact
  only in `MAIN` and in modules that import it. A rule without patterns fires in any
  module.
- To share a relation, name it first in a module that exports it, and import it in the
  others:

  ```clp
  (defmodule MAIN (export deftemplate ?ALL))
  (deffacts MAIN::start (task 1))
  (defmodule WORK (import MAIN deftemplate ?ALL))
  (defrule WORK::run (task ?x) => (printout t "task " ?x crlf))
  ```

  An import by name, such as `(import MAIN deftemplate task)`, needs the relation to exist
  by then. A function that is never called can declare several:
  `(deffunction MAIN::relations () (assert (task) (done)))`.

`(get-deftemplate-list *)` lists each relation with its module. One that two modules have
by mistake appears twice, as `A::p` and `B::p`.

---

## 16.10 Standard Library

Ferric implements the functions below, with CLIPS 6.30 reference cases for
supported behavior. Compatibility boundaries are called out here and in §16.11;
this is not a claim that every built-in or argument combination is identical.

Known arity and literal argument types are checked while loading constructs.
For example, `(abs 1 2)`, `(eq a)`, and `(min 1 a)` reject the containing rule
with an `ARGACCES4` or `ARGACCES5` diagnostic. What becomes of the previous
definition is described under
[Rejected Redefinitions](#rejected-redefinitions). Independent later
definitions can still load. A nested built-in call is checked by the result type
that CLIPS declares for it, so `(abs (str-cat a))`, `(length$ (+ 1 2))` and
`(+ 1 (printout t x))` are rejected as well. So are bounds of a `loop-for-count`
that cannot be an INTEGER and a `progn$` or `foreach` list that cannot be a
multifield (`[PRNTUTIL2]`). The values of variables, globals, user callables,
`if`, `progn`, `nth$` and other calls without a declared type, and dynamically
selected `funcall` targets, retain runtime checks. An explicit `expand$` defers
the surrounding call's checks until its fields have been expanded.

Unlike CLIPS, Ferric does not infer the types of variables. CLIPS rejects
`(defrule r (t (n ?x)) => (+ ?x 1))` with `[RULECSTR3]` if slot `n` holds only
strings, and Ferric reports the error when the call runs.

### Math Functions

| Function | Description | Example |
|----------|-------------|---------|
| `+` | Addition | `(+ 1 2)` => `3` |
| `-` | Subtraction | `(- 10 3)` => `7` |
| `*` | Multiplication | `(* 4 5)` => `20` |
| `/` | Division; two or more operands, always FLOAT | `(/ 10 3)` => `3.333...`; `(/ 100 2 5)` => `10.0` |
| `div` | Integer division; two or more operands, FLOAT operands truncated first | `(div 10 3)` => `3`; `(div 100 2 5)` => `10` |
| `mod` | Remainder; FLOAT `a - trunc(a / b) * b` if either operand is FLOAT, as in CLIPS (not C `fmod`) | `(mod 7.5 2)` => `1.5` |
| `abs` | Absolute value; a FLOAT is negated only when `< 0.0`, as in CLIPS, so `-0.0` and NaN keep their sign | `(abs -5)` => `5`; `(abs -0.0)` => `-0.0` |
| `min` | Minimum | `(min 3 7)` => `3` |
| `max` | Maximum | `(max 3 7)` => `7` |
| `**` | Power | `(** 2 10)` => `1024.0` |
| `sqrt` | Square root | `(sqrt 16)` => `4.0` |
| `round` | Round to nearest integer; half ties choose the lower integer, INTEGER inputs stay exact | `(round 2.5)` => `2`; `(round -2.5)` => `-3` |
| `ceiling` | Round up to integer; INTEGER inputs stay exact | `(ceiling 3.1)` => `4` |
| `floor` | Round down to integer; INTEGER inputs stay exact | `(floor 3.9)` => `3` |
| `pi` | Pi constant | `(pi)` => `3.14159...` |
| `exp` | e^x | `(exp 1)` => `2.718...` |
| `log` | Natural logarithm | `(log 2.718)` => `~1.0` |
| `log10` | Base-10 logarithm | `(log10 100)` => `2.0` |
| `sin`, `cos`, `tan` | Trigonometric | `(sin 0)` => `0.0` |
| `asin`, `acos`, `atan` | Inverse trigonometric | `(acos 1)` => `0.0` |
| `atan2` | Two-argument arctangent | `(atan2 1 1)` => `0.785...` |
| `sinh`, `cosh`, `tanh` | Hyperbolic | `(cosh 0)` => `1.0` |
| `asinh`, `acosh`, `atanh` | Inverse hyperbolic | `(asinh 0)` => `0.0` |
| `deg-rad`, `rad-deg` | Angle conversion | `(deg-rad 180)` => `3.14159...` |
| `deg-grad`, `grad-deg` | Degree/gradian conversion | `(deg-grad 90)` => `100.0` |

`min` and `max` return the selected operand with its own type, the first on a
tie: `(max 1 1.0)` is `1`. For a FLOAT, `round` computes `ceil(x - 0.5)` as
CLIPS does, so `(round -0.49999999999999994)` is `-1`.

INTEGER `+`, `-`, `*`, `div` and `abs` wrap on 64-bit overflow (two's
complement) rather than failing: `(+ 9223372036854775807 1)`,
`(div -9223372036854775808 -1)` and `(abs -9223372036854775808)` are all
`-9223372036854775808`. CLIPS leaves these cases to C's signed arithmetic,
which is undefined.

With mixed operands, `+`, `-` and `*` follow CLIPS: the INTEGER operands
before the first FLOAT are combined exactly as INTEGERs (wrapping), and that
total is converted to FLOAT once, when the first FLOAT operand is applied;
every later operand is converted to FLOAT on its own. So
`(+ 9007199254740993 1 0.5)` is `9007199254740994.0` (converting each INTEGER
separately would give `9007199254740992.0`) and `(* 0 -5 1.0)` is `0.0`, not
`-0.0`. Two-operand calls are unaffected.

`/` and `div` take two or more operands: the first starts the quotient and
each later operand divides it, so `(/ 100 2 5)` is `10.0` and `(div 100 2 5)`
is `10`. A zero divisor in any position (`0`, `0.0` or `-0.0` for `/`; any
operand that truncates to `0`, such as `0.5`, for `div`) is a division-by-zero
error. `/` converts every operand to FLOAT, as CLIPS does with its default
auto-float-dividend setting.

As in CLIPS, `+`, `-`, `*`, `/` and `div` evaluate their operands in order
and stop at the first one that is not a number or, for `/` and `div`, at the
first zero divisor: the operands after it are not evaluated, so
`(/ 1 0 (printout t x))` reports the division by zero without printing.

FLOAT-to-INTEGER conversions (`integer`, the operands of `div`, and `round`,
`ceiling` and `floor` of a FLOAT) saturate at the 64-bit limits and map NaN to
`0`: `(integer 1e30)` is `9223372036854775807`. CLIPS uses a C cast there,
whose result is undefined. `round`, `ceiling` and `floor` return an INTEGER
operand unchanged, so `(ceiling 9007199254740993)` is `9007199254740993`.

An argument that has to be an INTEGER can be a computed FLOAT, as in CLIPS. The
functions above, `evenp`, `oddp`, `random`, `sub-string`, `nth$` and the like cut
it in the same way: with `?x` = `2.9`, `(oddp ?x)` is `FALSE` and
`(sub-string ?x 4 abcdef)` is `"bcd"`. A literal FLOAT there is rejected at load.

Domain errors in `sqrt`, `asin`, `acos`, `acosh`, `atanh`, `log`, `log10`,
and `**` stop the current run with an `EMATHFUN1` diagnostic. Zero logarithm
arguments report `EMATHFUN2`; a `tan` asymptote reports `EMATHFUN3`. Following
CLIPS, overflow from functions such as `(exp 1000)` can still return `inf.0`,
and a NaN argument is not out of range, so these functions return `nan.0`
for it (except `**` with a negative base). These errors preserve output already produced and stop later RHS actions.

### Type Conversion

| Function | Description |
|----------|-------------|
| `integer` | Convert to integer (truncates floats) |
| `float` | Convert to float |

### Comparison Functions

| Function | Description |
|----------|-------------|
| `=` | First numeric operand equals every subsequent operand |
| `!=` / `<>` | First numeric operand differs from every subsequent operand |
| `>`, `<`, `>=`, `<=` | Each adjacent numeric pair satisfies the ordering |
| `eq` | First operand equals every subsequent operand (type-sensitive) |
| `neq` | First operand differs from every subsequent operand (type-sensitive) |

Numeric comparisons take two or more operands and stop at the first failed
comparison: `(< 2 1 (later-call))` returns FALSE without calling `later-call`.
`eq` and `neq` also take two or more operands and stop at the first failed
comparison. `(neq a b b)` is TRUE: the later operands need not differ from
each other. As in CLIPS, `!=`, `<>` and the orderings are TRUE when an operand is
NaN, and `=` is FALSE.

### Logical Functions

| Function | Description |
|----------|-------------|
| `and` | Logical AND |
| `or` | Logical OR |
| `not` | Logical NOT |

### Predicate / Type-Checking Functions

| Function | Returns TRUE when |
|----------|-------------------|
| `integerp` | Argument is an INTEGER |
| `floatp` | Argument is a FLOAT |
| `numberp` | Argument is INTEGER or FLOAT |
| `symbolp` | Argument is a SYMBOL |
| `stringp` | Argument is a STRING |
| `lexemep` | Argument is a SYMBOL or STRING |
| `instance-namep` | Argument is an INSTANCE-NAME |
| `multifieldp` | Argument is a MULTIFIELD |
| `evenp` | Argument is an even integer |
| `oddp` | Argument is an odd integer |

### String / Symbol Functions

| Function | Description | Example |
|----------|-------------|---------|
| `str-cat` | Concatenate to string | `(str-cat "a" "b")` => `"ab"` |
| `sym-cat` | Concatenate to symbol | `(sym-cat a b)` => `ab` |
| `str-length` | Character length of a STRING, SYMBOL or INSTANCE-NAME | `(str-length "hello")` => `5`; `(str-length [abc])` => `3` |
| `sub-string` | Extract a STRING from a STRING, SYMBOL or INSTANCE-NAME (1-indexed, inclusive, clipped bounds) | `(sub-string 0 2 abc)` => `"ab"` |
| `str-index` | First substring position (1-indexed), FALSE if not found; empty needle returns length + 1 | `(str-index "" "abc")` => `4` |
| `upcase` | Convert ASCII letters to uppercase (preserves type) | `(upcase [abc])` => `[ABC]`; `(upcase "é")` => `"é"` |
| `lowcase` | Convert ASCII letters to lowercase (preserves type) | `(lowcase "HELLO")` => `"hello"` |
| `str-compare` | Lexicographic comparison (-1, 0, or 1); an optional third argument limits it to that many leading bytes | `(str-compare "a" "b")` => `-1`; `(str-compare abcd abxy 2)` => `0` |
| `string-to-field` | First CLIPS field of a STRING, SYMBOL or INSTANCE-NAME | `(string-to-field "42 rest")` => `42` |
| `explode$` | Every CLIPS field of a STRING, as a multifield | `(explode$ "a \"b c\" 3")` => `(a "b c" 3)` |
| `symbol-to-instance-name` | SYMBOL to INSTANCE-NAME | `(symbol-to-instance-name x)` => `[x]` |
| `instance-name-to-symbol` | INSTANCE-NAME or SYMBOL to SYMBOL | `(instance-name-to-symbol [x])` => `x` |
| `funcall` | Call function by name at runtime | `(funcall + 1 2)` => `3` |

`str-cat` and `sym-cat` require at least one argument. They accept STRING,
SYMBOL, INSTANCE-NAME, INTEGER, and FLOAT values; a multifield, address, or
VOID result is an error. A failing operand prevents evaluation of later
operands. Use `implode$` when a multifield's printed fields are wanted.

Character-oriented string functions read an INSTANCE-NAME without brackets
and count Unicode scalar values. `length` and `length$` instead accept a
MULTIFIELD, SYMBOL, or STRING: they count fields for a multifield and bytes
for a lexeme. Both return `6` for `"héllo"`.

`string-to-field`, `explode$` and `read` use the CLIPS 6.30 field scanner:
quoted strings (with `\` escapes) are one STRING field, numbers keep their
INTEGER or FLOAT type, `[name]` is an INSTANCE-NAME, `;` starts a comment, and
tokens that are not values, such as `(` or `?x`, become STRINGs of their
spelling. `string-to-field` ignores the text after the first field and returns
`EOF` for empty input. Integers outside the 64-bit range saturate, and an
unterminated string keeps its text; for these CLIPS writes a `[SCANNER1]`
notice to the `wwarning` or `werror` router, and so does Ferric (`ferric run`
prints both routers on stdout, like `t`). A string that ends in a backslash
at the end of input gives CLIPS a byte that is not UTF-8, which Ferric holds as
U+FFFD (an [accepted permanent difference](#accepted-utf-8-and-format-divergences)).

Source text and `load-facts` share the field scanner's numeric grammar. Forms
such as `1.`, `.5`, and `1.e3` are floats; `1st`, `0x10`, and incomplete
exponents such as `5e` are single symbols. Source integers outside the signed
64-bit range saturate too, and each writes the same `[SCANNER1]` notice to
`wwarning`, whether it is read by a load, a top-level command, `load-facts`,
`eval`, `build` or `assert-string`. Ferric reads all the source of a load, or a
whole dynamic form, before acting on it, so those notices come before any other
output of the load, and a form that is rejected there can also have notices for
integers after its error, where CLIPS stops reading. A fact that `load-facts`
rejects has none past its error.

Comments end at CR or LF, including files that use CR-only line endings. A form
feed is whitespace within a line. A NUL or ETX (U+0003) between tokens ends the
source, so the text after it is not read. A byte order mark at the start of a file,
or of a source that the host passes to `load_str`, is skipped. Anywhere else, such as
in the text for `eval`, `build` or `assert-string`, U+FEFF is a symbol character.

In source strings, as in CLIPS, a backslash makes the next character literal:
`"a\"b"` contains a quote and `"a\\b"` one backslash, but `"a\nb"` is `anb`
and `"\q"` is `q`. There are no control-character escapes; use `crlf` and
`tab` in output calls, or a line break inside the string itself. The field
scanner reads quoted strings the same way, so `(eq "a\nb" (string-to-field
"\"a\\nb\""))` is TRUE. Two differences remain, in characters that hardly occur in
a source string. A backspace (U+0008) is kept, while CLIPS and the field scanner
delete the character before it. A NUL is kept too, with the text after it, while the
value of the string ends there in CLIPS: `(str-length "a<NUL>b")` is 3, not 1.

Source text (including `load-facts`) and the field scanner share CLIPS's rules
for symbols and variables. A symbol continues through every printable ASCII
character except `<"()&|~;` and space, and through every non-ASCII character. A
`<` starts a symbol, so `a<b` is `a` and `<b`. `=`, `:`, `<-` and `=>` are
symbols too, and have a special meaning only in these places:

- `=` before a call in a pattern field, an asserted field or a slot, and `:` before
  a call in a pattern field;
- `<-` between a variable and its pattern, and `=>` in a `defrule`;
- `=` between the name and the value in a `defglobal`.

So `=?x`, `a:b` and `M::` are symbols, `(b y <- 2)` is a fact of three fields, and
`(defrule = ...)` is a rule. As in CLIPS, a relation cannot be named `=` or `:`.

The name of a variable starts with a letter, a non-ASCII character or `*`, and
continues like a symbol: `?x?`, `?x:n`. After anything else the `?` is a wildcard
of its own, so `?1` is `?` and `1`. A name of two characters or more that starts
and ends with `*` is a global. A wildcard is not a value: `(printout t ?)` is a
load error.

### Multifield Functions

| Function | Description | Example |
|----------|-------------|---------|
| `create$` | Create a multifield | `(create$ a b c)` |
| `implode$` | Convert multifield fields to a STRING | `(implode$ (create$ a 3))` => `"a 3"` |
| `length`, `length$` | Multifield field count or SYMBOL/STRING byte length | `(length$ (create$ a b c))` => `3` |
| `nth$` | Get nth element (1-indexed), `nil` if absent | `(nth$ 2 (create$ a b c))` => `b` |
| `member$` | Find element position or contiguous subsequence range | `(member$ b (create$ a b c))` => `2` |
| `subsetp` | Subset test | `(subsetp (create$ a) (create$ a b))` => `TRUE` |
| `insert$` | Insert values before a position, or after the last field | `(insert$ (create$ a c) 2 b)` => `(a b c)` |
| `delete$` | Remove range (1-indexed, inclusive) | `(delete$ (create$ a b c) 2 2)` => `(a c)` |
| `replace$` | Replace range with values | `(replace$ (create$ a b c) 2 2 x)` => `(a x c)` |
| `first$` | First element as multifield | `(first$ (create$ a b c))` => `(a)` |
| `rest$` | All but first as multifield | `(rest$ (create$ a b c))` => `(b c)` |
| `expand$` | Expand a multifield into an ordinary call's argument list | `(+ (expand$ (create$ 1 2 3)))` => `6` |
| `delete-member$` | Remove matching fields or contiguous subsequences | `(delete-member$ (create$ a b a c) a)` => `(b c)` |
| `replace-member$` | Replace matching fields or subsequences | `(replace-member$ (create$ a b a) x a)` => `(x b x)` |
| `sort` | Stable predicate sort of scalar and multifield arguments | `(sort > (create$ 3 1 2))` => `(1 2 3)` |

`nth$` returns `nil` for a position that is zero, negative or past the end, and
`subseq$` the fields that exist between its two positions. For `delete$` and
`replace$`, a position outside the multifield or an end before the beginning is an
error (`[MULTIFUN1]`), which stops the rule: `(delete$ (create$ a b) 1 5)`. So is a
position below 1 for `insert$`, which appends if the position is past the end. The
action with such a call has [no effect](#rhs-evaluation-errors), unlike in CLIPS.
`member$` returns an INTEGER for a single-field match and a `(start end)`
pair for a longer contiguous one: `(member$ (create$ b c) (create$ a b c d))`
is `(2 3)`.

`implode$` quotes STRING fields and escapes their quotes and backslashes, so
`explode$` of its result gives back the original fields:
`(implode$ (create$ a "b c" 3))` is `"a \"b c\" 3"`.

`(sort <predicate> <value>...)` sorts the fields of its values with a function
named by a SYMBOL (a builtin, deffunction or defgeneric). As in CLIPS, the
predicate answers "should these two be exchanged?", so `(sort > (create$ 3 1
2))` returns `(1 2 3)`. It is a stable merge sort that calls the predicate in
the same order as CLIPS 6.30. The predicate is checked before any value is
evaluated: a name that reaches no visible function, any module-qualified name,
and a builtin or deffunction that cannot take two arguments print CLIPS's
`[ARGACCES5]` notice, and `sort` returns `FALSE`. An error inside the predicate
is an action error. So is a syntax form such as `if`, which CLIPS accepts as a
predicate with meaningless results.

Explicit `expand$` operands are evaluated first, in source order; remaining
operands keep their ordinary evaluation order and short-circuit behavior. One that has
no multifield to supply is an error only for a call that evaluates this argument. If
`?*one*` is `1`, `(or TRUE $?*one*)` prints CLIPS's `[ARGACCES5]` notice and is `TRUE`,
and `(printout t "total " $?*one*)` prints `total ` before it stops the rule.

`$?*name*` is `(expand$ ?*name*)`: if `?*g*` holds `(1 2)`, `(+ $?*g* 3)` is `6` and
`(create$ 0 $?*g*)` is `(0 1 2)`. The global has to hold a multifield, which may be
empty. The `$?` of a local variable expands nothing: in a call, `$?x` is `?x`.

Expansion applies to the argument lists of ordinary calls, wherever these stand, to
the values of a `bind`, and to the operands of a fact query:
`(do-for-all-facts ((?f $?*types*)) ...)` visits the facts of each template that the
global names. It is a load error (`[EXPRNPSR4]`) as an action, as a field of an
`assert`, `modify` or `duplicate`, and as an operand of `if`, `while`,
`loop-for-count`, `switch`, `progn`, `progn$`, `foreach`, `return` or `expand$`. A
template may have `(default-dynamic $?*name*)`, but an `assert` that needs this
default is refused. So is an expansion as the fact of a `modify` or `duplicate`
(`[ARGACCES5]`).

Known differences ([#546](https://github.com/plx/ferric-rules/issues/546)): CLIPS 6.30
goes wrong in two cases, and Ferric does not copy this.

- When a call has an `expand$` operand, CLIPS also evaluates each `expand$` nested in
  its other operands, once and before the call. Ferric evaluates it when its own call
  runs. If `?*g*` holds `(0)`, `(create$ $?*g* (progn (bind ?*g* 8 9) (create$ $?*g*)))`
  is `(0 0)` in CLIPS and `(0 8 9)` in Ferric. The condition and the actions of a query
  are operands too: if its templates or its condition are expanded, CLIPS reads every
  `$?*g*` in them before the first fact, so
  `(do-for-all-facts ((?f $?*types*)) TRUE (bind ?*g* $?*g* ?f:v))` adds only the value
  of the last fact. CLIPS crashes if such a nested `expand$` reads a slot of the query's
  fact, or a variable of a loop around it. The case is `stdlib/546_gap_nested_sequence`.
- A query whose condition expands to nothing, or that has a member whose templates do,
  finds no fact in Ferric. CLIPS takes the first template for the missing condition, so
  that `(any-factp ((?f a b)) $?*none*)` is `TRUE` if there is a `b`, and it drops the
  member. A condition that expands to several values is an error in Ferric, while CLIPS
  takes the others for templates. The case is
  `queries/546_gap_empty_sequence_in_a_query`.

In the place of a name or of a pattern field, as in `(bind $?*name* 1)`, `$?*name*`
is a syntax error. Where an expression stands in no call, in the initializer of a
global, a static default, a salience or a field of a `deffacts`, CLIPS 6.30 stops with
a system error. Ferric reports an error, for a `deffacts` at each `(reset)`.

Ordinary `progn` evaluates its expressions in order and returns the last value, or
FALSE for an empty body.

`funcall` evaluates all its operands before invoking the selected function,
including operands of short-circuit targets such as `and` and `eq`. Argument
effects can install a new callable definition before that invocation begins.
A module-qualified name, or a name that reaches no visible function, prints
CLIPS's `[ARGACCES5]` notice and returns FALSE without evaluating the
operands; as in CLIPS 6.30, `funcall` never resolves a qualified name, even one
that names a visible function. It likewise refuses every function that CLIPS
parses specially: `assert`, `modify`, `duplicate`, `bind`, `progn`, `if`,
`while`, `loop-for-count`, `progn$`, `foreach`, `switch`, `return`, `break`,
the fact queries (`any-factp`, `find-fact`, `do-for-fact` and so on) and the
COOL instance functions. The call prints `[ARGACCES5] Function funcall expected
argument #1 to be of type function without specialized parser` and returns
FALSE, so a computed call cannot return from a function, end a loop or bind a
variable.

CLIPS 6.30 checks the argument count of a system function when it parses a
direct call, but not in a `funcall`, and so does Ferric. Functions that can work
with another count do: `(funcall +)` is `0`, `(funcall str-cat)` is `""`,
`(funcall < 3)` is `TRUE`, and `(funcall first$ (create$ a) b)` ignores the `b`.
`undefrule`, `undeffacts` and `ppdefrule` print an `[ARGACCES4]` notice and return
no value. The others, such as `abs`, check the count themselves and stop the
evaluation. For a deffunction, a wrong count prints `[ARGACCES4]` and `[MISCFUN4]`
notices, and the call returns FALSE.

### Construct Introspection

| Functions | Result |
|-----------|--------|
| `get-deftemplate-list`, `get-defglobal-list`, `get-defrule-list` | Names owned by the current or specified module; `*` returns qualified names from all modules |
| `deftemplate-slot-names` | Slot names, including `implied` for an ordered relation |
| `deftemplate-slot-existp`, `deftemplate-slot-multip`, `deftemplate-slot-singlep` | Slot existence or cardinality kind |
| `deftemplate-slot-types`, `deftemplate-slot-allowed-values` | Declared types or allowed values |
| `deftemplate-slot-range`, `deftemplate-slot-cardinality` | Numeric or field-count bounds |
| `deftemplate-slot-defaultp` | `static`, `dynamic`, or FALSE when no default exists |
| `deftemplate-slot-default-value` | Stored static value, evaluation of the dynamic default, or `?NONE` |

Ordered relation declarations remain available to introspection after their
last fact is retracted and across reset. Parsing an assertion in `eval` or
`assert-string` source declares its relation even when the assertion does not
run, as loading source does. The built-in `initial-fact` of `MAIN` is a deftemplate
without slots, not an ordered relation. Querying a dynamic default evaluates
its expression, including side effects, and returns its value without checking
the slot's constraints or shape: a void or multifield result of a single-field
slot's default is returned as is, and a multislot default omits void elements.
Merely listing slots or asking the default kind does not evaluate it.

`deftemplate-slot-names` loads with an INTEGER or SYMBOL literal argument, as
in CLIPS 6.30. As in CLIPS, a missing deftemplate prints a `PRNTUTIL1` notice,
and a template or module argument that is not a SYMBOL when evaluated prints an
`ARGACCES5` notice; the rule continues. The query then returns `()` for
`deftemplate-slot-types`, `-allowed-values`, `-range`, `-cardinality` and the
construct lists, and FALSE for the other template queries. A slot name that is
not a SYMBOL stops the rule.

### Dynamic Source, Randomness, and Time

| Function | Behavior |
|----------|----------|
| `eval` | Evaluate the first expression in a STRING or SYMBOL and return its value |
| `build` | Load the first construct in a STRING or SYMBOL; return TRUE or FALSE |
| `assert-string`, `str-assert` | Assert the first fact in a STRING; return its address, FALSE for a suppressed duplicate, or FALSE after a notice for a fact that is refused |
| `seed` | Set the random stream from one INTEGER seed; returns VOID |
| `random` | Return an INTEGER, optionally within inclusive INTEGER bounds |
| `time` | Return wall-clock seconds since the Unix epoch as a FLOAT |

As in CLIPS, `assert-string` prints a notice on `werror` and returns FALSE if its
text calls an unknown function, names an unknown slot, gives one slot twice or a
single-valued slot not one value, or has another error that CLIPS finds when it
reads the fact. A syntax error (`[PRNTUTIL2]`), a local variable (`[PRNTUTIL6]`) and
an error while the fields are evaluated stop the rule instead. So does any error among
the actions of a `do-for-fact`, `do-for-all-facts` or `delayed-do-for-all-facts` in the
text, which CLIPS also reports as a syntax error of the query.

Dynamic source uses the active module and does not capture surrounding local
variables or method-chain state. Normal expression, source-size, and execution
limits still apply. `build` is unavailable while another construct is being
loaded, including in a construct initializer; pinned CLIPS 6.30 crashes for
these reentrant initializer cases. Use a host load call or a later RHS action.
A `defmodule` that `build` or `load` defines stays current for the rest of a root
expression and for later commands. In a rule or callable it does not outlast the
rule or call, as in CLIPS.
A failed `build` returns FALSE and reports its load diagnostics; earlier effects
of incremental loading are retained. A currently executing rule or callable
cannot be replaced, including through a helper's `build` call; the original
definition remains installed. Likewise, while a fact is being asserted,
modified, or duplicated, a `build` in its slot or field expressions cannot
redefine its template or give its ordered relation an explicit template. As in
CLIPS, code that is running keeps every template and ordered relation it names
in use: all facts of one `assert` command, an `eval` or `assert-string`
expression, and the actions of a rule that has removed itself with
`undefrule`. CLIPS instead refuses to remove an executing rule.

Each engine owns its random state, and snapshots preserve that state. Seeded
explicit draws match the pinned glibc-based CLIPS 6.30 reference where its
signed range arithmetic is defined. Ferric supports the full inclusive i64
range using widened arithmetic. CLIPS 6.30 overflows when the inclusive width
exceeds `i64::MAX`, and can crash; those ranges are not a conformance claim.
As in CLIPS, every new activation also takes one draw, whatever the strategy, so
asserting a fact between `seed` and `random` changes the result. This does not
add support for the Random conflict strategy.

The streams differ wherever the two engines create a different number of transient
activations. Known difference: a reset or clear in CLIPS can create some that Ferric
does not; see [Clearing working memory](#clearing-working-memory).

`time` is inherently nondeterministic. Reversed `random` bounds produce a
recoverable `MISCFUN3` notice and return the unbounded draw. A wrong argument
count that reaches execution likewise consumes and returns a draw, emits
`MISCFUN2`, and skips its operands. Literal calls with more than two arguments
are rejected at load, following CLIPS's source restriction.

### Fact Introspection Functions

| Function | Description | Example |
|----------|-------------|---------|
| `fact-existp` | Whether a fact address or index is live | `(fact-existp 1)` => `TRUE` |
| `fact-index` | Public assertion index (zero for the protected initial fact, -1 for a retracted address) | `(fact-index ?f)` => `1` for the first user fact |
| `fact-relation` | Get relation name as symbol, for a template without its module | `(fact-relation 1)` => `person` |
| `fact-slot-value` | Get named slot value | `(fact-slot-value 1 name)` => `"Alice"` |
| `fact-slot-names` | Get slot names as multifield | `(fact-slot-names 1)` => `(name age)` |

#### Fact addresses

A fact address (`?f <- (...)`, a query member, or an element of a `find-fact`
result) has type `FACT-ADDRESS`. It prints `<Fact-N>` using the public assertion
index, works with `retract`, `modify`, `duplicate`, and fact introspection,
and compares by identity with `eq` and `neq`. It is neither an INTEGER nor a
NUMBER: arithmetic, `str-cat`, and `sym-cat` reject it. Addresses can be stored
in fact fields, slots, multifields, and globals; engine snapshots preserve
their identities.

A later pattern can compare its fields with the address of an earlier one, as with
any variable: `?f <- (item) (holder (ref ?f))` joins each item with the holders of
its address. `~?f`, `|`, predicate and return-value constraints, fields of
multislots and `test` CEs work the same way, also inside `not`, `exists`, `forall`,
`and` and `or` (`patterns/463_*`). Only the address of the very fact matches: an
address stored before the fact was retracted, or before a `reset`, matches no
later fact. No fact holds its own address, so in `?f <- (item (ref ?f))` the
pattern never matches and `~?f` always holds. An expression in a pattern may read
the pattern's own address, where CLIPS 6.30 crashes.

An INTEGER designator always means a public fact index. It cannot be decoded
as an internal address. `(fact-relation (fact-index ?f))` therefore names
`?f`'s relation while the fact is live.

Retraction preserves an address's printed `<Fact-N>` identity. `fact-index`
then returns `-1`; `fact-existp`, `fact-relation`, `fact-slot-names`, and
`fact-slot-value` return `FALSE`. An address does not become an address to a
replacement fact. A runtime assertion using the derived default for a
`FACT-ADDRESS` slot receives `<Dummy Fact>`, a distinct address value with no
referenced fact; its introspection results are the same as a stale address.

The run-time rules below apply to computed designators and slot names. As in
CLIPS 6.30, a literal STRING or FLOAT designator to `retract`, `fact-existp`,
`fact-relation`, `fact-slot-names` or `fact-slot-value`, any literal argument
to `fact-index`, and a literal STRING slot name to `fact-slot-value` reject the
containing rule at load with `ARGACCES5`. A SYMBOL literal designator loads and
is checked when evaluated.

`modify` and `duplicate` take a variable or a global that holds an address or an
index. As in CLIPS, a literal index is accepted only in a top-level command,
not in a construct or in `eval` source (`[TMPLTFUN1]`). Any other literal target
(`[ARGACCES5]`) and a slot that is given twice (`[PRNTUTIL5]`) are rejected at
load. When a rule names the address of one of its own patterns, `?f <- (item)`,
the slots are also checked against the template at load, like those of an
`assert` (see [Slots](#slots)): an unknown slot, a constant that violates a
constraint, or a multifield for a single-field slot rejects the rule. Any other
target is checked when the action runs. Ferric also accepts a call as the
target, as in `(modify (nth$ 1 ?found) (n 2))`, which CLIPS 6.30 rejects.

A missing or negative fact index, or a designator that is neither an address
nor an INTEGER, also returns `FALSE` from `fact-existp`, `fact-relation`,
`fact-slot-names`, and `fact-slot-value`, and the rule continues. `fact-index`
returns `-1` for any argument that is not a fact address, including an INTEGER.
`fact-slot-value` resolves its designator before evaluating the slot argument,
so the slot argument is not evaluated when the designator names no live fact.
As in CLIPS, a slot argument that resets or retracts the fact still reads the
record the designator named, not a fact asserted afterwards. On a live fact, an invalid slot name or a slot argument that is not a symbol,
string, or instance name stops the rule. CLIPS 6.30 accepts only a SYMBOL slot
argument: it rejects a literal STRING at load, as Ferric does, and stops the
rule for a computed one, whereas Ferric also accepts a computed STRING or
INSTANCE-NAME slot name.

`retract` skips a missing index or a stale address and goes on to its next
target. A negative index ends that `retract` call: later targets are neither
evaluated nor retracted, and the rule continues. The symbol `*`, literal or
computed, retracts every fact in assertion order, including `initial-fact`;
later targets are ignored, the rule continues, and fact indices keep counting.
A target of any other type, or one whose evaluation fails, stops the rule after
the remaining targets have been retracted; an exhausted recursion, nesting or
loop limit stops it at once. A target that names the protected initial fact, as
in `(retract 0 ?f)`, also stops the rule after the remaining targets, including
a later `*`; CLIPS retracts the fact and continues. After some failures of a
numeric function, such as `(div 1 0)` or `(+ 1 ?symbol)`, CLIPS 6.30 instead
retracts the fact whose index equals the partial result; Ferric retracts nothing
for that target.

As in CLIPS, deffunctions, generic functions, queries, loops, `progn`, `switch` and
the longer branches of an `if` do not run in the rest of a `retract` call after a
failed or wrong-type target. They give FALSE there, in a later target as in a
[condition](#errors-in-conditions) that it leads to (`facts/530_*`,
`patterns/530_*`), so `(retract none (if (f) then 1 else ?f))` retracts `?f`. Only
`progn$` and `foreach` still run their first action, if a fact has been asserted or
retracted or a function called since the failed target. Until then, an `expand$` has
nothing to expand, so the target fails, or goes on without the error as described
there. Variables, literals, and other builtin calls are still evaluated and retracted.
CLIPS 6.30 also fails some of these, such as `eval` or `(nth$ 1 (create$ ?f))`, and
keeps their facts, or asserts an ordered fact without its fields, whereas Ferric
evaluates them as usual.

`modify` and `duplicate` given a missing index do nothing, without evaluating their
slot overrides, and the rule continues; a negative index or a target of another
type stops the rule, as in CLIPS. Given an ordered fact, both return `FALSE` and do
nothing, without evaluating the overrides.

As in CLIPS, `modify` and `duplicate` accept the address of a retracted fact and
assert a new fact from its old slot values, so two `modify` actions on one
address give two facts. Known difference: Ferric keeps the old values only for
the rule, the top-level command or construct, or the host's `reset()` that
retracted the fact, until it ends. Of a very large number of facts it keeps only
the last 32,768, or the last 16 MiB if that is less, besides those that its last
`reset` removed. Elsewhere, such as in another rule or a later defglobal that
reads the address from a global, a stale address is an error. CLIPS 6.30 still
copies the fact, but can already have freed some of its values.

As in CLIPS, each recoverable case prints a notice on `werror`. A missing
index prints `[PRNTUTIL1] Unable to find fact f-N.` from `retract`, `modify`,
`duplicate`, `fact-slot-names` and `fact-slot-value`; `fact-existp` and
`fact-relation` stay silent. A negative index to `retract`, a negative index or
wrong-type designator to a `fact-*` function, and any argument of `fact-index`
that is not a fact address print `[ARGACCES5]`. A stale or dummy address prints
nothing. Where CLIPS also prints `[ARGACCES5]` for a target that stops the
rule, Ferric reports its own action error instead.

`save-facts` renders addresses as quoted strings, such as `"<Fact-1>"` or
`"<Dummy Fact>"`, matching CLIPS. These fact files do not preserve address
identity; use an engine snapshot when identity must survive persistence.

### I/O Functions

| Function | Description |
|----------|-------------|
| `printout` | Write to a named channel |
| `format` | Printf-style formatting; write to a named channel and return the string (`nil` returns only) |
| `read` | Read the first CLIPS field of the next nonblank input line |
| `readline` | Read a line from input |
| `load-facts` | Load facts from a `.fct` file into working memory |
| `save-facts` | Save local or visible facts, optionally restricted to named templates |

`save-facts` and `load-facts` work both as RHS actions and ordinary expressions,
including at the REPL. Fact files contain literal facts with real template and
slot names, without an `assert` wrapper. Saving defaults to `local`; use
`(save-facts "facts.fct" visible template-name ...)` to select visible templates.
`local` saves the facts of deftemplates and relations that belong to the current
module, `visible` also those that it imports. With `local`, a name may have a module,
`A::p`, but selects facts only if A is current.
The templates must already exist when loading their facts. A file that cannot
be opened, a symbol `save-facts` mode other than `local` or `visible`, and a
template selector that is not a symbol or names no matching template return
`FALSE` and write a diagnostic, and evaluation continues. As in CLIPS, a lexical
(such as an unterminated string), syntax, template, or value error within a fact
of the file and a `save-facts` mode that is not a symbol stop the enclosing
evaluation (an RHS halts the run); facts loaded before the bad one stay asserted.
The first standalone token that does not open a fact, such as a word, number,
string, or stray `)`, quietly ends the file: `load-facts` returns `TRUE` and
ignores the rest. So does a character that starts no token, and an unterminated
string between two facts, which prints a `[SCANNER1]` notice. Saving escapes strings for reloading; fact
addresses remain the lossy quoted representation described above.

`printout` writes a top-level STRING without quotes, and a multifield in
parentheses with its STRING fields quoted but not escaped:
`(printout t (create$ "a" "two words") crlf)` writes `("a" "two words")`. Only
top-level `crlf`, `tab`, `vtab` and `ff` expand; inside a multifield they stay
symbols.

FLOATs print with up to 15 significant digits (CLIPS's `%.15g`), with `.0` on
integral values: `1.0`, `1e-05`, `1e+15`. Non-finite values print as `nan.0`,
`inf.0` and `-inf.0`. `str-cat` and `sym-cat` spell FLOATs the same way.

NaN generation and C printing vary across platforms: CLIPS may render
`(sin 1e309)` as `nan.0` or `-nan.0`. Ferric renders both NaN signs as `nan.0`
(or `nan` for numeric `format` conversions). The portable corpus checks exact
`format` padding and `implode$` consistency with the displayed scalar spelling.
Its direct `printout` non-finite fixture covers positive and negative infinity,
and the math NaN-propagation fixture prints each result's NaN kind rather than
its sign;
Rust host-value tests separately check scalar and multifield output for both
explicit NaN bit signs. Corpus output comparison remains byte-exact, with no
NaN normalization.

`format` writes its completed string to the named channel and returns the
same string. `(format t "n=%d%n" 42)` writes `n=42` followed by a newline;
`(format nil "n=%d" 42)` returns the string without writing it. `printout`
writes each argument before evaluating the next, including inside callable
bodies. Output from nested calls appears in evaluation order, and an error
in a later argument preserves the output already written. `printout` to `nil`
writes nothing and evaluates none of its arguments.

The channel of `printout` and `format` may be any expression that yields a
SYMBOL, STRING, INSTANCE-NAME or number; another value stops the rule. As in
CLIPS, `T` names the same channel as `t`.

Unknown channel names are an intentional difference. For a name other than `t`,
`stdout`, `stdin`, `nil`, `wclips`, `wdialog`, `wdisplay`, `werror`, `wtrace`,
`wwarning`, an open file or a router the host added, CLIPS 6.30 prints
`[ROUTER1] Logical name NAME was not recognized by any routers`, evaluates no
further argument, and continues; `format` then returns `""`. Ferric hosts do not
register channels: every name is a channel, which the host reads with
`get_output(name)` or `drain_output_events()`, and `format` returns its text. A
misspelled name is therefore not reported, and `ferric run` and the REPL print
only the [standard channels](#command-line-evaluation-and-inspection).

`format` follows CLIPS 6.30 and C `printf`: `%d %o %x %u` (FLOATs truncate),
`%f %e %g` (INTEGERs convert), `%s` (STRING, SYMBOL or INSTANCE-NAME; a number
is an error), `%c`, and `%n %r %t %v %%`, with `-` and `0` flags, width and
precision. The argument count must match the directives. Width and precision
count bytes, as in C, so `%.Ns` that cuts a multibyte character, and `%c` of a
byte of 128 or more, produce U+FFFD where C emits bytes that are not UTF-8.
CLIPS adds its `ll` length modifier and passes a malformed directive such as
`%5-3d` to `printf`, which on glibc prints it back as `%5-3lld`; Ferric reports
a format error. These are accepted permanent differences (see
[Accepted UTF-8 and format divergences](#accepted-utf-8-and-format-divergences)).
Ferric also rejects a width or precision above 4096 (CLIPS 6.30 crashes on
`%5000d`).

### Command-line evaluation and inspection

`ferric run file.clp` reads non-terminal standard input line by line, only
when a `read` or `readline` (including one in a deffacts or defglobal
initializer) asks for it, as CLIPS does. A program that never reads neither
waits for nor consumes its caller's input. A read error or invalid UTF-8 on
standard input prints one warning and then reads as end of input. Construct-only files receive an implicit reset and unlimited run. A file
containing any procedural form, including `assert`, is a script: its forms
execute in source order, with no additional reset/run or expression-result echo.
Use explicit `(reset)` and `(run)` where needed. The entire bounded file is
parsed before execution; later evaluation/loading failures retain earlier
effects and make the command exit unsuccessfully. That includes a command with
unusable arguments, such as `(run bad)`, which fails when it is reached; CLIPS
reports it and continues with the next command. `(exit)` ends the program, and
`(exit status)` with that exit status.

The CLI writes captured standard channels to process stdout in emission order:
`t`, `stdin`, `stdout`, `stderr`, `wclips`, `wdialog`, `wdisplay`, `werror`,
`wtrace`, and `wwarning`. These are Ferric's channel names; native CLIPS 6.30
does not accept all of them as output destinations. Host-facing CLI diagnostics
retain their usual text/JSON error handling.

The REPL accepts constructs, shell commands such as `(run)` and `(facts)`, and
ordinary expressions. It echoes non-void values, including assertion addresses,
and uses the runtime's CLIPS value/fact formatter. The arguments of `run`,
`load`, `exit` and the [listing commands](#prompt-commands) may be any
expression, `expand$` included. `(facts)` includes `f-0     (initial-fact)`. A
fresh Ferric engine has no `initial-fact` until it is reset or cleared or loads
a rule, where CLIPS lists f-0 from start-up. As in CLIPS, a negative `run` limit is none, and
`(run 0)`, or a run that fires exactly half of its limit, prints
`rule firing limit reached`. `(watch facts)` records each
assertion and retraction, including facts created and removed within one run.
`(watch rules)` includes each firing's fact basis. Watch settings are transient
host state and are disabled when restoring a snapshot.

`watch` and `unwatch` accept every CLIPS 6.30 watch item: `facts`, `instances`,
`slots`, `rules`, `activations`, `messages`, `message-handlers`,
`generic-functions`, `methods`, `deffunctions`, `compilations`, `statistics`,
`globals`, `focus`, and `all`. They return no value. Only `facts` and `rules`
(and `all`) produce trace output; the other items are accepted without effect,
so batch files that begin with `(unwatch compilations)` or `(watch statistics)`
run normally. Trailing construct names, as in `(watch facts item)` or
`(watch rules r)`, must name an existing deftemplate, defrule, deffunction,
defglobal, or defgeneric, as CLIPS requires; Ferric has no COOL classes, so names
after `instances`, `slots`, and `message-handlers` are not checked, and `methods`
takes generic function names but not method indices. Tracing stays global:
`(watch facts item)` traces every fact, not only `item` facts. An unknown item or
construct name, a non-symbol item, or a name after `messages`, `focus`,
`compilations`, `statistics`, or `all` is an error that stops the enclosing
evaluation, as in CLIPS.

`Engine::eval_str` evaluates exactly one expression with fresh local bindings.
Globals, engine changes, and output persist, including changes before a runtime
error. `(bind ?x 3)` returns `3`, but a later call cannot read `?x`; bind and read
within one `progn` to share a local. This differs from CLIPS's persistent prompt
locals. The Ferric REPL also accepts multiple forms on one input line.
`Engine::load_str` remains the construct-loading API.

For hosts that need cross-channel order, call `enable_output_events()` before
evaluation and consume `(channel, text)` chunks with `drain_output_events()`.
Draining clears the captured per-channel buffers. Reset and buffer clearing
preserve undelivered events. Output already buffered when observation starts is
delivered in channel-name order; snapshots retain those buffers but do not retain
the live event queue or observation setting.

### Agenda / Focus Functions

| Function | Description |
|----------|-------------|
| `get-focus` | Return the name of the module on top of the focus stack, or `FALSE` for an empty stack, as after a run that ended by itself |
| `get-focus-stack` | Return the focus stack as a multifield |
| `pop-focus` | Remove the top of the focus stack and return its module name, or `FALSE` for an empty stack |
| `clear-focus-stack` | Remove every entry of the focus stack; return no value |
| `get-current-module` | Return the name of the [current module](#current-module) |
| `set-current-module` | Make a module current and return the name of the previous one; an unknown name prints `[PRNTUTIL1]` and changes nothing |
| `get-strategy` | Return the current conflict-resolution strategy symbol |
| `set-strategy` | Select `depth`, `breadth`, `lex`, or `mea`, reorder pending activations, and return the previous strategy (see [Conflict Resolution Strategies](#conflict-resolution-strategies)) |
| `watch` | Trace `facts`, `rules`, or `all`; other CLIPS 6.30 items are accepted no-ops; return no value |
| `unwatch` | Stop tracing `facts`, `rules`, or `all`; other CLIPS 6.30 items are accepted no-ops; return no value |

---

## 16.11 Unsupported Features

The following features are explicitly out of scope.

| Feature | Status | Notes |
|---------|--------|-------|
| COOL object system | Not planned | Classes, instances, message-passing; INSTANCE-NAME values exist without objects |
| Certainty factors | Not planned | Probabilistic/fuzzy reasoning |
| Distributed evaluation | Not planned | Networked rule engines |
| `Simplicity` strategy | Deferred | Until fully specified |
| `Complexity` strategy | Deferred | Until fully specified |
| `Random` strategy | Deferred | Until fully specified |
| General cross-engine tie equivalence | Partial | Depth/breadth traversal and blocker history match the covered cases, with rules that share positive, `not` and `exists` conditions and groups. Two boundaries remain, also for LEX/MEA ties whose recency and specificity are equal: the order in which a rule that is added over existing facts receives matches that CLIPS keeps in a hash table, and rules that place the `$?` of one pattern differently (see [Activation Ordering Contract](#activation-ordering-contract)) |
| Truth maintenance (`logical` CE) | Explicitly rejected | Logical support is outside the current supported subset; no performance claim is implied |
| More than four nested `not`/`exists`/`forall` operators | Not supported | Reduce combined source nesting depth |
| File routers (`open` and file-backed logical-name I/O) | Not supported | `close` finds no open file and returns FALSE; use host I/O, captured output, `load-facts`, or `save-facts` |
| Environment commands `load*`, `batch*`, `ppfact`, and `exit` outside the command line | Not supported | Drive loading, batching, and process lifetime from the host |
| Remaining `ppdef*`, `list-def*`, and `undef*` commands | Not supported | See [Prompt commands](#prompt-commands) for the implemented ones; construct-list getters are listed in §16.10 |
| Legacy aliases `mv-append`, `str-implode`, `wordp`, `subset` | Not supported | Use `create$`, `implode$`, `symbolp`, and `subsetp` |
| `set-salience-evaluation` | Not supported | Only definition-time salience evaluation is supported; when-activated/every-cycle modes are unavailable |
| Load-time checks of the inferred types of variables | Not supported | CLIPS rejects a rule that passes a variable to a function that its slot types or other uses rule out, or that connects a literal with a function that cannot return it, such as `a&=(+ 1 2)` (`RULECSTR1`-`RULECSTR3`); Ferric checks the value when evaluated, so the run stops there, or the pattern does not match |
| Reentrant `build` during construct initialization | Explicitly rejected | Invoke it after loading; the pinned reference crashes on these initializer cases |
| Methods for system functions, such as `(defmethod + ...)` | Explicitly rejected | Give the generic function a name of its own; see [Names of system functions](#names-of-system-functions) |
| Other absent non-COOL built-ins | Not supported | A name omitted from the supported surface is not implicitly provided; unknown calls report `EXPRNPSR3` |

---

## 16.12 String and Symbol Comparison Semantics

### Byte-Equality Comparison

Ferric uses **byte-equality comparison** for strings and symbols. Two values
are equal if and only if their byte sequences are identical.

- No Unicode normalization is performed. NFC and NFD representations of the
  same character are treated as distinct values.
- No collation or locale-aware ordering.
- No case-insensitive comparison built in.

### sub-string Indexing

`sub-string` counts characters (Unicode scalar values) from one, includes
both ends, clips out-of-range bounds, and always returns a STRING:
`(sub-string 0 2 abc)` is `"ab"` and `(sub-string 3 2 abc)` is `""`.

### Compatibility with CLIPS

Like CLIPS 6.30, `str-length`, `sub-string` and `str-index` count characters
of UTF-8 text, and comparisons use the bytes. Ferric strings and symbols are
always valid UTF-8, while CLIPS can build byte strings that are not. Where
CLIPS would produce such bytes (`%c` of a byte of 128 or more, `%.Ns` that cuts
a multibyte character, or a scanned string that ends in an escaped end of
input), Ferric holds U+FFFD instead; these are accepted permanent differences,
each still characterized as a corpus gap case (see
[Accepted UTF-8 and format divergences](#accepted-utf-8-and-format-divergences)).

### Guidance for Unicode Users

If your application requires normalization-aware comparison, normalize strings
to a canonical form (e.g., NFC) before asserting them as facts. This ensures
consistent matching regardless of input source.

---

## 16.13 External Interface Contracts (FFI + Embedding)

Ferric provides a C-compatible FFI layer (`ferric-rules-ffi`) for embedding into
C, C++, Swift, Kotlin (NDK), and other languages with C FFI support.

### Engine Lifecycle

```c
#include "ferric.h"
#include <stdlib.h>

// Create engine with defaults
FerricEngine* engine = ferric_engine_new();

// Or with configuration
FerricConfig cfg = {
    .string_encoding = FERRIC_STRING_ENCODING_UTF8,
    .strategy = FERRIC_CONFLICT_STRATEGY_DEPTH,
    .max_call_depth = 256,
    .max_partial_matches = 0,  // no limit
    .max_split_attempts = 0    // no limit
};
FerricEngine* engine = ferric_engine_new_with_config(&cfg);

// Load, reset, run
ferric_engine_load_string(engine, "(defrule r (go) => (printout t \"hello\" crlf))");
ferric_engine_reset(engine);

uint64_t fired;
ferric_engine_run(engine, -1, &fired);

// Read output into caller-owned storage
size_t output_len = 0;
if (ferric_engine_get_output_copy(engine, "t", NULL, 0, &output_len) ==
    FERRIC_ERROR_OK) {
    char* output = malloc(output_len);
    if (output != NULL &&
        ferric_engine_get_output_copy(engine, "t", output, output_len,
                                      &output_len) == FERRIC_ERROR_OK) {
        // use output
    }
    free(output);
}

// Clean up
ferric_engine_free(engine);
```

### Logical Run Continuation

`ferric_engine_run_ex` always begins a *fresh logical run*: it clears any
pending halt request and the accumulated action diagnostics, but leaves working
memory, the agenda, globals, and captured output untouched. Hosts that split
one long run into bounded chunks — to poll for cancellation between them —
must not use repeated `ferric_engine_run_ex` calls for that, because each call
discards the halt flag and diagnostics that the previous chunk produced. A rule
set that halts on its 100th activation then fires 101 rules through a
100-activation chunk loop.

`ferric_engine_continue_run_ex` resumes the current logical run instead:

```c
uint64_t chunk_fired = 0, total_fired = 0;
FerricHaltReason reason;

if (ferric_engine_run_ex(engine, CHUNK, &chunk_fired, &reason) != FERRIC_ERROR_OK)
    return -1;
total_fired += chunk_fired;

while (reason == FERRIC_HALT_REASON_LIMIT_REACHED) {
    if (host_canceled())   // cancellation is the host's outcome, not the engine's
        break;
    if (ferric_engine_continue_run_ex(engine, CHUNK, &chunk_fired, &reason) !=
        FERRIC_ERROR_OK)
        return -1;
    total_fired += chunk_fired;
}
```

Contract:

- Continuation is legal only after `ferric_engine_run_ex` or a previous
  continuation returned `FERRIC_HALT_REASON_LIMIT_REACHED`. Any other call
  returns `FERRIC_ERROR_INVALID_ARGUMENT`, records a per-engine message, and
  leaves `*out_fired` and `*out_reason` unmodified.
- `FERRIC_HALT_REASON_AGENDA_EMPTY`, `FERRIC_HALT_REASON_HALT_REQUESTED`, and
  `FERRIC_HALT_REASON_ACTION_ERROR` are terminal and end continuation
  eligibility.
- `*out_fired` is that chunk's count, not a running total. Hosts accumulate it.
- Read-only queries and `ferric_engine_clear_error` may be interleaved between
  chunks. Any other call that reaches engine state ends the logical run,
  whether or not it then succeeds — a rejected `ferric_engine_retract` counts.
- A call rejected *before* it reaches engine state changes no runtime or
  continuation state, though it still publishes its documented error on the
  channels described under Error Handling. A null handle or an overlapping or
  reentrant call leaves the logical run intact for a later serialized
  continuation.
- Absent host cancellation, a chunked run and an equivalent one-shot run report
  the same total fired count, halt reason, agenda state, and action
  diagnostics.
- Host cancellation is not `FERRIC_HALT_REASON_HALT_REQUESTED`. The ABI has no
  canceled state: a canceling host stops submitting chunks, reports its own
  outcome, and starts any later logical run with `ferric_engine_run_ex`. The
  agenda is left intact.
- Cancellation does **not** guarantee an un-halted engine. The halt flag
  reflects whatever the chunks that did run executed. If a chunk landed exactly
  on an activation that called `(halt)`, that chunk still reports
  `FERRIC_HALT_REASON_LIMIT_REACHED` — the pending halt only surfaces as
  `HALT_REQUESTED` on the next chunk that can run — so a host canceling at that
  boundary leaves a halted engine. Query `ferric_engine_is_halted` if the
  distinction matters; `ferric_engine_run_ex` clears the flag either way when it
  starts the next logical run.
- Continuation eligibility is per-handle and is not serialized. A handle
  produced by `ferric_engine_deserialize_*` always begins a fresh logical run.

### Thread transfer and serialization

Rust `Engine` is structurally `Send + Sync`: ownership can transfer, shared
reads may run concurrently, and mutation requires exclusive access. A raw C
handle may move between OS threads for use and destruction, but the C host
must serialize all
runtime calls, including reads, and protect the allocation's lifetime:

- An atomic admission guard rejects overlapping runtime calls and same-engine
  reentry from a host callback with `FERRIC_ERROR_INTERNAL_ERROR`.
- `ferric_engine_last_error_copy` is separately synchronized and copies one
  coherent snapshot per call, including during callbacks or other calls.
- `ferric_engine_last_error` may be called from any thread. The host must
  protect use of its borrowed pointer against another borrowed error read or
  destruction. Prefer the copy API when those windows could overlap.
- Borrowed output strings must also be copied or consumed before another call
  can invalidate them; transfer does not extend their documented lifetime.
- Successful destruction must not overlap any access, including diagnostics
  and use of borrowed pointers. Admission is not a handle registry and cannot
  make a stale pointer safe. `ferric_engine_free_unchecked` remains an ABI
  compatibility alias with the same lifetime obligations as ordinary free.
- `FERRIC_ERROR_THREAD_VIOLATION` keeps its numeric ABI value but is never
  returned.

Global error functions use thread-local storage. Retrieve or copy a global
error on the same OS thread as the failing call, before another call can
replace it. A transferred handle carries its per-engine error snapshot, not
the previous thread's global error. Bindings should copy output and errors
before releasing the host-side protection that makes them valid.

### Error Handling

Two error channels exist:

1. **Per-engine errors**: `ferric_engine_last_error()` /
   `ferric_engine_last_error_copy()` / `ferric_engine_clear_error()`
2. **Global (thread-local) errors**: `ferric_last_error_global()` /
   `ferric_last_error_global_copy()` / `ferric_clear_error_global()`

Failures involving a validated raw-engine handle publish the same current
message to both that engine's snapshot and the calling thread's global
fallback. Failures before handle validation (for example, creation or
null-handle errors) update only the global channel. Engine snapshots are
independent: an operation on one engine does not overwrite another engine's
message. The error readers never replace the message they read: a null
`out_len` passed to `ferric_engine_last_error_copy` (with a valid handle) or
`ferric_last_error_global_copy` is reported only by the return code.

Bindings should prefer the per-engine channel for engine operations and use the
global channel as a fallback or for pre-engine failures.

### Embedded-NUL String Policy

Ferric's Rust strings can contain `\0`, but the legacy C ABI represents input
strings and `FerricValue` Symbol/String payloads as NUL-terminated C strings.
The C ABI therefore uses an explicit-rejection policy at that legacy boundary:

- A legacy `const char *` input ends at its first NUL by definition; bytes
  after it are not part of the C string. Bindings starting from a
  pointer-plus-length string must reject embedded NUL before calling any such
  entry point.
- `ferric_value_symbol_bytes` and `ferric_value_string_bytes` accept an
  explicit UTF-8 byte span and return `FERRIC_ERROR_INVALID_ARGUMENT` if it
  contains embedded NUL. Their output remains Void on failure.
- Fact-field, global, and named-slot queries return
  `FERRIC_ERROR_INVALID_ARGUMENT` (with a diagnostic) instead of converting a
  stored NUL-bearing Symbol/String to empty or truncated `FerricValue` data.
  This rule applies recursively to multifields.
- `ferric_engine_get_output` returns NULL and records
  `FERRIC_ERROR_INVALID_ARGUMENT` when captured output contains embedded NUL.
  Use `ferric_engine_get_output_copy` for exact access.
- Length-reporting copy APIs preserve every source byte, including embedded
  NUL. Their reported length includes one additional trailing terminator, so
  callers must use `out_len` rather than `strlen`.
- Snapshot serialization/deserialization APIs are byte-oriented and preserve
  their serialized bytes exactly. If a restored engine contains NUL-bearing
  values, the same legacy-egress rejection rules apply.

The Go binding rejects embedded NUL before every legacy `C.CString`
conversion. Rejections return `ErrInvalidArgument` through error-bearing APIs;
their diagnostic identifies the offending argument and the byte offset of the
first NUL. `Engine.GetOutputE`, `Engine.ClearOutputE`, and
`Engine.PushInputE` expose these errors for I/O arguments. The older
convenience methods delegate to those error-aware methods and intentionally
discard the error for compatibility; an invalid channel never aliases its
prefix, and invalid input is not queued.

Snapshot payloads remain byte-oriented and may contain NUL. Snapshot file
paths are handled by Go's filesystem APIs rather than `C.CString`; invalid
paths therefore retain the platform's `os.PathError` behavior.

### Copy-to-Buffer Contract

The `*_copy` functions follow a uniform contract:

| Condition | Return Code | `*out_len` |
|-----------|-------------|------------|
| No source value (for example, no error or no channel output) | `FERRIC_ERROR_NOT_FOUND` | 0 |
| `out_len` is NULL | `FERRIC_ERROR_INVALID_ARGUMENT` | (not written) |
| `buf` is NULL, `buf_len` is 0 (size query) | `FERRIC_ERROR_OK` | Required size (incl. NUL) |
| `buf` non-null, `buf_len` >= needed | `FERRIC_ERROR_OK` | Bytes written (incl. NUL) |
| `buf` non-null, `buf_len` < needed | `FERRIC_ERROR_BUFFER_TOO_SMALL` | Full needed size (incl. NUL) |

On truncation, the buffer receives `buf_len - 1` bytes followed by a NUL
terminator and the function returns `FERRIC_ERROR_BUFFER_TOO_SMALL`; truncation
is never reported as success. `ferric_engine_get_output_copy` follows this
contract and is the preferred output accessor for caller-owned storage. The
reported length is authoritative even when the copied payload contains an
embedded NUL.

### Fact Lifecycle

```c
// Assert and get fact ID
uint64_t fact_id;
ferric_engine_assert_string(engine, "(color red)", &fact_id);

// Retract by ID
ferric_engine_retract(engine, fact_id);

// Query facts
size_t count;
ferric_engine_fact_count(engine, &count);

size_t field_count;
ferric_engine_get_fact_field_count(engine, fact_id, &field_count);

FerricValue val;
ferric_engine_get_fact_field(engine, fact_id, 0, &val);
// ... use val ...
ferric_value_free(&val);
```

### Action Diagnostics

Rule-action evaluation failures are collected as action diagnostics, distinct
from API/ABI failures. They do not invalidate the engine, but they stop the
current activation and `run()` as described above. An error in a condition is
also collected here, whatever call led to it, and that call still succeeds:

```c
size_t diag_count;
ferric_engine_action_diagnostic_count(engine, &diag_count);

for (size_t i = 0; i < diag_count; i++) {
    size_t needed;
    // Size query
    ferric_engine_action_diagnostic_copy(engine, i, NULL, 0, &needed);
    char* buf = malloc(needed);
    ferric_engine_action_diagnostic_copy(engine, i, buf, needed, &needed);
    printf("warning: %s\n", buf);
    free(buf);
}
ferric_engine_clear_action_diagnostics(engine);
```

### Value and Memory Management

| Function | Purpose |
|----------|---------|
| `ferric_string_free` | Free a Ferric-allocated C string |
| `ferric_value_multifield_copy` | Deep-copy a borrowed `FerricValue` array and its nested tree into one Ferric-owned multifield; external-address payload pointers remain caller-owned |
| `ferric_value_free` | Free a `FerricValue` and its owned resources (recursive); returns `FERRIC_ERROR_INVALID_ARGUMENT` if any `value_type` tag is unknown (that value's payload is left untouched; known siblings and owned arrays are still freed) |
| `ferric_value_array_free` | Free an array of `FerricValue`s; same unknown-tag contract as `ferric_value_free` |

Structured values passed to assertion APIs and
`ferric_value_multifield_copy` are borrowed for the call: Ferric never retains
or frees their strings or arrays. The copy constructor returns an independent
Ferric-owned tree that must be released with `ferric_value_free`; only
Ferric-owned trees may be passed to Ferric value cleanup APIs. External-address
payload pointers are shallow and caller-owned in this legacy copy helper.
Engine assertion and value-conversion APIs reject `ExternalAddress`; copying
this field does not create a transferable Rust host token. A `FactAddress` value
is output only: `integer` holds the public index printed as `<Fact-N>`, or `-1`
for `<Dummy Fact>`, and assertion APIs reject it. Multifield-copy inputs
must be acyclic and no deeper than 128 nested multifield levels.

Other borrowed pointers must **not** be freed by the caller.
`ferric_last_error_global` remains valid until a later call on the same thread
records or clears a global error (`ferric_clear_error_global` or any failing
call); repeated `ferric_last_error_global` calls do not invalidate it and
return the same pointer while the message is unchanged.
`ferric_engine_last_error` remains valid until the next borrowed last-error
read on that engine or engine destruction; error writers and the copy API do
not invalidate it. `ferric_engine_get_output` returns a per-engine,
per-channel snapshot that remains valid until a later borrowed read for the
same engine and channel replaces it; that channel is cleared; the engine is
reset or cleared; or until engine destruction. Reads on other engines do not
invalidate it, and later output writes are not reflected in an existing
snapshot. Use `ferric_engine_get_output_copy` when the caller should own the
bytes.

### Panic Policy

Every public C function is generated as a small `extern "C"` wrapper around a
non-extern Rust implementation. The `ffi-dev` and `ffi-release` profiles retain
unwind support, and each wrapper catches ordinary Rust panics before they can
reach the C ABI.

A contained panic records a stable message naming the export, without
formatting or downcasting the panic payload. The calling thread's global error
channel is always updated; a supplied live engine also receives
the same per-engine message. Ownership-consuming free functions update only
the global channel because a panic can make the handle's remaining lifetime
indeterminate.

Return sentinels are fixed by category:

| Return category | Panic sentinel |
|-----------------|----------------|
| `FerricError` | `FERRIC_ERROR_INTERNAL_ERROR` |
| Any pointer | NULL |
| `FerricValue` | Void |
| `void` | Return after recording the diagnostic |

Containment does not cover non-unwinding termination such as allocator
abort/OOM or an explicit process abort. Foreign callbacks must still return
normally and obey their own no-unwind contract.

---

## 16.14 Machine-Readable CLI Diagnostics

The `ferric` CLI supports `--json` mode for structured diagnostics on stderr.

### Commands

```
ferric run [--json] <file>    # load, reset, run, print output
ferric check [--json] <file>  # load and validate without executing
```

### JSON Diagnostic Format

Each diagnostic is a single JSON object on one line of stderr:

```json
{"command":"run","level":"error","kind":"load_error","message":"Unexpected token at line 3"}
```

### Field Descriptions

| Field | Type | Values |
|-------|------|--------|
| `command` | string | `"run"` or `"check"` |
| `level` | string | `"error"` or `"warning"` |
| `kind` | string | Diagnostic category (see below) |
| `message` | string | Human-readable diagnostic text |

### Diagnostic Kinds

| Kind | Emitted by | Description |
|------|-----------|-------------|
| `io_error` | run, check | File not found or I/O failure |
| `load_error` | run, check | Parse or compilation error |
| `runtime_error` | run | Execution failure |
| `action_warning` | run | Non-fatal action diagnostic |

### Evolution Contract

- New fields may be added to diagnostic objects in future versions.
- Existing documented fields will not be removed or repurposed.
- Parsers should ignore unknown fields for forward compatibility.

### Exit Codes

| Code | Meaning |
|------|---------|
| 0 | Success |
| 1 | Runtime or load error |
| 2 | Usage error (missing argument) |

A program that `ferric run` or the REPL executes can end it with any status,
including these, by calling `(exit status)`. The process gets the low bits of the
INTEGER, as in CLIPS.

### Example: CI Integration

```bash
# Check syntax and capture errors as JSON
ferric check --json rules.clp 2> errors.json
if [ $? -ne 0 ]; then
    cat errors.json | jq '.message'
fi

# Run and capture warnings
ferric run --json rules.clp 2> diagnostics.json
```

Standard output (stdout) contains the rule engine's normal output. All
diagnostics are emitted to stderr.

### Template constraints

Primitive template slot unions (`SYMBOL`, `STRING`, `INTEGER`, `FLOAT`,
`NUMBER`, `LEXEME`, `INSTANCE-NAME`, `FACT-ADDRESS`, `EXTERNAL-ADDRESS`) are
retained and checked, together with allowed-value lists, numeric ranges, and
multislot cardinality. Default values, seed facts, literal rule assertions, and
literal pattern restrictions are validated before their construct is installed;
runtime values and host template assertions are always validated.
Unlike CLIPS 6.30 with its default dynamic checking disabled, Ferric rejects
runtime values that violate a declared slot constraint. See
[the migration notes](migration.md#template-constraints-and-computed-defaults)
for default derivation, external-address handling, and the remaining
unsupported class attributes (`allowed-classes`, `allowed-instance-names`).
