//! Checks that panics unwind in every profile that ships the C library.
//!
//! The artifacts themselves are built, linked into C programs and run by the
//! `panic_containment*_c_test` targets in this crate's BUILD.bazel.

use std::path::Path;

/// Returns the workspace root directory (two levels above `CARGO_MANIFEST_DIR`,
/// since `ferric-rules-ffi` lives at `crates/ferric-rules-ffi`).
fn workspace_root() -> String {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    Path::new(manifest_dir)
        .parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root")
        .to_str()
        .expect("workspace root is valid UTF-8")
        .to_string()
}

fn workspace_manifest() -> String {
    std::fs::read_to_string(Path::new(&workspace_root()).join("Cargo.toml"))
        .expect("workspace Cargo.toml must be readable")
}

/// Confirm that the default test profile retains normal unwind semantics.
///
/// If `panic = "abort"` were active for test builds, `catch_unwind` would
/// terminate the process instead of returning `Err`. The fact that this test
/// passes proves the test profile is NOT using `panic = "abort"`.
#[test]
fn default_test_profile_uses_unwind() {
    let result = std::panic::catch_unwind(|| {
        panic!("deliberate panic to verify unwind semantics");
    });
    assert!(
        result.is_err(),
        "catch_unwind should have caught the panic — test profile must use unwind, not abort"
    );
}

#[test]
fn ffi_profiles_use_unwind_for_containment() {
    let manifest = workspace_manifest();
    for profile in ["ffi-dev", "ffi-release"] {
        let marker = format!("[profile.{profile}]");
        let start = manifest
            .find(&marker)
            .unwrap_or_else(|| panic!("missing {marker}"));
        let rest = &manifest[start + marker.len()..];
        let end = rest.find("\n[").unwrap_or(rest.len());
        assert!(
            rest[..end].contains("panic = \"unwind\""),
            "{profile} must retain unwind support for generated C wrappers"
        );
    }
}
