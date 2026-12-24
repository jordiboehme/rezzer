#!/usr/bin/env bash
# Tests for check-test-modules.sh on made-up folders, and the check of this repository. No build,
# no network.
# Usage: bash scripts/ci/test-check-test-modules.sh
set -u

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$here/check-test-modules.sh"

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

# tree <name> <main.rs lines...>: a repository with one crate whose tests/all/ holds nav.rs
tree() {
  local dir="$work/$1/crates/formats/x/tests/all"
  shift
  mkdir -p "$dir"
  printf '%s\n' "$@" > "$dir/main.rs"
  : > "$dir/nav.rs"
}

passes_with_every_line() {
  tree good 'mod nav;'
  bash "$script" "$work/good" | grep -q '^1 test program(s) checked$'
}

fails_without_the_line() {
  tree missing 'mod walk;' 'mod nav_run;'
  bash "$script" "$work/missing" | grep -q 'nav\.rs has no .mod nav;. line'
}

fails_on_a_line_in_a_comment() {
  tree comment '// mod nav;'
  ! bash "$script" "$work/comment" >/dev/null
}

fails_on_a_folder_without_its_line() {
  tree folder 'mod nav;'
  mkdir "$work/folder/crates/formats/x/tests/all/forms"
  : > "$work/folder/crates/formats/x/tests/all/forms/mod.rs"
  ! bash "$script" "$work/folder" >/dev/null
}

fails_when_there_is_no_program() {
  mkdir -p "$work/none/crates"
  ! bash "$script" "$work/none" >/dev/null
}

for t in passes_with_every_line fails_without_the_line fails_on_a_line_in_a_comment \
  fails_on_a_folder_without_its_line fails_when_there_is_no_program; do
  "$t"
  check "$t" "$?"
done

bash "$script"
check "this repository" "$?"

[ "$failures" -eq 0 ]
