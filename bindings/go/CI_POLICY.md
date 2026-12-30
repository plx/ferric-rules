# Go Bindings CI Policy

## What CI runs

Bazel tests, so the same command gives the same result locally:

```sh
bazel test //bindings/go/...
```

CI also runs [the `go` command](#the-go-command) once, as a user of the module
would, for what those tests leave out.

Under `//bindings/go`:

| Target | Checks |
| --- | --- |
| `:go_test`, `internal/ffi:ffi_test` | all tests, with the race detector |
| `:go_asan_test`, `internal/ffi:ffi_asan_test` | all tests, with AddressSanitizer and LeakSanitizer (Linux x86-64) |
| `:golangci_lint_test` | `golangci-lint` with `.golangci.yml`, on the whole module |
| `internal/ffi:update_header_test` | the committed `ferric.h` is the generated one |

They run with the Go version in `go.mod`, the oldest that we support. Only the
AddressSanitizer tests need a later one, named in `bazel/go.MODULE.bazel`. The
version of `golangci-lint` is in `tools/multitool.lock.json`.

Bazel does not repeat a test that passed on the same inputs. The property tests
choose new random inputs on every run; `--nocache_test_results` repeats them.

When the header test fails, `bazel run //crates/ferric-rules-ffi:update_header`
updates both committed copies.

To run some tests, give the flags of a Go test program, and `--test_output=all`
to see their output:

```sh
bazel test //bindings/go:go_test --test_arg=-test.run=TestEngine --test_output=all
```

### The go command

The Bazel tests link an engine with debug assertions, and rules_go ignores the
`#cgo LDFLAGS` line of `internal/ffi/ffi.go`. Only this step covers that line and
the release library that [README.md](README.md) tells users to install:

```sh
bazel run //bindings/go/internal/ffi:install_native_lib
bazel run @rules_go//go -- -C "$PWD/bindings/go" test ./...
```

It uses the machine's C compiler, and Go downloads the modules of `go.mod`.

## Repeat-run stress testing (local)

Go bindings use CGo and serialized native ownership whose lifecycle races may
not appear in a single run. CI runs the suite at most once; repeat runs are a
local tool for concurrency-related changes:

```sh
bazel test --runs_per_test=30 //bindings/go:go_test //bindings/go/internal/ffi:ffi_test
```

Use 30 or more after concurrency-related changes: the original due diligence
review surfaced intermittent failures at that level.

### Interpreting failures

Race-detector and repeat-run failures typically indicate:

- **Native overlap or stale handles**: every raw handle operation must remain
  inside its serialized lifetime lease through output/error copying. Goroutine
  migration is supported; constructors pin only while copying TLS diagnostics.
- **Race conditions**: concurrent access to shared state without proper
  synchronization. The race detector reports the exact goroutines and memory
  locations involved.
- **Resource leaks**: C-allocated memory not freed promptly, causing
  use-after-free or double-free under repeated runs.

If a failure is not reproducible locally, increase the count or try running on a
Linux VM to match CI conditions.

## Native ownership sanitizer

The AddressSanitizer tests link an engine whose Rust code, the standard library
included, is instrumented too. LeakSanitizer is enabled so that both successful
copy/free cycles and partial conversion failures must release every
Ferric-owned allocation. `//crates/ferric-rules-ffi:canary_rust_use_after_free_test`
checks that the engine is really instrumented.

Go slices passed to `AssertFact` or `AssertTemplate` remain caller-owned.
The binding borrows their converted elements only while calling
`ferric_value_multifield_copy`; the returned recursive tree is entirely
Ferric-owned and is released through `ferric_value_free`. No Go or C allocator
storage is transferred to Rust's value cleanup.

A report has the names of functions if `llvm-symbolizer` is installed and the
program keeps its symbols:

```sh
bazel test --strip=never //bindings/go:go_asan_test //bindings/go/internal/ffi:ffi_asan_test
```

The broader operating-system and clean-consumer binding matrix is tracked
separately by FR-DIST-008.
