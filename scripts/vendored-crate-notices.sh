#!/usr/bin/env bash
# Writes the notices of the crates built from a copy in Rezzer's source tree
# (vendor/<crate>, used through [patch.crates-io]) to stdout. cargo-about lists
# only crates with a registry source, so third-party-notices.sh appends this
# part after its output.
#
# Usage: scripts/vendored-crate-notices.sh <root> <metadata.json>
#
# <root> is the repository root, <metadata.json> the output of
# `cargo metadata --format-version 1`. A crate counts as vendored when it has
# no source and its manifest is under <root>/vendor/. For each one the block
# gives its name, version and license expression, the "- Copyright: " lines of
# its VENDORED.md and every license file of its folder (LICENSE*, LICENCE*,
# COPYING* and the files in LICENSES/), unchanged.
#
# Exit 2 on a usage error, 1 when the metadata cannot be read, no crate is
# vendored, or a vendored crate has no copyright line or no license file.
set -euo pipefail

usage() {
  echo "usage: $(basename "$0") <root> <metadata.json>" >&2
  exit 2
}

[ "$#" -eq 2 ] || usage
[ -n "$1" ] && [ -n "$2" ] || usage
root="$(cd "$1" && pwd -P)" || { echo "error: no folder $1" >&2; exit 1; }
metadata="$2"
[ -s "$metadata" ] || { echo "error: $metadata is missing or empty" >&2; exit 1; }
command -v jq >/dev/null || { echo "error: jq is not on PATH" >&2; exit 1; }

# One line per vendored crate: name, version, license, folder (tab separated),
# sorted by name.
crates="$(jq -r --arg vendor "$root/vendor/" '
  .packages[]
  | select(.source == null and (.manifest_path | startswith($vendor)))
  | [.name, .version, (.license // ""), (.manifest_path | sub("/Cargo.toml$"; ""))]
  | @tsv
' "$metadata" | LC_ALL=C sort)" || { echo "error: cannot read $metadata" >&2; exit 1; }

if [ -z "$crates" ]; then
  echo "error: no crate under $root/vendor/ in $metadata" >&2
  exit 1
fi

line() {
  printf '%s\n' "========================================================================"
}

echo "Vendored crates"
line
echo
echo "These crates are built from a copy in Rezzer's source tree (vendor/)."
echo "The VENDORED.md file next to each copy says what Rezzer changed in it."
echo

while IFS=$'\t' read -r name version license dir; do
  [ -n "$license" ] || { echo "error: $name $version has no license field" >&2; exit 1; }
  copyright="$(sed -n 's/^- Copyright: //p' "$dir/VENDORED.md" 2>/dev/null || true)"
  [ -n "$copyright" ] || {
    echo "error: $dir/VENDORED.md has no '- Copyright: ' line" >&2
    exit 1
  }
  files=()
  while IFS= read -r f; do
    files+=("$f")
  done < <(find "$dir" -maxdepth 1 -type f \( -name 'LICENSE*' -o -name 'LICENCE*' -o -name 'COPYING*' \) | LC_ALL=C sort
    if [ -d "$dir/LICENSES" ]; then find "$dir/LICENSES" -maxdepth 1 -type f | LC_ALL=C sort; fi)
  [ "${#files[@]}" -gt 0 ] || { echo "error: $dir has no license file" >&2; exit 1; }

  line
  echo "$name $version, vendored ($license)"
  line
  echo
  echo "Crate:"
  echo "  - $name $version"
  echo
  printf '%s\n' "$copyright"
  for f in "${files[@]}"; do
    echo
    echo "--- ${f#"$root"/} ---"
    echo
    cat "$f"
  done
  echo
done <<< "$crates"
