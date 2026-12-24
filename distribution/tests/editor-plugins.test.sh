#!/usr/bin/env bash
# Checks the editor plugins that `package.sh editors` built, and their checksums.
#   editor-plugins.test.sh <dir with the .vsix, the .zip and SHA256SUMS>
set -euo pipefail
dir="${1:?artifact directory}"
here="$(cd "$(dirname "$0")" && pwd)"
fail() { echo "FAIL $*" >&2; exit 1; }

one() { # one <pattern>: the only file with that name
  local found
  found="$(cd "$dir" && ls $1 2>/dev/null || true)"
  [ "$(printf '%s\n' "$found" | grep -c .)" = 1 ] || fail "expected one $1, found: ${found:-none}"
  printf '%s' "$found"
}
names() { unzip -Z1 "$dir/$1"; }
# `grep -q` would close the pipe early, which `pipefail` reports as an error.
has() { names "$1" | grep -Fx "$2" >/dev/null || fail "$1 has no $2"; }
lacks() { if names "$1" | grep -E "$2"; then fail "$1 contains the files above"; fi; }

vsix="$(one 'veld-vscode-*.vsix')"
zip="$(one 'veld-jetbrains-*.zip')"
version="${vsix#veld-vscode-}"; version="${version%.vsix}"
[ "$zip" = "veld-jetbrains-$version.zip" ] || fail "the plugins have two versions: $vsix, $zip"
base="$(grep -m1 '^version' "$here/../../Cargo.toml" | cut -d'"' -f2)"
[ "$version" = "${base%%-*}" ] || fail "the plugins are $version, veld is $base"

for file in extension/package.json extension/out/extension.js extension/out/launch.js \
  extension/syntaxes/veld.tmLanguage.json extension/schemas/veld.toml.schema.json \
  extension/node_modules/vscode-languageclient/package.json; do has "$vsix" "$file"; done
unzip -p "$dir/$vsix" extension/package.json | grep "\"version\": \"$version\"" >/dev/null || fail "$vsix has another version inside"
lacks "$vsix" '^extension/(src|test|package-lock\.json|PUBLISHING\.md)|\.map$|(^|/)\.env|\.vsix$'

has "$zip" "veld-jetbrains/lib/veld-jetbrains-$version.jar"
# The IDE has its own Kotlin library, and a second one clashes with it.
lacks "$zip" 'kotlin-stdlib|kotlinx-coroutines'

# Every archive has a checksum, once, and it is right.
for file in "$vsix" "$zip"; do
  [ "$(grep -c " [ *]\{0,1\}$file\$" "$dir/SHA256SUMS")" = 1 ] || fail "SHA256SUMS must name $file once"
done
(cd "$dir" && if command -v sha256sum >/dev/null 2>&1; then sha256sum -c SHA256SUMS; else shasum -a 256 -c SHA256SUMS; fi)
echo "ok   $vsix and $zip"
