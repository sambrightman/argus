#!/usr/bin/env bash
# The shell popup's history tests (crates/argus-tui/src/shell_history_tests.rs)
# on bash 4.0 to 5.2, built from GNU's releases into target/bash-versions
# (CI runs them on Ubuntu's bash and macOS's): a preloaded bash must leave its
# history as a bash started when it's shown would. bash before 4.4 isn't
# preloaded with its history read ahead: those check it's left alone.
#
#   scripts/test-bash-versions.sh [VERSION…]   (default: 4.0 4.1 4.2 4.3 4.4.18 5.0 5.1 5.2)
#
# About ten minutes, most of it building.
set -euo pipefail

cd "$(dirname "$0")/.."
versions=("$@")
[ ${#versions[@]} -gt 0 ] || versions=(4.0 4.1 4.2 4.3 4.4.18 5.0 5.1 5.2)
root=$PWD/target/bash-versions
mkdir -p "$root"

bashes=()
for v in "${versions[@]}"; do
    bin=$root/$v/bin/bash
    if [ ! -x "$bin" ]; then
        echo "building bash $v"
        src=$root/src-$v
        rm -rf "${src:?}"
        mkdir -p "$src"
        curl -fsSL "https://ftp.gnu.org/gnu/bash/bash-$v.tar.gz" | tar xz -C "$src" --strip-components=1
        # (old sources, today's compilers: their errors made warnings again)
        (cd "$src" &&
            CFLAGS="-O1 -std=gnu89 -Wno-implicit-function-declaration -Wno-implicit-int \
-Wno-int-conversion -Wno-incompatible-pointer-types -Wno-return-type -Wno-deprecated-non-prototype" \
                ./configure --prefix="$root/$v" --without-bash-malloc --disable-nls >"$root/build-$v.log" 2>&1 &&
            make -j8 >>"$root/build-$v.log" 2>&1 &&
            make install >>"$root/build-$v.log" 2>&1) ||
            { echo "bash $v didn't build: see $root/build-$v.log"; continue; }
    fi
    "$bin" --version | head -1
    bashes+=("$bin")
done

[ ${#bashes[@]} -gt 0 ] || { echo "no bash built"; exit 1; }
# (every case on every bash: a failure names the bash)
ARGUS_TEST_BASHES=$(IFS=:; echo "${bashes[*]}") \
    cargo nextest run -p argus-git-tui --no-fail-fast history_tests
