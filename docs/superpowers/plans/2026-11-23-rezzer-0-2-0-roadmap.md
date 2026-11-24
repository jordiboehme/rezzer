# Rezzer 0.2.0 roadmap

Date: 2026-11-23. Decided by Jordi on 2026-11-23 (engram jordi/projects/rezzer/rezzer-0-1-0-released-and-0-2-0-scope, "Plan change 2").

## What 0.2.0 is (Jordi, 2026-11-23)

- The PDF fixes made since 0.1.0, already on branch `fix/pdf-code-blocks` in /Users/jordi/git/rezzer-code: plan a and plan b tasks b1 to b3 and task bp (the engine safety fixes found by fuzzing). Jordi's condition: the measure must show it improves the PDF reading against v0.1.0 (same tool and truth on both reads, total wrong lower, every held to wrong fact named and ruled)
- The dependency update (plan 2026-11-23-dependency-update.md; Rust stays on 1.99.1)
- Folder input (the scale design's core, cut as below)
- The HTML reader (spec of 2026-10-28, re-checked before its plan)
- Mail (design 2026-11-23-rezzer-mail-design.md)

0.3.0: the rest of the PDF plan (plan b tasks b4 to b9 and the close b10 with 0 wrong in every set). After that: PowerPoint, Word, EPUB and the language work (branch `feat/office-readers`).

0.2.1 or later (Jordi, 2026-11-24): archives beyond ZIP: tar, tar.gz/tgz, tar.bz2, tar.xz, tar.zst, the single compressed files (.gz, .bz2, .xz, .zst) and 7z. A path that appears twice in a tar is converted in every version, with names that do not conflict and frontmatter that carries the time dimension (version order, tar mtime, which one is current).

## Order and branches

The integration branch is `fix/pdf-code-blocks` (name kept for the ledgers). One implementer per checkout.

| # | Stream | Where | When |
|---|---|---|---|
| 1 | Task bp: gate, review, fix rounds | rezzer-code | now |
| 2 | Dependency update | worktree /Users/jordi/git/rezzer-deps, branch `chore/deps-0.2.0` | now; merged into the integration branch before 3 and 4 build |
| 3 | Folder input (plan written when 2 is near done) | own worktree | after 2 |
| 4 | HTML reader (plan after the spec re-check) | own worktree | after 2, may overlap 3 |
| 5 | Mail (plan when 3 and 4 are near done) | own worktree | after 3 and 4 |
| 6 | Release-on-merge on main (port of Crystalline PR #212, gate on `ci-passed`) | worktree /Users/jordi/git/rezzer-rom from main | now; lands on main before the 0.2.0 PR |
| 7 | Close: measure against v0.1.0, version 0.2.0 and README pins, release-notes/v0.2.0.md (from the 0.1.1 draft plus everything after), README status paragraph, docs/formats/pdf.md with the named limits and the PDF cases left for 0.3.0, final whole-branch review, merge main, private check, full gate, PR; merging it is the release, after Jordi's go | rezzer-code | last |

Plans are written two or three tasks ahead, not all at once.

## Folder input cut (controller's ruling; Jordi may override)

In: the collection walk of a folder, the ZIP container, the journal with resume and re-run, the converted collection layout, overviews, `rezzer convert <source> -o <dir>`, `rez` with `output_dir` starting a job, the three navigation operations, progress in the CLI and stdio MCP. Out: HTTP progress and upload (server mode), TAR, benchmark numbers as a release gate. Mail documents live at `<output>/mail/<key>` and `<output>/attachment/<hash>` (mail design section 4).

## Rules for every dispatch (from the lessons in Crystalline)

- "Run every long command in the foreground with `timeout: 600000`; never background it, and never end your turn waiting for a notification." Split gate commands that fit in 600 s; "check `pgrep -fl cargo-nextest` before starting a run". The controller nudges at once when an agent reports background work
- Narrow briefs: 2 to 4 items per implementer dispatch
- Truth before cues: a non-author agent writes facts before any heuristic cue is built
- Idempotency as tests where output must be stable
- Merges: `git merge --no-commit`, then the commit form with the leak check
- Privacy: Jordi's own files and mail never go into the repo; only the controller runs the private check
- Fix rounds until the review is clean, Minors included; after two rounds on one cue, a ruling on what is output
