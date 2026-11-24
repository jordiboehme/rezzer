# Vendored mail-parser

- Crate: mail-parser 1.0.1 from crates.io, Apache-2.0 OR MIT (LICENSES/Apache-2.0.txt,
  LICENSES/MIT.txt).
- Source: the published package `mail-parser-1.0.1.crate`, SHA-256
  `3d4ea9311ef3ca6189aa85c5f984bd47b2f12079bcabae28917d900ab26c9ecc` (the checksum in
  Cargo.lock), upstream git commit `a56d5f1dc0050a9de123df926081e436334ba9e5`
  (`.cargo_vcs_info.json`).
- Nothing left out: every file of the package is here byte for byte, its own `.gitignore`
  included (its `Cargo.lock` is added in spite of that `.gitignore`).
- Used through `[patch.crates-io]` in the workspace and fuzz manifests. The directory is
  excluded from the workspace, so its own tests, examples and benches are not built.
- Patch: none yet in this commit (the unchanged copy).
- On a bump: vendor the new version unchanged in one commit, then apply the patch again.
