# Where CLIPS compatibility constrains optimization

**Status.** Design considerations for a future review. Ferric's
[current compatibility contract](compatibility.md) still applies. There is no
new execution mode, configuration switch or change to the meaning of a rule.
[Issue #588](https://github.com/plx/ferric-rules/issues/588) tracks the decision
to revisit these questions after the expression interpreter pilot.

Ferric is a Rust rule engine that aims to run CLIPS programs. A rule's
conditions select facts and its actions can change the facts that other rules
see. The engine can end two runs with identical facts and still give its
caller different answers. A condition may have printed a line, a module may have
acquired focus, or the next call to `random` may return a different number.
The most useful question for an optimization is **which intermediate events
can a program observe?**

Ferric uses CLIPS 6.30 as an independent reference. A known difference can be
defensible. An unexplained difference is a defect in our understanding.
Ferric already [evaluates some conditions logically](compatibility.md#clips-630-condition-defects)
where the reference loses a variable correlation. It also
[clears old working memory in bulk](compatibility.md#clearing-working-memory),
which can change focus, condition evaluation and randomness during reset.
The corpus records these differences so that even a change back toward CLIPS
is visible to reviewers.

## One firing, two histories

Consider this program with the default conflict strategy.

```clips
(deffacts start (status pending) (watching))

(defrule replace-status
  ?old <- (status pending)
  =>
  (retract ?old)
  (assert (status complete)))

(defrule missing-status
  (watching)
  (not (status ?))
  =>
  (printout t "missing" crlf))

(reset)
(seed 42)
(run)
(printout t (random) crlf)
```

An *activation* is a match waiting on the agenda to fire. Retraction makes
`missing-status` eligible. The following assertion cancels that activation
before the engine can fire it. The rule never prints `missing`. Nevertheless,
CLIPS takes a random draw when it creates an activation, even under the depth
strategy. Seeding after reset isolates the draw consumed during replacement.

A matcher that sees only the final state could skip the creation and
cancellation. It would leave the same status fact and produce the same rule
output, yet the explicit `random` call would use a different position in the
stream. Add auto-focus or a test with an effect and even the next rule to fire
can change. See [activation draws](compatibility.md#dynamic-source-randomness-and-time)
and [the reset example in #529](https://github.com/plx/ferric-rules/issues/529).

This distinction separates three kinds of work.

| Kind | Example | What justifies it |
| --- | --- | --- |
| Change the representation | Delay constructing a fact address until the value escapes a query. | Preserve identity, order, errors and every other observation. |
| Prove an optimization applies | Hoist a comparison that reads only a stable outer binding. | Prove it is safe for this expression and keep ordinary execution elsewhere. |
| Change the contract | Only let explicit application calls consume the application random stream. | Specify the different answer and show why applications benefit enough to accept it. |

Only the last case calls for a deliberate divergence. A faster representation
or a stronger proof may make the proposed language change unnecessary.

## Three opportunities worth examining first

### Make the dependencies of conditions explicit

A rule's left-hand side determines which combinations of facts match. A test
such as `(test (eligible ?id ?balance))` looks like a function of two values.
The function can also consult a mutable global, query working memory, read the
clock, draw a random value, write output or fail. A single-pattern constraint
can run as a fact enters the network. A test after a join runs when a partial
match reaches it. A later update to a queried relation does not by itself
reevaluate an existing test. Moving the call can change what it sees.

For a predicate that depends only on its inputs, a matcher could evaluate it
once per distinct input, push it closer to the fact that supplies those inputs,
or share the result across rules. Three separate questions matter.

- **Effects.** Can another part of the program tell how many times it ran?
- **Stability.** Could the same arguments produce a different answer before
  the cached result is reused?
- **Failure.** Can evaluating it earlier expose an error on a path that used
  to skip it?

For example, given numeric inputs, `(and (<> ?d 0) (> (/ ?n ?d) 2))` protects
the division. A pure division can still fail. Moving it ahead of the guard
would change behavior. A method restriction that prints before a later
argument fails its type test presents the opposite problem. Even eliminating
a candidate known to lose can suppress output.

Conservative analysis can already identify safe cases. A stronger future
contract could require designated match predicates to be deterministic,
effect-free and defined for their admitted inputs. It would need to say what
happens when the compiler cannot establish those properties. Silently caching
a stateful test would be particularly difficult to diagnose.

### Define order independently of the matching network

Ferric's incremental matcher, Rete, stores partial matches as facts arrive.
Rules can share their leading conditions. Under depth and breadth, the order
in which a shared join visits its successors influences which equal-salience
activation fires first. Retraction, blocker history and adding a rule over
existing facts can also affect that order. The
[activation ordering contract](compatibility.md#activation-ordering-contract)
describes the covered cases and existing limits on replay across engines.

A possible alternative would preserve module focus, explicit salience and the
chosen strategy's priorities, then define ties in terms of logical events and
stable data. For example, depth and breadth could order update events by age,
then order matches from the same event by rule definition, source-ordered fact
timestamps and multifield partition. LEX and MEA would retain their recency
and specificity comparisons. A complete rule would also have to cover
reactivation, late installation, strategy changes and snapshot restore.
Determinism alone does not imply agreement with CLIPS.

Why care about a tie? Consider these positive conditions in source order.

```clips
(person ?a)
(person ?b)
(connection ?a ?b)
```

With `N` people a literal left-to-right plan can build `N²` pairs before it
checks for a connection. With unique person IDs and a sparse connection
relation, starting from the edges and looking up their endpoints can avoid
that intermediate product. The logical tuples can be identical while the
engine discovers them in a different order. Preserving the original order
may require additional bookkeeping or sorting. An explicit ordering rule
would let the planner compare those costs with the savings from indexed
joins, shared prefixes or deferred construction of matches.

The simplified Manners benchmark illustrates the risk. Two eligible guests
can compete for the same next seat. Seating one retracts the count fact that
made both eligible. A different tie can change the rest of the seating.
A valid seating is a useful invariant. It cannot prove that two engines made
the same decisions. Compare the pending agenda and chosen guest at each step.

### Separate fixed definitions from mutable engine state

An embedding application may load a rule set once and run many independent
sessions. If definitions remain fixed, a compiler can resolve callable IDs,
module visibility, global slot numbers, template offsets and method candidate
lists ahead of time. The value of a global is still mutable. A method's
restriction query may still have to run on every dispatch.

An immutable program could share definitions, constants, instructions and
Rete topology. Each session would own its facts, identities, partial matches,
agenda, globals, random state and I/O. Sharing requires an explicit account of
symbol ownership. A numeric ID interned in one engine cannot simply be read
against another engine's symbol table.

First compare against ordinary dynamic definitions with correct cache
invalidation. A genuine change in semantics would arise if a session pinned
a definition generation and rejected or deferred a `build`, `load` or
redefinition that CLIPS would make visible immediately. Measure first use,
repeated calls, startup and memory across many sessions. Include a program
that replaces a callable between two uses to make the distinction observable.

## Other choices and their costs

### Observe a batch of updates at a defined boundary

A matcher could propagate the net change from a group of assertions and
retractions. This could cut work on churn and replacement-heavy programs,
especially when most new activations would be cancelled. The opening example
shows why treating every rule body as an indivisible batch is unsafe.

A defensible boundary would specify what an intervening fact query, agenda
inspection, nested evaluation or host callback can see. It would also specify
what remains if a later action fails. A replacement with identical fields
can still create a new identity and recency. Combining updates must account
for both. Separating application randomness from activation creation removes
one constraint on batching, but leaves focus changes, condition effects and
activation history observable.

### Treat support as a logical relation

For `(not (blocked ?id))` a keyed count of zero admits the match. For
`(exists (transaction ?id))` a positive count admits it. With stable equality
keys, many partial matches could share the count and only a transition across
zero would require downstream work. Similar sharing might reduce the cost of
large groups of siblings that get withdrawn together.

Ferric already avoids recording every possible supporting fact for each
parent. The harder question is whether it can discard **which** fact decided
the condition and **when** a replacement was considered. Under the
[current rules](compatibility.md#test-ces-after-a-negated-or-existential-condition),
a test that failed when a candidate arrived need not run again when a global
changes. Recomputing logical truth from the current facts can create a new
activation. Compare the sequence of releases and reactivations after deleting
successive blockers. Measure frequently updated keys as well as heavily
shared ones, since maintaining a count can cost more than finding one witness.

### Fix query membership at entry

An [immediate fact query](compatibility.md#fact-query-expressions) can visit
facts its body asserts. Retracting the last fact and then appending another
can end that traversal, while appending first can keep it going. A fixed
selection could avoid maintaining live successor positions and could make
batch selection or indexed joins cheaper.

A snapshot of IDs answers who was present at entry. It does not answer
whether a removed member is skipped, whether its old fields remain readable,
or whether a later update through its address is valid. Existing delayed
queries already select tuples before running their bodies. Compare that
behavior and the cost of capturing a large selection against a live scan
that stops after one hit. Optimize read-only queries under the current
contract first.

### Shorten the lifetime of removed facts

CLIPS can use a removed fact's fields in `(retract ?f) (modify ?f (n 2))`.
Ferric already [bounds how long it retains those values](compatibility.md#fact-addresses).
Invalidating the address for writes immediately could reduce retention and
simplify reclamation. A program that needs those values could copy fields
before retraction. Reads by a delayed query are a separate decision. No
version of this proposal permits a stale address to designate a new occupant
of the same storage slot.

### Define failure and resource accounting explicitly

An index might answer an existence query with a few probes where nested
iteration would consume thousands of visits. Preserving the logical visit
count can be cheap when the number of skipped prefixes is known. A budget
based on work performed instead could let a previously interrupted query
finish, or make the failure point depend on the plan. Account for building
the index, temporary memory, partial matches and multifield split attempts.
Keep effective bounds even when a faster algorithm changes the units.

Stopping at the first failed operand could also simplify control flow, but
CLIPS can process subsequent targets of a `retract` after an earlier error.
That difference changes the facts left for the next run. Any benefit here
would have to outweigh the cost to applications that recover from errors.
See [RHS evaluation errors](compatibility.md#rhs-evaluation-errors).

## What the expression VM can preserve

The proposed [expression virtual machine](https://github.com/plx/ferric-rules/issues/576)
(VM) would compile expressions and procedural bodies into instructions. Its
pilot can keep these choices open while targeting the existing semantics.
The useful separation is between **what the compiler knows** and **what an
execution contract permits it to change**.

- The compiler can identify input slots, reads of mutable state, possible
  effects and failures, and the source location of a call. Unknown calls
  require conservative treatment. An assumption about a definition needs a
  lifetime and an invalidation rule.
- Instructions can distinguish a resolved call from dynamic lookup and
  represent short-circuiting with explicit branches. A failed type guard
  must use operands already evaluated exactly once. Retrying an expression
  that printed, bound a value or changed a fact would repeat the effect.
- The matcher decides join order, propagation, support and activation
  visibility. The VM can invoke engine operations and communicate expression
  dependencies. Bytecode alone cannot make an intermediate activation
  unobservable.
- Keep instruction data private and separate from invocation state. Preserve
  source locations and logical depth and budget checks. Rebuild derived code
  from validated definitions on restore. If a future contract changes an
  assumption, cached code and snapshots need a way to reject or rebuild
  incompatible state without silently changing the meaning of a saved run.

None of this requires a second evaluator, public instruction format, general
effect analysis or selectable behavior in the pilot. The same boundaries
are useful if Ferric keeps its current evaluator.

## Which workloads would distinguish the alternatives?

The [performance epic](https://github.com/plx/ferric-rules/issues/562) identifies
existing workloads. The following are hypotheses about what to measure.
No speedup from changing semantics has been established.

| Workload | Useful comparison | Observation at risk |
| --- | --- | --- |
| Manners and wide joins | Reorder selective joins and count intermediate matches. | Which activation wins a tie and which guest is seated. |
| Churn and reset | Compare per-update propagation with a batch. | Focus, errors and random draws from cancelled matches. |
| Negation and existence | Compare a shared count with tracking a particular witness. | Which waiting matches are released and in what order. |
| Fact queries | Compare live traversal, capture at entry and indexed selection. | Membership and order after a mutation. |
| Generic methods and functions | Compare guarded dispatch with fixed definitions across repeated calls. | Visibility of replacements and effects of restriction queries. |

Use straight-line arithmetic and counted loops as controls. Better instructions
can speed them up while preserving exactly what a program computes.

## How to judge a proposed difference

Start with the strongest implementation that preserves current behavior.
For example, improving fact traversal and reusing callable layouts can help
without changing the meaning of a query or a function. Compare one proposed
difference at a time against that baseline.

1. **Show the distinction.** Give a minimal program, the pinned CLIPS 6.30
   result, current Ferric result and proposed result. Name the observation
   that changes, the applications affected and the behavior they can rely on.
2. **Test both answers.** Retain the independent CLIPS golden. Assert the
   intended Ferric outcome separately, including the exact change allowed.
   Check negative controls where the difference must disappear. Exercise
   step and resume, reset and snapshot restore. Preserve unrelated checks on
   firing order, fact identities, focus, output, errors and random draws.
   The [assessment oracles](compatibility-assessment.md) distinguish an
   accepted gap from a conformance pass.
3. **Measure the reason to change.** Follow the
   [measurement protocol](../benches/PROTOCOL.md). Compare release builds on
   the same machine and inputs, including cold setup, repeated execution,
   memory and an unfavorable workload. For batching, count activations
   created and cancelled. For join planning, measure peak partial matches.
   Report benefits that depend on different semantics separately from
   equivalent-work speedups over CLIPS.
4. **Keep the decision narrow.** Specify how existing applications can keep
   their behavior and how a reviewer can detect unintended drift. Preserve
   numeric and string meaning, binding and scope, explicit salience and focus,
   short-circuiting, fact identity, resource protection and deterministic
   restore. A change to any of these would need its own justification.

If the gain disappears when setup is counted, or an equivalent optimization
gets close enough, keep the current contract. The point of documenting the
alternative is to make that comparison possible.
