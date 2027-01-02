#!/usr/bin/env bash
# Try the keeper with a key, a home, and a keychain of its own. Those of whoever runs this stay out of it.
set -euo pipefail

cd "$(dirname "$0")"
folder="$(mktemp -d)"
folder="$(cd "$folder" && pwd -P)"
keychain="$folder/home/Library/Keychains/test.keychain-db"
trap 'HOME="$folder/home" security delete-keychain "$keychain" 2>/dev/null || true; rm -rf "$folder"' EXIT

export MACOSX_DEPLOYMENT_TARGET=11.0
build=(cargo --quiet build --locked --release --target-dir target/test)
"${build[@]}" --bin release-key
FERRUS_RELEASE_PUBLIC_KEY="$(target/test/release/release-key new "$folder/release.key")"
export FERRUS_RELEASE_PUBLIC_KEY
"${build[@]}" --bin ferrus-keeper --example ask

# Only a keychain in the home of the user has the list of programs that macOS checks by the hash of their code.
export HOME="$folder/home"
mkdir -p "$HOME/Library/Keychains" "$HOME/Library/Preferences"
security create-keychain -p test "$keychain"
security set-keychain-settings "$keychain"
security default-keychain -s "$keychain"
security list-keychains -s "$keychain"
[[ "$(security default-keychain)" == *"$keychain"* ]]

hash_of() {
  codesign -dvvv "$1" 2>&1 | sed -n 's/^CDHash=//p'
}
# A program with its identifier, and the options of its signature.
program() {
  local name="$1"
  shift
  cp target/test/release/examples/ask "$folder/$name"
  codesign --force --sign - --identifier "test.$name" "$@" "$folder/$name" 2>/dev/null
}
signature_of() {
  FERRUS_RELEASE_KEY="$(cat "$folder/release.key")" \
    target/test/release/release-key sign "$(hash_of "$folder/$1")" "$FERRUS_RELEASE_PUBLIC_KEY"
}
is() {
  if [ "$2" != "$3" ]; then
    echo "FAILED: $1: expected '$3', got '$2'" >&2
    exit 1
  fi
  echo "ok: $1"
}
item() {
  security find-generic-password -s Ferrus "$keychain" >/dev/null 2>&1 && echo there || echo none
}

cat >"$folder/entitlements.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>com.apple.security.get-task-allow</key><true/></dict></plist>
PLIST
program one --options runtime
program two --options runtime
program other --options runtime
program open
program debugged --options runtime --entitlements "$folder/entitlements.plist"
mkdir "$folder/first" "$folder/second"
cp target/test/release/ferrus-keeper "$folder/first/"
codesign --force --sign - --identifier dev.ferrus.keeper --options runtime "$folder/first/ferrus-keeper" 2>/dev/null
first="$folder/first/ferrus-keeper"
second="$folder/second/ferrus-keeper"

zero="$(printf '00%.0s' {1..32})"
key="$(printf '5a%.0s' {1..32})"
new="$(printf 'a5%.0s' {1..32})"
none="$(printf '00%.0s' {1..64})"
one="$(signature_of one)"
two="$(signature_of two)"

is "a program without a signature is refused" "$("$folder/other" "$first" "$none" write "$key")" "1 $zero"
is "so is one with the signature of another" "$("$folder/other" "$first" "$one" write "$key")" "1 $zero"
is "and one that lets libraries in" "$("$folder/open" "$first" "$(signature_of open)" write "$key")" "1 $zero"
is "and one that lets debuggers in" \
  "$("$folder/debugged" "$first" "$(signature_of debugged)" write "$key")" "1 $zero"
"$folder/other" "$first" "$one" swap "$key" "$folder/one" 
is "and one that becomes a release after it has asked" "$(item)" none

is "there is no key before one is made" "$("$folder/one" "$first" "$one" read)" "-25300 $zero"
is "a release makes it" "$("$folder/one" "$first" "$one" write "$key")" "0 $key"
# What an update does: both programs are in another place, and the earlier release is gone.
cp "$first" "$second"
rm -r "$folder/first" "$folder/one"
is "the next release reads it" "$("$folder/two" "$second" "$two" read)" "0 $key"
is "and cannot replace it" "$("$folder/two" "$second" "$two" write "$new")" "-25299 $zero"
is "another program still does not get it" "$("$folder/other" "$second" "$two" read)" "1 $zero"

cat >"$folder/library.c" <<'C'
#include <stdio.h>
__attribute__((constructor)) static void start(void) { puts("a library was let in"); }
C
clang -dynamiclib -o "$folder/library.dylib" "$folder/library.c"
# The hardened runtime keeps libraries out only with System Integrity Protection. The computers of GitHub may lack it.
protection="$(csrutil status)"
if [[ "$protection" == *"status: enabled"* ]]; then
  is "no library gets into the release or the keeper" \
    "$(DYLD_INSERT_LIBRARIES="$folder/library.dylib" "$folder/two" "$second" "$two" read)" "0 $key"
else
  echo "SKIPPED: no library gets into the release or the keeper: $protection"
fi
is "macOS gives it to the keeper alone" \
  "$(security dump-keychain -a "$keychain" | grep -oE 'cdhash:[0-9a-f]+|requirement: .*' | sort -u | tr '\n' ' ')" \
  "cdhash:$(hash_of "$second") requirement: cdhash H\"$(hash_of "$second")\" "
