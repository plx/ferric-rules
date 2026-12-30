#!/usr/bin/env bash
# Tests small-disk.sh with a stand-in for df.
# Usage: small_disk_test.sh SMALL_DISK_SH
set -euo pipefail

script="$PWD/$1"
file="$TEST_TMPDIR/small-disk.bazelrc"
mkdir "$TEST_TMPDIR/bin"
export HOME="$TEST_TMPDIR" PATH="$TEST_TMPDIR/bin:$PATH"

# df_reports TOTAL USED AVAILABLE, in GB
df_reports() {
    cat >"$TEST_TMPDIR/bin/df" <<EOF
#!/bin/sh
echo "Filesystem 1024-blocks Used Available Capacity Mounted on"
echo "/dev/disk $(($1 * 1048576)) $(($2 * 1048576)) $(($3 * 1048576)) 1% /"
EOF
    chmod +x "$TEST_TMPDIR/bin/df"
}

fail() {
    echo "FAIL: $1" >&2
    exit 1
}

df_reports 252 60 10
"$script" "$file"
grep -q '^common --experimental_disk_cache_gc_max_size=8G$' "$file" ||
    fail "a quota of 70 GB on a disk of 252 GB is small"

df_reports 60 20 40
rm "$file"
"$script" "$file"
[[ -f "$file" ]] || fail "a disk of 60 GB is small"

printf '#!/bin/sh\necho nonsense\n' >"$TEST_TMPDIR/bin/df"
if "$script" "$file"; then fail "output of df without numbers is an error"; fi
[[ -f "$file" ]] || fail "an error must leave the file alone"

df_reports 500 100 400
"$script" "$file"
[[ ! -e "$file" ]] || fail "a disk that is large now needs no limits"
