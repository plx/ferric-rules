//! The `ferric` program under test.

use std::path::PathBuf;

/// Absolute path of the program. Cargo provides one; Bazel provides a path
/// relative to the directory it starts tests in, which a child started in a
/// directory of its own could not find.
pub fn ferric_program() -> PathBuf {
    std::env::current_dir()
        .expect("the test has a working directory")
        .join(env!("CARGO_BIN_EXE_ferric"))
}
