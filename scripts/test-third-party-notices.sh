#!/usr/bin/env bash
# Tests for third-party-notices.sh that need no cargo-about: the usage errors
# exit 2 before cargo-about runs. The real run is the notices job in release.yml.
# Also vendored-crate-notices.sh on made-up metadata (needs jq).
# Usage: bash scripts/test-third-party-notices.sh
set -u

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$here/third-party-notices.sh"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

failures=0

check() {
  # check <name> <condition result: 0 = ok>
  if [ "$2" -eq 0 ]; then
    echo "ok   $1"
  else
    echo "FAIL $1"
    failures=$((failures + 1))
  fi
}

usage_error() {
  # usage_error <args...>: exit 2, a usage line on stderr, no output file
  bash "$script" "$@" >"$work/out" 2>"$work/err"
  status=$?
  [ "$status" -eq 2 ] && grep -q '^usage: ' "$work/err" && [ ! -s "$work/out" ]
}

notices_rejects_no_argument() {
  usage_error
}

notices_rejects_two_arguments() {
  usage_error "$work/a.txt" "$work/b.txt" && [ ! -e "$work/a.txt" ] && [ ! -e "$work/b.txt" ]
}

notices_rejects_empty_argument() {
  usage_error ""
}

# vendored-crate-notices.sh on a made-up tree: a vendored crate, a path crate
# outside vendor/ and a registry crate. Paths in the metadata are physical, as
# cargo writes them.
vendored_script="$here/vendored-crate-notices.sh"

# tree <name>: a fresh root with vendor/good (copyright line, two license
# files) and crates/own; prints the physical root.
tree() {
  local r="$work/$1"
  mkdir -p "$r/vendor/good/LICENSES" "$r/crates/own"
  r="$(cd "$r" && pwd -P)"
  printf '%s\n' '# Vendored good' '' '- Crate: good 1.2.3 from crates.io, MIT.' \
    '- Copyright: Copyright (c) 2020 Good Authors' > "$r/vendor/good/VENDORED.md"
  printf '%s\n' 'MIT text of good' > "$r/vendor/good/LICENSE-MIT"
  printf '%s\n' 'Apache text of good' > "$r/vendor/good/LICENSES/Apache-2.0.txt"
  printf '%s\n' 'own license' > "$r/crates/own/LICENSE"
  printf '%s\n' "$r"
}

# metadata <root>: cargo metadata shaped JSON for the tree.
metadata() {
  cat <<JSON
{"packages": [
  {"name": "good", "version": "1.2.3", "license": "MIT OR Apache-2.0", "source": null,
   "manifest_path": "$1/vendor/good/Cargo.toml"},
  {"name": "own", "version": "0.1.0", "license": "MPL-2.0", "source": null,
   "manifest_path": "$1/crates/own/Cargo.toml"},
  {"name": "reg", "version": "2.0.0", "license": "MIT",
   "source": "registry+https://github.com/rust-lang/crates.io-index",
   "manifest_path": "/registry/reg-2.0.0/Cargo.toml"}
]}
JSON
}

vendored_rejects_one_argument() {
  bash "$vendored_script" "$work" >"$work/out" 2>"$work/err"
  [ "$?" -eq 2 ] && grep -q '^usage: ' "$work/err" && [ ! -s "$work/out" ]
}

vendored_lists_the_vendored_crate_only() {
  local r
  r="$(tree ok)"
  metadata "$r" > "$work/ok.json"
  bash "$vendored_script" "$r" "$work/ok.json" >"$work/out" 2>"$work/err" || return 1
  grep -qx '  - good 1.2.3' "$work/out" &&
    grep -qx 'good 1.2.3, vendored (MIT OR Apache-2.0)' "$work/out" &&
    grep -qx 'Copyright (c) 2020 Good Authors' "$work/out" &&
    grep -qx 'MIT text of good' "$work/out" &&
    grep -qx 'Apache text of good' "$work/out" &&
    grep -qx -- '--- vendor/good/LICENSES/Apache-2.0.txt ---' "$work/out" &&
    ! grep -q 'own\|reg 2.0.0' "$work/out"
}

vendored_fails_without_a_copyright_line() {
  local r
  r="$(tree nocopy)"
  printf '%s\n' '# Vendored good' > "$r/vendor/good/VENDORED.md"
  metadata "$r" > "$work/nocopy.json"
  bash "$vendored_script" "$r" "$work/nocopy.json" >"$work/out" 2>"$work/err"
  [ "$?" -eq 1 ] && grep -q 'Copyright' "$work/err"
}

vendored_fails_without_a_license_file() {
  local r
  r="$(tree nolicense)"
  rm -r "$r/vendor/good/LICENSE-MIT" "$r/vendor/good/LICENSES"
  metadata "$r" > "$work/nolicense.json"
  bash "$vendored_script" "$r" "$work/nolicense.json" >"$work/out" 2>"$work/err"
  [ "$?" -eq 1 ] && grep -q 'no license file' "$work/err"
}

vendored_fails_when_no_crate_is_vendored() {
  local r
  r="$(tree none)"
  printf '%s\n' '{"packages": []}' > "$work/none.json"
  bash "$vendored_script" "$r" "$work/none.json" >"$work/out" 2>"$work/err"
  [ "$?" -eq 1 ] && grep -q 'no crate under' "$work/err"
}

for t in notices_rejects_no_argument notices_rejects_two_arguments \
  notices_rejects_empty_argument vendored_rejects_one_argument \
  vendored_lists_the_vendored_crate_only vendored_fails_without_a_copyright_line \
  vendored_fails_without_a_license_file vendored_fails_when_no_crate_is_vendored; do
  "$t"
  check "$t" $?
done

if [ "$failures" -ne 0 ]; then
  echo "$failures test(s) failed"
  exit 1
fi
echo "all tests passed"
