# Rezzer 0.2.0 roadmap

Date: 2026-11-23. Decided by Jordi on 2026-11-23 (engram jordi/projects/rezzer/rezzer-0-1-0-released-and-0-2-0-scope, section "Plan change 2026-11-23").

## What 0.2.0 is

- The PDF work of the former 0.1.1 (branch `fix/pdf-code-blocks`, plan b: docs/superpowers/plans/2026-11-15-pdf-wrong-reads-b.md), finished: task bp (backport of the engine safety fixes) and tasks b4 to b10
- Every dependency updated, each changelog read for new features, breaking changes and bugs that may have affected Rezzer. Rust stays on the 1.99 line (Jordi, 2026-11-23: "1.100.x has issues with some libraries")
- Folder input: local folders for the CLI and MCP, and archives (a ZIP of files); built from the agreed scale design (/Users/jordi/git/rezzer/docs/superpowers/specs/2026-10-20-rezzer-scale-design.md), with the 0.2.0 cut below
- The HTML reader (spec of 2026-10-28, /Users/jordi/git/rezzer-html/docs/superpowers/specs/2026-10-28-rezzer-html-design.md, to be re-checked before its plan)
- Mail: docs/superpowers/specs/2026-11-23-rezzer-mail-design.md

Moved to 0.3.0: PowerPoint, Word, EPUB and the language work (branch `feat/office-readers` in /Users/jordi/git/rezzer-office, plan 1b paused in Task 5 fix round 1).

## Order and branches

The integration branch is `fix/pdf-code-blocks` in /Users/jordi/git/rezzer-code (its name stays to keep the ledgers valid). One implementer per checkout.

| # | Stream | Where | Starts |
|---|---|---|---|
| 1 | Plan b: bp gate and review, then b4 to b9 | rezzer-code | now |
| 2 | Dependency update (plan 2026-11-23-dependency-update) | worktree /Users/jordi/git/rezzer-deps, branch `chore/deps-0.2.0` from the integration branch | now, alone in its worktree; merged into the integration branch before stream 3 starts |
| 3 | Folder input (plan written when stream 2 is near done) | its own worktree | after 2 is merged |
| 4 | HTML reader (plan written after the spec re-check) | its own worktree | after 2 is merged, may overlap 3 |
| 5 | Mail (plan written when 3 and 4 are near done) | its own worktree | after 3 and 4 |
| 6 | Close (former b10): full measure, docs, release notes for 0.2.0, version 0.2.0, full gate, final review | rezzer-code | last |

Plans are written two or three tasks ahead, not all at once (lesson of plan 7).

## Folder input: the 0.2.0 cut (controller's ruling, Jordi may override)

In: the collection walk of a folder, the ZIP container, the journal with resume and re-run, the converted collection layout on disk, the overviews, `rezzer convert <source> -o <dir>`, `rez` with `output_dir` starting a job, the three navigation operations, progress in the CLI and stdio MCP.
Out (later): progress over HTTP MCP and the upload cap (server mode, sub-project 2), TAR containers, the benchmark harness numbers as a release gate (the measurement task stays in, as a baseline).
"Archive uploads" in 0.2.0 means a ZIP handed over as a file or as an inline data URI; HTTP upload is server mode.
Cost if wrong: an HTTP pipeline user waits for server mode; the cut can widen in the folder input plan.

## Mail overrides the scale design's address scheme

Mail documents live at `<output>/mail/<key>` and attachments at `<output>/attachment/<hash>`, not under `<output>/<source name>/...` (mail design section 4). Folder input must allow a reader to place units at such fixed addresses.

## Rules for every dispatch (from the lessons in Crystalline)

- "Run every long command in the foreground with `timeout: 600000`; never background it, and never end your turn waiting for a notification." Give split gate commands that fit in 600 s, and "check `pgrep -fl cargo-nextest` before starting a run; never start a second one". The controller nudges at once when an agent reports background work
- Narrow briefs: 2 to 4 items per implementer dispatch
- Truth before cues: a non-author agent writes facts before any heuristic cue is built (mail: quote and reply header detection, Sent role, body choice; HTML: whatever the HTML spec scores)
- Idempotency as tests where output must be stable: two runs give byte-equal output; a shuffled walk order gives the same output
- Merges: `git merge --no-commit`, then the commit form with the leak check
- Privacy: Jordi's own files and mail never go into the repo; only the controller runs the private check
- Fix rounds until the review is clean, Minors included; after two rounds on one cue, a ruling on what is output

## Open for Jordi

- The release-on-merge PR on main and the ruleset setting "Require branches to be up to date before merging"
