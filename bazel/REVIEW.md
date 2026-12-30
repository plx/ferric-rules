# Review instructions: `bazel/`

These checks add to the root `REVIEW.md` for changes under this directory, which has
the build rules and the pinned toolchains. A mistake here seldom breaks the build. It
makes many targets build or test something other than their names say.

## Treat as Important

- **A check that no longer checks.**
  - `rust/defs.bzl` gives every target the lint levels of its `Cargo.toml`, the
    declared `cfg`s and its features. A test without the features of its package
    loses the tests behind them and still passes.
  - `go/module_srcs.bzl` finds Go tests that no `go_test` lists, and `cargo_package`
    in `cargo/package.bzl` finds packages missing from `CARGO_MEMBERS` and sources
    that are in no target. Keep these failures.
  - `cc/header_compile_test.bzl` expects a certain error message, so that a header
    that fails for another reason does not count.
- **Sanitizers that see nothing.** `sanitizers/defs.bzl` and `go/asan.bzl` instrument
  Rust's standard library and the C code too, and stop at the first report.
  `canary_*_test` in `crates/ferric-rules-ffi` has a program with a real bug for each
  sanitizer. A new instrumented configuration needs its own.
- **What ships.** A test of a shipped artifact uses a `shipped_*` rule of
  `rust/profiles.bzl`, so that the same test can run on the release build. With a
  plain `opt_*` rule, no run ever tests what users get. A `release_*` rule below a
  target of `//...` puts the slow build into every PR.
- **The oldest supported Rust.** `cargo/cargo_check.sh` runs the Cargo and rustc
  of the release that the target names, whatever `rust-toolchain.toml` says.
  `msrv_1_75_test` (the workspace without the Python crate) and
  `python_msrv_1_83_test` keep `--locked`, and each checks the default features and
  `--all-features`. The archive that each starts from has only results for
  packages of crates.io, never for this workspace.
- **Fixtures without a network.** The evidence actions in `compat/defs.bzl` keep
  `block-network`: the examples are programs from the internet.
- **Downloads** have a SHA-256 or integrity value, and `MODULE.bazel.lock` is what
  Bazel wrote, never an edit by hand.
- **Rules that ask the machine.** A repository rule, or an action that starts a
  program of the host, makes a result depend on the machine, and others get that
  result from the cache. `python/maturin_dist.py` does it on purpose: it links with
  the machine's C compiler, as a source install does.

## Always check

- **Facts that are here a second time.** Nothing compares most of them:
  - `EDITION`, `RUST_VERSION` and `VERSION` in `rust/defs.bzl` with
    `[workspace.package]` in `Cargo.toml`;
  - the releases in `checks.MODULE.bazel` with `rust-version` in the root and Python
    `Cargo.toml`, and its Verus release with `VERUS_RELEASE` in
    `scripts/install-verification-tools.sh`;
  - `RELEASE_SETTINGS` in `rust/profiles.bzl` with `[profile.release]` and
    `.bazelrc`;
  - `PYTHON_VERSIONS` in `python/defs.bzl` with `python.MODULE.bazel` and the
    `requires-python` of the Python crate. A version missing from it is not tested.
- **Another configuration builds the engine again.** A transition or a `with_cfg`
  rule outside the profiles in `rust/profiles.bzl` compiles every crate once more.
  The PR says why it is worth that.
- **`bazel mod tidy`** drops `rustc_linux_x86_64_1_99_1` from `checks.MODULE.bazel`,
  although `sanitizers/` uses it. Do not apply that.

## Evidence required

- A finding about a macro names a target that uses it and what that target now
  leaves out.
