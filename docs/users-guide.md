# Ferric User's Guide

This guide shows how to embed **ferric-rules** in a Rust application, starting
from a minimal rule set and building up through the CLIPS features you are
likely to reach for: templates, negation and existential patterns, salience,
`deffunction` and `defgeneric`, `defglobal`, and multi-module rule packs with
a focus stack. Each section shows both the CLIPS-side definition and the Rust
code that drives it.

This document is a practical guide, not a reference. For the full surface see:

- [`compatibility.md`](compatibility.md) — CLIPS feature compatibility matrix.
- [`migration.md`](migration.md) — CLIPS → ferric-rules migration notes.
- [`project-overview.md`](project-overview.md) — where things live in the
  workspace.

---

## 1. How ferric-rules fits in your app

A ferric-rules `Engine` is a self-contained forward-chaining production
system. You load CLIPS source into it once, and at runtime:

1. **Assert** facts that describe the current situation (user state, sensor
   readings, parsed requests, whatever your domain calls for).
2. **Run** the engine. It matches the asserted facts against the rules you
   loaded, fires them in priority order, and records their effects: new
   facts, modified facts, printed output, updated globals, module focus
   changes.
3. **Read** the results — either by pulling facts back out of working memory
   or by reading captured `printout` channels.

Each Rust `Engine` is `Send + Sync`: ownership can move between threads, and
shared reads are supported. Mutation requires exclusive access; serialize host
operations when sharing an engine. Create one per decision context (per session,
per request, per worker) or reset and reuse. See the [host contract](host-api.md)
for the ownership of values and fact handles.

The facade crate re-exports the runtime, parser, and core APIs. The crates are
not published to crates.io yet; use the GitHub source dependency:

```toml
# Cargo.toml
[dependencies]
ferric-rules = { git = "https://github.com/plx/ferric-rules" }
```

```rust
use ferric_rules::runtime::{Engine, EngineConfig, RunLimit};
```

The equivalent Cargo command is
`cargo add --git https://github.com/plx/ferric-rules ferric-rules`. Commit your
application's `Cargo.lock` to retain the resolved revision, or add a `rev` to
the dependency to pin a specific commit.

If you need engine serialization (see §13), turn on the `serde` feature:

```toml
ferric-rules = { git = "https://github.com/plx/ferric-rules", features = ["serde"] }
```

---

## 2. A minimal embedding

_Runnable example: [`examples/users-guide/01-minimal-embedding/`](../examples/users-guide/01-minimal-embedding/)._

Here is the smallest useful program: one rule, one fact, one printout.

<!-- example: 01-minimal-embedding/src/main.rs -->
```rust
use ferric_rules::runtime::{Engine, RunLimit};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut engine = Engine::with_rules(
        r#"
        (defrule greet
            (user ?name)
            =>
            (printout t "Hello, " ?name "!" crlf))
    "#,
    )?;

    engine.assert_ordered_symbol("user", "Alice")?;
    engine.run(RunLimit::Unlimited)?;

    assert_eq!(engine.get_output("t"), Some("Hello, Alice!\n"));
    Ok(())
}
```

A few things are worth noticing:

- `Engine::with_rules` is the one-line constructor: it parses the source,
  compiles it into the Rete network, and returns an engine ready to use.
  It applies `(reset)`, so `(initial-fact)` and any `deffacts` groups are
  already asserted by the time it returns.
- `assert_ordered_symbol("user", "Alice")` is a convenience for the common
  "relation with a single symbol field" case. The longer form,
  `engine.assert_ordered("user", fields)`, takes anything that converts
  into a field list: a `Vec<Value>`, a single primitive (`i64`, `f64`), a
  `Symbol`, or a `FerricString`.
- `RunLimit::Unlimited` runs until the agenda drains. `RunLimit::Count(n)`
  caps the run at `n` firings — useful when you need bounded execution in
  a request handler.
- `get_output("t")` returns whatever rules wrote to the standard output
  channel (`t` in CLIPS). If nothing was written, it returns `None`.

---

## 3. Ordered facts vs. template facts

_Runnable example: [`examples/users-guide/02-ordered-vs-template/`](../examples/users-guide/02-ordered-vs-template/)._

CLIPS has two kinds of facts. Ferric supports both.

**Ordered facts** are positional. They are the right choice for transient
flags, simple tuples, and anything where the shape is stable and the name
makes the meaning obvious:

```clips
(color red)
(reading temperature 72.4)
(pair 1 2 3)
```

**Template facts** have named slots. Use them when the shape is more than a
couple of fields, when fields have defaults, or when you expect to `modify`
them later:

<!-- example: 02-ordered-vs-template/rules/people.clp -->
```clips
(deftemplate person
    (slot name)
    (slot age (default 0))
    (multislot hobbies))
```

From Rust, template facts can be built by name:

<!-- example: 02-ordered-vs-template/src/main.rs -->
```rust
fn assert_person(engine: &mut Engine, name: &str, age: i64) -> anyhow::Result<()> {
    let name_sym = engine.symbol_value(name)?;
    engine.assert_template(
        "person",
        &["name", "age"],
        vec![name_sym, Value::Integer(age).into()],
    )?;
    Ok(())
}
```

Unspecified slots use their declared defaults. `(default (+ 1 2))` evaluates
once when the template is defined; `(default-dynamic (gensym*))` evaluates
for each assertion that omits that slot. Supplied slots skip their defaults,
and `modify`/`duplicate` preserve existing values in omitted slots. Fields and
defaults evaluate in slot declaration order.

Templates can constrain types, allowed values, numeric ranges and multislot
lengths, for example `(slot age (type INTEGER) (range 0 150))` or
`(multislot labels (allowed-symbols red green) (cardinality 1 3))`.
`?DERIVE` (also the implicit default) chooses values satisfying these
constraints; a multislot repeats its derived value to its minimum length.
`(default ?NONE)` requires callers to supply the slot. Known invalid literals
fail at load time; computed values are checked before the fact is published.
See [template constraint compatibility](compatibility.md#163-deftemplates) for details and
allocation limits on automatically expanded defaults.

Fact duplication is disabled by default, matching CLIPS. Reasserting the same
ordered relation and fields—or the same template and fully resolved slot
values—returns the existing fact ID through the convenience assertion APIs and
does not create another activation. Use the detailed result when the
distinction matters:

```rust
use ferric_rules::runtime::FactAssertionResult;

match engine.assert_ordered_with_result("color", color_value)? {
    FactAssertionResult::Asserted(id) => println!("created {id:?}"),
    FactAssertionResult::Duplicate(id) => println!("already present as {id:?}"),
}
```

You can opt into duplicates with `engine.set_fact_duplication(true)` or
`(set-fact-duplication TRUE)`. The setter returns the previous setting, and
the policy survives reset and serialization.

Rules can also assert template facts with named slots:
`(assert (person (name Alice) (age 30)))`. Omitted slots use their declared
defaults, and slot names, types and cardinality are validated.

Partial patterns let rules match on just the slots they care about, which
is usually what you want:

<!-- example: 02-ordered-vs-template/rules/people.clp -->
```clips
(defrule adult
    (person (name ?n) (age ?a))
    (test (>= ?a 18))
    =>
    (printout t ?n " is an adult" crlf))
```

---

## 4. Priority and mutual exclusion: salience + guard facts

_Runnable example: [`examples/users-guide/03-salience-and-guards/`](../examples/users-guide/03-salience-and-guards/)._

Salience is the primary knob for rule priority. Higher salience wins, and
within a salience tier the active conflict-resolution strategy decides
(Depth by default — most recent activations fire first).

A common idiom is *priority-ordered suppression*: you have several
candidate actions, you want exactly one, and the rules that "win" assert a
guard fact that disqualifies the others. The mobile-engagement ruleset in
the README is a worked example of this pattern. A small version:

<!-- example: 03-salience-and-guards/rules/alerts.clp -->
```clips
(defrule alarm-on-fire
    (declare (salience 100))
    (sensor smoke high)
    (not (decision-made))
    =>
    (assert (alert evacuate))
    (assert (decision-made)))

(defrule warn-on-heat
    (declare (salience 50))
    (sensor temperature ?t)
    (test (> ?t 90))
    (not (decision-made))
    =>
    (assert (alert high-temp))
    (assert (decision-made)))

(defrule monitor
    (declare (salience 10))
    (initial-fact)
    (not (decision-made))
    =>
    (assert (alert none))
    (assert (decision-made)))
```

The `(initial-fact)` anchor in `monitor` is load-bearing: a rule whose only
positive condition is a `(not ...)` needs an explicit anchor to fire under
ferric. `(initial-fact)` is asserted automatically on every `(reset)`.

From the host side you assert your sensor readings, run, and inspect
working memory for the `(alert ...)` fact:

<!-- example: 03-salience-and-guards/src/main.rs -->
```rust
fn classify(engine: &mut Engine, smoke: &str, temperature: f64) -> anyhow::Result<Option<String>> {
    engine.reset()?;

    let smoke_kind = engine.symbol_value("smoke")?;
    let smoke_level = engine.symbol_value(smoke)?;
    engine.assert_ordered("sensor", vec![smoke_kind, smoke_level])?;

    let temp_kind = engine.symbol_value("temperature")?;
    engine.assert_ordered("sensor", vec![temp_kind, Value::Float(temperature).into()])?;

    engine.run(RunLimit::Unlimited)?;

    for (_, fact) in engine.find_facts("alert")? {
        if let ferric_rules::core::Fact::Ordered(of) = fact {
            if let Some(Value::Symbol(sym)) = of.fields.first() {
                if let Some(name) = engine.resolve_core_symbol(*sym) {
                    return Ok(Some(name.to_string()));
                }
            }
        }
    }
    Ok(None)
}
```

Two points about this shape:

- `engine.reset()` is the usual "clean slate" between decisions. It clears
  captured output and action diagnostics, retracts user facts, evaluates each
  global's initial value expression again, and re-asserts `(initial-fact)` and
  any `deffacts` groups. What those expressions print is captured after the
  earlier output is cleared.
- `find_facts("alert")` is a read-only lookup by *ordered-fact* relation
  name. It does not intern the symbol, so a missing relation just returns
  an empty vector. It covers the relations of that name in all
  [modules](#9-modules-and-focus-stacks), `find_facts("A::alert")` only that
  of module `A`. (Template facts aren't returned by `find_facts`; iterate
  `engine.facts()` and filter by `template_name_by_id` for those.)

---

## 5. Negation, existentials, and the pattern menagerie

_Runnable example: [`examples/users-guide/04-pattern-menagerie/`](../examples/users-guide/04-pattern-menagerie/)._

Ferric supports the CLIPS pattern connectives you are likely to need:
`not`, `exists`, `forall`, NCC (negated conjunction via `(not (and ...))`),
and constraint connectives (`&`, `|`, `~`) inside patterns. A compact tour:

<!-- example: 04-pattern-menagerie/rules/menagerie.clp -->
```clips
(deftemplate task (slot id) (slot done (default FALSE)))
(deftemplate ticket (slot severity) (slot status))

;; not — fires when nothing matches
(defrule report-no-tasks
    (start)
    (not (task))
    =>
    (printout t "queue is empty" crlf))

;; exists — fires once when at least one match exists
(defrule have-work
    (exists (task (done FALSE)))
    =>
    (printout t "work pending" crlf))

;; forall — fires when every task is done (vacuously true when none exist)
(defrule all-complete
    (ready)
    (forall (task (id ?i)) (task (id ?i) (done TRUE)))
    =>
    (printout t "everything done" crlf))

;; NCC — negate a conjunction
(defrule no-pending-deadline
    (now)
    (not (and (task (id ?i)) (deadline ?i)))
    =>
    (printout t "no pending deadlines" crlf))

;; constraint connectives inside a pattern
(defrule escalate
    (ticket (severity ~low) (status open|in-progress))
    =>
    (printout t "needs attention" crlf))
```

A few rules of thumb:

- `forall (P) (Q)` is "for every P, some Q." If there are no P facts, it is
  vacuously true. That usually matches what you want for "all tasks
  complete," but read the logic carefully before wiring it up.
- Up to four combined `not`/`exists`/`forall` levels are supported along
  each pattern path, and `and`/`or` groups nest freely inside each other and
  inside all three. A `(not (and ...))` may mix fact patterns with `test` CEs, and
  `forall` takes several requirements: `(forall (P) (Q) (R))` is "for every P,
  both Q and R." For deeper nesting, use a helper rule that asserts an
  intermediate "flag" fact. See
  [the nesting restrictions](compatibility.md#pattern-nesting-restrictions)
  and [reducing excessive nesting](migration.md#reduce-excessive-nesting).
- A field can be tested by any function call, also under `not`, `exists` and
  `forall`:

  ```clp
  (anchor ?min)
  (not (data ?x&:(> (* ?x ?x) (* ?min ?min))))
  ```

  A `data` fact whose square is larger blocks the match, and retracting it
  unblocks the match. See
  [predicate and return-value constraints](compatibility.md#predicate-and-return-value-constraints).

### Parser nesting limit

Ferric accepts at most 64 nested S-expression lists at every rule-source
boundary. A top-level list has depth 1; an atom outside a list has depth 0.
Depth 64 parses, interprets, and drops normally. The opening parenthesis at
depth 65 is rejected with a source-located
`S-expression nesting depth 65 exceeds maximum of 64` diagnostic.

Parsing is linear in the source byte/token count. Tokens and accepted syntax
trees use linear memory, while the open-list parser stack is capped at 64
frames. A source may have at most 2,097,152 tokens
([source limits](compatibility.md#source-and-compiled-network-limits)), and
parsing stops after 1,000 syntax errors. This makes extreme balanced or
unbalanced nesting reject without native-stack growth; applications do not need
process isolation merely to protect against deeply parenthesized rule source.

---

## 6. RHS actions: modify, retract, duplicate, bind

_Runnable example: [`examples/users-guide/05-rhs-actions/`](../examples/users-guide/05-rhs-actions/)._

Rule right-hand sides can assert, retract, modify, and duplicate facts, and
`bind` local variables or globals. Fact-address variables (`?f <- (pattern)`)
capture a fact's identity so you can hand it to `retract` or `modify`, or match
facts that store it:

<!-- example: 05-rhs-actions/rules/counter.clp -->
```clips
(deftemplate counter (slot value (default 0)))

(defrule increment
    ?c <- (counter (value ?v))
    ?t <- (tick)
    =>
    (modify ?c (value (+ ?v 1)))
    (retract ?t))
```

`modify` replaces a template fact with a new assertion and returns its address.
The original address becomes stale, including when slot values are unchanged.
`retract` removes a fact by address. `duplicate` creates a copy with slot
overrides. A suppressed duplicate insertion returns `FALSE`.

For control flow inside the RHS, ferric supports the action-level forms:
`if/then/else`, `while/do`, `loop-for-count`, `progn$`/`foreach`, and
`switch/case/default`. `(break)` exits the nearest enclosing loop or action
fact query. Fact mutation and focus control also work in ordinary
expressions, user functions, and methods.

---

## 7. User functions and generics

_Runnable example: [`examples/users-guide/06-functions-and-generics/`](../examples/users-guide/06-functions-and-generics/)._

`deffunction` lets you factor a computation out of your rules:

<!-- example: 06-functions-and-generics/rules/temp.clp -->
```clips
(deffunction celsius-to-fahrenheit (?c)
    (+ (* ?c 1.8) 32))

(defrule report-temp
    (reading celsius ?c)
    =>
    (printout t ?c "C = " (celsius-to-fahrenheit ?c) "F" crlf))
```

`defgeneric` + `defmethod` give you type-dispatched generics with a
most-specific-wins rule. Methods can call `(call-next-method)` to chain to
the less-specific method:

<!-- example: 06-functions-and-generics/rules/describe.clp -->
```clips
(defgeneric describe)

(defmethod describe ((?x NUMBER))
    (str-cat "number(" ?x ")"))

(defmethod describe ((?x INTEGER))
    (str-cat "int/" (call-next-method)))

(defrule show
    (value ?v)
    =>
    (printout t (describe ?v) crlf))
```

`(describe 7)` chains through the INTEGER method into NUMBER and yields
`"int/number(7)"`; `(describe 2.5)` skips straight to NUMBER and yields
`"number(2.5)"`.

`deffunction` and `defmethod` bodies support `assert`, `retract`, `modify`,
`duplicate`, `halt`, `focus`, `reset`, `clear`, and action queries. These calls
also work inside expressions such as `(bind ?f (assert (reading 7)))`.
`assert`, `modify`, and `duplicate` return a fact address, or `FALSE` when
insertion is suppressed; `retract`, `halt`, `reset`, and `clear` return no
value. Engine mutation is unavailable in rule match conditions, including
through called functions.

Source `(reset)` takes effect immediately and keeps the active callable's
parameters, local bindings, and output. Its remaining expressions continue,
and the run can select new activations afterward. Source `(clear)` retracts
facts but cannot remove constructs in active use; execution continues with
those constructs intact. Use the host `engine.clear()` API to remove everything
between runs. `halt` finishes the current RHS before stopping the run.

Accepted parameter types in `defmethod`: `INTEGER`, `FLOAT`, `NUMBER`,
`SYMBOL`, `STRING`, `LEXEME`, `MULTIFIELD`, or unrestricted `(?x)`. A
parameter can add a final query after its types, as in
`((?x SYMBOL (eq ?x special)))`, and a wildcard `$?name` parameter accepts
optional types and a query, as in `(($?r SYMBOL))`. See
[Generic Functions and Methods](compatibility.md#168-generic-functions-and-methods)
for dispatch order and specificity.

`next-methodp` checks for another applicable method without advancing the
chain. `override-next-method` supplies replacement arguments to the remaining
methods; `call-specific-method` selects a generic's explicit method index.
Parameter queries are evaluated during these searches, so querying the next
method can itself have side effects.

### Standard-library calls

Built-ins cover arithmetic, strings, multifields, fact and template inspection,
and dynamic source. For example, this rule prints `3 (b c) 6`:

```clips
(defrule library-demo =>
    (printout t
        (eval "(+ 1 2)") " "
        (delete-member$ (create$ a b a c) a) " "
        (+ (expand$ (create$ 1 2 3))) crlf))
```

`expand$` supplies a multifield's fields as individual function arguments, and
`$?*name*` those of a global: `(+ $?*scores*)`.
`replace-member$` replaces matching fields or subsequences. Ordinary `progn`
evaluates a sequence and returns its last value; `progn$` still iterates over
a multifield. `eq` and `neq` accept two or more values and short-circuit;
`neq` compares each later value with the first. `mod` preserves fractional
operands. `length` and `length$` count UTF-8 bytes for strings and symbols,
and fields for multifields. Use `implode$` to turn a multifield into text:
`str-cat` and `sym-cat` accept scalar atoms, not multifields.

`eval` evaluates one expression from text; `build` loads one construct.
`assert-string` and its alias `str-assert` assert one fact from a string.
These calls use the active module without capturing surrounding local
variables. Run `build` after initial loading; calling it from a construct
initializer is explicitly unsupported. Host loading remains useful when you
want structured load errors and control over each load operation.

`get-deftemplate-list`, `get-defglobal-list`, and `get-defrule-list` list a
module's own definitions. `deftemplate-slot-*` functions expose names, types,
allowed values, bounds, and defaults. Asking for a dynamic default's value
evaluates it, including its effects.

`seed` and `random` provide an engine-owned random stream; `time` returns wall
clock seconds. Snapshots preserve the random state. Seeded draws match the
pinned CLIPS reference; as there, each new activation also takes a draw. See [the compatibility reference](compatibility.md#1610-standard-library)
for exact signatures and remaining boundaries.

---

## 8. Globals

_Runnable example: [`examples/users-guide/07-globals/`](../examples/users-guide/07-globals/)._

`defglobal` declares named mutable state. Globals have `?*name*` syntax and
must be updated with `(bind ?*name* ...)` (bind never *creates* globals; it
only updates them).

<!-- example: 07-globals/rules/sessions.clp -->
```clips
(defglobal ?*session-count* = 0)

(defrule count-session
    (session-start)
    =>
    (bind ?*session-count* (+ ?*session-count* 1))
    (printout t "session " ?*session-count* crlf))
```

From the host side, look up globals by their bare name — without the
surrounding `*`s — even though the CLIPS-side syntax includes them:

<!-- example: 07-globals/src/main.rs -->
```rust
if let Some(Value::Integer(n)) = engine.get_global("session-count") {
    println!("engine has counted {n} sessions");
    assert_eq!(*n, 3);
} else {
    panic!("expected session-count to be an Integer");
}
```

`(reset)` evaluates each global's initial value expression again.

---

## 9. Modules and focus stacks

_Runnable example: [`examples/users-guide/08-modules-and-focus/`](../examples/users-guide/08-modules-and-focus/)._

Non-trivial rule sets benefit from being split into modules with explicit
focus control. Modules declare what they export; other modules import what
they need. A module matches only the facts whose template or ordered relation
it [sees](compatibility.md#facts-and-modules), and only rules in the currently
focused module are eligible to fire.

A simple example: two modules look at the same `(reading ...)` template,
but each one has its own rule. The host pre-asserts the reading, then the
focus stack decides which module's rules fire and in what order.

<!-- example: 08-modules-and-focus/rules/pipeline.clp -->
```clips
(defmodule SENSORS (export deftemplate reading))

(deftemplate reading (slot kind) (slot value))

(defrule SENSORS::observe
    (reading (kind ?k) (value ?v))
    =>
    (printout t "SENSORS observed " ?k "=" ?v crlf))

(defmodule ALERTS (import SENSORS deftemplate ?ALL))

(defrule ALERTS::warn
    (reading (kind ?k) (value ?v))
    (test (> ?v 100))
    =>
    (printout t "ALERTS: high " ?k " (" ?v ")" crlf))
```

The `focus` action pushes modules onto a LIFO stack. You can also push from
Rust before calling `run`:

<!-- example: 08-modules-and-focus/src/main.rs -->
```rust
engine.push_focus("ALERTS")?;
engine.push_focus("SENSORS")?;
engine.run(RunLimit::Unlimited)?;
```

`SENSORS` is on top (pushed last), so its agenda drains first; then the
stack pops to `ALERTS` and that module's rules become eligible.

A later phase also sees the facts that an earlier one asserts or modifies: the
rules of `ALERTS` are activated while `SENSORS` runs, and fire once `ALERTS` is on
top. The module has to import their template or ordered relation.

Focus-based decomposition is the recommended way to enforce phases in a
reasoning process — sensor fusion first, then business rules, then alert
generation, for example. Within one module, salience can order phases, as in §15.

---

## 10. Driving the engine from Rust

_Runnable example: [`examples/users-guide/09-driving-from-rust/`](../examples/users-guide/09-driving-from-rust/)._

A typical request-handler shape looks like this:

```rust
pub struct Classifier {
    engine: Engine,
}
```

The constructor compiles the rules once; `classify` reuses the engine
across requests, resetting between each one:

<!-- example: 09-driving-from-rust/src/main.rs -->
```rust
    pub fn classify(&mut self, req: &Request) -> anyhow::Result<Decision> {
        // Start from a clean slate: reset reapplies deffacts + initial-fact.
        self.engine.reset()?;

        // Project the request onto facts. Note that `symbol_value` and
        // `assert_ordered` both borrow the engine mutably, so bind first.
        let tier = self.engine.symbol_value(&req.tier)?;
        self.engine.assert_ordered("user-tier", tier)?;
        self.engine
            .assert_ordered("session-count", req.session_count)?;
        if req.has_crashed {
            self.engine.assert_ordered_symbol("has-crashed", "yes")?;
        }

        // Bounded run — production handlers should always cap iterations.
        let _result = self.engine.run(RunLimit::Count(1_000))?;

        // Pick up the decision either from a fact or a printout channel.
        let decision = self.read_decision()?;

        // Surface non-fatal rule warnings if you want to log them.
        for diag in self.engine.action_diagnostics() {
            eprintln!("rule warning: {diag:?}");
        }
        self.engine.clear_action_diagnostics();
        self.engine.clear_output_channel("t");

        Ok(decision)
    }
```

`read_decision` walks `find_facts("decision")` and converts the matched
`(decision ?d)` ordered fact into a `Decision` enum — see the example for
the full pattern.

A few useful patterns:

- **Reset + reuse beats rebuild.** Rule compilation is a one-time cost.
  Keep the engine, call `reset()` between decisions. `clear()` is the
  heavier "forget everything including user-registered constructs" hammer;
  use sparingly.
- **Prefer facts over printout for decisions.** `printout` is great for
  logging and debugging, but machine-readable output should come from
  facts you can inspect with `find_facts` or `facts()`.
- **Cap the run.** Even a correct rule set can loop under pathological
  inputs; `RunLimit::Count(n)` is cheap insurance. Check the
  `HaltReason` in the returned `RunResult` to distinguish normal
  completion from reaching the cap or an `ActionError`. An action error skips
  the rest of the failing activation and leaves later agenda work available
  for a subsequent `run()`; inspect `action_diagnostics()` before continuing.
- **Step when you need to observe.** For debugging or when you want to
  interleave rule firing with external I/O, `engine.step()` fires exactly
  one activation and returns it.

---

## 11. Input and output channels

_Runnable example: [`examples/users-guide/10-io-channels/`](../examples/users-guide/10-io-channels/)._

`printout t "..."` writes to a channel called `t`. Ferric captures channel
output in an in-memory buffer; read it back with `get_output(name)` and
clear it with `clear_output_channel(name)`. You can write to any channel
name — `t` is the conventional "standard output," but using a dedicated
channel per concern (`audit`, `trace`, etc.) and reading them separately
is often cleaner. As in CLIPS, `T` is the same channel as `t`.

To consume output in cross-channel order, enable `engine.enable_output_events()`
before execution, then call `engine.drain_output_events()`. Each returned pair
contains a channel and its text; adjacent writes may be combined. Draining also
clears the channel buffers. Pending events survive reset and clear, while
snapshots retain only the ordinary channel buffers, not live observation state.

For *input*, `(read)` and `(readline)` consume from an engine-managed
input buffer. Push lines from Rust before the run (or install a lazy line
source with `engine.set_input_source(...)`, which they pull from, one line at a
time, once the pushed lines run out). To show a prompt before such a read
blocks, install `engine.set_before_input(...)`: it receives the drained output
events and action diagnostics just before each source read:

<!-- example: 10-io-channels/src/main.rs -->
```rust
engine.push_input("hello world");
engine.assert_ordered("prompt-line", ())?;
engine.run(RunLimit::Unlimited)?;
```

`format` writes to its logical name and returns the formatted string.
Use `nil` to return the string without writing it, as in this `printout`:

<!-- example: 10-io-channels/rules/io.clp -->
```clips
(defrule echo-line
    (prompt-line)
    =>
    (printout t (format nil "n=%d" 42) crlf)
    (bind ?line (readline))
    (printout t "got: " ?line crlf))
```

File-backed logical-name routers and `open` are not supported. Use host file
I/O with these buffers, or `load-facts` and `save-facts` for fact files. The
`close` command is a compatibility stub.

---

## 12. Configuration

_Runnable example: [`examples/users-guide/11-configuration/`](../examples/users-guide/11-configuration/)._

`EngineConfig` controls string encoding, conflict resolution strategy,
the user-function recursion limit, the per-activation action-loop
budget, and the limits on partial matches and split attempts. The factory helpers
cover the common cases:

<!-- example: 11-configuration/src/main.rs -->
```rust
// UTF-8 symbols and strings, Depth strategy, 64-frame recursion limit,
// and a 1,000,000-iteration action-loop budget.
let _engine = Engine::new(EngineConfig::default());

// ASCII mode with the CLIPS LEX strategy.
let _engine = Engine::new(EngineConfig::ascii().with_strategy(ConflictResolutionStrategy::Lex));

// Increase recursion depth and reduce the per-activation budget shared by
// while/loop-for-count, including nested loops in deffunctions.
let mut cfg = EngineConfig::utf8();
cfg.max_call_depth = 256;
cfg.max_action_loop_iterations = 10_000;
// Limit the memory that matching can take. There is no limit by default.
cfg.max_partial_matches = NonZeroUsize::new(1_000_000);
// Limit the work of splitting facts among multifields, for each operation.
cfg.max_split_attempts = NonZeroUsize::new(10_000_000);
let _engine = Engine::new(cfg);
```

`max_action_loop_iterations` is the combined budget for `while` and
`loop-for-count` during one fired rule activation. Every entered loop body
costs one iteration, so nested loops and loops called through deffunctions or
generic functions draw from the same budget. A false initial `while` condition
or an empty/descending count range costs nothing. Exhaustion stops the
activation with `EvalError::ActionIterationLimit`; the default is 1,000,000.

`max_partial_matches` limits what the match network holds at a time: one for
each condition that a partial match has passed, one for each activation, and one
for each partial match that a fact blocks at a `not` or supports at an `exists`. A
`not` or `exists` over several conditions also takes one for each partial match that
reaches it and one for each match of these conditions, and some patterns with
multifields take one for each of their matches. A few conditions that share no variable, or a
pattern with several multifields, can match in more ways than fit in memory. As in
CLIPS, nothing limits that by default, so **set a limit if others write the rules or
the facts**. It does not count the facts themselves, or bound the
time that matching takes. An operation that exceeds it
returns `EngineError::PartialMatchLimit` (or a `LoadError`, or an action
diagnostic if a rule did it). The engine then has an empty agenda and refuses to
match or run until `reset()` succeeds or you call `clear()`; you can still read its
facts. A partial match takes a few hundred bytes, and more if it binds
multifields. See
[Limit on partial matches](compatibility.md#limit-on-partial-matches).

`max_split_attempts` limits how long a pattern with several multifields can keep one
operation busy, which may be far longer than anyone will wait without a single
match. Each length that a multifield tries counts. One operation is one call, such
as an assertion, a load or a `reset()`, with everything it does; in a run, the firing
of each rule is one, so a long run does not add up. The count does not depend on time,
and exceeding the limit has the same consequences, with
`EngineError::SplitAttemptLimit`. **Set both limits if others write the rules or the
facts.** See [Limit on split attempts](compatibility.md#limit-on-split-attempts).

Available strategies are `Depth` (default), `Breadth`, `Lex`, and `Mea`.
Salience takes priority in each strategy. Depth selects the newest activation;
breadth selects the oldest. LEX compares sorted fact recencies, rule specificity,
and finally older activations. MEA compares the first pattern's recency before
using the LEX comparison. Configure these through the host API or use
`(set-strategy breadth)`, which returns the previous strategy and reorders
pending activations. `(get-strategy)` returns the current strategy. `Simplicity`,
`Complexity`, and `Random` are not implemented.

If you pass source via `Engine::with_rules_config(source, config)`,
configuration and rule loading happen in one call.

---

## 13. Error handling

_Runnable example: [`examples/users-guide/12-error-handling/`](../examples/users-guide/12-error-handling/)._

Two categories of things can go wrong:

**Fatal errors** return `Err` from the fallible engine methods.
`Engine::with_rules` returns `InitError` on parse or compilation failure;
Host operations such as `assert_*` and `retract` return `EngineError` for
problems such as missing templates, encoding violations, or stale or foreign
handles.

Known built-in arity and literal type errors are also load errors: a rule
containing `(abs 1 2)` or `(min 1 wrong)` is rejected before execution. Other
valid constructs in the same source still load. A rejected replacement leaves
the earlier rule, deffacts, deftemplate or method in place, but a deffunction
whose new body is rejected loses its earlier one (see
[Rejected Redefinitions](compatibility.md#rejected-redefinitions)). Values
computed at runtime are checked when used.

**Non-fatal action diagnostics** are warnings from the most recent `run` or
`step` — for example, division by zero during expression evaluation. The
run stops with `HaltReason::ActionError`, and the engine remains usable.
A `reset`, a load, an assertion or a retraction adds one for a condition that it
could not evaluate. Such a reset leaves out the rest of the deffacts but succeeds,
so the diagnostic is the only sign (see
[Errors in conditions](compatibility.md#errors-in-conditions)).
Inspect them after the run:

<!-- example: 12-error-handling/src/main.rs -->
```rust
    let _ = engine.run(RunLimit::Unlimited)?;

    let diags = engine.action_diagnostics();
    println!("action diagnostics after run: {}", diags.len());
    for diag in diags {
        println!("  - {diag:?}");
    }
```

`reset` and `clear` clear earlier diagnostics before doing new work. `run` and
`step` clear those of the run or step before them and keep what was added since,
so one look after each run sees everything.

---

## 14. Snapshots and warm starts

_Runnable example: [`examples/users-guide/13-snapshots/`](../examples/users-guide/13-snapshots/)._

With the `serde` feature enabled, you can freeze an engine to bytes and
thaw it later. This is useful for:

- **Warm starts.** Compile the rules and pre-populate `deffacts` once,
  serialize, then deserialize per worker/request to skip compilation.
- **Snapshots.** Capture a running engine's state for replay or audit.
- **Hot handoff.** Move an engine across processes or tasks that don't
  share memory.

<!-- example: 13-snapshots/src/main.rs -->
```rust
    // Offline: compile once, save a baseline snapshot.
    let engine = Engine::with_rules(rules)?;
    let bytes = engine.serialize(SerializationFormat::Cbor)?;
    println!("snapshot size: {} bytes", bytes.len());

    // Online: fast path — no parsing, no compilation.
    let mut engine = Engine::deserialize(&bytes, SerializationFormat::Cbor)?;
    engine.assert_ordered("reading", 7_i64)?;
    engine.run(RunLimit::Unlimited)?;
```

Use `Cbor` for persistence. All formats include a versioned envelope, size
limits, a corruption checksum, and validation of restored engine state. Facts,
globals, rules, output, focus, and pending activations survive a round trip;
resuming does not re-fire an activation that already fired.

`Json` is also available for debugging and inspection. Pass the same format to
`deserialize` that you used for `serialize`. JSON's payload is readable after
the binary envelope and rejects non-finite floats.

Legacy unversioned snapshots are explicitly rejected. Use the producing Ferric
version to export durable application data before upgrading; rebuilding a
compiled engine cache is separate from recovering that data. Host-owned
`ExternalAddress` identities are rejected instead of discarded. See the
[snapshot contract](snapshots.md) for limits, version compatibility, and errors.

---

## 15. A larger worked example: phased reading pipeline

_Runnable example: [`examples/users-guide/14-pipeline/`](../examples/users-guide/14-pipeline/)._

Pulling the pieces together. A small diagnosis pipeline that uses
templates, salience-ordered phases, a deffunction helper, and a global as
a tuning knob:

<!-- example: 14-pipeline/rules/pipeline.clp -->
```clips
(defglobal ?*scale* = 1.0)

(deftemplate reading
    (slot id)
    (slot kind)
    (slot value))

;;; Phase 1 — normalize: rewrite Fahrenheit readings to Celsius.
(deffunction f-to-c (?f) (/ (- ?f 32.0) 1.8))

(defrule normalize
    (declare (salience 100))
    ?r <- (reading (kind fahrenheit) (value ?v))
    =>
    (modify ?r (kind celsius) (value (* ?*scale* (f-to-c ?v)))))

;;; Phase 2 — diagnose: classify each Celsius reading.
;;; Diagnoses come out as ordered facts: (diagnosis <id> <level> "<message>").

(defrule overheat
    (declare (salience 50))
    (reading (id ?i) (kind celsius) (value ?c))
    (test (> ?c 40))
    =>
    (assert (diagnosis ?i alert "overheat")))

(defrule nominal
    (declare (salience 50))
    (reading (id ?i) (kind celsius) (value ?c))
    (test (<= ?c 40))
    =>
    (assert (diagnosis ?i info "nominal")))
```

Driving it from Rust:

<!-- example: 14-pipeline/src/main.rs -->
```rust
fn run(engine: &mut Engine, inputs: &[(i64, &str, f64)]) -> anyhow::Result<()> {
    engine.reset()?;

    for (id, kind, value) in inputs {
        let kind_sym = engine.symbol_value(kind)?;
        engine.assert_template(
            "reading",
            &["id", "kind", "value"],
            vec![
                Value::Integer(*id).into(),
                kind_sym,
                Value::Float(*value).into(),
            ],
        )?;
    }

    let result = engine.run(RunLimit::Count(10_000))?;
    println!("pipeline complete: {} rules fired", result.rules_fired);
```

What's on display here:

- The `normalize` rule fires before `overheat`/`nominal` because of its
  higher salience. Once every Fahrenheit reading is rewritten to Celsius,
  the next salience tier classifies them.
- `f-to-c` is a `deffunction` called from a rule's RHS.
- `?*scale*` is a global that normalization uses as a tuning knob. Set
  it from CLIPS via `(bind ?*scale* 1.05)` or inspect it from Rust via
  `engine.get_global("scale")`.
- Diagnoses come out as **ordered** facts (`(diagnosis 1 alert "overheat")`)
  so they can be inspected with `find_facts("diagnosis")` from Rust.
  Named template facts are another supported result shape; see §3.

This example keeps normalization and diagnosis in one module and uses salience
for phase order. Multi-module applications must also arrange the focus stack
for each phase; see §9.

---

## 16. Tips, gotchas, and idioms

A non-exhaustive list worth internalizing:

- **`=` is numeric; `eq` is type-sensitive.** `(= 1 1.0)` is `TRUE`;
  `(eq 1 1.0)` is `FALSE`. Use `eq` for symbol/string compares.
- **`format` writes and returns a string.** Use `nil` as its logical name
  when only the returned string is needed.
- **`run` from a rule RHS is a no-op.** Don't try to trigger another run
  mid-firing; use focus/salience instead. From a prompt expression, `run` fires
  its rules in place.
- **Source `reset` is immediate.** It restores facts and globals while
  preserving active local bindings and output. An unconditional rule that
  resets can activate again; use a run limit or an explicit halt when needed.
- **Source `clear` preserves active constructs.** It removes facts, refuses
  construct removal, and continues the current execution. During fact
  initialization, or when the prompt expression itself asserts or queries
  facts or calls a deffunction or generic function, it refuses before
  removing facts. At the prompt, with no constructs in use, it clears
  constructs and restores `initial-fact` as f-0.
- **Equal-salience order follows network construction.** Under depth and
  breadth, ties follow activation creation order, which depends on how the
  rules' network is built. It is deterministic, the same on every run, and
  survives snapshots. Some ties still differ from CLIPS (see the
  [activation ordering contract](compatibility.md#activation-ordering-contract)),
  so encode precedence with salience, focus, or phase facts if order matters.
- **Prefer `find_facts` and `facts()` to `printout` for machine output.**
  Printouts are strings; facts have types.
- **A `reset` clears action diagnostics, and a `run` or `step` those of the
  previous one.** Inspect them after each run, also for errors in the conditions
  that a reset or an assertion has evaluated.
- **Templates and ordered relations are module-scoped.** Export them from the
  module that owns them; import them from modules that need them.
- **Symbols are interned per-engine.** Use `engine.symbol_value("foo")`
  when you need an engine-scoped `HostValue` with a specific symbol; `resolve_core_symbol`
  goes the other way.

---

## 17. Beyond Rust: other language bindings

Ferric's engine core is reachable from other languages via `ferric-rules-ffi`
(C ABI) and the higher-level wrappers built on it:

- **C / C++ / other FFI hosts**: link against `libferric_rules_ffi` and include
  the generated `ferric.h`. See [`compatibility.md`](compatibility.md)
  §16.13 for the C contract.
- **TypeScript / Node.js**: `packages/ferric` (`@ferric-rules/node`, backed by
  the `crates/ferric-rules-napi` native addon) provides a synchronous `Engine`,
  a worker-backed `EngineHandle`, and an `EnginePool` for Node 22+. See
  [its README](../packages/ferric/README.md), the
  [API reference](typescript-binding-api.md), and the
  [normative contract](typescript-binding-normative-contract.md).
- **Swift**: `bindings/swift` is a local Swift 6 package over the C ABI for
  macOS 15 and iOS 18 or newer. Runs support cooperative task cancellation and
  synchronous `halt()`; `close()` stops the active run before queued cleanup.
  Configuration, single-step execution, input, globals, fact lookup, and
  inspection are exposed as owned Swift values. See
  [its README](../bindings/swift/README.md) for building and use.
- **Go**: `bindings/go` provides an idiomatic `Engine` façade; see its
  [README](../bindings/go/README.md).
- **Python**: `crates/ferric-rules-python` exposes `import ferric` through
  `cp312-abi3` wheels for GIL-enabled CPython 3.12 through 3.15. Free-threaded
  CPython, subinterpreters, and other interpreters are not currently
  supported. `Engine` operations serialize across threads without
  waiting for the native mutex under the GIL; the documented load/run/snapshot/
  file cohort also releases the GIL during work. Active-run-only `halt()` and
  synchronous, idempotent `close()` may run on any supported Python thread;
  close and final-reference cleanup destroy the native engine exactly once.
  See the package
  [threading, GIL, and lifecycle contract](../crates/ferric-rules-python/README.md#threading-gil-and-lifecycle-contract)
  and [source build and host-wheel consumer instructions](../crates/ferric-rules-python/README.md#building-from-source).
- **CLI**: the `ferric` binary (`crates/ferric-rules-cli`) runs `.clp` files
  batch-style or drops you into a REPL. `ferric check [--json] file.clp`
  validates without running; `ferric run` executes. Construct-only files get an
  implicit reset/run. Files with procedural forms execute as scripts, so include
  `(reset)` and `(run)` explicitly. Piped input is read line by line when
  `read`/`readline` asks for it, and standard logical output channels print to
  stdout in order.
  The REPL evaluates expressions such as `(+ 1 2)` and echoes their values.
  Use `(save-facts "file.fct")` and `(load-facts "file.fct")` to exchange facts;
  `(facts)`, `(agenda)`, and watch output show public fact indices and real
  template/slot names.

Rust hosts can use `engine.eval_str("(+ 1 2)")` to evaluate one expression.
Each call has fresh local bindings; use one `progn` expression when several
operations need the same local variable. Engine changes and output persist.

For anything not covered here, start with [`compatibility.md`](compatibility.md)
for "what's supported" and [`migration.md`](migration.md) for the differences
a CLIPS veteran would notice.
