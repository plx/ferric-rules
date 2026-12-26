# Snapshot fixtures

`legacy-raw.cbor` uses the pre-envelope `EngineSnapshotRef` layout at
`56b39e7` and the existing ciborium 0.2.2 encoder. It contains the result of:

```clips
(defglobal ?*count* = 3)
(assert (durable 42))
```

The fixture was generated through that unchanged raw payload representation
while implementing the envelope. It is an old-format regression fixture, not a
historical user database. The test checks that the payload contains the durable
fact, then verifies public restore rejects its missing version envelope. The
declared migration is application-data export through the producing version;
Ferric does not automatically migrate raw RETE internals.


`schema-1.cbor` is a version-one CBOR envelope generated on September 6, 2026,
from the finalized ordered join membership, named seeds, typed template metadata,
and bounded evaluator configuration. The producing source is `schema-1.clp`:
construct with `Engine::with_rules`, set focus to `WORK`, run exactly one firing,
then call `serialize(SerializationFormat::Cbor)`. At this checkpoint item 3 is
`done`, global `seen` is 1, item 1 is pending, and item 2 is blocked.

The current schema rejects these unchanged bytes with `UnsupportedVersion(1)`. The source
still exercises resume/reset behavior after a current-format roundtrip. Keep
this fixture: replacing it would conceal an incompatible layout change.

`schema-2.cbor` preserves the previous format. It added ordered field-count guards,
sequence (multifield) match plans, and each token's capture lengths. Its source
is `schema-2.clp`: construct with `Engine::with_rules`, run exactly one firing,
then serialize with CBOR. `(row a b)` has three splits and the `bag` fact six
slot-segment splits; one of the nine has fired. Schema 3 rejects these unchanged
bytes with `UnsupportedVersion(2)`: schema 2 could store field-level disjunctions
as separate rule variants with incorrect matching and firing behavior. Keep
both its source and bytes as a compatibility boundary regression.

`schema-3.cbor` preserves the previous format. Its source, `schema-3.clp`, retains the
same split checkpoint and adds dormant scalar and sequence rules containing
`~x|y` field constraints. These store disjunctive predicates in the compiled
graph. Construct with `Engine::with_rules`, run exactly one firing, then
serialize with CBOR. The committed-byte regression resumes the other eight
splits and checks that together they cover every split once, retracts and
replaces facts, installs rules sharing the restored joins, and resets. It then
asserts facts that exercise both disjunctions, verifies overlapping alternatives
fire once per matching field, replaces a supporting fact, and installs rules
sharing the restored disjunctive paths. Schema 4 rejects these unchanged bytes
with `UnsupportedVersion(3)`: schema 3 stored seed facts computed at load time,
without the field initializers needed for correct reset-time evaluation.

`schema-4.cbor` preserves the previous format. Its source, `schema-4.clp`, keeps the
same pending split and disjunction checkpoint, but supplies ordered and
template seed fields through expressions. An additional ordered seed reads a
global in an arithmetic expression. Construct with `Engine::with_rules`, run
one firing, then serialize with CBOR. The committed-byte test checks the
existing resume behavior, then separately replaces the seed function after
restoring the fixture and verifies that reset uses its new values. Keep all
older fixture bytes unchanged. Schema 5 rejects this fixture with
`UnsupportedVersion(4)` because method restrictions now include query
expressions and wildcard types.

`schema-5.cbor` records generic method queries and is explicitly rejected by
the current runtime. Its source, `schema-5.clp`, extends the
schema-4 checkpoint with a generic whose fixed parameter has a query and whose
wildcard has both type and query restrictions. The committed-byte test resumes
pending matches, exercises reset-time initializers after callable replacement,
and checks method selection and wildcard bindings after restoration.
`schema-6.cbor` records typed fact addresses and is explicitly rejected by
the current runtime. Its source, `schema-6.clp`, adds a typed
fact address captured by the first firing. Restoration preserves that address,
eight pending split matches, deferred seed expressions, and method restrictions.
The previous fixture bytes remain unchanged.

`schema-7.cbor` preserves the previous format. `schema-7.clp` preserves a dormant
assertion expression in its seed initializer and adds a function, method, and
rule that exercise mutation and action-query return values after restoration.
Separate round-trip tests preserve fact numbering and refraction after source
clear refuses construct removal. Schema 8 rejects these unchanged bytes with
`UnsupportedVersion(7)` because template constraints and deferred dynamic defaults
add persisted metadata.

`schema-8.cbor` preserves the previous format. Its source, `schema-8.clp`, retains the
same one-fired/eight-pending checkpoint and adds a constrained template with
allowed symbols, a numeric range, multislot cardinality, a computed static
default, and a dynamic default. The latter increments a counter when an omitted
slot is asserted. The resume test checks that restoration does not increment
that counter, that supplied slots skip the dynamic call, that static values
survive callable replacement, and that later dynamic calls use the replacement
function. Invalid assertions continue to fail after restoration. All older
fixture bytes remain unchanged.

`schema-9.cbor` preserves random-generator state, construct declaration order,
and allowed-value source order. Its source adds a partially consumed seeded
stream and a mixed-type allowed-value list to the previous checkpoint. The
current schema rejects these unchanged bytes with `UnsupportedVersion(9)`.

`schema-10.cbor` preserves the previous format. Its source, `schema-10.clp`, retains
simple negative and NCC matches supported by two blockers each. The resume
test removes the primary blocker, round-trips the migrated state through each
codec, removes the final blocker, and checks exact firing order. The split,
method, default, expression-effect, and random-state resume checks also remain.
All older fixture bytes remain unchanged.

`schema-11.cbor` preserves the previous format. Its source adds a dormant auto-focus
rule with salience computed from a global and a lower-priority control rule.
After restoration, changing that global leaves the stored priority unchanged;
asserting a new match pushes MAIN even after the previous agenda emptied its
focus stack. The previous split, blocker migration, initializer, method,
default, and random-state checks remain. Schema 10 bytes remain unchanged and
are explicitly rejected.

`schema-12.cbor` preserves the previous format. Its source adds dormant rules with
different specificity and an absent first conditional element. Restoration
preserves their rule complexity and produces the CLIPS LEX/MEA order after
new matches arrive. Activations retain all recency positions, including zero
for absent conditional elements; both codecs validate those positions against
the saved network. Schema 11 bytes remain unchanged and are explicitly rejected.

`schema-13.cbor` preserves the previous format. Its source adds an ordered relation,
a template, dynamic query restrictions, and a dormant rule with a typed LHS
conditional/query. The resume test replaces the target-producing function and
checks that later queries use its new ordered alternatives, including duplicates.
Both codecs retain these expressions without evaluating them during restore.
Schema 12 bytes remain unchanged and are explicitly rejected.

`schema-14.cbor` preserves the previous format. Its source is that of schema 13, and the
engine then defines a module before the single firing, so the limited run is
suspended in that module and leaves MAIN current. The resume test continues the
run after restoration and checks that it ends in the module it was suspended in.
Schema 13 bytes remain unchanged and are explicitly rejected.

`schema-15.cbor` preserves the previous format. Its source adds dormant rules whose
comparisons compile to a join test and to a slot test. New facts after
restoration check that both keep their function and the offset of each operand.
Another dormant rule has a test CE with an absence position of its own, which
the LEX/MEA order of the restored rules depends on.
Schema 14 bytes remain unchanged and are explicitly rejected.

`schema-16.cbor` preserves the previous format. Its source adds dormant rules with
different patterns over one relation, two of which match a fact in several ways
and one of which queries another template.
The resume test asserts such facts, installs a rule that shares a restored
pattern, and checks that the rules activate in the CLIPS order.
Schema 15 bytes remain unchanged and are explicitly rejected.

`schema-17.cbor` preserves the previous format. Its source adds defglobals whose
initializers use `gensym*`, assert a fact and query it. The resume test checks
that restoring does not evaluate them, and that each reset does, with a function
replaced after restoration. The asserted fact precedes the initial fact, so the
saved fact indices start at zero.
Schema 16 bytes remain unchanged and are explicitly rejected.

`schema-18.cbor` preserves the previous format. A generic's methods are stored in their
dispatch order rather than in index order. Its source adds two methods that do
not outrank each other, the first with the higher index. The resume test checks
that the first still runs and that a method with its restrictions replaces it in
place.
Schema 17 bytes remain unchanged and are explicitly rejected.

`schema-19.cbor` preserves the previous format. Its source adds two seed facts and two
dormant rules that join on the address of the fact that their first pattern
matched, one of them in a `not`. New facts after restoration check that a saved
match and a later one both join on their own address.
Schema 18 bytes remain unchanged and are explicitly rejected.

`schema-20.cbor` preserves the previous format. Its source adds rules with constraints
that call a function: one on a pattern that matches a fact in several ways, and
negated and existential ones that keep the match that decided. The resume test
changes the global that the function reads, which counts for new facts only, and
retracts the deciding facts one by one, up to one that a comparison is an error
for.
Schema 19 bytes remain unchanged and are explicitly rejected.

`schema-21.cbor` preserves the previous format. Its source is that of schema 20, loaded by
an engine with a limit of 300 partial matches. The resume test checks that a
restored engine stops at that limit and that a reset makes it usable again.
Schema 20 bytes remain unchanged and are explicitly rejected.

`schema-22.cbor` preserves the previous format. ASCII symbols and strings are stored as
text rather than as arrays of numbers. Its engine has the default UTF-8
encoding, and its source adds a seed fact with a string and a symbol that are not
ASCII and a dormant rule that joins on them. `schema-22-ascii.cbor` holds only
such a fact and rule, from an engine in ASCII mode. Each file covers text that
the other one cannot contain, so a format needs both. Their resume tests check
both values and their encoding, fire the rule with a new fact, and check that
only the ASCII engine rejects text that is not ASCII.
Schema 21 bytes remain unchanged and are explicitly rejected.

`schema-23.cbor` preserves the previous format. Its source adds rules that share
positive, negative and existential joins and a group of conditions under different
variable names, and the regeneration test loads three more rules after the first one
has fired, with a fact between them, so that two joins see older matches in an order
of their own. One of two groups that begin alike holds a fact twice, so the time at
which the other one got their common match is noted.
The resume test checks the order in which new facts and retractions activate them.
Schema 22 bytes remain unchanged and are explicitly rejected.

`schema-24.cbor` preserves the previous format. Its source is that of schema 23, loaded by
an engine with the same limit on partial matches and one of 400 split attempts.
The resume test checks that a restored engine counts the same attempts as the
saved one, stops at that limit, and is usable again after a reset.
Schema 23 bytes remain unchanged and are explicitly rejected.

`schema-25.cbor` preserves the previous format. Its source adds a `not` and an `exists` that two
facts decide about, each with one of several splits. The resume test retracts the facts
one by one, with another save in between, and checks the order in which the rules are
activated.
Schema 24 bytes remain unchanged and are explicitly rejected.

`schema-26.cbor` is the current format. Ordered facts, the patterns that match them, the
queries of conditions and the seed facts name the module of their relation. Its source adds a
relation name that two modules use apart from each other, a module that imports one of the two
relations, and a rule in each module with the same conditions, among them a query of that name.
The resume test checks that each rule sees the facts of its own relation only, after another save
as well, and so does a rule that it adds.
Schema 25 bytes remain unchanged and are explicitly rejected.

Regenerate the schema 26 files only after an intentional change to their
unreleased layout:

```sh
cargo test -p ferric-rules-runtime --features serde regenerate_schema_twenty_six_fixtures -- --ignored
```
