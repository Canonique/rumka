#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
# SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0
#
# Checks or replaces the vendored copy of Umka.
#
#   tools/vendor-umka.sh check [ARCHIVE]    fail unless the copy matches the release
#   tools/vendor-umka.sh update [ARCHIVE]   replace the copy with the release's files
#
# The version, the address and the SHA-256 of the release archive are in
# crates/rumka-sys/vendor.txt. Without ARCHIVE the script downloads it.
# The files are copied byte for byte.

set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
crate="$root/crates/rumka-sys"
mode=${1:-check}
archive=${2:-}

# The library, and the programs that the tests and the fuzz seeds use.
paths=(LICENSE src tests examples)

field() {
    sed -n "s/^$1 = //p" "$crate/vendor.txt"
}

version=$(field version)
url=$(field url)
sha256=$(field sha256)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

if [[ -z $archive ]]; then
    archive="$work/umka.tar.gz"
    curl --fail --silent --show-error --location --proto '=https' --tlsv1.2 -o "$archive" "$url"
fi
echo "$sha256  $archive" | sha256sum --check --quiet -

mkdir "$work/release" "$work/expected"
tar -xzf "$archive" -C "$work/release" --strip-components=1
for path in "${paths[@]}"; do
    cp -R "$work/release/$path" "$work/expected/$path"
done

case $mode in
    check)
        diff -r "$work/expected" "$crate/umka"
        echo "crates/rumka-sys/umka matches Umka $version"
        ;;
    update)
        rm -rf "$crate/umka"
        cp -R "$work/expected" "$crate/umka"
        echo "crates/rumka-sys/umka is now Umka $version; see CONTRIBUTING.md"
        ;;
    *)
        echo "usage: $0 check|update [ARCHIVE]" >&2
        exit 2
        ;;
esac
