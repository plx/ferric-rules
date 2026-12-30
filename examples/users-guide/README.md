# User's Guide examples

Runnable companions to [`docs/users-guide.md`](../../docs/users-guide.md).
Each subfolder is a small Cargo binary that demonstrates one section of the
guide end-to-end. The folder index follows the guide's section numbering.

The `00-` folders hold the programs published on the documentation site:
[`00-landing/`](00-landing/) for the landing page and
[`00-getting-started/`](00-getting-started/) for the getting-started page.

| Section | Example folder |
| ------: | --------------------------------------------------------------- |
|     §2  | [`01-minimal-embedding/`](01-minimal-embedding/)                 |
|     §3  | [`02-ordered-vs-template/`](02-ordered-vs-template/)             |
|     §4  | [`03-salience-and-guards/`](03-salience-and-guards/)             |
|     §5  | [`04-pattern-menagerie/`](04-pattern-menagerie/)                 |
|     §6  | [`05-rhs-actions/`](05-rhs-actions/)                             |
|     §7  | [`06-functions-and-generics/`](06-functions-and-generics/)       |
|     §8  | [`07-globals/`](07-globals/)                                     |
|     §9  | [`08-modules-and-focus/`](08-modules-and-focus/)                 |
|     §10 | [`09-driving-from-rust/`](09-driving-from-rust/)                 |
|     §11 | [`10-io-channels/`](10-io-channels/)                             |
|     §12 | [`11-configuration/`](11-configuration/)                         |
|     §13 | [`12-error-handling/`](12-error-handling/)                       |
|     §14 | [`13-snapshots/`](13-snapshots/)                                 |
|     §15 | [`14-pipeline/`](14-pipeline/)                                   |

## Running

`cargo run` in an example folder builds and runs that example. So does Bazel, from
anywhere in the repository and without an installed Rust toolchain:

```sh
bazel run //examples/users-guide/01-minimal-embedding
```

These are the checks that CI runs on every pull request that can affect them:

```sh
bazel test //examples/users-guide/...                        # run every example
bazel test //tools/users-guide-sync:published_examples_test  # compare the published snippets
```

An example fails its test by exiting with an error, so it asserts its own results.

## Layout

Each example folder follows the same shape:

```
NN-slug/
├── Cargo.toml         # binary crate that depends on the `ferric-rules` facade
├── BUILD.bazel        # `users_guide_example()`: the program and its test
├── README.md          # links back to the matching guide section
├── rules/             # `.clp` rule sources, loaded via include_str!
│   └── *.clp
└── src/main.rs        # Rust driver for the rules
```

Trivial "hello world" examples inline the rule source as a string literal
in `main.rs`; everything else lives in `rules/` so the rule logic stays
readable and re-usable. The `00-` examples keep `rules.clp` in `src/`, where the
published pages tell readers to save it.

A new example also goes into `CARGO_MEMBERS` in `bazel/cargo/package.bzl` and into
`sources` in this folder's `BUILD.bazel`.

## Keeping the guide and the site in sync

Each runnable code block in the guide may carry an HTML-comment marker
immediately above the fence, e.g.

````markdown
<!-- example: 01-minimal-embedding/src/main.rs -->
```rust
fn main() { /* ... */ }
```
````

The `users-guide-sync` tool (`tools/users-guide-sync/`) reads the guide,
finds every marked block, and verifies (after light whitespace
normalization: trimming lines and dropping blank lines) that the snippet
appears in the named example file. If guide and example drift apart, CI
fails with a pointer to the offending block. Untagged blocks are ignored, but
the tool records how many tagged blocks each document has: update that number
when you add or remove one.

The tool also reads the site's getting-started page and its landing page, where
the marker is a comment line above the `String.raw` constant. Blocks that readers
use as they stand have stricter markers than `example:`, which accepts any
fragment. A block marked `example-file:` must equal the named file, and one marked
`example-region:` must equal the lines of the file between `// begin example` and
`// end example`.
