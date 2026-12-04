# Dependency update for 0.2.0 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every dependency of Rezzer at its newest version that fits Rust 1.99.1, with each changelog read for new features, breaking changes and bugs that may have affected Rezzer, and the PDF read unchanged or every change explained.

**Architecture:** One audit task produces the facts (versions, Rust floors, release dates, yanks, changelog findings) in a research report; bump tasks apply them in groups, each with its gate and the PDF scorecard; a close task merges into the 0.2.0 integration branch.

**Tech Stack:** Cargo (resolver 3), cargo-deny, cargo-nextest, GitHub Actions pins, the Rezzer PDF scorecard (`scripts/measure/scorecard.sh`).

**Spec:** the roadmap docs/superpowers/plans/2026-11-23-rezzer-0-2-0-roadmap.md (stream 2) and the format of the last audit, docs/research/2026-11-10-dependency-audit.md.

## Global Constraints

- Worktree /Users/jordi/git/rezzer-deps, branch `chore/deps-0.2.0`, made from the integration branch `fix/pdf-code-blocks`. Never push.
- Rust stays at 1.99.1 (`rust-toolchain.toml` channel and `rust-version` in Cargo.toml unchanged). Jordi, 2026-11-23: "1.100.x has issues with some libraries." A crate whose newest version needs a newer Rust stays at its newest version that builds with 1.99.1; each such hold is listed in the audit with the version that needs what.
- Pins stay exact (`=x.y.z`). Licences MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0 or the ones deny.toml already allows; never GPL, AGPL or LGPL.
- Release age: a version younger than 7 days on the day of the bump is not taken (the dependabot cooldown); check crates.io for yanks of every new pin.
- Before every cargo run: `export PATH="/opt/homebrew/opt/rustup/bin:$PATH"` and check that /Users/jordi/.cache/rust-quiet.lock does not exist (never delete it; if it exists, wait).
- Commit form: `out=$(python3 -I /Users/jordi/.cache/rezzer-private-check/leakcheck.py /Users/jordi/git/rezzer-deps origin/main) && echo "$out" && [ "$out" = clean ] && git commit -m "<message>"`, after `git add`. Plain conventional commits, no AI attribution, no co-author lines. No em or en dashes in any file.
- Never read, list or name anything under /Users/jordi/Downloads or ~/.cache/rezzer-private-check. Never push, stash, reset --hard, clean, pkill or killall. No subagents.
- Run every long command in the foreground with `timeout: 600000`; never background it, and never end your turn waiting for a notification. Check `pgrep -fl cargo-nextest` before starting a run; never start a second one. Gate parts that do not fit in 600 s are split (`cargo nextest run --workspace --no-run` first, then `--partition count:N/4`).
- Build folders outside the repo: `CARGO_TARGET_DIR=$HOME/.cache/rezzer-measure-deps/target`. Measure folder `MEASURE_HOME=$HOME/.cache/rezzer-measure-deps` with `MEASURE_LOCK=/Users/jordi/.cache/rust-quiet.lock`.
- The PDF scorecard binds every task that changes a crate the PDF path uses (hayro*, pdf crates, layout, text and encoding crates, anything in `cargo tree -p rezzer-read-pdf`): `scripts/measure/scorecard.sh HEAD $MEASURE_HOME/sc/<task>` against the baseline of Task 1, diff of all scorecard and regions files; the truth is the integration branch's truth (see Task 1). Any diff is a stop: report the rows, do not adapt facts or code to it, wait for a ruling.

## Review Focus

1. A bump that changes PDF output (text extraction, fonts, encodings): caught by the scorecard rule above.
2. A crate whose new version raised its Rust floor above 1.99.1 and slipped in through `cargo update` of a transitive crate: `cargo +1.99.1 check --workspace --all-targets --locked` in the gate, and `cargo tree` checked for new duplicate versions.
3. A behaviour change hidden in a minor version (default features, parsing leniency, error types): the audit lists each changelog line that touches an API Rezzer calls, and the bump task adds a test where Rezzer relies on the old behaviour.
4. The fuzz project's lock (`fuzz/Cargo.lock`), which broke before when a workspace pin moved without it: Task 4 makes it resolve with the same versions as the workspace.
5. CI and tool pins (GitHub Actions by commit hash, cargo-deny, cargo-nextest, actionlint, zizmor): bumped with the hash and version comment checked against the release, never a moving tag.

---

### Task 1: Audit (facts only, no code change)

Two parts, two dispatches (narrow briefs): 1a crates, 1b CI, tools and baselines.

**Files:**
- Create: `docs/research/2026-11-23-dependency-audit.md`

- [ ] **1a.1** For every pinned crate in `Cargo.toml` (workspace dependencies), in each crate's own `Cargo.toml` and in `fuzz/Cargo.toml`: the current pin, the newest version, its release date, its `rust-version` (from the crate's Cargo.toml on crates.io), whether it is yanked, the newest version that fits Rust 1.99.1 and is at least 7 days old, licence, maintenance (as in the 2026-11-10 audit).
- [ ] **1a.2** For every crate that moves: read the changelog (CHANGELOG.md, GitHub releases, or the commit list) from the pinned version to the target. Write per crate: new features Rezzer could use (one line each, with where in Rezzer), breaking changes and whether Rezzer's code is hit (grep the call sites and name them), and fixed bugs that may have affected Rezzer's output or robustness (with the Rezzer code path).
- [ ] **1a.3** The hayro family: is the hold reason of 2026-11-15 (0.9.0 drops `OutlineGlyph::font_cache_key`) still true in the newest hayro? Answer with the API of the newest version; no code change.
- [ ] **1a.4** Group the moving crates for the bump tasks: (A) no breaking change and not on the PDF path, (B) no breaking change on the PDF path, (C) a breaking change Rezzer's code hits (one entry per crate with the call sites).
- [ ] **1b.1** CI and tools: every action pin in `.github/workflows/*.yml` (hash, version comment, newest release, its hash), the tool versions installed by `taiki-e/install-action` and the cargo-deny action, `.github/dependabot.yml` settings.
- [ ] **1b.2** Baselines on the unchanged branch: the PDF scorecard (`scripts/measure/scorecard.sh HEAD $MEASURE_HOME/sc/before`, with the truth the integration branch uses: read docs/superpowers/plans/2026-11-15-pdf-wrong-reads-b.md and .superpowers/sdd/2026-11-15-pdf-wrong-reads-b/task-b3-report.md "## Fix round 11" in /Users/jordi/git/rezzer-code for the rescore with `b3t/newtruth` under $HOME/.cache/rezzer-measure-code; copy that truth into $MEASURE_HOME, never edit it), `cargo deny` duplicate warnings, binary size of `cargo build --release -p rezzer` (stripped).
- [ ] **1b.3** Commit the report: `docs: audit the dependencies for 0.2.0`.

### Task 2: Bump groups A and B

- [ ] **Step 1:** Set the new pins of group A, `cargo update` for the transitive crates, `cargo +1.99.1 check --workspace --all-targets --locked`.
- [ ] **Step 2:** Gate: fmt, clippy `-D warnings` on host, `x86_64-unknown-linux-gnu` and `x86_64-pc-windows-msvc`, nextest workspace (split), `cargo deny --all-features --locked check`, the corpus test. Commit `build(deps): bump <list>`.
- [ ] **Step 3:** The same for group B, then the PDF scorecard against `before`. Identical: commit. A diff: stop and report.
- [ ] **Step 4:** Write the result per crate in the audit report (bumped, held with reason).

### Task 3: Group C, one crate per commit

- [ ] Per crate: a test first where Rezzer relies on behaviour the changelog says changed (red or named a pin), the code change at the call sites the audit names, the gate, the scorecard when the crate is on the PDF path. Commit `build(deps): bump <crate> to <version> and <what changed in Rezzer>`. A crate whose change is larger than its call sites (a new design) is held, with the reason in the audit, and named for the controller.

### Task 4: Fuzz lock, CI and tool pins

- [ ] **Step 1:** `fuzz/Cargo.toml` pins match the workspace pins; `fuzz/Cargo.lock` resolves (`cargo check` in fuzz) and every crate it shares with the workspace lock has the same version.
- [ ] **Step 2:** Bump the action pins and tool versions of Task 1b (hash plus version comment, checked against the release); actionlint and zizmor clean on the workflows.
- [ ] **Step 3:** Commit `ci: bump action and tool pins` and `build(fuzz): match the fuzz lock to the workspace`.

### Task 5: Close

- [ ] **Step 1:** Full gate on the final tree (Task 2 step 2 list) plus `cargo +1.99.1` check, `cargo tree -d` against the baseline (no new duplicate versions without a reason), release binary size against the baseline, the PDF scorecard against `before`.
- [ ] **Step 2:** The audit report gets its summary (bumped, held, why) and the gate results; commit `docs: record the dependency update for 0.2.0`.
- [ ] **Step 3:** The controller merges `chore/deps-0.2.0` into the integration branch with `git merge --no-commit` and the commit form, after the review is clean.
