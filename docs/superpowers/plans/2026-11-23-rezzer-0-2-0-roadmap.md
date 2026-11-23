# Rezzer 0.2.0 release plan and the road after it

Date: 2026-11-23. Decided by Jordi on 2026-11-23 (engram jordi/projects/rezzer/rezzer-0-1-0-released-and-0-2-0-scope, "Plan change 2").

## 0.2.0: the PDF fixes made since 0.1.0, released now

Branch `fix/pdf-code-blocks` in /Users/jordi/git/rezzer-code: plan a and plan b tasks b1 to b3 (code blocks and spans, colon lines, lists, raised marks, addresses, drawn rows and grids, gutters, column heads over drawn boxes, the scorecard work) and task bp (the engine safety fixes found by fuzzing, ported from the office branch).

Release only if the measure shows it improves the PDF reading against v0.1.0 (Jordi's condition): the same tool and truth on the reads of v0.1.0 and of the branch head, total wrong lower, and every fact that goes from held to wrong named and ruled.

Steps:
1. Task bp: gate on the head, then its review and fix rounds
2. Measure v0.1.0 against the head (held, missing, wrong per set; the bar between them)
3. Release files: version 0.2.0 in Cargo.toml and every version pin in the README; release-notes/v0.2.0.md (from the draft v0.1.1.md, which is removed, plus the b and bp work) in Jordi's voice and the release notes convention (motto H1, summary, New & Noteworthy, Fixes only for bugs a 0.1.0 user could see, Breaking changes); the README status paragraph (0.2.0 is no longer "PowerPoint, EPUB and HTML"); docs/formats/pdf.md with the named limits of b3 (a row one line pitch above column heads joins the heads; a clean table of short cells next to a stretch of word spaces is kept laid out); docs and README for the scorecard where they changed
4. Final whole-branch review against v0.1.0 (most capable model), fix rounds until clean
5. Merge main in (`git merge --no-commit`, then the commit form), the private check by the controller, the full gate, then the PR with CI green
6. Jordi's go, then the tag (the tag push publishes; release on merge is not set up yet)

## After 0.2.0

- 0.3.0: the rest of the PDF plan (plan b tasks b4 to b9 and the close b10 with 0 wrong in every set)
- Then: the dependency update (plan 2026-11-23-dependency-update.md, audit redone when it starts; Rust stays on the 1.99 line until Jordi says otherwise), folder input (scale design core, cut as below), the HTML reader, mail (design 2026-11-23-rezzer-mail-design.md)
- After that: PowerPoint, Word, EPUB and the language work (branch `feat/office-readers`)

### Folder input cut (controller's ruling, for when it starts; Jordi may override)

In: the collection walk of a folder, the ZIP container, the journal with resume and re-run, the converted collection layout, overviews, `rezzer convert <source> -o <dir>`, `rez` with `output_dir` starting a job, the three navigation operations, progress in the CLI and stdio MCP. Out: HTTP progress and upload (server mode), TAR, benchmark numbers as a release gate. Mail documents live at `<output>/mail/<key>` and `<output>/attachment/<hash>` (mail design section 4).

## Rules for every dispatch (from the lessons in Crystalline)

- "Run every long command in the foreground with `timeout: 600000`; never background it, and never end your turn waiting for a notification." Split gate commands that fit in 600 s; "check `pgrep -fl cargo-nextest` before starting a run". The controller nudges at once when an agent reports background work
- Narrow briefs: 2 to 4 items per implementer dispatch
- Truth before cues: a non-author agent writes facts before any heuristic cue is built
- Idempotency as tests where output must be stable
- Merges: `git merge --no-commit`, then the commit form with the leak check
- Privacy: Jordi's own files and mail never go into the repo; only the controller runs the private check
- Fix rounds until the review is clean, Minors included; after two rounds on one cue, a ruling on what is output
