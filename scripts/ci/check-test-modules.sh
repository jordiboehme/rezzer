#!/usr/bin/env bash
# Checks that every test file in a tests/all/ folder is a module of the program there. Cargo
# builds only tests/all/main.rs: a file without its `mod` line there is never compiled, its tests
# never run and nothing says so.
#
# Usage: scripts/ci/check-test-modules.sh [<repository>]   (default: this one)
# Exit 0 when at least one such folder is found and all pass, 1 otherwise.
set -euo pipefail

root="${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"

found=0
bad=0
while IFS= read -r main; do
  found=$((found + 1))
  dir="$(dirname "$main")"
  for path in "$dir"/*; do
    file="$(basename "$path")"
    if [ -d "$path" ]; then
      # A folder is a module only with a mod.rs; the others hold parts of a module or data.
      [ -f "$path/mod.rs" ] || continue
      name="$file"
    else
      case "$file" in
        main.rs) continue ;;
        *.rs) name="${file%.rs}" ;;
        *) continue ;;
      esac
    fi
    if ! grep -qE "^mod $name;" "$main"; then
      echo "::error file=$main::$path has no \`mod $name;\` line in $main, so its tests never run"
      bad=1
    fi
  done
done < <(find "$root/crates" -path '*/tests/all/main.rs' -type f | LC_ALL=C sort)

if [ "$found" -eq 0 ]; then
  echo "::error::no tests/all/main.rs below $root/crates"
  exit 1
fi
[ "$bad" -eq 0 ] || exit 1
echo "$found test program(s) checked"
