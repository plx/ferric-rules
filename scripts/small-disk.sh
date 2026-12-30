#!/usr/bin/env bash
# Limit Bazel's caches on a small disk.
#
#     scripts/small-disk.sh [FILE]
#
# Writes FILE, by default small-disk.bazelrc in the checkout, or deletes it when
# the disk is large. .bazelrc imports it if it exists.
set -euo pipefail

# One checkout with full caches takes about 40 GB, and each more about 9 GB.
SMALL_GB=100

file="${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/small-disk.bazelrc}"

# Used plus available, because a container with a quota reports the total size of
# its host's disk. Bazel keeps its caches and outputs below the home directory.
disk="$(df -Pk "$HOME")"
size="$(awk 'END { if ($3 $4 ~ /^[0-9]+$/) printf "%d", ($3 + $4) / 1048576 }' <<<"$disk")"
if [[ -z "$size" ]]; then
    printf 'small-disk: cannot read the size of the disk from df:\n%s\n' "$disk" >&2
    exit 1
fi

if ((size >= SMALL_GB)); then
    rm -f "$file"
    echo "Disk: $size GB. Bazel's caches keep the limits of .bazelrc."
    exit
fi

cat >"$file" <<EOF
# Written by scripts/small-disk.sh for a disk of $size GB. Run it again after the
# disk has changed; put settings of your own into .bazelrc.user.

# Bazel only trims when it is idle, so a build can exceed the size for a while.
common --experimental_disk_cache_gc_max_size=8G
common --experimental_disk_cache_gc_idle_delay=30s

# Unpacked dependencies have no limit on their size, only on their age.
common --repo_contents_cache_gc_max_age=1d
common --repo_contents_cache_gc_idle_delay=30s
EOF
echo "Disk: $size GB, which is small. Wrote lower limits for Bazel's caches to $(basename "$file")."
