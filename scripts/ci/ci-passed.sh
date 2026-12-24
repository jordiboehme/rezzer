#!/usr/bin/env bash
# Decides whether the required check `ci-passed` is green.
#
# Usage: NEEDS='<toJSON(needs)>' bash scripts/ci/ci-passed.sh
#
# NEEDS is the `needs` context of the ci-passed job in .github/workflows/ci.yml: one entry per
# job, with its `result` and its `outputs`.
#
# - A job without an `if:` always runs, so only `success` passes.
# - A job with `if: needs.changes.outputs.rust == 'true'` may also be `skipped`, but only when
#   `changes` succeeded and its output `rust` is exactly `false`: a documentation-only change,
#   or a tree without Cargo.toml. With any other output, also none, a skip is a mistake.
# - Every other result fails: `failure`, `cancelled`, `abandoned` (a job that never got a
#   runner) and whatever GitHub adds later.
#
# The two lists below name every job that ci-passed needs. A job that is missing in NEEDS or
# that no list names fails too. test-ci-passed.sh compares the lists with ci.yml.
#
# Exit 0 when the check is green, 1 otherwise. It names every job that did not pass.
set -euo pipefail

always="changes workflow-lint"
rust_only="fmt clippy pagevision-detect test cargo-deny"

if [ "${1:-}" = "lists" ]; then
  printf 'always %s\nrust_only %s\n' "$always" "$rust_only"
  exit 0
fi

needs="${NEEDS:-}"
# -s reads the whole input as a list, so empty input is an empty list and not a silent pass.
if ! jq -es 'length == 1 and (.[0] | type == "object" and length > 0 and all(.[]; type == "object"))' \
  <<<"$needs" >/dev/null 2>&1; then
  echo "::error::ci-passed: NEEDS is empty or is not the needs context of the job"
  exit 1
fi

bad=0
fail() {
  echo "::error::ci-passed: $1"
  bad=1
}

# result <job>: its result, or `missing`
result() {
  jq -r --arg job "$1" '.[$job].result // "missing" | tostring' <<<"$needs"
}

changes="$(result changes)"
rust="$(jq -r '.changes.outputs.rust? // "" | tostring' <<<"$needs")"
echo "ci-passed: changes says rust='$rust'"

for job in $always; do
  got="$(result "$job")"
  echo "  $job: $got"
  [ "$got" = success ] || fail "$job always runs and must succeed, but its result is '$got'"
done

for job in $rust_only; do
  got="$(result "$job")"
  echo "  $job: $got"
  case "$got" in
    success) ;;
    skipped)
      if [ "$changes" != success ] || [ "$rust" != false ]; then
        fail "$job was skipped, but changes (result '$changes', rust='$rust') does not say that it is not needed"
      fi
      ;;
    *) fail "the result of $job is '$got'" ;;
  esac
done

while IFS= read -r job; do
  case " $always $rust_only " in
    *" $job "*) ;;
    *) fail "scripts/ci/ci-passed.sh does not know the job '$job', add it to one of its lists" ;;
  esac
done < <(jq -r 'keys[]' <<<"$needs")

[ "$bad" -eq 0 ] || exit 1
echo "ci-passed: every job passed or was not needed"
