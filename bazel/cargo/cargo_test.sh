#!/usr/bin/env bash
# Runs Cargo commands with the Cargo and rustc of one release, offline. Each COMMAND is
# a string such as "check --workspace".
#
#   cargo_test.sh dependencies OUT FILES COMMAND...
#       Runs them on a workspace that has the manifests but empty crates, and packs
#       what Cargo made of the crates.io packages into OUT. FILES lists the manifests
#       and the sources that Cargo wants to exist.
#   cargo_test.sh test DEPENDENCIES COMMAND...
#       Runs them on the real workspace, starting from that archive.
#
# CREATES lists files that they have to leave in the target directory.
# CARGO_BIN and VENDOR are relative to the current directory. WORK is the same
# directory for both commands, because Cargo reuses nothing that moved.
set -euo pipefail

mode="$1" archive="$PWD/$2"
shift 2
root="$PWD"
sysroot="$(cd "$(dirname "$(realpath "$CARGO_BIN")")/.." && pwd)"

mkdir "$WORK" # fails if something else uses it
trap 'rm -rf "$WORK"' EXIT
mkdir "$WORK/workspace" "$WORK/cargo"
ln -s "$(realpath "$VENDOR")" "$WORK/vendor"
export CARGO_HOME="$WORK/cargo" CARGO_TARGET_DIR="$WORK/target"
export CARGO_NET_OFFLINE=true RUSTFLAGS="-D warnings"
export RUSTC="$sysroot/bin/rustc" PATH="$sysroot/bin:/usr/bin:/bin"
unset RUSTUP_TOOLCHAIN
cat >"$CARGO_HOME/config.toml" <<TOML
[source.crates-io]
replace-with = "vendored"
[source.vendored]
directory = "$WORK/vendor"
TOML

run() {
    local command file
    rustc --version
    for command in "$@"; do
        echo "cargo --locked $command"
        # shellcheck disable=SC2086 # deliberately split into words
        cargo --locked $command
    done
    for file in ${CREATES:-}; do
        ls -l "$CARGO_TARGET_DIR/$file"
    done
}

case "$mode" in
    dependencies)
        files="$1"
        shift
        members=()
        while IFS= read -r file; do
            copy="$WORK/workspace/$file"
            mkdir -p "$(dirname "$copy")"
            case "$file" in
                *Cargo.toml | *Cargo.lock)
                    cp -L "$file" "$copy"
                    members+=($(sed -n '/^\[package\]/,/^\[/s/^name = "\(.*\)"/\1/p' "$file"))
                    ;;
                */src/lib.rs) touch "$copy" ;;
                *) echo 'fn main() {}' >"$copy" ;;
            esac
        done <"$files"
        cd "$WORK/workspace"
        run "$@"
        # Only results for the packages of crates.io may be reused. Without its
        # fingerprint, Cargo builds a crate again.
        for member in "${members[@]}"; do
            rm -r "$CARGO_TARGET_DIR"/*/.fingerprint/"$member"-* 2>/dev/null || true
        done
        tar -C "$WORK" -cf - target | gzip -1 >"$archive"
        ;;
    test)
        while IFS= read -r file; do
            mkdir -p "$WORK/workspace/$(dirname "$file")"
            cp -L "$file" "$WORK/workspace/$file"
        done < <(cd "$root" && find -L . -path ./external -prune -o -type f -print)
        tar -C "$WORK" -xzf "$archive"
        cd "$WORK/workspace"
        run "$@"
        ;;
esac
