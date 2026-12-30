# Sourced by the actions that run the go command, or a program that runs it.

# enter_module GOROOT_FILE PROXY_MARKER MODULE_DIR FILE...
#
# Changes to a copy of a Go module, in which the go command works offline.
# CC, CGO_CFLAGS and CGO_LDFLAGS name the C compiler for the cgo package.
enter_module() {
    local root="$PWD" file copy variable module="$3"
    # The go command rejects symlinks in //go:embed, which the standard library uses.
    GOROOT="$(dirname "$(realpath "$1")")"
    GOPROXY="file://$(dirname "$(realpath "$2")")/modcache/cache/download"
    shift 3

    work="$(mktemp -d)"
    trap 'rm -rf "$work"' EXIT
    mkdir "$work/src" "$work/tmp" "$work/home"
    for file in "$@"; do
        copy="$work/src/${file#"$module/"}"
        mkdir -p "${copy%/*}"
        cp -L "$file" "$copy"
    done

    # The toolchain names its files relative to the execution root.
    for variable in CC CGO_CFLAGS CGO_LDFLAGS; do
        printf -v "$variable" %s "$(sed -E \
            "s@(^|[ =:,]|-I|-L|-B|-isystem|-iquote)(external|bazel-out)/@\\1$root/\\2/@g" <<<"${!variable}")"
        export "${variable?}"
    done
    export CGO_ENABLED=1 CGO_CFLAGS_ALLOW='.*' CGO_LDFLAGS_ALLOW='.*'

    export GOROOT GOPROXY PATH="$GOROOT/bin:/usr/bin:/bin"
    export GOTOOLCHAIN=local GOWORK=off GOSUMDB=off GOFLAGS=-modcacherw
    export HOME="$work/home" TMPDIR="$work/tmp" GOPATH="$work/gopath" GOCACHE="$work/gocache"
    cd "$work/src"
}
