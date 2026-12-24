#!/usr/bin/env bash
# Tests for ci-passed.sh on made-up results, and the check that its job lists agree with
# .github/workflows/ci.yml. Needs jq and ruby. No build, no network.
# Usage: bash scripts/ci/test-ci-passed.sh
set -u

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$here/ci-passed.sh"
workflow="$here/../../.github/workflows/ci.yml"

failures=0
always="changes workflow-lint"
rust_only="fmt clippy pagevision-detect test cargo-deny"

# needs <rust output> <result of the rust jobs> [<job>=<result>...]: a needs context in which
# the other jobs succeed. `<job>=` without a result takes the job out.
needs() {
  local rust="$1" gated="$2" json='{}' job
  shift 2
  for job in $always; do json="$(jq -c --arg j "$job" '.[$j] = {result: "success", outputs: {}}' <<<"$json")"; done
  for job in $rust_only; do json="$(jq -c --arg j "$job" --arg r "$gated" '.[$j] = {result: $r, outputs: {}}' <<<"$json")"; done
  json="$(jq -c --arg r "$rust" '.changes.outputs.rust = $r' <<<"$json")"
  for job in "$@"; do
    json="$(jq -c --arg j "${job%%=*}" --arg r "${job#*=}" \
      'if $r == "" then del(.[$j]) else .[$j].result = $r end' <<<"$json")"
  done
  printf '%s\n' "$json"
}

# expect <pass|fail> <name> <needs json> [<text the output must hold>]
expect() {
  local want="$1" name="$2" json="$3" text="${4:-}" out rc=0 got=pass
  out="$(NEEDS="$json" bash "$script" 2>&1)" || rc=$?
  # Exit 1 is the decision "not green". Any other code is a crash of the script.
  [ "$rc" -eq 0 ] || got=fail
  if [ "$got" != "$want" ] || [ "$rc" -gt 1 ] || ! grep -qF -- "$text" <<<"$out"; then
    echo "FAIL $name (exit $rc, wanted $want with '$text')"
    printf '%s\n' "$out" | sed 's/^::/  ::/'
    failures=$((failures + 1))
  else
    echo "ok   $name"
  fi
}

expect pass "every job succeeded" "$(needs true success)"
expect pass "documentation only: the Rust jobs are skipped" "$(needs false skipped)"
expect pass "a job that ran without need and succeeded" "$(needs false skipped fmt=success)"

for job in $rust_only; do
  expect fail "$job skipped although it is needed" "$(needs true success "$job=skipped")" "$job was skipped"
  expect fail "$job skipped without an answer from changes" "$(needs '' success "$job=skipped")" "$job was skipped"
done
expect fail "all Rust jobs skipped although they are needed" "$(needs true skipped)" "test was skipped"
expect fail "an answer that is neither true nor false" "$(needs False skipped)" "test was skipped"
expect fail "workflow-lint skipped, documentation only" "$(needs false skipped workflow-lint=skipped)" "workflow-lint always runs"
expect fail "workflow-lint skipped" "$(needs true success workflow-lint=skipped)" "workflow-lint always runs"

for result in failure cancelled skipped abandoned; do
  expect fail "changes $result, the rest skipped" "$(needs '' skipped "changes=$result")" "changes always runs"
  # A job can set its output and fail or be cancelled after that.
  expect fail "changes $result after it said false" "$(needs false skipped "changes=$result")" "test was skipped"
done

for job in $always $rust_only; do
  for result in failure cancelled abandoned something-new Success; do
    expect fail "$job $result" "$(needs true success "$job=$result")" "'$result'"
  done
  expect fail "$job failed, documentation only" "$(needs false skipped "$job=failure")" "'failure'"
  expect fail "$job missing" "$(needs true success "$job=")" "'missing'"
done
expect fail "a job that no list names" "$(needs true success brand-new=success)" "does not know the job 'brand-new'"
expect fail "a job without a result" "$(needs true success | jq -c 'del(.fmt.result)')" "'missing'"

expect fail "empty input" "" "NEEDS is empty"
expect fail "blank input" "  " "NEEDS is empty"
expect fail "an empty object" "{}" "NEEDS is empty"
expect fail "a list of results" '["success"]' "NEEDS is empty"
expect fail "an object of plain results" '{"changes":"success"}' "NEEDS is empty"
expect fail "null" "null" "NEEDS is empty"
expect fail "broken JSON" '{"changes":' "NEEDS is empty"
expect fail "two documents" "$(needs true success)$(needs true success)" "NEEDS is empty"

# The lists of the script against the workflow: a job without `if:` is in the first list, one
# with exactly the condition on `rust` in the second. Another condition needs a new rule. Every
# job that ci-passed does not wait for must come after it, so a new job cannot be forgotten.
# shellcheck disable=SC2016 # ${{ }} is GitHub's syntax, not the shell's
wanted="$(ruby -ryaml -e '
  jobs = YAML.load_file(ARGV[0])["jobs"]
  needs = jobs["ci-passed"]["needs"]
  always, rust = [], []
  needs.each do |name|
    job = jobs.fetch(name)
    case job["if"]
    when nil
      abort "#{name} has no if: but needs another job, so it can be skipped" if job["needs"]
      always << name
    when "${{ needs.changes.outputs.rust == \x27true\x27 }}"
      abort "#{name} must need the job changes and no other" unless [job["needs"]].flatten == ["changes"]
      rust << name
    else abort "ci-passed.sh has no rule for the condition of #{name}: #{job["if"]}"
    end
    abort "#{name} has continue-on-error, which hides a failure" if job["continue-on-error"]
  end
  forgotten = jobs.keys - needs - %w[ci-passed release-check release]
  abort "ci-passed does not need #{forgotten.join(", ")}" unless forgotten.empty?
  gate = jobs["ci-passed"]
  # Without always() a failed job skips the gate, and GitHub counts a skipped check as passed.
  abort "ci-passed must run with always()" unless gate["if"] == "${{ always() }}"
  abort "ci-passed has continue-on-error" if gate["continue-on-error"]
  abort "a step of ci-passed has if: or continue-on-error" if gate["steps"].any? { |s| s["if"] || s["continue-on-error"] }
  given = gate["steps"].map { |s| s.dig("env", "NEEDS") }.compact
  abort "ci-passed must get NEEDS from toJSON(needs)" unless given == ["${{ toJSON(needs) }}"]
  puts "always #{always.sort.join(" ")}", "rust_only #{rust.sort.join(" ")}"
' "$workflow")"
ruby_rc=$?
listed="$(bash "$script" lists | while read -r list jobs; do
  # shellcheck disable=SC2086 # one job per word
  echo "$list $(printf '%s\n' $jobs | LC_ALL=C sort | tr '\n' ' ' | sed 's/ $//')"
done)"
if [ "$ruby_rc" -eq 0 ] && [ "$wanted" = "$listed" ]; then
  echo "ok   the job lists agree with ci.yml"
else
  echo "FAIL the job lists do not agree with ci.yml"
  printf 'ci.yml:\n%s\nci-passed.sh:\n%s\n' "$wanted" "$listed"
  failures=$((failures + 1))
fi

echo "$failures failure(s)"
[ "$failures" -eq 0 ]
