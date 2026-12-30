# Go source build

The module path is `github.com/plx/ferric-rules/bindings/go`. Earlier source
snapshots used the nonexistent `github.com/prb/ferric-rules/bindings/go` path;
update imports and local `replace` directives when upgrading.

The `go` command needs a C compiler and the native static library, which is not
in the repository. From a checkout of the same Ferric revision, one of these
builds it for the current host and puts it beside the committed C header:

```sh
# With Bazel, which brings its own compilers:
bazel run //bindings/go/internal/ffi:install_native_lib

# With an installed Rust toolchain:
cargo build -p ferric-rules-ffi --release --features serde
cp target/release/libferric_rules_ffi.a bindings/go/internal/ffi/lib/
```

A Go consumer can then use a local module replacement:

```sh
go mod edit -replace github.com/plx/ferric-rules/bindings/go=/absolute/path/to/ferric-rules/bindings/go
go get github.com/plx/ferric-rules/bindings/go
```

The static library must match the source/header revision and target; rebuild it
after an update of the checkout. Cross platform bundled Go distribution is
deferred.

`bazel test //bindings/go/...` tests and lints the binding with neither step nor
an installed Go. See [CI_POLICY.md](CI_POLICY.md).

## API

The package is built around one type, `Engine`, created with `NewEngine`
(optionally `WithSource`, `WithSnapshot`, `WithStrategy`, `WithEncoding`,
`WithMaxCallDepth`, `WithMaxPartialMatches`, `WithMaxSplitAttempts`) and released
with `Close`. Engine methods serialize native access internally, so a single
`Engine` may be used from several goroutines; for parallel work, create one
`Engine` per goroutine. See the package examples (`example_test.go`) for typical
use.

- `WithSource` loads the source and resets the engine. A failure has the type and
  code that `Load` or `Reset` returns for the same source, such as `*ParseError`
  or `*CompileError`.
- `Run` and `RunWithLimit` take a `context.Context`. A cancelable context is
  checked between batches of at most 100 rule firings; cancellation returns
  the partial `RunResult` and an error wrapping `ctx.Err()`.
- `RunWithLimit` accepts zero for unlimited work and positive limits. Negative
  limits return a typed `InvalidArgumentError` before running.
- `Step` fires at most one activation and reports whether a rule fired.
- `WithMaxPartialMatches` limits the partial matches (tokens, activations, and
  what `not`, `exists` and multifield patterns list) held at a time; there is no
  limit without it. An operation that exceeds the limit fails with
  `ErrResourceLimit`, also `NewEngine` with `WithSource`, and so does every later
  one that matches or runs until `Reset` succeeds or `Clear` is called. Set a limit when others write the
  rules or the facts. It does not count the facts themselves, or bound the time
  that matching takes.
- `WithMaxSplitAttempts` limits the lengths that one operation tries for the
  multifields of patterns, which can take very long without a single match. An
  operation is one call of a method; in a run, it is the firing of one rule. There
  is no limit without it, and exceeding it has the same consequences as above.
- `Serialize` / `WithSnapshot` round-trip an engine. `WithSnapshot` rejects
  nil/empty bytes, combination with `WithSource` (even an empty source), and
  explicit configuration overrides; a restored engine uses its saved
  configuration.
- Most convenience methods that drop errors (for example `Rules`,
  `AgendaSize`, `GetOutput`) have `...E` variants that also report errors
  such as `ErrEngineClosed`.
- In a program with several modules, `AssertFact("A::item")` names the relation
  `item` of module `A`; a plain name depends on the current module (see
  [host-api.md](../../docs/host-api.md)). `FindFacts("item")` reads the
  relations of that name in all modules, `FindFacts("A::item")` that of `A`.
- A fact address that a rule stored (`?f <- (...)`, or the `<Dummy Fact>` slot
  default) is returned as an opaque `FactAddress`. `Index` reports the printed
  `<Fact-N>` number, or false for `<Dummy Fact>`. It is output only: asserting
  one returns `ErrInvalidArgument`, and the index is not a fact ID and repeats
  after `Reset`. Use fact IDs and application keys to look up facts. In JSON and
  other text encodings it is the CLIPS spelling, such as `<Fact-1>`.
