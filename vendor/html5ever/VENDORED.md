# Vendored html5ever

- Crate: html5ever 0.40.1 from crates.io, MIT OR Apache-2.0 (LICENSE-MIT, LICENSE-APACHE).
- Source: the published package `html5ever-0.40.1.crate`, SHA-256
  `456a1a377e608e555d22ddab27ac0114bc7a7b4199078108e34c2aeae6c9b130` (the checksum in
  Cargo.lock), upstream git commit `d7232d746d3112f08926d169591576bd12fe2fdf`.
- Left out: `data/bench/` (benchmark inputs, never built here).
- Used through `[patch.crates-io]` in the workspace and fuzz manifests. The directory is
  excluded from the workspace, so its own tests, examples and benches are not built.
- Patch: none yet. The patch is a separate commit, so it reads as one diff against this copy.
