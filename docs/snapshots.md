# Snapshot contract

Enable the Rust `serde` feature and use `SerializationFormat::Cbor` (also
`SerializationFormat::RECOMMENDED`) for persistence, via the `ciborium` crate.
`SerializationFormat::Json` is also available for debugging and inspection.
The former experimental bincode, MessagePack, and Postcard codecs were removed;
their envelope and C/binding discriminants (`0`, `3`, `4`) are rejected and will
not be reused.

The CLI built with `--features serde` also defaults to CBOR for both
`ferric snapshot rules.clp -o state.ferric` and
`ferric repl --snapshot state.ferric`. JSON snapshots need `--format json` when
saving and `--snapshot-format json` when restoring.

Snapshots retain facts and their internal rule-matching identities, templates, globals and their reset
initializers, deffacts, functions, rules, focus, queued activations, refraction,
halt state, buffered input/output, and diagnostics. Successful restoration
preserves subsequent rule behavior, including pending activations and the last
blocker/support transitions of `not`, `exists`, and negated conjunctions.
Compilation caches are retained and validated so later rule installation works.
An already fired activation does not reappear merely because the engine was
restored. A snapshot does not say whether a stored loop was written as `foreach` or
`progn$`, which run alike: after restoration, errors in either name
`progn$`. No callbacks or host objects are installed by decoding. Host-facing fact handles
are recreated after restoration; query facts by durable application IDs instead
of persisting a handle. See [host-api.md](host-api.md).

## Versions and application updates

The current schema is 26. Ordered facts and the patterns that match them name the module
of their relation. Schema 25 stored only the name, so that all modules shared a relation,
and is rejected with `UnsupportedVersion(25)`.

Each partial match at a `not` or `exists` has one deciding match, if there is any: the
fact, the way in which it matches a pattern with several multifields, and its turn when
the fact goes. Restoration checks that it is a match, and
[within limits](#envelope-and-limits) that it is the first one. The indexes by which joins
and conditions find facts follow from the facts, so a snapshot leaves them out and they
are made again. Schema 24 stored every fact that matches, and those indexes, and is
rejected with `UnsupportedVersion(24)`.

The configuration retains the limit on split attempts
(`EngineConfig::max_split_attempts`), which applies to the restored engine as
well. Schema 23 lacks it and is rejected with `UnsupportedVersion(23)`.

Rules share the joins that they share in CLIPS, and a snapshot retains what each
of them needs from a shared join: which variables it binds, which rules a
constraint or test CE belongs to, which partial matches a result of a negated or
existential group holds, what a group is compared on because it starts another
group, in which order a rule that was added over existing facts visits the older
matches, and when these reached its joins. What a partial match holds of its facts
is left out, since restoration finds it in the facts. Schema 22 stored a network of
other joins and is rejected with `UnsupportedVersion(22)`.

ASCII symbols and strings are stored as text, like UTF-8
ones, and restoration rejects text that is not ASCII. The stored declarations of
ordered relations name every module that uses one, because each of them can
conflict with an import. Schema 21 stored ASCII text as arrays of numbers and only
the first module of each relation, and is rejected with `UnsupportedVersion(21)`.

The configuration also retains the limit on partial matches
(`EngineConfig::max_partial_matches`). Schema 20 lacks it and is rejected with
`UnsupportedVersion(20)`.

The matches that CLIPS's pattern network finds are
retained with the constraints that decided them: which facts, and which splits
of their multislots, passed a constraint that calls a function. Restoration does not
evaluate a constraint again. Schema 19 evaluated
such constraints for each partial match and is rejected with
`UnsupportedVersion(19)`.

A join records whether later patterns read the address
of its fact, and its matches then hold that address. Schema 18 compiled a field that
reads one into a new variable that matches any value, and is rejected with
`UnsupportedVersion(18)`.

A generic's methods are stored in dispatch order, which
depends on the order of their definitions. Schema 17 stored them in index order and is rejected with
`UnsupportedVersion(17)`.

Defglobals retain their initializer expressions and the
modules that these were written in. Restoration validates the expressions
without executing them; each later reset evaluates them. Schema 16 stored only
the values that the initializers produced at load and is rejected with
`UnsupportedVersion(16)`.

The compiled network retains its pattern nodes: where
each pattern belongs in CLIPS's pattern network, how old its branches are, and
which conditions a fact enters from it. Facts asserted and rules added after
restoring therefore activate rules in the same order as uninterrupted execution.
Schema 15 lacks these nodes and is rejected with
`UnsupportedVersion(15)`.

Native comparison tests store the CLIPS function they
replace and an integer offset for each operand, and each test CE stores whether
it has a recency position of its own. Schema 14 stored tests with other results
and lacks these positions, and is rejected with `UnsupportedVersion(14)`.

A snapshot taken between two parts of a run that a host
splits retains the module in which the run continues. Schema 13 did not record it,
so a restored run continued in the focused module, and is rejected with
`UnsupportedVersion(13)`.

Query members retain their ordered restriction
expressions, including dynamic and multiple targets. Restoration validates these
expressions without executing them; queries resolve their targets when called.
Active query cursors and their temporary target protection are not persisted.
Schema 12 stored only single template names and is rejected with
`UnsupportedVersion(12)`.

Snapshots retain each rule's CLIPS specificity and
each activation's conditional-element recencies, including absent positions.
LEX and MEA ordering keys use sorted recencies, specificity, and older
activation ties. Restore checks this metadata against terminals and the token
graph. Schema 11 used different ordering semantics and is rejected with
`UnsupportedVersion(11)`.

Snapshots retain each rule's auto-focus flag and its
resolved definition-time salience. Restoration rebuilds focus subscriptions
without evaluating the declaration again or pushing modules for pending
activations. Schema 10 lacks this rule metadata and is rejected with
`UnsupportedVersion(10)`.

Snapshots preserve the primary blocker and attachment
chronology of simple negative and NCC matches. Removing a blocker after restoring
therefore migrates or unblocks matches in the same order as uninterrupted
execution. Schema 9 lacks this history and is rejected with `UnsupportedVersion(9)`.

Snapshots retain the per-engine random generator's
position, construct declaration order for introspection, and the original order
of allowed slot values. Restoring never reseeds the random stream or sorts those
lists. Schema 8 lacks this state and is rejected with `UnsupportedVersion(8)`.

Templates retain allowed-value lists, numeric ranges,
multislot cardinality constraints, evaluated static defaults, and deferred dynamic
defaults with their defining module. Restoring a snapshot does not execute
defaults; omitted slots evaluate dynamic defaults when a fact is asserted.
Schema 7 lacks this metadata and is rejected with `UnsupportedVersion(7)`.

Expressions retain executable engine effects, and
source reset/clear now apply immediately while preserving active execution.
The flag for a fact chronology whose indices start at zero, after a refused
source clear or when defglobal initializers assert facts, is persisted so that
restored fact indices continue. Schema 6 lacks this flag and the corrected
execution contract and is rejected with `UnsupportedVersion(6)`.

Typed fact addresses retain their assertion identity,
working-memory epoch, and public display index. Live, retracted, and dummy
addresses survive snapshots, including nested values and rule bindings. Restored
address metadata is checked against the working-memory chronology. Schema 5
lacks this representation and is rejected with `UnsupportedVersion(5)`.

Generic methods retain fixed-parameter queries,
wildcard type restrictions, and wildcard queries. Schema 4 lacks that metadata
and is rejected with `UnsupportedVersion(4)`. This version also uses corrected
loop, empty-callable, and wildcard argument semantics.

Deffacts store executable field initializers rather
than values computed at load time, so their expressions and global references
run on each reset. Schema 3 snapshots lack these initializers and are rejected
with `UnsupportedVersion(3)` before payload decoding.

Field-level `|` constraints remain a single
predicate in the compiled graph, including inside negated and quantified
patterns. Schema 2 could store expanded rule variants with incorrect
multiplicity and matching behavior; it cannot be resumed under the corrected
semantics. Schema 1 also predates field-count guards, multifield match plans,
and per-token capture lengths. Both versions are rejected with
`UnsupportedVersion(1)` or `UnsupportedVersion(2)` before payload decoding.
To upgrade application data, export it with the producing Ferric version and
assert it into a newly compiled engine; there is no automatic RETE-state
migration.

Builds supporting a schema must keep its meaning and pass the stored fixture
and resume regressions. Changes to the serialized layout or runtime semantics
that make an old state invalid require a schema-version change, a documented
compatibility decision, and a fixture regression. Crate version and snapshot
schema version are separate. Snapshots are not a promise to migrate arbitrary
RETE internals forever.

This is an explicit pre-1.0 break from legacy raw snapshots. Unversioned bytes
return `LegacySnapshot`; Ferric never guesses a codec, rebuilds an empty engine,
or silently drops persisted facts. The legacy fixture records the old raw CBOR
shape and is deliberately rejected by the public restore API. Before upgrading
an application that owns legacy data, use its producing Ferric version to
export that application's durable data, then assert it into the new engine.
Keep the original bytes until that application migration is verified.

Rebuilding a compiled engine cache from rule source and seed facts is useful
when the cache contains no unique application data. It is not recovery of
durable task or session state. Applications should retain their authoritative
data and rule/schema versions independently when they need a migration path
across unsupported snapshot versions. Ferric supplies no scheduler or general
migration framework.

## Envelope and limits

Every format uses the same binary envelope, including JSON:

| Bytes | Meaning |
| --- | --- |
| 0–7 | Magic `FERRIC\0S` |
| 8–9 | Little-endian schema version (`26`) |
| 10 | Codec: JSON `1`, CBOR `2` (`0`, `3`, `4` were removed codecs) |
| 11 | Capability flags (`0`; unknown flags are rejected) |
| 12–19 | Little-endian payload byte length |
| 20–51 | SHA-256 of bytes 0–19 followed by the payload |
| 52 onward | Codec payload |

The checksum detects accidental corruption; it is not authentication. The caller
selects the codec, which must match the header. Trailing bytes, corrupt lengths,
unknown versions/flags, and mismatched checksums are errors before state is
installed. Never accept snapshots as trusted executable policy solely because
their checksum is valid.

Supported persistence bounds are 16 MiB including the envelope, 128 Serde nesting
levels, and 4,194,304 Serde decode steps across the whole payload. The step budget
is derived from the configured byte cap (one step per four maximum bytes), not
from the size of the particular input. Scalars, options, enums, containers and
map keys consume steps, a string one step whatever its length. Struct field names,
enum tags and newtype wrappers do not, because decoding them cannot take more
memory than the input that spells them. This is a work bound, not a count of facts or an
exact heap-memory allowance. Ignored fields consume the same budget.
Facts, join tokens and rules average five bytes or more per step, so snapshots
made of them reach the byte cap first, even when most values are repeated symbols
or small integers. The step limit mainly bounds forged payloads of one-byte
elements. `Engine::serialize` reports either limit as `LimitExceeded`.
Declared collection lengths do not control allocation capacity, and one above the
byte cap is rejected before any element is read.

A snapshot has the tests of a condition twice: as the rule evaluates them, and as
CLIPS compares them, which decides what a rule that is loaded later can share. The
second form is compact, but rules with many test CEs and constraints reach the byte cap
at a smaller size of source than others.
Regression tests cover 50,000 runtime-asserted two-slot
template facts, 5,000 pending indexed join matches, and a 2,500-rule base in both
JSON and CBOR, and facts of repeated symbols close to the byte cap in both.
Runtime values allow 32 nested multifields; stored action/expression trees allow
16 levels, and 4 more in the conditions of a rule for the calls that stand for `|`,
`&`, `~` and `=` in a field constraint; alpha paths 64 value tests plus one ordered field-count test,
beta parent paths 66 nodes (including root
and terminal), and compiled NCC dependency depth 8. The source-language
quantifier nesting limit remains 4: one multi-pattern `exists` can lower to two
NCC layers. Requested call-depth configuration is
preserved; all restored engines apply the same effective 32-call ceiling and
64 active-expression-frame limit as fresh engines. NCC partner branches must share their declared prefix and cannot form callback cycles.
Derived template defaults have separate expansion bounds of 1,000,000 fields and
32 MiB of estimated storage, including repeated string payloads. These bounds are
checked before allocation and do not limit a declared maximum cardinality or
facts supplied explicitly. Static values already stored in a snapshot remain
subject to the ordinary snapshot byte and decode-step limits.
A multifield join token is checked by rebuilding its recorded split; other splits
are not re-enumerated. The match that decides about a partial match at a negated or
existential pattern is checked in the same way. If the network keeps the splits of a fact
because a constraint of the pattern had to be evaluated for each, finding the recorded one
takes one operation for each split up to it. Unless a call or a test CE had a say in
it, no earlier fact may match, but an allowance of 1,000,000 operations ends this second
check without an error. An engine spreads these searches over its life, and to repeat all
of them could take far longer than everything else: in
`(reading ?t) (not (reading ?u&:(> ?u ?t)))`, each of N ascending readings waits for the
next one, and N²/2 comparisons come before that. As in
matching, a bound field that rejects a value prunes every split sharing it:
`(key ?a) (key ?b) (not (lst $? ?a $? ?b $?))` costs at most about two passes
over the list for each pair of keys, provided the list does not repeat them.
Each capture length the split search tries is charged, plus the size of the fact
whenever a test copies a capture. A join that compares a capture with
a bound multifield of the same length is charged for each value it reads, up to
the first difference, plus one operation per 64 bytes of equally long strings.

A partial match that no fact decides about is compared with all facts, which makes some
engines too large to save. With a list of N fields and N keys that are not in it,
`(key ?k) (not (lst $? ?k $?))` tries N² splits, which exceeds the allowance at about 1,200
keys. An equality with an earlier variable, also inside a multifield, narrows many facts
down to those that hold the value, so `(tag ?t) (exists (item (tags $? ?t $?)))` stays
within the allowance. Without one, the cost is about tokens × facts:
`(tag ?t) (not (item (tags ?n&:(> ?n (+ ?t 100)) $?)))` fails to save at about 1,500 tags
and 1,500 items if none blocks a tag.
Graph validation has a 10,000,000-operation work allowance. Compiler-cache validation
has a separate equal one, and so has the search through the imports of modules for the
relations of their `deffacts`. Another is for the work before validation that finds what a
snapshot leaves out: the values of the partial matches and what the groups of
conditions depend on. What that finds is also limited to 64 MiB of estimated storage,
including the text of strings, because any number of partial matches can hold a part of
the same fact: a list of N fields that matches `(l $?a ?x $?b)` takes about N²
values. A value is charged before it is copied, and a short multifield with room for
eight fields, so patterns that bind many multislots can reach this limit before that on
bytes. Making the indexes of facts has two more allowances of the same size. It takes one
operation for each value that an index looks at and one for each 64 bytes of a string, and
each value under which an index files a fact counts as 56 bytes. An index of the fields of
multifields counts as soon as 16 facts belong there, because a search can then make it.
Validation charges
cross-products and test widths before evaluating them. Rules that differ only in a test CE
have conditions of their own in the network, but matches are compared and groups are looked
at once for all of them. Engines with expensive validation or large stored
state can exceed these persistence bounds; their direct engine API remains usable.

An engine that has discarded its partial matches because an operation exceeded
`max_partial_matches` or `max_split_attempts` has nothing to resume, so saving
it reports `LimitExceeded` until a reset succeeds. A snapshot with more partial
matches than its limit is rejected as `InvalidState`.

Writes use a bounded output buffer. Before they return bytes, they restore an engine
from these with all limits and checks of a read, so what has been saved can be restored.
JSON explicitly rejects non-finite floats. Recommended CBOR preserves
NaN payload bits, infinities, negative zero, and signed 64-bit integers.
Host-owned `ExternalAddress` identities, including nested values, are unsupported
and rejected rather than changed to null.

## Validation and errors

Restoration checks symbol pools, of which only that of the configured encoding may have
symbols, and value references; fact identities,
timestamps and indexes; template slot types, allowed values, ranges,
cardinalities, defaults and indexes; module and construct ownership; runtime
rule metadata; graph ancestry and memory ownership; exact positive joins;
the variables and tests of shared joins, that each rule finds all
variables that its tests and actions read, and that it owns the tests that it uses and
no others; that the fact that decides about a partial match at a `not` or `exists`
matches it, and that none does where no fact decides; complete NCC
ownership; the numbers, branches and subscribers of pattern nodes, and which of
them came after some facts; token reverse indexes; activation identity,
chronology, recency and strategy keys; compiler-cache references; and the symbols,
templates and relations that patterns and their tests name.
The splits retained for a constraint must divide their fact, pass the constant
tests and be in the order in which they were found. It rejects unfinished
predicate work. Historical predicate outcomes are retained, since re-evaluating
a predicate against globals changed later would alter refraction and resume
behavior. Dynamic default expressions receive the same value-identity and depth
checks as other compiled expressions, and their owning module must match their
template. Literal portions of initializers are checked without executing calls
or reading globals; unresolved globals can remain deferred until assertion or
reset.

These checks run at snapshot boundaries, not on ordinary evaluation paths.
Decoding creates a separate engine; an error cannot partially replace the caller's
existing engine. Callers receive owned errors distinguishing legacy data, unknown
version/capabilities, wrong format, limits, checksum failure, codec failure, and
invalid restored state. Byte, decode-step, nesting, and validation-work overruns
return `SerializationError::LimitExceeded` on both reads and writes. Invalid references and graph relationships remain
`InvalidState`, and malformed codec input remains `Decode`. The C and language
bindings preserve useful diagnostics through their existing snapshot error
categories.

Fact timestamps and beta node IDs use checked allocation. An exhausted counter
remains a valid snapshot state: reads, retraction, and persistence still work.
A new assertion returns an owned error; an unsuccessful `modify` preserves the
original fact. Reset starts a fresh fact chronology and the documented seed
state. Rule loading checks the complete definition (including all `or` variants)
before replacing an old rule, and reports exhaustion without partially changing
the network. A fresh engine is needed for further rule installation once beta
node IDs are exhausted. No counter wraps or silently reuses an old identity.
