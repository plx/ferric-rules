# Migrating from CLIPS to Ferric

This guide covers practical steps for migrating existing CLIPS applications
to Ferric. For detailed feature compatibility, see [compatibility.md](compatibility.md).

---

## Pre-1.0 seed and reset changes

Loading `deffacts` now registers a named definition without asserting its facts.
Call `reset()` after loading startup rules and seeds, or use Rust
`Engine::with_rules`, which already loads and resets. A later load leaves
existing application facts unchanged until the next reset. `LoadResult` no
longer reports deffacts seeds as newly asserted facts. Explicit `assert` and
`load-facts` continue to add facts immediately.

Top-level `assert` now evaluates field expressions and globals, including
through string-assert binding APIs. Invalid fields cause an error rather than
being dropped. Deffacts retain their expressions and evaluate them at each
reset after global initialization; globals defined later and callable
replacements affect those values. Loading a deffacts definition has no expression side
effects. `load-facts` accepts literal data only.

Rust code that matches or constructs parser fact types must handle the new
`FactValue::Expression` variant and the `FactSlotValue::ordered_expression`
field. `EngineError` has a new `FactInitialization { definition, reason }`
variant, which `Engine::reset()` now returns when a deffacts initializer fails.

A definition is identified by module and local name. Successful replacement
moves it to the end of that module's definition order; reset visits modules
in creation order, then their definitions in order. `undeffacts` removes
definitions without retracting current facts; its `*` selector applies only to
the current module. An invalid individual definition
leaves its previous definition intact. This atomic replacement is deliberately
stronger than CLIPS 6.30, which removes the old same-name definition before
reporting some replacement errors.

The internal `(initial-fact)` remains matchable by rules but is hidden from
host fact lookup/enumeration and protected against retract, modify, and
duplicate. Replacing `MAIN::initial-fact` with a user `deffacts` is rejected.
These restrictions differ from CLIPS; keep application bootstrap state in
ordinary named facts. Empty and leading-negative rule conditions use the
independent RETE root token. Reset establishes that root and the internal
initial fact before asserting application seeds.

Core-internal consumers of `AlphaMemory::lookup_by_slot` now receive an
iterator in insertion order instead of a borrowed hash set. Collect that
iterator when a materialized collection is needed. Public engine fact APIs
retain their existing result types.

## Pre-1.0 snapshot codec removal

The experimental bincode, MessagePack and Postcard snapshot codecs were removed
from every surface: Rust `SerializationFormat`, the CLI `--format` /
`--snapshot-format` values, the C ABI (`FERRIC_SERIALIZATION_FORMAT_BINCODE`,
`_MESSAGE_PACK`, `_POSTCARD` and the `ferric_engine_{serialize,deserialize}_{bincode,msgpack,postcard}`
exports), and the TypeScript, Python and Go `Format` enums. CBOR (the default)
and JSON remain, with unchanged numeric values (JSON `1`, CBOR `2`); the removed
values `0`, `3` and `4` are now rejected. To keep a snapshot written with a
removed codec, restore it with the producing version and re-save it as CBOR.

## Pre-1.0 instance names

`Value` has a new `InstanceName` variant for CLIPS instance names such as
`[widget]` (Ferric still has no object system), and the parser's
`LiteralKind`/`Atom` and `SlotValueType` gained matching variants. Exhaustive
matches on these enums need a new arm. The C ABI adds value type
`FERRIC_VALUE_TYPE_INSTANCE_NAME = 7` (a `string_ptr` holding the spelling
without brackets) and `ferric_value_instance_name_bytes`; C and Go hosts that
switch on `value_type` should handle it. The bindings return instance names as
`InstanceName` values (`FerricInstanceName` in TypeScript,
`Value.instanceName` in Swift). Earlier versions returned `[widget]` as a
SYMBOL spelled with its brackets, so a host that compares with that symbol
(`Symbol("[widget]")`, `FerricSymbol("[widget]")`, `.symbol("[widget]")`) no
longer matches and should compare with the instance-name value instead.

In the parser, the lexer has a new `Token::InstanceName`, and
`SlotConstraint::constraint` is now `constraints: Vec<Constraint>`, because a
multislot pattern holds a sequence of field constraints. In the core,
`CompilablePattern` has a new `sequence` field, so struct literals need it
(`sequence: None` for a pattern without multifield fields).

## Pre-1.0 procedural and callable changes

Anonymous count loops now use CLIPS syntax: replace `(loop-for-count (5) ...)`
with `(loop-for-count 5 ...)`. Empty callable bodies, unmatched `if`/`switch`
branches, and completed `while`/`loop-for-count` expressions return `FALSE`.
Wildcard parameters flatten excess multifield arguments; fixed parameters
preserve multifields as single arguments. Unknown calls in function and method
bodies now fail during loading, including calls in branches that never execute.
Forward references within a load remain supported (see
[the source-order changes](#pre-10-source-order-loading)).

Unqualified calls to a deffunction or generic from rule RHS actions, function
and method bodies, and method queries now fail during loading unless the callable
is visible in the calling module: defined there, or exported by its module and
imported by the caller (see [Export/Import](compatibility.md#exportimport)).
Previously the loader accepted an unqualified call to a callable defined in
any module. A module-qualified call such as `(OTHER::f)` needs only the export; one
to a nonexistent module or callable, or to one that its module does not export,
also fails during loading instead of at run time. Add the missing
`export`/`import` declarations to programs that relied on the old lookup.

A rule that binds the variable of a surrounding `loop-for-count`, `progn$` or
`foreach` is now a load error, in its actions and conditions, as in CLIPS and as
it already was in callables. The `bind` previously replaced the value for the rest
of the iteration. A `bind` in a condition no longer changes what the rest of the
condition reads: `(test (progn (bind ?x 9) (= ?x 9)))` compares the matched `?x`.
`progn$` accepts a multifield expression without a loop variable; its parsed
`ActionExpr::Progn` then has `UNNAMED_FIELD` as its `var_name`.

Parser `MethodParameter` struct literals need a `query` field. `MethodConstruct`
and runtime `RegisteredMethod` also store wildcard type/query restrictions;
`RegisteredMethod` stores one optional query per fixed parameter. Use `None`
and empty restriction vectors when there are no queries or wildcard types.
`GenericRegistry::define_method` registers a method (see
[the method definitions](#pre-10-method-definitions)).

## Pre-1.0 source-order loading

One `load_str`, `load_file` or `with_rules` call now defines each top-level form
before it reads the next, as CLIPS does and as separate calls always did (see
[Source Order](compatibility.md#source-order)). It previously defined rules
after every other construct and ran assertions last. Sources that relied on that
need changes:

- A top-level `assert` or a `deffacts` that calls a function defined later in the
  source is a load error, and so is a top-level `assert` that reads a defglobal
  defined later. Move the definition up. Deffacts may still read a defglobal that
  is defined later.
- A deffunction, defmethod or defrule may still call a function that the same
  load defines later, but it now takes effect with that function: defglobal
  initializers, static defaults, salience expressions and assertions before that
  point cannot call it, nor a previous definition of it, and such a rule is
  installed after rules that were written after it, which can change the order of
  equal-salience activations.
- A rule that follows a top-level `assert` in the source is installed after that
  fact exists, so the order of its equal-salience activations can change.
- A rule cannot precede a `deftemplate` that it uses.
- A rule, deffunction or defmethod that names an undefined defglobal, or one its
  module does not import, is rejected with `[GLOBLPSR1]` instead of failing when
  it runs. A rule condition that calls an unknown function is likewise rejected
  with `[EXPRNPSR3]`.
- `Err` lists the load errors in source order; a caller rejected after waiting
  for a later function is listed with that function.
- A construct defined with a module-qualified name, such as
  `(deffunction A::f ...)`, and `(defglobal A ...)` make module A current, so
  unqualified forms after it, in the same load or the next, belong to A, and
  `Engine::current_module()` reports it. Put a `defmodule` or a qualified name on
  the next form where another module is meant.
- `(defglobal A ?*x* = 1)` defines the global in A rather than in the current
  module, and naming an unknown module is an error for every construct kind.
- A deffunction, defgeneric or defmethod defined as `A::f` is registered as `f` in
  A: call it as `(f)` or `(A::f)`. `(funcall A::f)` no longer reaches it, as in
  CLIPS; use `(funcall f)`.

A deffunction whose redefinition has an invalid body no longer keeps its
previous body, as in CLIPS: it becomes an empty function returning `FALSE` if
something calls it, and is removed otherwise (see
[Rejected Redefinitions](compatibility.md#rejected-redefinitions)). A host that
reloads deffunctions should not rely on the old one surviving an `Err`. Rules,
deffacts, deftemplates and methods still keep their previous definition.

## Pre-1.0 load-time validation

Ferric now rejects more constructs when it loads them, as CLIPS 6.30 does.
These used to load and fail, or silently never match, when they ran:

- A deffunction or method body that reads a variable it does not define
  (`[PRCCODE3]`).
- `?f:slot` outside a fact query of `?f`, including for the address of a rule
  pattern. Bind the slot in the pattern, `(item (n ?n))`, or call
  `(fact-slot-value ?f n)`.
- A predicate, return-value or connected field constraint that reads a variable
  nothing before it binds (`[ANALYSIS4]`), such as `(a ?x&~?y)` or `(a 5&?y)`
  without an earlier `?y`.
- A rule that binds the variable of a surrounding `loop-for-count`
  (`[PRCDRPSR1]`), `progn$` or `foreach` (`[MULTIFUN2]`). Callables already
  rejected it.
- A deffunction, defgeneric or defmethod named after a construct type or a
  system function (`[DFFNXPSR1]`, `[DFFNXPSR2]`, `[GENRCPSR3]`, `[GENRCPSR16]`).
  Its calls used to run the built-in. A defmethod for a function that CLIPS lets
  methods overload, such as `+`, is rejected as unsupported; rename the generic.
- A deffunction or defmethod named `get-current-module`, `set-current-module`,
  `pop-focus` or `clear-focus-stack`. Ferric now has these CLIPS functions; remove
  a definition that stood in for one.
- A deffunction with two parameters of the same name (`[PRCCODE7]`).
- A built-in call whose argument is another built-in call with an unsuitable
  result type, such as `(+ 1 (str-cat a))` (`[ARGACCES5]`), and a
  `loop-for-count` bound or `progn$`/`foreach` list of the wrong type
  (`[PRNTUTIL2]`). Only the construct that contains the call is rejected.
- A slot value in an `assert`, `deffacts` or `default-dynamic` whose built-in
  call has an unsuitable result type, or whose known fields already exceed the
  slot's cardinality (`[CSTRNCHK1]`), and a call that returns a multifield, or a
  `$?` variable, in a single-field slot (`[TMPLTDEF2]`).
- An `assert` in a defglobal initializer or a condition that cannot suit its
  template, and a call of an unknown function in an initializer
  (`[EXPRNPSR3]`), also in a branch that does not run. An initializer is now
  checked before any of it runs.
- A `modify` or `duplicate` of a rule's own pattern address whose slots cannot
  suit the template: an unknown slot (`[TMPLTDEF1]`), a constant that violates
  a constraint (`[CSTRNCHK1]`), or not one value for a single-field slot
  (`[TMPLTDEF2]`).
- A `modify` or `duplicate` in a construct with a literal target, such as
  `(modify 1 (n 2))` (`[TMPLTFUN1]`, `[ARGACCES5]`), or with a slot given twice
  (`[PRNTUTIL5]`). Bind the index to a variable first, or match the fact.

- A `:` between a variable and a call, such as `(a ?x:(> ?x 1))`. A pattern used to
  take it for a second field and never match. Write `?x&:(> ?x 1)` for a predicate.

- A deffunction call with a wrong number of arguments (`[ARGACCES4]`), unless
  `expand$` supplies some of them.
- A `defmethod` whose parameter restriction names an unknown class
  (`[GENRCPSR14]`), one class twice (`[GENRCPSR11]`), or a class and one of its
  superclasses (`[GENRCPSR15]`), such as `(?x NUMBER INTEGER)`.
- A second `defmodule` for a module (`[CSTRCPSR4]`). It used to replace the
  import and export lists and make the module current. Only `MAIN` can be defined
  again, until it has an import or export list. To return to a module, define the
  next construct with its qualified name, such as `(defrule A::r ...)`.
- A deftemplate, defglobal, deffunction, defgeneric, defmethod or defmodule by
  which some module sees two definitions of one name (`[CSTRCPSR3]`), and a
  pattern or fact that does so for an ordered relation. Local definitions used to
  hide imported ones, and a call of a name imported twice failed when it ran.
  Rename one definition, or export and import only the names that are needed. See
  [Export/Import](compatibility.md#exportimport).
- A deffunction named after an imported defgeneric (`[DFFNXPSR5]`), and a
  defgeneric or defmethod named after an imported deffunction (`[GENRCPSR4]`).
- A `deffacts` with a fact that leaves out a slot whose static default is a fact
  address (`[PRNTUTIL6]`), such as a `(type FACT-ADDRESS)` slot without a default.
  Supply the slot.

These used to load, and such rules could fire. CLIPS rejects them too:

- A pattern address whose name another pattern address (`[ANALYSIS1]`) or an
  earlier pattern field (`[ANALYSIS2]`) in the same scope has, such as
  `?f <- (a) ?f <- (b)` or `(a ?f) ?f <- (b)`. Rename one of them; to match only
  a fact whose address is `?f`, write `?g <- (b) (test (eq ?g ?f))`.
- A rule whose pattern fields spell one variable both `?x` and `$?x`
  (`[ANALYSIS3]`). No single field equals a multifield, so after `(a $?x)` the
  pattern `(b ?x)` never matched, but `(b ~?x)` matched every `(b ?)` and
  `(not (b ?x))` always held. Rename one of the variables or drop the comparison.

- A `defmodule` with an `export` or `import` of an unknown construct type, of a type
  without a name, or with anything beside `?ALL` or `?NONE`. Such a module used to
  exist and to become current, so that the constructs after it were its own.
- A wildcard next to `&` or `|` or after `~`. `~?` used to match every value. Write
  `~1` for `?&~1`, and drop a field such as `?|6` or `~?` to a plain `?`.
- A second `~` in one constraint, such as `~~1`.
- A `test` of a constant or variable, or with more than one operand. The operands
  after the first used to be ignored: write `(test (and ... ...))`.
- A `while` or `loop-for-count` without `do` whose body is empty or starts with a
  constant or variable. Insert `do`.
- A pattern field that mixes a single value and a multifield (`[PATTERN2]`), such as
  `$?x&1` or `$?r&~?f`. The second one used to match every field.
- A pattern field whose literals contradict each other (`[RULECSTR1]`), such as
  `red&blue`, for which `red|blue` is probably meant. It never matched.
- A fact or deftemplate named `and`, `or`, `not`, `test`, `exists`, `forall`, `logical`
  or `object` (`[PATTERN1]`), also in a `load-facts` file. Rename it.
- An import by name of a construct that does not exist yet or that the module does
  not export (`[MODULPSR1]`), such as `(import A deftemplate nosuch)`. It used to
  import nothing. Define the constructs of the exporting module before the importing
  `defmodule`. The errors for an unknown module and for a missing export have the
  wording of CLIPS now.
- A deftemplate with two slots of one name (`[PRNTUTIL5]`). Its facts used to have
  both.
- A slot whose `type` names a kind of value twice, such as `(type INTEGER INTEGER)` or
  `(type NUMBER INTEGER)`, and `?none` or `?derive` for `(default ?NONE)` or
  `(default ?DERIVE)` (`[PRNTUTIL2]`).
- A `switch` with two cases of one expression (`[PRCDRPSR3]`), an `assert` without a
  fact, a `bind` without a variable (`[PRNTUTIL2]`), and a condition that binds the
  member of a surrounding fact query (`[FACTQPSR3]`).
- A `switch` with a `case` after its `default` (`[PRNTUTIL2]`). Put the default last. A
  `case` may now have no actions, as in `(case 1 then)`; it returns `FALSE`.
- A `return` in a deffacts (`[PRCDRPSR2]`), which made every reset fail, and a
  `return` with more than one value (`[PRNTUTIL2]`).
- A pattern or fact `initial-fact` with a field. It used to declare an ordered
  relation.
- A pattern in which a single-valued slot has to equal a `$?` variable of a
  multislot (`[RULECSTR1]`). It never matched.
- A module qualifier on the relation of an ordered fact or pattern (`[MODULDEF1]`).
  `(assert (MAIN::item 9))` used to assert a fact that was named `MAIN::item` and that
  a pattern `(item ?)` did not match. Drop the qualifier, and name the module of the
  construct if needed, as in `(deffacts MAIN::start (item 9))`; see
  [Facts and Modules](compatibility.md#facts-and-modules).

A construct or command with a syntax error used to have no effect. As in CLIPS, the
relations that it names before the error now stay declared, the globals before it
stay defined, and a salience or static default before it is evaluated. A later
deftemplate of such a name in another module can then conflict (`[CSTRCPSR3]`).

A rule may now read a local above its `bind`, which was rejected before. In a
`progn$` or `foreach` over `?x`, a rule's `(bind ?x-index ...)` no longer changes
what the loop body reads, but sets a local that lasts after the loop. A
deffunction or defgeneric named `atan2`, `ceiling`, `floor` or `println` now
replaces the Ferric built-in of that name, which CLIPS 6.30 does not have; calls
used to run the built-in. Where a module sees both a deffunction and a
defgeneric of one name, a call now runs the defgeneric. Loading no longer looks
into `(create$ ...)` in a slot: a fragment that violates the slot's constraints
is reported when the fact is built, so an unused `default-dynamic` or a rule that
never fires may hold one. `evenp`, `oddp`, `setgen`, `seed`, `random`,
`sub-string`, `subseq$`, `insert$`, `delete$`, `replace$` and the index of
`call-specific-method` take a computed FLOAT and cut it to an INTEGER; it used to
be a type error.

## Expression effects and source lifecycle

Fact mutation, `halt`, `focus`, `reset`, `clear`, and action queries now work
inside expressions, deffunctions, and methods. `assert`, `modify`, and
`duplicate` return typed fact addresses or `FALSE` when insertion is
suppressed. `modify` replaces the original assertion even when its values do
not change. A missing index makes modify/duplicate return `FALSE` without
evaluating their slot overrides, and retract ignores missing targets; other
unresolved targets behave as described under typed fact addresses below.
Effects completed before a later evaluation error remain visible.

Source `(reset)` now executes immediately, preserves output and active local
bindings, and continues the current RHS or callable. It also allows the run to
select new activations. A nested reset inside reset-time initialization is
ignored. Source `(clear)` inside an active rule removes facts and restarts
public fact numbering at zero, then preserves in-use constructs and continues
execution. During fact initialization, in a callable called outside a rule,
or when the prompt expression calls a deffunction or generic function, it
refuses before removing facts. At the prompt, with no constructs in use, clear removes constructs and
restores `initial-fact` as f-0; the next user assertion is f-1. Source clear
preserves input and output. Public host `reset()` and `clear()` retain their
output-clearing and construct-removal contracts.

Action queries return their last body value, `FALSE` when no body runs, or no
value after `break`. Ordinary action queries stop selecting members after a
reset; delayed queries retain their captured tuples and slot values. Old
addresses remain stale. Mutation during rule match conditions remains
unsupported, including through called functions. Modify/duplicate can copy a
fact that the same rule, top-level command or reset has retracted. Later its
contents are gone; retain field values explicitly when constructing a
replacement then.

The Rust variant `RuntimeExpr::EffectCall` has a second field, `operands`, with
the translated operands of its call. Patterns need `..`. Build the variant with
`evaluator::from_action_expr`.

## Typed fact addresses

`Value` and `AtomKey` have a new `FactAddress` variant, and so does the
parser's `SlotValueType`. `EngineError` has a new `FactEpochExhausted` variant,
which `reset` returns when the working-memory epoch counter is exhausted.
Exhaustive matches on these enums need new arms. For #403, the public
`ferric_rules_runtime::evaluator::EvalError` enum likewise gains
`MathDomain`, `MathOverflow` and `MathSingularity` variants. Rule variables bound to facts and fact-query results now carry this
type instead of integers containing arena keys. It prints `<Fact-N>` using the
public index retained at assertion time; FACT-ADDRESS slot defaults print
`<Dummy Fact>`. Integer fact designators always mean public indices.

Addresses are neither INTEGER nor NUMBER. Arithmetic, `str-cat`, and `sym-cat`
reject them. Missing or negative indices, stale addresses, and computed
designators of any other type make `fact-existp`, `fact-relation`,
`fact-slot-names`, and `fact-slot-value` return `FALSE` (`fact-index` returns
`-1` for anything but an address), and the rule continues; `fact-slot-value`
does not evaluate its slot argument in that case. On a live fact, an invalid
slot name or a computed slot argument that is not a symbol, string, or instance
name stops the rule; CLIPS 6.30 accepts only a symbol there. As in CLIPS, a
literal STRING or FLOAT designator to these functions or `retract`, any literal
`fact-index` argument, and a literal STRING slot name to `fact-slot-value`
reject the containing rule at load with `ARGACCES5`. `retract` skips missing targets, stops evaluating
its targets at a negative index, and stops the rule for a wrong-type target
after retracting the rest; later deffunction and generic-function targets are
not called, while other targets are still retracted, including builtin targets
such as `progn$`, `switch`, and `funcall` that CLIPS 6.30 skips. `modify` and
`duplicate` given a missing index do nothing; negative indices, wrong-type
targets, and addresses of facts that an earlier rule retracted stop the rule.
`FactAddress` equality uses the assertion identity and working-memory epoch, so
stale addresses cannot alias facts created after reset.

Rust host assertions reject the address of a fact even when nested or copied from
an owned fact. They accept the `<Dummy Fact>` default, which names no fact, so an
owned copy of a fact with an unset `FACT-ADDRESS` slot can be reasserted. Use host
fact handles for embedding operations; do not persist or decode runtime addresses
as host handles. Snapshots retain internal addresses as described below.

The bindings return addresses as opaque, read-only values. Earlier versions
rejected them on output, which made `facts()` fail while any fact held one. The C
ABI adds value type `FERRIC_VALUE_TYPE_FACT_ADDRESS = 8`, whose `integer` holds
the public index or `-1` for `<Dummy Fact>`; C and Go hosts that switch on
`value_type` should handle it. Go returns `FactAddress`, Python `FactAddress`,
TypeScript `FerricFactAddress` (a new member of the `ClipsValue` union) and Swift
`Value.factAddress(index:)` (a new case, so exhaustive switches need an arm). All
of them reject an address as fact input. See
[Host values and fact handles](host-api.md) for what the index means.

## Pre-1.0 activation order between patterns

Equal-salience ties between rules with different patterns over the same facts now
follow the pattern network of CLIPS 6.30, for assertion and for retraction. Rules
whose patterns match one fact in several ways, such as `(a $? ?x $?)`, now take
turns match by match. The
[activation ordering contract](compatibility.md#activation-ordering-contract)
describes the order. Programs that need a particular order between rules should
use salience, `focus` or phase facts.

Hosts that build `ferric_rules_core` rules themselves need these changes:

- `CompilablePattern` has a new public field, `path`, with the pattern's place in
  that network. `path: None` gives all patterns with the same alpha path one
  place, as old as the first of them whose path chooses no capture lengths.
  A path that orders capture lengths must order all of the pattern's captures that
  have a choice, in the order of its sequence plan.
- The `Join`, `Negative` and `Exists` variants of `BetaNode` have a new field,
  `pattern`, which names the pattern node that they are entered from.
- `BetaNetwork::create_join_node`, `create_negative_node` and
  `create_exists_node` take an `impl Into<PatternEntry>` instead of an
  `AlphaMemoryId`. An `AlphaMemoryId` still works as an argument.
- `BetaNetwork::subscribers_for_alpha` replaces `join_nodes_for_alpha`,
  `negative_nodes_for_alpha` and `exists_nodes_for_alpha`.
- `MatchHost::test_identity` returns an `ExpressionKey` instead of a hash.

## Pre-1.0 joins on pattern addresses

The variable of `?f <- (pattern)` now holds the fact's address in the rest of the
LHS, as in CLIPS. In `?f <- (item) (holder (ref ?f))` the field used to bind a new
variable, so the rule matched every holder, and `(not (holder (ref ?f)))` was
blocked by any holder. `~?f` and comparisons such as `:(eq ?r ?f)` never matched.
A rule that worked around this with `(holder (ref ?r)) (test (eq ?r ?f))` still
works, but a direct join finds its facts through an index.

In `ferric-rules-core`, `CompilablePattern` has a new `fact_variable` field, the
name of the pattern's address (`None` without one), `MatchHost` a new required
method `fact_address`, which returns the address to bind for a fact, and
`BetaNode::Join` a new `fact_binding` field.

## Pre-1.0 constraints and errors in conditions

A constraint that reads only its own pattern, such as `?x&:(> ?x ?*limit*)`, is
now evaluated once for each fact, when the fact is asserted, as in CLIPS. Ferric
used to evaluate it for each partial match, with the globals and facts of that
moment. A rule that relied on that can use a test CE after the pattern instead. An
error in a condition now ends the actions, the run or the reset that led to it;
see [Errors in conditions](compatibility.md#errors-in-conditions). Rust hosts need
these changes:

- `ActionError` has a new variant, `Condition { rules, error }`, for an error in a
  constraint or test CE. It used to be reported as the error itself, without the
  rule, and errors of simple comparisons were not reported at all.
  `EvalError::HaltedByCondition` is a new variant for the actions that stop
  because of one, and `EvalError::EffectInCondition` for a change of the engine in
  a condition, which used to be an `UnsupportedOperation`. Exhaustive matches need
  all three. An expression that stops because of one, as in `eval_str`, does not
  fail but gives `FALSE`.
- Text of an `EvalError` without a source location no longer ends in
  `at unknown location`.
- `run` and `step` drop only the action diagnostics of the previous run or step.
  Those of a reset, load, assertion or retraction since then used to be lost and
  are now reported with the run, in every binding. The result of
  `EnginePool.evaluate` in Node has a new field `diagnostics`.

Hosts that build `ferric_rules_core` rules themselves also need these:

- `MatchHost::test` returns a `TestOutcome` instead of a `bool`. The host takes
  note of the error itself. `MatchHost::comparison_error` is a new method that
  receives the errors of comparisons, with the rules that they belong to.
- `PredicateMatch::parent_token` is an `Option`: a constraint of one pattern is
  tested without a partial match. Rules share the test of such a constraint, and
  `ReteNetwork::rules_with_condition` names all that an error concerns.
- `CompilablePattern` has two new public fields. `walk` holds the tests of a
  pattern that calls on the host, or whose captures and tests depend on their
  order; `conditions` lists the tests of a negated or existential pattern that the
  host evaluates. `None` and an empty list keep the previous meaning.
- `AlphaNode` has a new variant, `Walk`, and `BetaNode::Negative` and
  `BetaNode::Exists` have a new field, `search`.

## Pre-1.0 limit on partial matches

`EngineConfig::max_partial_matches` limits the partial matches that an engine holds
at a time. The default is `None`, which sets no limit, so nothing changes for
engines that do not use it. See
[Limit on partial matches](compatibility.md#limit-on-partial-matches).

- `EngineError`, `LoadError` and `EvalError` have a new variant
  `PartialMatchLimit`. `Engine::run`, `step` and `retract` can now fail with it.
- `FerricConfig` has a new last field, `max_partial_matches`, so C hosts must be
  recompiled with the new header. Zero sets no limit. Code that assigns the fields
  of an uninitialized struct one by one must assign this one too. The new error
  code is `FERRIC_ERROR_RESOURCE_LIMIT` (16).
- Python and Node have a new error class, `FerricResourceLimitError`, and Go has
  `ErrResourceLimit` with `ResourceLimitError`. In Swift the error is
  `EngineError.native` with code 16.
- In `ferric-rules-core`, `ReteNetwork::set_partial_match_limit` sets the limit.

## Pre-1.0 joins that rules share

Rules now share the joins that they share in CLIPS 6.30: `not`, `exists` and
negated groups as well as patterns, whatever the variables are called, and only if
the test CEs that follow are the same. A rule added over existing facts goes
through the facts as in CLIPS. Equal-salience ties can therefore change, and an
auto-focus rule added at run time can push its module where it did not before. A rule with
groups of conditions can be activated once more when a condition in a group loses its
support, and test CEs behind the group are then evaluated again. The
[activation ordering contract](compatibility.md#activation-ordering-contract)
describes the order. An error in a condition that several rules share now names
all of them.

A test CE that compares a field of the pattern before it with a variable of an
earlier pattern, such as `(a ?x) (b ?y) (test (> ?y ?x))`, now runs as a native
comparison, like the constraint `?y&:(> ?y ?x)`. So do the comparisons in an `and`, as
in `?y&:(and (> ?y ?x) (< ?y 9))`, and those in the `or` of a constraint that reads no
earlier pattern. The diagnostic of an error in them
therefore no longer ends in a location such as `at line 1:33`. The error of a native
comparison names the function that the source has, also in a constraint such as
`?y&:(> ?x ?y)`, for which it named `<`, and `-` for a subtraction.

A test CE after a `not` or `exists` runs again when what decided the condition goes
or, as long as the test fails, for every further fact that could decide it, once for each
way in which the fact matches. A test
that prints or counts can therefore do so more often than before, like in CLIPS. If
the test CE after a `not` that starts a rule is FALSE at a reset, the rule no longer
matches before the next one
([Test CEs after a negated or existential condition](compatibility.md#test-ces-after-a-negated-or-existential-condition)).

The [limit on partial matches](compatibility.md#limit-on-partial-matches),
`max_partial_matches`, counts more than before, so hosts may have to raise a tight
one. It now includes what a `not` or `exists` over several conditions lists, and
every way in which a fact matches a pattern with multifields if a test CE compares one
of its fields with a variable of an earlier pattern, as in
`(p ?x) (seq $? ?y $?) (test (> ?y ?x))`, and the comparison is an error for some
values: `<`, `<=`, `>`, `>=`, `<>` or `!=`, or `eq` or `neq` with a sum such as
`(+ ?x 1)`. Such a pattern now keeps these matches in memory as soon as the fact is
there, as in CLIPS, but not for `=`, `eq` or `neq` on their own, nor for a test CE that
is not just a comparison, such as `(test (> (abs ?y) ?x))`.

Hosts that build `ferric_rules_core` rules themselves need these changes:

- `CompilablePattern::conditions` holds `MatchCondition`s: the index of the
  condition, the variables that the host reads to evaluate it, and a key that tells
  whether two rules mean the same. It also applies
  to positive patterns, whose test CEs belong there. A condition without a key is never
  shared.
- `CompilablePattern::join_key` is a new field. It lists all tests that the pattern has
  in its join in the order of CLIPS, whether they are in `variable_slots`,
  `negated_variable_slots` or `conditions`, and rules share the join if these are the
  same. Without it, the comparisons themselves and the keys of the conditions decide.
  In these keys, a variable that a condition of the rule binds is
  `ExpressionToken::Variable` with its name. The compiler puts the two other new
  variants in its place: `Bound` for a field of an earlier fact or its address, and
  `Address` for that of the fact that the pattern matches.
- `PatternPath::variables` holds `PathVariable`s: the first and the last field that a
  variable starts, and whether CLIPS compares each by a primitive.
- In a `SequencePattern` of a template, `SlotIndex::Ordered` selects a logical field, as
  for ordered facts, and `SlotIndex::Template` a slot of the fact. Slots that no split
  concerns need no segment.
- `Comparison::exchanged` makes a comparison whose first argument is not the field, so
  that an error names the function in the source. `Comparison` has a private field for
  that, so build it with one of its constructors, `new` or `exchanged`, instead of a
  literal.
- `CompilableCondition::Predicate` holds a `MatchCondition` too, and
  `CompilableCondition::Exists` is new. Give an `exists` over several conditions
  as that instead of two nested `Ncc`.
- `MatchHost::test_identity` is gone, since the keys replace it. `PredicateMatch`
  has two new fields, `node` and `fact`. A condition is now tested before its match
  is stored: `parent_token` is the match before it, and `fact` what the pattern
  adds. `bindings` replaces `token`. It holds the variables that the condition reads,
  numbered as `rule` does, also if another rule built the node.
- A `Token` holds only what its own join binds, in `values`, which replaces
  `bindings`. `TokenStore::value` looks a value up by its `BoundField`: the join that
  binds it, and its place among what that join binds. `JoinTest::beta_var` and the
  indexes of a `BetaMemory` name values in the same way, and `insert_indexed` and
  `remove_indexed` take a function that finds them. `create_join_node` takes the slots
  to bind without variables.
- `NetworkDrive::retract_fact` takes the `FactEntry` that the fact base returned
  for the removed fact.
- Collect the `RulePriming`s of a rule with several variants, as with an `or`, in one of
  them with `RulePriming::append`, and prime all variants together.
- `ReteNetwork::rule_match` returns what the match of an activation binds, with the
  numbers of its rule.
- `ReteNetwork::rules_with_condition` also names all rules that share a condition
  on several patterns.
- `BetaNode::Join` has a new field, `host_tests`, and its `bindings` include the
  address that `fact_binding` was for. `BetaNode::Predicate` has `host_tests`
  instead of `rule`, `condition_index` and `own_join`, `BetaNode::Terminal` has
  `variables`, and `BetaNode::Ncc` has `exists`, `correlated`, `tied` and `passing`.
- `BetaNode::Join::bindings` and `MatchSearch::bindings` are `BoundSlots`: the slots that
  the node binds in their order, with `None` for the address of the fact, and without
  variables, since each rule has its own numbers (`RuleVariables`).
- `MatchSearch` has `matching` and `passing` instead of `conditions`: the tests on a
  match of the pattern, and those that the partial match has to pass after that. Both
  are `HostTests`, which list each rule that has the tests as a `TestOwner`.
- `BetaNetwork::create_ncc_node` creates the partner and the memory as well, so
  `create_ncc_partner`, `set_ncc_partner`, `allocate_ncc_memory` and
  `link_ncc_after_subnetwork` are gone. `create_predicate_node` takes the tests as
  `HostTests`. `create_terminal_node_with_complexity` is gone too, because a terminal
  also records the variables of its rule. A rule has one terminal only.
- `NccMemory` tracks which result holds which partial match, by the variables that
  they agree on, and has other methods.
- `ExistsMemory::add_support` and `remove_support` take a place in the chronology, like
  `add_blocker` and `remove_blocker` of a `NegativeMemory`, and facts have to be added in
  the order of their assertion.
- `ValueRef::Shared` holds a `SharedValue`, which dereferences to the value and keeps its
  hash. Partial matches share large values of a fact, so the same one can be in several.
- After decoding a `ReteNetwork`, call `ReteNetwork::restore` with the facts and the epoch
  of their addresses before anything else. A snapshot leaves out what tokens hold of their
  facts and what groups of conditions read of the facts before them.
- `MatchHost::is_fixed` is a new method that tells whether the outcome of a
  condition can change. The default, `false`, is always right.
- The hidden snapshot checks take more: `ReteNetwork::validate_snapshot_rules` and
  `validate_snapshot_rules_checked` a closure that returns `RuleMetadata` instead of
  a tuple, the latter also one that checks which variables a rule finds, and
  `ReteCompiler::validate_snapshot` and `validate_snapshot_checked` the symbol table.
  `ReteNetwork::validate_snapshot_checked` takes no epoch any more, and
  `validate_snapshot_binding_values` and `validate_snapshot_binding_values_checked` are
  gone, as `restore` has replaced them.

## Pre-1.0 limit on split attempts

`EngineConfig::max_split_attempts` limits the lengths that one operation tries for
the multifields of patterns. The default is `None`, which sets no limit, so nothing
changes for engines that do not use it. See
[Limit on split attempts](compatibility.md#limit-on-split-attempts).

- `EngineError`, `LoadError` and `EvalError` have a new variant
  `SplitAttemptLimit`. The other bindings report it like an exceeded limit on
  partial matches.
- `FerricConfig` has a new last field, `max_split_attempts`, so C hosts must be
  recompiled with the new header. Zero sets no limit. Code that assigns the fields
  of an uninitialized struct one by one must assign this one too.
- In `ferric-rules-core`, `ReteNetwork::set_split_attempt_limit` sets the limit and
  `renew_split_attempts` starts an operation. `ReteNetwork::exceeded_limit` replaces
  `partial_match_limit_exceeded` and names the limit.

## Pre-1.0 deciding facts of `not` and `exists`

A `not` or `exists` of one pattern notes the one fact that decides about a partial
match, like CLIPS, and no longer all facts that match. The memory for a condition thus
grows with its partial matches, and not with their product with the facts.

- [`max_partial_matches`](compatibility.md#limit-on-partial-matches) counts one for
  each partial match that a fact blocks or supports, so the same limit admits more.
- When a fact is retracted that decided about partial matches, each of them looks for
  the next fact that matches. As in CLIPS, a single retraction can thus compare every
  partial match that the fact decided about with every later fact, unless an equality with
  an earlier variable narrows these down. Before, it compared nothing. Such a search makes
  [split attempts](compatibility.md#limit-on-split-attempts) for patterns with
  multifields. A condition compares a fact with a partial match once at most, so the
  number of comparisons does not grow over the life of an engine. A partial match that
  goes from one fact to the next takes more work than a fact that is struck off a list,
  however, so it can take longer to assert many facts that all match and then to retract
  them all.
- If a call or a test CE decides about the partial matches of a pattern with several
  multifields, the split that passed it counts for the order in which they are settled
  when the fact goes. This can change the order of activations with equal salience.
- A fact that matches a pattern in several ways no longer decides about a partial match
  by a way that a function call in the pattern rejects. This happened if the partial match
  came from the same fact.
- A `not` or `exists` that compares an earlier variable with a field inside a multifield,
  as in `(not (b $? ?x $?))`, now indexes all fields of these facts once it would have to
  look through 16 of them. The index takes memory for each field, and time for each field
  of a fact that comes or goes, until fewer than 8 facts are left. If the condition
  compares all fields but a fixed number with an earlier multifield, as in
  `(not (b ? $?x))`, the index has one entry for each fact. In exchange, neither a new
  partial match nor a retraction looks at facts without the value.
- The index of a slot has the facts with a multifield there as well, with one entry for
  each. This also goes for joins such as `(p (values $?x)) (q (values $?x))`: a new match
  of the first pattern no longer looks at all facts of the second one.
- In `ferric-rules-core`, an index of an alpha memory is one of an `IndexedField`, into
  which a `SlotIndex` converts. It has the facts by hashes of their values, so
  `AlphaMemory::lookup_by_slot` can return facts with another value too. A serialized
  `ReteNetwork` lacks these indexes, which `ReteNetwork::restore` makes again.
- In `ferric-rules-core`, `MatchMemory` replaces `NegativeMemory` and `ExistsMemory`,
  with `MatchMemoryId` for their two identifiers. `BetaNode::Negative` and
  `BetaNode::Exists` have the field `matches` for it, and `match_tests` instead of
  `search`, whose type `MatchSearch` is now `MatchTests`. `BetaNetwork::match_memory`,
  `get_match_memory`, `get_match_memory_mut` and `match_memory_ids` replace the
  accessors of the two memories, and `ReteCardinality::match_memories` their two counts.

## Pre-1.0 ordered relations of modules

An ordered relation now belongs to a module, as in CLIPS, and other modules see it only
through an import (see [Facts and Modules](compatibility.md#facts-and-modules)). All
modules used to share ordered facts by name. A rule that matched a fact of a relation that
its module does not see no longer fires, and nothing reports that.

- To find such programs, evaluate `(get-deftemplate-list *)` after a run. A relation in two
  modules, such as `MAIN::go A::go`, is now two.
- To share a relation, export it from the module that names it first and import it in the
  others. Check each `deffacts` and `assert` that follows a `defmodule`: without a module
  in its name it uses the relations of that module.
- A pattern `(initial-fact)` outside `MAIN` needs an import of `initial-fact`. A rule
  without patterns does not.
- A module may define a deftemplate with the name of a relation that it does not see. This
  was rejected.
- With `visible`, `save-facts` no longer accepts a name with a module, such as `A::p`; write
  `p`. With `local` it accepts the name of a relation or deftemplate that belongs to any
  module, but saves facts only if that module is current.
- `assert_ordered("p", ...)` and its counterparts in the bindings use the relation that the
  current module sees; `reset` makes `MAIN` current. They fail if it sees none while
  another module has one. `A::p` names the relation of module A. Such a name used to be a
  label that no rule matched. The relation name of the fact is now `p`, without the module,
  and a label like `"ns::event"` fails unless there is a module `ns`. An empty name fails as
  well. See [host-api.md](host-api.md).
- `find_facts("p")` still returns the facts of all modules, and `find_facts("A::p")` those
  of A.
- In Rust, `OrderedFact::relation`, `AlphaEntryType::OrderedRelation` and the methods of
  `FactBase` that take a relation use `Relation`, a name with its module, instead of
  `Symbol`. Read the name with `resolve_core_symbol(fact.relation.name)` and the module with
  `relation_module_name(fact.relation)`. The new `ExpressionToken::Relation` stands for one
  that a query in a condition names.

## Pre-1.0 snapshot schema 26

Snapshots are written with schema 26. Schema 25 snapshots are rejected with
`UnsupportedVersion(25)` because they store the name of a relation without its module.

## Pre-1.0 snapshot schema 25

Schema 24 snapshots are rejected with
`UnsupportedVersion(24)` because a `not` or `exists` now stores the one match that
decides about each partial match, and because the indexes of facts are no longer stored
but made again. An engine whose indexes can need more than 64 MiB of estimated storage
[cannot be saved](snapshots.md#envelope-and-limits).

## Pre-1.0 snapshot schema 24

Schema 23 snapshots are rejected with
`UnsupportedVersion(23)` because the engine configuration now stores the limit on
split attempts, which a restored engine keeps.

## Pre-1.0 snapshot schema 23

Schema 22 snapshots are rejected with
`UnsupportedVersion(22)` because rules now share the joins that they share in
CLIPS, so a network of schema 22 has other nodes. The snapshot of a rule base with many
test CEs is larger than before, because each join holds the tests that rules must have
in common to share it. One with many partial matches is smaller, because it no longer
holds a copy of what they bind.

`Engine::serialize` now restores an engine from the bytes before it returns them, so it
also reports what exceeds a limit only there. It reports a value that cannot be encoded
as `SerializationError::Encode` before it looks for other inconsistencies.

## Pre-1.0 snapshot schema 22

Schema 21 snapshots are rejected with
`UnsupportedVersion(21)` because ASCII symbols and strings are now stored as text
instead of arrays of numbers, and because the stored declarations of ordered
relations now name every module that uses one.

## Pre-1.0 snapshot schema 21

Schema 20 snapshots are rejected with
`UnsupportedVersion(20)` because the engine configuration now stores the limit on
partial matches, which a restored engine keeps.

## Pre-1.0 snapshot schema 20

Schema 19 snapshots are rejected with
`UnsupportedVersion(19)` because the network now stores the matches that
constraints with calls have accepted, and the one match that decides about some
negated and existential conditions. It also stores how many of the diagnostics a
run has reported. Restoring a snapshot does not evaluate those constraints again.

## Pre-1.0 snapshot schema 19

Schema 18 snapshots are rejected with
`UnsupportedVersion(18)` because their networks hold the wrong joins described
[above](#pre-10-joins-on-pattern-addresses).

## Pre-1.0 snapshot schema 18

Schema 17 snapshots are rejected with
`UnsupportedVersion(17)` because a generic's methods are now stored in
dispatch order instead of index order.

## Pre-1.0 snapshot schema 17

Schema 16 snapshots are rejected with
`UnsupportedVersion(16)` because defglobals now store their initializer
expressions, which every reset evaluates, instead of the values computed at
load. Restoring a snapshot does not evaluate them.

## Pre-1.0 snapshot schema 16

Schema 15 snapshots are rejected with
`UnsupportedVersion(15)` because the compiled network now persists its pattern
nodes, which decide the order in which a fact enters the patterns it matches.

## Pre-1.0 snapshot schema 15

Schema 14 snapshots are rejected with
`UnsupportedVersion(14)` because the native tests that replace comparisons in
field constraints now store the CLIPS function and one integer offset per
operand, and because test CEs store whether they add an absent recency position
under LEX and MEA. `ferric-rules-core` replaces the ordering, `Lex*` and offset variants of
`JoinTestType` with `Compare(Comparison)`, and those of `ConstantTestType` with
`Compare(Comparison, AtomKey)` and `CompareSlot(Comparison, SlotIndex)`, and
adds `own_join` to `CompilableCondition::Predicate`, `BetaNode::Predicate` and
`BetaNetwork::create_predicate_node`.

## Pre-1.0 snapshot schema 14

Schema 13 snapshots are rejected with
`UnsupportedVersion(13)` because a snapshot now records the module in which a run
that a host splits into parts continues. Older schemas remain rejected, as
described below.

## Pre-1.0 snapshot schema 13

Parser `ActionExpr::QueryAction::bindings` now stores `Vec<QueryBinding>` instead
of member/template string pairs. Each binding has `variable`, `restrictions`,
and `span` fields; `restrictions` contains source-ordered `ActionExpr` values.
Runtime `RuntimeExpr::QueryAction` uses the corresponding `RuntimeQueryBinding`
with compiled restriction expressions. Update direct AST construction and
pattern matching to handle multiple expressions per member.

Schema 12 snapshots are rejected with
`UnsupportedVersion(12)` because query members now store restriction expressions
instead of a single template name. Dynamic targets resolve when a query executes;
restoring the expressions does not evaluate them or resume an active query.
Schema 11 snapshots are rejected with
`UnsupportedVersion(11)` because LEX/MEA activations now retain absent-CE recency
positions and rule complexity, with CLIPS-compatible ordering keys. Rule
complexity is computed at definition and restored without reevaluating rules.
Schema 10 snapshots are rejected with
`UnsupportedVersion(10)` because rule auto-focus metadata now persists.
Definition-time salience is stored as its resolved integer; neither it nor
pending activations cause new focus changes during restore. Schema 9 snapshots
are rejected with
`UnsupportedVersion(9)` because negative and NCC blocker attachment histories
now persist to preserve activation order after retraction. Schema 8 snapshots
are rejected with `UnsupportedVersion(8)` because random-generator state,
construct declaration order, and allowed-value source order now persist.
Schema 7 snapshots are rejected with
`UnsupportedVersion(7)` because template constraints and dynamic default
expressions now persist in registered template metadata. Schema 6 snapshots are rejected with
`UnsupportedVersion(6)` because executable effects and immediate lifecycle
semantics change restored behavior, and cleared fact chronology is now
persisted. Schema 5 snapshots are rejected with
`UnsupportedVersion(5)` because fact addresses now have a distinct persisted
identity and reset epoch. Schema 4 snapshots are rejected with
`UnsupportedVersion(4)` because generic methods now retain parameter queries
and typed wildcard restrictions. Callable control-flow and wildcard argument
semantics have also been corrected. Schema 3 snapshots are rejected with
`UnsupportedVersion(3)` because deffacts now preserve field initializers and
evaluate them at reset rather than retaining values computed during loading.
Schema 2 snapshots are rejected with
`UnsupportedVersion(2)`: their compiled graphs could expand field-level `|`
constraints into rule variants with incorrect matching and firing behavior.
Schema 1 snapshots remain rejected with `UnsupportedVersion(1)` because their
compiled patterns did not check field counts. Restore an old snapshot with the
version that produced it, export the application data, and assert it into a
new engine; see [snapshots.md](snapshots.md).

## Pre-1.0 rule declarations and focus

- `focus`, auto-focus, and the host `push_focus` APIs (Rust
  `Engine::push_focus`, Python `push_focus`, Node `pushFocus`) leave the stack
  unchanged when the module is already on top, as CLIPS does. Pushing `A`
  twice now leaves the stack that the host accessors (Rust
  `Engine::get_focus_stack`, Python `focus_stack`) return bottom-first as
  `["MAIN", "A"]`, not `["MAIN", "A", "A"]`; a module deeper in the stack may
  still be pushed again.
- `ferric_rules_parser::stage2::RuleConstruct` has two new public fields for
  `(declare (salience <expression>) (auto-focus TRUE|FALSE))`. Struct
  literals must add `salience_expression: None, auto_focus: false` to keep the
  previous meaning.
- `ferric_rules_core::ReteNetwork` no longer queues match-time work, so there
  is nothing to drain: `pop_pending_predicate_match`, `pop_pending_event`,
  `resolve_predicate_match`, `resolve_ncc_left_activation`, `PendingReteEvent`
  and the `Pending*` structs are gone. A host with test CEs or auto-focus rules
  implements `MatchHost`, which owns the network and the facts, answers each
  test CE and receives each auto-focus notice. It then asserts, retracts and
  resets through `NetworkDrive`, and installs rules with
  `ReteCompiler::build_condition_plan` followed by `NetworkDrive::prime_rule`.
  Remove a fact from the `FactBase` before `NetworkDrive::retract_fact`. The
  `ReteNetwork` and `ReteCompiler` methods that take a `FactBase` still work
  for a network without either; a test CE never passes there.

## Pre-1.0 CLIPS behavior fixes

The fixes for issues #320 to #346, #395, #396, #403, #404 and #406 make these cases behave
like CLIPS 6.30. Programs that relied on the earlier behavior need changes:

- An ordered pattern matches only facts with the same number of fields:
  `(data ?x)` no longer matches `(data 1 2)`. Use `$?` to match the rest.
- A multislot pattern matches the whole multislot: `(tags ?t)` needs exactly
  one value. Use `(tags $? ?t $?)` to match any member.
- An immediate fact query whose body retracts or modifies the last fact of its
  template ends there. It previously went on to a fact that the body asserted
  afterwards, so `(do-for-all-facts ((?c counter)) TRUE (modify ?c (n (+ ?c:n 1))))`
  ran until the iteration limit.
- `sort` asks its predicate whether two fields should be exchanged, so
  `(sort > ...)` sorts ascending and `(sort < ...)` descending.
- `string-to-field`, `explode$` and `read` use the CLIPS field scanner: a
  quoted string that contains spaces stays one STRING field. `read` still
  returns only the first field of its line.
- `format` rejects an argument count that does not match its directives, `%s`
  of a number, and a malformed directive such as `%5-3d`.
- `format` writes its result to its logical name unless that name is `nil`, so
  `(printout t (format t ...) crlf)` now prints the text twice; use `nil` when
  the result goes into another output call. `printout` and `println` write each
  argument as soon as it is evaluated, so output from nested calls appears in
  place and text written before an argument error stays visible.
  `(printout nil ...)` no longer evaluates its arguments.
- `str-cat` and `sym-cat` spell FLOATs like `printout` (`(str-cat 1e20)` is
  `"1e+20"`), and `printout` quotes STRING fields inside a multifield.
- `round` breaks half ties toward the lower integer, and `min`/`max` return the
  selected operand with its own type.
- `str-length`, `sub-string` and `str-index` count characters and accept
  SYMBOLs, `sub-string` clips out-of-range positions, and `nth$` returns `nil`
  for a missing position.
- `fact-index` returns the public assertion index, and `fact-existp`,
  `fact-relation`, `fact-slot-value`, `fact-slot-names` and `retract` accept
  that index as well as a fact address. An INTEGER was previously read as an
  internal fact handle.
- `halt` inside a loop or query body no longer skips the rest of the body or
  later loops; the run stops when the RHS finishes.
- Each fact visited by a query counts against
  `EngineConfig::max_action_loop_iterations`, like a loop iteration.
- These are now load errors, as in CLIPS: a parenthesized `defmethod`
  parameter such as `((?x))` (write `(?x)`), a single-field slot pattern with
  several field constraints such as `(color red green)`, and a slot that
  appears twice in one template pattern.
- A variable must be bound before an `|` alternative uses it, so
  `(item ?x|99)` and `(mnj (x ?x|?y) (y ?x|?y))` are now load errors, as in
  CLIPS. `?x&a|b` binds `?x` for every alternative. Overlapping alternatives
  no longer fire twice, and `not`, `exists` and `forall` test the whole
  disjunction.
- Source files, the REPL and `load-facts` scan numbers like `explode$`: a
  lexeme that starts with a digit, sign or `.` runs to the next CLIPS
  delimiter. `(place 1st)` now has one field, not `1 st`; `1-2`, `0x10`,
  `12abc` and `5e` are single SYMBOLs; `1.`, `.5` and `1.e3` are FLOATs (`.5`
  was a SYMBOL). Integers outside the signed 64-bit range saturate instead of
  rejecting the file, and each writes a `[SCANNER1]` notice to `wwarning`,
  which `ferric run` prints. A `;` comment ends at CR as well as LF. The parser no
  longer reports `ParseErrorKind::InvalidNumber`.
- Top-level `assert` evaluates field expressions and globals in the module
  current at its source position, and deffacts evaluate theirs at each reset
  (see [the seed and reset changes](#pre-10-seed-and-reset-changes)). A
  statically invalid field rejects the whole `assert` command; an evaluation
  error keeps the facts it asserted earlier.
- A built-in call with a known wrong argument count or a literal argument of
  the wrong type, such as `(abs 1 2)`, `(eq a)` or `(min 1 a)`, now rejects the
  containing construct at load with `ARGACCES4` or `ARGACCES5`. Other
  definitions in the source still load.
- Math domain, overflow and singularity errors now stop the rule with
  `EMATHFUN1`, `EMATHFUN2` or `EMATHFUN3` instead of returning `nan` or `inf`:
  `(sqrt -1)`, `(log 0)` and `(tan (/ (pi) 2))` are errors. A NaN argument
  still returns `nan`, as in CLIPS.
- `length` and `length$` count the bytes of a STRING or SYMBOL, and `length$`
  accepts those lexemes as well as a multifield.
- `str-cat` and `sym-cat` reject multifield arguments.
- `funcall` evaluates all its operands before calling its target, including
  those of short-circuit targets such as `and` and `eq`. A module-qualified
  name, or a name that reaches no visible function, prints `[ARGACCES5]` and
  returns FALSE instead of stopping the evaluation.
- `eq` and `neq` take two or more arguments and compare every later argument
  with the first.
- `mod` with a FLOAT operand returns `a - trunc(a / b) * b`, as CLIPS does.
- A comparison in a field constraint gives the result of the CLIPS call. `<>`
  compares numbers, so `(b ?y&:(<> ?y 1))` no longer matches `(b 1.0)` or
  `(b word)`; `neq` keeps the old meaning. In a negated pattern, an error in a
  comparison with a variable of an earlier pattern now blocks the rule, so
  `(a ?x) (not (b ?y&:(> ?y ?x)))` no longer holds if there is a `(b word)`.
  `eq`, `neq` and `=(...)` with an offset distinguish INTEGER from FLOAT,
  `str-compare` accepts SYMBOLs, and sums wrap at the 64-bit limits.
- `<`, `>`, `<=` and `>=` with a NaN operand are TRUE, as in CLIPS.
- Under LEX and MEA, a test CE after a group such as `(exists (not (a)) (test ...))`
  can add an absent recency position, and `(exists (exists (a)) (test ...))` can
  have a lower specificity. Rules with such conditions may fire in a different
  order.
- A test CE, or a constraint that reads an earlier pattern, runs as soon as a
  partial match reaches it instead of after the whole `assert`, `retract`, `reset` or
  rule installation. Rules with a test CE can therefore fire in a different
  order from rules of equal salience, and output from such a condition
  can appear earlier.
- A constraint that reads only its own pattern is evaluated once for each fact,
  and an error in a condition ends the actions, run or reset that led to it (see
  [above](#pre-10-constraints-and-errors-in-conditions)).
- On reset, rules with an empty LHS or a leading test CE activate before rules
  that start with a negation, whichever is defined first. Under depth, a rule
  that starts with a negation now fires first.
- Every reset evaluates the defglobal initializers again instead of restoring
  the values they produced at load, and it does so before asserting the initial
  fact and the deffacts (see [Reset Behavior](compatibility.md#reset-behavior)).
  Initializer output, which a host's `load_str` used to lose, is captured at load
  and at each reset. `(gensym*)` initializers change on every reset. Fact
  queries in initializers find only facts that earlier initializers asserted.
  Facts that initializers assert precede the initial fact, which is then no
  longer f-0. To compute a value once, bind the global from a rule or the host.
- An initializer that fails during a reset stops it. `EngineError` has a new
  `GlobalInitialization { global, reason }` variant for that; exhaustive matches
  need an arm.
- A second `defglobal` for an existing global redefines it instead of being
  rejected as a duplicate. An initializer that calls an unknown function, or a
  built-in with arguments that cannot be valid, is rejected at load even if the
  call would not run, and a deftemplate or ordered relation that an initializer
  names is in use, so it cannot be redefined.
- Every new activation takes one draw from the stream that `random` reads, so
  asserting facts between `seed` and `random` changes the numbers.
- `modify` and `duplicate` of an ordered fact return `FALSE` and do nothing.
  `modify` used to retract and reassert the fact, which could fire its rule again
  without end, and `(modify ?f (0 x))` replaced a field by position, which CLIPS
  cannot parse. Retract the fact and assert a new one instead.
- The new built-ins (`random`, `seed`, `time`, `eval`, `build`,
  `assert-string`, `str-assert`, `progn`, `expand$`, `delete-member$`,
  `replace-member$`, the `deftemplate-slot-*` functions,
  `get-deftemplate-list`, `get-defglobal-list`, `get-defrule-list`,
  `next-methodp`, `override-next-method` and `call-specific-method`) take
  precedence over user deffunctions and defgenerics of the same name, which are
  no longer called. Rename such functions.

Source strings now also read escapes as CLIPS does: a backslash makes the
next character literal, as in the `string-to-field`, `explode$` and `read`
scanner. `"\n"`, `"\t"` and `"\r"` are `n`, `t` and `r`, not a line break,
tab or carriage return, and `"\q"` is `q` instead of keeping its backslash.
Use `crlf` and `tab` in `printout`, or a line break inside the string.
`"\""` and `"\\"` are unchanged.

Source text, `load-facts` files and dynamic source now read a form feed as
whitespace and a NUL or ETX between tokens as the end of the source. Each of
these used to reject the whole source as an unexpected character.

`ferric_rules_parser::ParseResult` has a new public field,
`integer_overflows`, with the spans of the saturated integers. Struct literals
must add it; `..ParseResult::default()` leaves it empty.

A source with more than 2,097,152 tokens is now rejected with
`LoadError::ResourceLimit` (resource `source tokens`), even when it is within
the 16 MiB limit. Only text with fewer than about eight bytes per token can
reach the new limit first, such as a generated fact file of several MiB; split
it into several loads. A source with more than 1,000 syntax errors reports the
first 1,000 and one final error. `ParseErrorKind` has two new variants for
these, `TokenLimitExceeded` and `ErrorLimitExceeded`, which exhaustive matches
must handle.

## Pre-1.0 symbols and variables in source text

Source text is now split into symbols and variables as CLIPS 6.30 does it (see
[String / Symbol Functions](compatibility.md#string--symbol-functions)). `=`, `:`,
`<-`, `,`, a backquote and `?` can be, or be part of, a symbol. So `load-facts` reads
back symbols such as `:`, `<-`, `a:b`, `a?b` and `,` from a file that `save-facts`
wrote. As in CLIPS, it still refuses a field that is just `=`. Sources that relied on
the earlier rules need changes:

- `=?x` in a pattern is a symbol and no longer compares with `?x`. Write `?x`, or
  `?y&:(eq ?y ?x)`.
- `<` ends a symbol: `a<b` is `a` and `<b`. A variable name ends there too.
- `?1`, `?_x` and `?-x` are the wildcard `?` followed by another field. Start the
  name of a variable with a letter.
- `?*a*b*` is one global. `?*a` is a local variable named `*a`, not a global.
- `$?*a*` is the global `?*a*`, whose fields become arguments of the call around it.
  It used to be a local variable named `*a*`, and is no longer accepted as a
  parameter or in a pattern. Rename such a variable.
- `?` and `$?` are rejected as an argument, as a field of a fact, and as the name
  of a parameter, a loop variable or a fact address.
- `(& ...)`, `(| ...)` and `(~ ...)` no longer call `and`, `or` and `not`.

`(n =(+ 1 2))` is now accepted as a field or slot of an asserted fact, for the
value of the call.

A loop variable may have a colon in its name. Inside a fact query of `?x`, the body of
a loop over `?x:n` reads the loop variable and not the slot `n` of the member.

A byte order mark is skipped at the start of a file and of the text given to
`load_str`. It used to be an unexpected character. The parser functions do not skip
it: for `parse_sexprs` and `lex` it is a symbol character.

`ActionExpr::Progn` and the runtime's `RuntimeExpr::Progn` have a new field
`foreach`: whether the loop was written with that name, which its errors now use.
Snapshots do not contain it.

`InterpretErrorKind` has new variants: `ReservedName` for a relation or deftemplate
with the name of a conditional element, `FunctionName` for a call that does not start
with a symbol, `ExpectedExpression` for an operand that is none, and
`DuplicateQueryMember`. Exhaustive matches must handle them. The kind stays
`InvalidStructure` where CLIPS does not look for just a call or an operand: for a field
or slot of a fact, an action of a form such as `if`, the target of a `bind`, and a loop
bound or list such as `(5)`. `ModuleConstruct` has a
new field, `export_spans`, with the place of each export.

`interpret_constructs_with` and `interpret_action_expr_with` take a function that
tells which names are deftemplates. The lists in an asserted fact of such a name are
read as slots, so that a slot may be called `if` or `while`.

In the parser, `Token` and `Connective` lost `Colon`, `Equals` and `LeftArrow` /
`Assign`; these tokens are now `Symbol`s. A name such as `?x:n` is one
`SingleVar` atom instead of three atoms. `Token` and `Atom` have a new variant
`MultiGlobalVar` for `$?*name*`.

## Pre-1.0 recoverable notices

These cases now print the notice that CLIPS 6.30 prints on `werror`, and the
rule continues. `ferric run` and the REPL show the new lines, and a host that
treats any `werror` text as a failure sees them. The fact and focus calls were
silent before and still return the same values:

- A missing fact index prints `[PRNTUTIL1]` from `retract`, `modify`,
  `duplicate`, `fact-slot-names` and `fact-slot-value`.
- A negative index to `retract`, a negative index or wrong-type designator to a
  `fact-*` function, and an argument of `fact-index` that is not a fact address
  print `[ARGACCES5]`.
- `focus` on a missing module prints `[PRNTUTIL1]`.
- `funcall` of a function that CLIPS parses specially, such as `return`,
  `break`, `bind`, `progn`, `if` or `assert`, prints `[ARGACCES5]` and returns
  `FALSE` without evaluating its operands. `return` and `break` previously acted
  on the enclosing function or loop, `progn` ran its operands, and `bind` and
  `assert` stopped the rule. Write the call directly instead.
- `sort` with a predicate name that reaches no function, is module-qualified, or
  names a function that cannot take two arguments prints `[ARGACCES5]` and
  returns `FALSE` without evaluating the values to sort. These calls previously
  stopped the rule, except that a qualified name could sort and a predicate with
  the wrong parameter count returned `()` when there was nothing to compare.
- `funcall` with a wrong argument count for a deffunction prints `[ARGACCES4]` and
  `[MISCFUN4]` and returns `FALSE`; the same for `undefrule`, `undeffacts` and
  `ppdefrule` prints `[ARGACCES4]`. Many other built-ins now run with a count that a
  direct call rejects: `(funcall +)` is `0`. All of these previously stopped the
  rule.
- `expand$` of a value that is not a multifield is an error only if the call around it
  evaluates the argument. If `?x` is `1`, `(or TRUE (expand$ ?x))` prints `[ARGACCES5]`
  and is `TRUE`, and `(create$ (f) (expand$ ?x))` calls `f` before it fails. Both used to
  fail at once. An error inside an `expand$` that the call does not evaluate is reported
  as a diagnostic, and the rule continues.
- `load-facts` ends the file at a lexical error between two facts and returns
  `TRUE`, printing `[SCANNER1]` for an unterminated string. It previously stopped
  the rule.

- `assert-string` of a fact that CLIPS refuses when it reads it, such as one with an
  unknown function, an unknown slot or a slot given twice, prints the error and
  returns `FALSE`. Only a syntax error, a local variable or an error among the actions
  of a fact query still stops the rule.

## Pre-1.0 results that changed

- `(close NAME)` returns `FALSE`, since no file is open; it returned `TRUE`.
  `(close t)` is an error.
- `str-compare` takes a third argument, the number of bytes to compare.
- `foreach` has no `do` keyword. In `(foreach ?x ?list do ...)` the `do` is now an
  action, a symbol without effect. Only a loop without other actions returns a
  different value: `do` instead of `FALSE`.
- A top-level command that binds an undefined global, such as
  `(progn (assert (a)) (bind ?*none* 1))`, does nothing. It used to run up to the
  `bind`. In Rust, `eval_str` then returns a load error instead of an evaluation
  error.
- In a multislot or ordered pattern without a multifield, a field such as
  `:(> ?n 1)&$?y` equals a `$?y` that holds just this value. It used to match
  nothing, and `~$?y` every value. In a single-valued slot, a field that starts
  with a test or a `~` may now name a `$?` variable; it used to be rejected.
- An ordered fact may have the name of a deftemplate that its module does not see,
  also one that the host asserts, for which the current module counts. It used to be
  rejected. It belongs to a relation of that module.
- `delete$` and `replace$` with a range that is not within the multifield, and
  `insert$` at a position below 1, are errors that stop the rule (`[MULTIFUN1]`).
  They used to change the fields that exist, or none: `(delete$ (create$ a b) 1 5)`
  returned `()`. Test the length first, or take the fields to keep with `subseq$`,
  which still accepts any range.
- `fact-relation` returns the plain name of a deftemplate that was declared as
  `MODULE::name`. It used to return the qualified name, which no fact query accepts.
  Hosts still read the name of the declaration.
- A host call that takes the name of a template accepts `MODULE::name` also if the
  template was declared with its plain name, and a plain name that the current module
  sees also if the declaration has the qualifier. Both used to fail with "template not
  found". Names that worked mean the same template as before.

## Pre-1.0 retract targets

- `(retract *)` retracts every fact, including `initial-fact`, and the rule
  continues; it previously stopped the rule. The initial fact returns at the
  next reset.
- A `retract` target whose evaluation fails, or that names the protected
  initial fact, no longer keeps the later targets. They are retracted first and
  the rule then stops, as for a target of the wrong type.
- After such a target, a deffunction, a generic function, a query, a loop or a
  `progn` no longer runs in the later targets, nor in the conditions of a rule that
  they lead to, where it gives FALSE. A rule whose condition needs one is then not
  activated, even in the next run.

## Pre-1.0 void slot values

A void result supplied for a single-field slot, such as `(n (printout t ""))`,
is stored as the symbol `nil` in `assert`, `deffacts`, `modify` and `duplicate`,
as in CLIPS. It was previously an error that stopped the reset or the rule.

## Pre-1.0 void conditions

A void result is a true condition, as in CLIPS, where only the symbol `FALSE` is
false: `(if (printout t "x") then a else b)` returns `a`. `if`, `while`, `not`,
`and`, `or`, test CEs, predicate constraints, method queries and fact queries
previously treated it as false.

## Pre-1.0 method definitions

- A `defmethod` whose restrictions are identical to an existing method's now
  replaces it, as in CLIPS. It previously added a second method, normally only
  reached through `call-next-method`. An explicit index that is in use now
  replaces the method that has it, and a repeated `defgeneric` is accepted; both
  were load errors.
- Methods that do not outrank each other now run in definition order even when
  their explicit indices are out of order.
- An explicit `defmethod` index below 1 or above 2147483647 is a load error
  (`[GENRCPSR6]`), as in CLIPS. Such an index was previously accepted or
  truncated.
- `ferric_rules_parser::MethodConstruct` has a new field, `comment`, for the
  optional comment string that `defmethod` now accepts. Struct literals must add
  it.
- The parser reads an `else` without actions as `else (progn)`, as CLIPS does.
  The `else_actions` of that `ActionExpr::If` were empty.
- In `ferric_rules_runtime::functions`, `GenericRegistry::define_method`
  replaces `register_method` and `register_restricted_method`, and
  `GenericFunction::define_method` replaces `add_method` and `next_auto_index`.
  Both return an error for an indistinguishable method. The method
  `GenericFunction::methods` replaces the field of that name and
  `methods_by_precedence`; it lists the methods in dispatch order. The type
  `evaluator::MethodChain` and the field `EvalContext::method_chain` are private.

## Pre-1.0 output channel names

- `printout` and `format` to `T` write to the channel `t`, as in CLIPS. The text
  previously went to a separate channel; read `t` instead of `T`.
- The channel of `printout` in a rule may be a variable, global or call, as it
  already could in a deffunction. A computed channel previously stopped the rule.

## Pre-1.0 prompt commands

`list-focus-stack`, `agenda`, `rules`, `facts`, `run`, `load`, `undefrule`,
`undeffacts` and `ppdefrule` now do the same in rules, deffunctions, methods and
expressions, as in CLIPS (see
[Prompt commands](compatibility.md#prompt-commands)):

- Outside a rule's RHS, `undefrule`, `ppdefrule`, `rules` and `load` previously
  did nothing and returned a value, and `list-focus-stack`, `agenda`, `run` and
  `undeffacts` stopped the evaluation. All of them now act, and all but `load`
  return no value.
- An unqualified `undefrule` name means the rule in the current module or, if
  that has none, in a module it imports, and `*` means the current module's
  rules. Both previously removed matching rules of every module. Name another
  module's rule as `MODULE::name`; the `MODULE::` form that selected all of a
  module's rules is gone.
- An unknown name in `undefrule`, `undeffacts` or `ppdefrule`, an unknown module
  in `agenda`, and a file that `load` cannot open print a notice, and the rule
  continues. `undefrule` and `ppdefrule` ignored an unknown name; the others
  stopped the rule. `load` returns `FALSE` when the file or some of its
  constructs do not load, instead of stopping the rule.
- `rules` in a rule lists the current or named module's rules in definition order
  with a tally. It previously listed all modules' rules, sorted, and printed
  `(no rules)` when there were none.
- `ppdefrule *` prints the `[PRNTUTIL1]` notice of CLIPS instead of every rule.
- `(facts)` lists only facts whose template is visible in the current module;
  use `(facts *)` for all. `(agenda *)` prints the headings of modules that have
  no activations.
- `facts`, `agenda`, `list-defrules`, `list-focus-stack`, `run` and `undeffacts`
  are now built-in functions, so a deffunction with one of these names is no
  longer called. CLIPS rejects such a definition.
- `ferric run` executes the commands before one with unusable arguments, which
  previously rejected the whole file, and `(exit status)` sets the exit status.
- A module that a rule's `build` or `load` defines or selects is no longer
  current after the rule.

## Pre-1.0 current module

`focus`, an auto-focus push and the host `set_focus`/`push_focus` calls now make
the focused module current, as in CLIPS (see
[Current Module](compatibility.md#current-module)):

- After a `focus` in a rule or callable, `build`, `assert-string`, `eval`,
  computed names, construct lists and the prompt commands use the focused
  module. They previously used the rule's or callable's own module.
- `Engine::current_module()` follows the focus after `run`, `step`, `set_focus`,
  `push_focus` and a host assertion that activates an auto-focus rule. So do the
  calls that use it: `load_str` without a `defmodule`, `get_global`, `eval_str`, and
  assertions of ordered facts, which cannot have the name of a deftemplate that the
  module sees. Use module-qualified names, or focus MAIN first, to work in MAIN. The
  name of a template in a host call depends on the current module only if no
  declaration has it (see [Host values and fact handles](host-api.md)).
- A run that stops early, `step` included, pops the focuses that have nothing
  left to fire, so `get_focus_stack()` may be shorter, or empty, afterwards.
- `(return)` on the RHS of a rule also removes the topmost entry of the rule's
  module from the focus stack, so that module's other rules wait until it is
  focused again. It previously only ended the RHS. To skip the remaining actions
  without leaving the module, put them in an `if`.
- `(get-focus)` returns `FALSE` for an empty focus stack, not `MAIN`.
- An action fact query on the RHS of a rule looks up template names that it computes,
  as in `((?f (create$ a)))`, in the current module, as queries elsewhere do. It used
  the module of the rule.
- A test CE resolves a computed template or function name in the module of the
  rule, callable or `deffacts` that changed the fact, instead of its rule's
  module. Its globals are its rule's, which `ferric run` previously looked up in
  MAIN during a reset.

## Pre-1.0 loops over single values

`progn$` and `foreach` over a value that is not a multifield stop the rule, as in
CLIPS, and a literal there is a load error. The body previously ran once. Wrap
the value in `create$`.

## Pre-1.0 shell and inspection changes

The fixes for issue #413 change these command-line and inspection behaviors:

- `ferric run` still loads a construct-only file, resets, and runs it. A file
  with any top-level procedural form, including `assert`, `printout`, or
  `watch`, is now a script: its forms run in source order with no implicit
  reset or run. A script that relied on the old implicit reset/run loads its
  rules but never fires them, and still exits 0. Add explicit `(reset)` and
  `(run)` forms where the program should start.
- `ferric run` reads piped standard input when `read` or `readline` asks for a
  line, instead of ignoring it, and prints every standard logical channel to
  stdout in emission order, not only `t`. A program that never reads leaves
  its standard input unread. A read error or invalid UTF-8 prints one warning
  and then reads as end of input. Output printed before a read, such as a
  prompt, reaches stdout before the read waits for input, as in CLIPS. Hosts
  can supply the same on-demand input with `Engine::set_input_source`, and
  receive pending output before each source read with
  `Engine::set_before_input`.
- The REPL's `(save "file")` command is removed. Use
  `(save-facts "file.fct")` and `(load-facts "file.fct")`, which also work in
  rules and expressions and reload template facts with their slot names.
- `(agenda)` now prints CLIPS rows such as `0      pos: f-1`, with `*` for a
  negated condition or an empty LHS and a `For a total of N activations.`
  tally. `(agenda *)` adds module headings.
  An empty agenda prints nothing, not `(no activations)`. `(facts)` and
  `(rules)` print CLIPS listings with their tallies.
- `watch` and `unwatch` previously accepted any argument, traced nothing, and
  returned `TRUE`. They now return no value. `facts`, `rules`, and `all` trace
  assertions, retractions, and firings; the other CLIPS 6.30 watch items are
  accepted without effect. An unknown item, or a construct name that does not
  name an existing construct of the right kind, stops the evaluation.
- `load-facts` returns `FALSE` with a notice when the file cannot be opened. A
  lexical, syntax, template, value, or source-limit error in the file stops
  the enclosing evaluation (an RHS halts the run); facts loaded before it stay
  asserted. The first token that does not open a fact ends the file quietly,
  even before a later error. `save-facts` returns `FALSE` for an unknown symbol mode or a bad
  template selector, and stops the evaluation when its mode is not a symbol.
- Source `set-strategy` and `get-strategy` now work for `depth`, `breadth`,
  `lex`, and `mea`; `set-strategy` returns the previous strategy and reorders
  pending activations. An unknown strategy name writes CLIPS's `[ARGACCES5]`
  notice and keeps the current strategy. `complexity`, `simplicity`, and
  `random` are rejected.

See [Command-line evaluation and inspection](compatibility.md#command-line-evaluation-and-inspection)
for the full contract.

## Pre-1.0 Python support range

The Python binding now requires GIL-enabled CPython 3.12 through 3.15; support
for 3.9, 3.10 and 3.11 has been dropped. Host wheels are tagged `cp312-abi3`
and no longer install on older interpreters. Upgrade to CPython 3.12 or newer
before updating.

## Step 1: Check Feature Coverage

Review your CLIPS codebase for features that Ferric does not support:

**Not supported (will not compile):**
- COOL object system (`defclass`, `definstances`, `defmessage-handler`,
  `send`, `make-instance`)
- Certainty factors
- Conflict strategies: `simplicity`, `complexity`, `random`

**Partially supported:**
- Pattern nesting: up to four combined `not`/`exists`/`forall` levels are
  supported, subject to compiled-condition limits. Directly nested negations
  cancel first, and `and`/`or` groups do not count.
  Snapshot validation allows eight compiled NCC dependency levels, enough for
  every rule within the four-level source limit (each `exists` compiles to a
  double negation at most). See
  [the compatibility limits](compatibility.md#source-and-compiled-network-limits).

If your rules use only `defrule`, `deftemplate`, `deffacts`, `deffunction`,
`defglobal`, `defmodule`, `defgeneric`, and `defmethod` with standard
library functions, you are likely in the supported subset.

## Step 2: Validate with ferric check

Use the CLI to validate your files without executing:

```bash
ferric check rules.clp
```

Or with machine-readable output for CI integration:

```bash
ferric check --json rules.clp 2> errors.json
```

Fix any reported parse or compilation errors before proceeding.

## Step 3: Review Rule Patterns and Actions

### Reduce excessive nesting

A condition with more than four nested `not`, `exists` or `forall` levels does not
load. Directly nested negations cancel and need no change. Move the inner levels
of any other condition into a helper rule that maintains a fact:

```clp
;; Exceeds Ferric's four-level source limit
(not (and (a) (not (and (b) (not (and (c) (not (and (d) (not (e))))))))))

;; Within the limit, with a helper fact for `(and (d) (not (e)))`
(not (and (a) (not (and (b) (not (and (c) (not (d-without-e))))))))
```

### Use if/then/else in actions and callable bodies

The ordinary CLIPS `if`/`then`/`else` form works in rule RHS actions and callable
bodies (`deffunction` and `defmethod`). A direct `if` expression inside an LHS
`test` CE is unsupported. For example, this rule action is supported:

```clp
;; Supported in Ferric
(defrule classify
    (value ?x)
    =>
    (if (> ?x 10) then (printout t "big") else (printout t "small")))
```

To select matching rules with the condition instead, use a `test` CE:

```clp
(defrule classify-big
    (value ?x) (test (> ?x 10)) => (printout t "big" crlf))
(defrule classify-small
    (value ?x) (test (<= ?x 10)) => (printout t "small" crlf))
```

## Step 4: Review format Usage

Like CLIPS, `format` writes to its logical name and returns the formatted
string. Use `nil` when only the return value is needed:

```clp
;; Write a line and return its text.
(format t "value=%d%n" 42)

;; Format without writing, then include the result in another output call.
(printout t (format nil "value=%d" 42) crlf)
```

## Step 5: Understand Comparison Semantics

Ferric implements two distinct equality operators:

- `=` performs **numeric** equality. It coerces types: `(= 1 1.0)` is TRUE.
- `eq` performs **value** equality. It is type-sensitive: `(eq 1 1.0)` is FALSE.

This matches CLIPS semantics, but is a common source of bugs when migrating.
Use `=` for numeric comparisons and `eq` when you need exact type+value matching
(e.g., comparing symbols or strings).

## Step 6: Review Execution Effects

Fact mutation works inside deffunctions, methods, and ordinary expressions:

```clp
(deffunction record-and-double (?x)
    (assert (saw ?x))
    (* ?x 2))

(defrule compute
    (value ?x)
    =>
    (printout t (record-and-double ?x) crlf))
```

`(run)` does nothing while a run is in progress, as in CLIPS. Source `(reset)`
executes immediately, preserves output and active locals, and can reactivate
rules before the run ends. Source `(clear)` removes facts but preserves
constructs in active use. Both continue the current action sequence.

## Step 7: Review String Handling

Ferric uses byte-equality comparison with no Unicode normalization:

- ASCII content: behavior identical to CLIPS.
- Non-ASCII content: ensure inputs are normalized to a consistent form
  (e.g., NFC) before asserting.
- `sub-string` counts Unicode scalar values with one-based, inclusive positions.
  It clips starts below one and ends beyond the STRING or SYMBOL text.

## Step 8: Test Incrementally

1. Start with `ferric check` to validate syntax.
2. Run with `ferric run` and compare output to CLIPS.
3. Compare working-memory state, firing counts and observable output. Supported
   depth/breadth ordering follows activation creation chronology; LEX uses
   sorted fact recencies, specificity, and older-activation ties, while MEA
   compares the first pattern's recency before LEX.
4. Use `(declare (salience ...))` and `(focus ...)` to enforce ordering
   where side-effect order matters.

## Step 9: Embed via FFI (Optional)

If your application embeds CLIPS via its C API, Ferric provides a similar
C FFI surface. Key differences:

- Raw engines may move between OS threads; the host must serialize runtime
  calls and protect borrowed-pointer use and destruction. Per-engine error
  copies are separately synchronized. Both free entry points now have the same
  lifetime contract. The legacy thread-violation error code is reserved but
  never returned.
- Error handling uses return codes plus synchronized error channels. A failure
  involving a validated raw-engine handle updates both its per-engine snapshot
  and the calling thread's global fallback; pre-handle failures update only
  global state.
- Prefer `ferric_engine_get_output_copy` for captured output. The legacy
  `ferric_engine_get_output` pointer is an engine-owned, per-channel snapshot:
  another engine cannot invalidate it, but a later borrowed read for the same
  engine/channel can replace it; output clear/reset operations and engine
  destruction invalidate the relevant snapshot.
- Include `ferric.h` and link against the Ferric shared library.

See [compatibility.md](compatibility.md) Section 16.13 for the full FFI
contract.

Python `Engine` ordinary operations now serialize across threads. Code that
previously expected a `wrong thread` exception should use the normal result
or operation error; a closed engine reports `engine has been closed` on every
thread. `halt()` still cancels only an active run, and `close()` remains an
idempotent destruction barrier. A `halt()` or `close()` that arrives after the
last firing of an explicit `limit`, or during `run(limit=0)`, no longer changes
the result: the run returns `LIMIT_REACHED` rather than `HALT_REQUESTED`, as the
TypeScript and Swift bindings do, and as Go does for positive limits (a zero
limit means unlimited there). The same holds when the last allowed firing itself
calls `(halt)`: `run(limit=1)` of such a rule returns `LIMIT_REACHED` and leaves
`is_halted` set, as in every other binding. Same-engine reentry during Python conversion is
explicitly rejected. This pre-1.0 change removes the creator-thread
requirement without adding an asynchronous operation queue.

Go `Engine` now serializes its complete native operation and diagnostic-copy
window internally, so callers may use it from different goroutines without a
lifetime `runtime.LockOSThread`. Constructors pin temporarily for thread-local
error retrieval. `Halt` queues behind an active operation; use a cancelable
run context for active-run cancellation.

Pre-1.0 breaking changes to the Go binding (September 2026): the package is
now just the core `Engine`. `PinnedEngine`, `Coordinator`, `Manager`,
`NewManager`, `Manager.Evaluate`/`EvaluateNative`, the `Wire*` types and
conversion helpers, `PanicError`, the `WithLogger`/`WithTracerProvider`/
`WithMeterProvider` observability options, and the `bindings/go/temporal`
package were removed, along with their OpenTelemetry and Temporal module
dependencies. Share one `Engine` across goroutines, or create one per
goroutine for parallel work, and wrap it in your own queue or activity if you
need one. `Engine.Clear` now returns an `error` (including `ErrEngineClosed`)
instead of discarding it. `Engine.Step` now returns `(bool, error)`, reporting
whether a rule fired; the `FiredRule` type was removed because its `RuleName`
was never populated.

`NewEngine(WithSource(...))` now returns the same error types and codes as
`Engine.Load` and `Engine.Reset`: `*ParseError` for a syntax error,
`*CompileError` for a construct that does not compile, and `*RuntimeError` when
the first reset fails. Before, every failure was a `*ParseError` with code 0.

In the Node package, `JSON.stringify` now writes `FerricSymbol`,
`FerricInstanceName` and `FerricFactAddress` as tagged objects, such as
`{"__type":"FerricSymbol","value":"red"}`, instead of `{}`. `assertFact` and
`assertTemplate` accept a parsed symbol or instance name; a fact address stays
output only. In TypeScript, the instance types of the three classes, and so the
members of `ClipsValue` that describe them, now require `toJSON()`. Code that
implements or mocks one of these types must add it, or use the class.

---

## Common Gotchas

| Gotcha | Detail |
|--------|--------|
| `=` vs `eq` | `=` is numeric (coerces types); `eq` is value+type sensitive |
| `format` writes and returns | Use `nil` to format a string without also writing it |
| `sub-string` positions | One-based, inclusive Unicode scalar positions; bounds clip to the text |
| Function bodies can mutate facts | Effects complete immediately; earlier effects survive a later evaluation error |
| `run` from RHS is a no-op | `(run)` inside a rule action does nothing |
| Source `reset`/`clear` continue execution | Reset immediately restores working state; clear removes facts and retains active constructs |
| LHS guards belong in patterns/tests | Use RHS `if/then/else` for action control; use `(test ...)` CEs for match-time guards |
| Activation order | Depth/breadth compare activation chronology; LEX/MEA compare fact recencies and specificity before older-activation ties |

---

## Quick Reference: CLIPS to Ferric

| CLIPS Feature | Ferric Status |
|---------------|---------------|
| `defrule` | Supported |
| `deftemplate` | Supported |
| `deffacts` | Supported |
| `deffunction` | Supported (bodies may assert, retract, modify, duplicate, halt, focus, reset and clear, and run action queries) |
| `defglobal` | Supported |
| `defmodule` | Supported |
| `defgeneric` / `defmethod` | Supported (bodies may assert, retract, modify, duplicate, halt, focus, reset and clear, and run action queries) |
| `assert` / `retract` / `modify` / `duplicate` | Supported |
| `printout` / `format` / `read` / `readline` | Supported |
| `not` / `exists` / `forall` / `test` | Supported within the four-level source nesting limit above |
| Salience | Supported |
| Focus stack | Supported |
| Depth / Breadth | Supported |
| LEX / MEA | Supported through host configuration; source strategy commands remain unsupported |
| `defclass` / COOL | Not supported |
| `if` / `then` / `else` | Supported in rule RHS actions and callable bodies; direct use in `test` CEs is unsupported |
| Certainty factors | Not supported |

## Template constraints and computed defaults

Parser `SlotDefinition` struct literals now require a `constraints` field;
use `SlotConstraints::default()` when unconstrained. `DefaultValue` has new
`Expressions(Vec<ActionExpr>)` and `Dynamic(Vec<ActionExpr>)` variants;
exhaustive consumers must handle them without treating dynamic expressions
as definition-time values.

A default of a single-field slot that is not one value, such as `(default)`,
`(default 1 2)` or `(default (create$ 1))`, is now found by the loader and no longer by
the parser. It is a `LoadError::Compile` instead of a `LoadError::Interpret`, and a
compile error instead of a parse error in the bindings. The parser returns such a
default as `DefaultValue::Expressions` or `DefaultValue::Dynamic`.

Ferric retains primitive `(type ...)` unions, `allowed-symbols`,
`allowed-strings`, `allowed-lexemes`, `allowed-integers`, `allowed-floats`,
`allowed-numbers`, `allowed-values`, numeric `range`, and multislot
`cardinality`. Category-specific allowed lists constrain only their value
kinds; `(allowed-integers 1)` still permits symbols unless a type restriction
excludes them. Integer and float allowed values remain distinct. Conflicting
facets fail at load time. Class constraints (`allowed-classes` and
`allowed-instance-names`) remain unsupported.

Static `(default ...)` expressions evaluate once during template definition.
`(default-dynamic ...)` evaluates for each omitted slot on each assertion,
including host assertions and `load-facts`. Supplied values skip defaults;
`modify` and `duplicate` retain omitted values. Dynamic defaults resolve
callables in the template's module and direct global references in the
assertion caller's module. Slot evaluation follows declaration order.
`?DERIVE` selects a constraint-valid value; multislot minimum cardinality can
produce a nonempty default. `?NONE` requires an explicit value. Automatically
expanded defaults are limited to 1,000,000 fields and 32 MiB estimated storage.

Known invalid literal assertions, LHS constraints and defaults reject the
construct before installation. Runtime assertions, `modify`, `duplicate`,
and host template assertions validate complete values before publishing the
fact. This remains intentionally stricter than CLIPS 6.30's default `FALSE`
dynamic-constraint setting. A failed `modify` leaves the original fact intact;
a failed RHS action produces a diagnostic and stops that RHS. Effects from
expressions evaluated before an error remain visible.

`FACT-ADDRESS` and `INSTANCE-NAME` values and constraints are supported; a
derived `FACT-ADDRESS` default is `<Dummy Fact>`. `INSTANCE-ADDRESS` and
instance-class type declarations are rejected because the supported value model
has no corresponding tagged value. External-address slots still require
`(default ?NONE)` or an explicit valid value because Ferric does not
manufacture host identity tokens. For the few
CLIPS 6.30 derivation cases that produce a value violating their own constraint,
Ferric chooses a valid default; see [compatibility.md](compatibility.md).

## September 2026 embedding API changes

- Rust assertions accept engine-scoped host values and opaque `FactHandle`s.
  Use `engine.symbol_value`, `HostValue::multifield`, named template slots, and
  `()` for empty fields. Raw core symbols cannot be used as portable input.
  Re-query fact handles after reset or restore; persist application IDs in facts.
  See [host-api.md](host-api.md).
- Snapshots use a bounded, versioned envelope (schema 26); CBOR is recommended
  and is the default for CLI, TypeScript, Python and Swift consumers. Legacy
  unversioned, schema-1, schema-2, schema-3, schema-4, schema-5, schema-6,
  schema-7, schema-8, schema-9, schema-10, schema-11, schema-12, schema-13,
  schema-14, schema-15, schema-16, schema-17, schema-18, schema-19, schema-20,
  schema-21, schema-22, schema-23, schema-24 and schema-25 snapshots are rejected
  explicitly.
  Export durable application data through the producing version before upgrading; see
  [snapshots.md](snapshots.md).
- Python plain `str` now means a CLIPS string. Use `ferric.Symbol` for symbols.
  Typed strings and symbols compare distinctly from each other and plain strings.
  Python `None`, Node `null`, and Swift `.void` cannot be stored in facts.
  Use an explicit application sentinel instead. Unsupported external values
  produce errors rather than null conversions. Owned Python fact values remain
  readable after closing their source engine and can be asserted into another
  engine, which interns symbol text into its own symbol table.
- Node requires version 22 or newer. Integers and fact IDs use `bigint` when they
  exceed safe-number precision; run counts accept exact safe integers. Closing a
  worker, handle or pool waits for supported native work and cleanup to finish.
- Requested callable depth remains configurable and persists, while actual
  evaluation is capped at 32 calls and 64 expression frames. Excessive recursive
  work returns an action diagnostic; deeply nested definitions are rejected.
- Go source imports use `github.com/plx/ferric-rules/bindings/go`. Engine
  operations serialize across goroutines; the worker/pool APIs were removed.
  Swift's local package uses Swift 6, macOS 15 or iOS 18, with asynchronous native
  work and owned results. Swift `run()` now checks task cancellation and host
  `halt()` between native chunks, returning partial progress as `.haltRequested`.
  Close stops the active run and rejects queued runs before cleanup. These
  wrapper outcomes do not set the native halt flag; see the
  [Swift lifecycle contract](../bindings/swift/README.md#ownership-and-concurrency)
  for precedence and cooperative limits.
- The `ferric-rules-pinned` crate and the `ferric_pinned_*` C API are removed.
  They only worked around the old thread-affine engine; `Engine` is now
  `Send + Sync`, so move it to the thread that should run it or wrap it in your
  own worker. The no-op `Engine::check_thread_affinity` and
  `Engine::move_to_current_thread` shims and `EngineError::WrongThread` are
  gone too. In C, `FERRIC_ERROR_THREAD_VIOLATION` (2) stays defined but is
  never returned, and the former pinned error codes 11-15 are retired and will
  not be reused.
