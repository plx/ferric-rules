# CLIPS compatibility discovery corpus

The [granular corpus](corpus/README.md) provides reference-verified CLIPS programs,
coverage levels, exact output oracles, and active known-gap characterizations.
Run `bazel test //crates/ferric-rules:compat_corpus` for Ferric and
`bazel build //tests/compat:goldens` to recheck the CLIPS 6.30 oracles; the test
`//tests/compat:gate_test` rejects any disagreement.

The existing [semantic differential lane](../examples/ferric-semantic/README.md)
and `crates/ferric-rules/tests/ferric_semantic_regressions.rs` remain complementary.
