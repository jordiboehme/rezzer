# Contributing to Rezzer

Thanks for helping. Rezzer turns files into knowledge for AI agents, and every file it reads wrong is a report worth having.

## Report a problem or ask for a format

Open an [issue](https://github.com/jordiboehme/rezzer/issues). Name the Rezzer version (`rezzer --version`), your system and the file type. If you can share the file, attach it or link it. If you can't, describe its structure: which program made it, what is in it and what Rezzer printed.

A security problem goes to the private report form instead. See [SECURITY.md](SECURITY.md).

## Build and test

You need Rust. rustup picks the right version from `rust-toolchain.toml`.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
cargo deny --all-features --locked check
```

`cargo test --workspace` works too if you don't have cargo-nextest.

## Test policy

A new feature comes with tests for it, and a bug fix comes with a test that fails without the fix. A wrong read of a real file gets a test with the same shape as that file, so the fix is proven on the path that failed.

In a crate with a `tests/all/` folder a new test file goes there, with a `mod` line in its `main.rs`. A file directly in `tests/` builds as a program of its own, which is slow. That is only for a test with its own `#[global_allocator]`.

## Pull requests

- Keep a pull request to one topic.
- CI runs formatting, clippy with warnings as errors, the tests on macOS, Linux and Windows, cargo-deny and a lint of the workflows. A pull request needs a green `ci-passed` check before it merges.
- Commits are plain conventional commits (`feat:`, `fix:`, `docs:` and so on).
- No em dashes or en dashes in any file. Use a plain hyphen.

## Rules for code and files

- Rezzer is MPL-2.0. Dependencies must have a permissive or MPL license (MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0). No GPL, AGPL or LGPL code, and no code copied or rewritten from such projects. `cargo deny` checks the licenses.
- Every reader runs inside the one binary. No helper programs, no external processes.
- Rezzer never runs code from a file: no macros, no scripts, no PostScript.
- What Rezzer can't read is said in the output, with the reason. No silent gaps.
- Test files must be public and have a license that allows sharing. List each one with its source URL and license in [tests/corpus/MANIFEST.md](tests/corpus/MANIFEST.md). Never add private documents.
- Pin dependencies to an exact version (`crate = "=x.y.z"`).
