#!/usr/bin/env bash
# Runs `cargo check` with the Cargo and rustc of one release, offline, once for each
# FLAGS: a string of extra Cargo flags.
#
#   cargo_check.sh dependencies OUT FILES FLAGS...
#       Checks a workspace that has the manifests but empty crates, and packs what
#       Cargo made of the crates.io packages into OUT. FILES lists the manifests and
#       the sources that Cargo wants to exist.
#   cargo_check.sh test DEPENDENCIES FLAGS...
#       Checks the real workspace, starting from that archive.
#
# CARGO_BIN and VENDOR are relative to the current directory. WORK is the same
# directory for both commands, because Cargo reuses nothing that moved.
set -euo pipefail

command="$1" archive="$PWD/$2"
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

check() {
    local flags
    rustc --version
    for flags in "$@"; do
        echo "cargo check --locked $flags"
        # shellcheck disable=SC2086 # flags are deliberately word-split
        cargo check --locked $flags
    done
}

case "$command" in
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
                    members+=($(sed -n '/^\[package\]/,/^\[/s/^name = "\(.*\)"/-p \1/p' "$file"))
                    ;;
                */src/lib.rs) touch "$copy" ;;
                *) echo 'fn main() {}' >"$copy" ;;
            esac
        done <"$files"
        cd "$WORK/workspace"
        check "$@"
        # Only results for the packages of crates.io may be reused.
        cargo clean --locked "${members[@]}"
        tar -C "$WORK" -cf - target | gzip -1 >"$archive"
        ;;
    test)
        while IFS= read -r file; do
            mkdir -p "$WORK/workspace/$(dirname "$file")"
            cp -L "$file" "$WORK/workspace/$file"
        done < <(cd "$root" && find -L . -path ./external -prune -o -type f -print)
        tar -C "$WORK" -xzf "$archive"
        cd "$WORK/workspace"
        check "$@"
        ;;
esac
