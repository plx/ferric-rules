# Host values and fact handles

The pre-1.0 host API separates values supplied by applications from the local
keys used inside RETE. Use names to create facts, `engine.symbol_value` for
symbols, and returned `FactHandle`s for lookup/retraction.

```rust
use ferric_rules_runtime::{Engine, EngineConfig, HostValue};
let mut engine = Engine::new(EngineConfig::default());
let ready = engine.symbol_value("ready")?;
let id = engine.assert_ordered("candidate", vec![HostValue::from(42_i64), ready])?;
let copy = engine.get_fact_owned(id)?.unwrap();
engine.retract(id)?;
let replacement = engine.assert(copy)?;
# Ok::<(), ferric_rules_runtime::EngineError>(())
```

Primitive integers, floats and strings remain ordinary inputs. A raw core
`Value::Symbol` or `Value::InstanceName` has no engine provenance and is
rejected, including inside a multifield; create them with
`Engine::symbol_value` and `Engine::instance_name_value`. `HostValue::multifield` retains its elements' ownership and rejects
mixed origins. Nested void values and invalid string encodings are rejected
before assertion. Host values allow 32 multifield levels and one million total
values per assertion. Opaque external tokens remain valid in memory and are
explicitly rejected by snapshot serialization.

Rule-language `Value::FactAddress` values are distinct from host `FactHandle`s.
They retain their printed index after retraction and snapshots preserve their
internal identity. Host assertions reject them, including nested values and
owned fact copies. The `<Dummy Fact>` default of an unset `FACT-ADDRESS` slot
names no fact, so the Rust API accepts it and an owned copy of such a fact can
be reasserted.

The other bindings return an address as an opaque, read-only value that carries
only the public index printed as `<Fact-N>`, or no index for `<Dummy Fact>`, so
facts and globals that hold one stay readable. They reject every address as
input, `<Dummy Fact>` included. The index is display metadata, not an identity:
it repeats after `reset`, a stale address keeps it, and it is not a host fact
handle. Inspect or retract facts using the host handles returned by the engine,
and keep application IDs in facts.

| Binding | Fact-address value | Public index |
| --- | --- | --- |
| C | `FERRIC_VALUE_TYPE_FACT_ADDRESS` | `integer`, or `-1` for `<Dummy Fact>` |
| Go | `FactAddress` | `Index()` |
| Swift | `Value.factAddress(index:)` | associated value |
| Node | `FerricFactAddress` | `index` |
| Python | `FactAddress` | `index` |

`SymbolHandle` and `HostValue` can move between threads along with their engine.
Symbols survive `reset`. They are invalid after `clear` or in a separately
restored engine. Clone an owned fact value with `HostFact::value` when it needs
to escape the fact's borrow; ordinary `facts`/`get_fact` queries continue borrowing
stored facts without cloning their values. An owned template fact is rejected
if its template's name, slot meanings or constraints changed after capture.

`FactHandle::as_raw` and `from_raw` serve numeric embedding APIs. Numbers are
process-unique unsigned 64-bit handles (including values above signed 64-bit and
JavaScript safe-integer ranges), stable while a fact lives in one engine, and checked by that
engine. A foreign or stale handle cannot select a numerically colliding RETE
slot. Retraction removes its mapping; reset clears fact handles; clear and
restoration establish fresh host identities. Snapshot facts and subsequent rule
behavior survive, but cached host handles do not. Put durable application IDs
in fact fields and query them after restoration.

An engine with `EngineConfig::max_partial_matches` or
`EngineConfig::max_split_attempts` can fail to assert or retract a fact with
`EngineError::PartialMatchLimit` or `EngineError::SplitAttemptLimit`. The change to
working memory stands, but the engine matches nothing until `reset` succeeds or
`clear` is called; see
[Limit on partial matches](compatibility.md#limit-on-partial-matches) and
[Limit on split attempts](compatibility.md#limit-on-split-attempts). The other
bindings have the same options. They report both limits as one error, whose message
names the limit:

| Binding | Options | Error |
| --- | --- | --- |
| C | `FerricConfig.max_partial_matches` and `.max_split_attempts`, 0 for no limit | `FERRIC_ERROR_RESOURCE_LIMIT` |
| Go | `WithMaxPartialMatches`, `WithMaxSplitAttempts` | `ErrResourceLimit`, `*ResourceLimitError` |
| Swift | `EngineConfig.maxPartialMatches`, `.maxSplitAttempts` | `EngineError.native` with code 16 |
| Node | `maxPartialMatches`, `maxSplitAttempts` | `FerricResourceLimitError` |
| Python | `max_partial_matches`, `max_split_attempts` | `FerricResourceLimitError` |

`ferric_engine_new_with_source_config` returns no error code. C hosts that need one
load the source into an engine from `ferric_engine_new_with_config` and reset it.

This is a deliberate API break: `Engine::assert` accepts an owned `HostFact`,
not an arbitrary core `Fact`; use `assert_ordered` or `assert_template_slots`
for new facts. Use `()` for empty ordered fields. Template slot/value pairs
avoid mismatched parallel arrays, and duplicate slots are rejected. Scalar
values for multislots become one-element multifields.

Ordered assertion takes a relation name as source text in the current module does: it is
the relation that this module has or imports, or a new one of this module (see
[Facts and Modules](compatibility.md#facts-and-modules)). The name of a deftemplate that
the module sees is rejected; use the template assertion API. Unlike source text, it also
rejects a name of which the module sees no relation while another module has one. `A::p`
names the relation `p` of module A, whichever module is current, and gives A a new one if
it sees none. If A only imports one, the name is rejected; use the module that has it. A new
relation that would conflict with an import is rejected as well (`[CSTRCPSR3]`). These
errors, and that for a malformed or empty name, are `EngineError::InvalidHostValue`. An
unknown module is `EngineError::ModuleNotFound`. An assertion that is rejected for its name
changes nothing. The other bindings report the two errors as
`FERRIC_ERROR_INVALID_ARGUMENT` and `FERRIC_ERROR_NOT_FOUND` (C, and as their codes 9 and 3
in Swift), `ErrInvalidArgument` and `ErrNotFound` (Go), or `FerricRuntimeError` and
`FerricModuleNotFoundError` (Node and Python).

`reset` makes `MAIN` current, a load leaves its last module current, and focus calls and
runs change the [current module](compatibility.md#current-module). So does an assertion or
a retraction that activates a rule with auto-focus. Use qualified names in programs with
several modules. `load_str`, `eval_str` and the string assertions of the bindings take CLIPS
source: there, a relation has no qualifier, and a name that the current module does not see
silently becomes a new relation.

`find_facts("p")` returns the facts of the relations `p` of all modules, in no particular
order, and `find_facts("A::p")` those of the relation of A. The relation name of a fact has
no qualifier; `relation_module_name` gives the module of a relation in Rust. An owned
ordered fact goes back to its own relation, whichever module is current; if that name is a
deftemplate there now, it is rejected. A name that source text cannot give a relation, such
as `test`, is accepted. No rule can match such a fact, and `load-facts` refuses it in a file
that `save-facts` wrote.

A host names a template in the same way in every binding, whether it asserts a fact or
asks for the names of the slots. Unlike that of an ordered relation, a plain name does not
always mean what the current module sees:

- `MODULE::name` is the template of that module, whether it was declared as
  `(deftemplate MODULE::name ...)` or as `(deftemplate name ...)` in the module. It need
  not be visible in the current module.
- A plain name that a declaration has is that template, whichever module is current, even
  if that module has one of its own, declared as `MODULE::name`; use the qualified name for
  that. Only one module can have a declaration with this plain name (see
  [Template declaration spellings across modules](compatibility.md#template-declaration-spellings-across-modules)).
- Any other plain name is the template that the current module has or imports, as in
  source text.

An assertion with a name that means no template is `EngineError::TemplateNotFound`, also if
its module is unknown. `template_slot_names` returns `None` for it.

`templates()` and the facts that a host reads have the name of the declaration, so that
this name always leads back to the same template.

The `core` crate and borrowed RETE inspection remain low-level facilities.
`resolve_core_symbol` is an explicit adapter for a raw key obtained from the
same engine's borrowed state. Core keys alone are not portable input values.
Ordinary symbol lookup uses `resolve_symbol(SymbolHandle)` and checks ownership.
