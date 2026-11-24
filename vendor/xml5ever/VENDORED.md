# Vendored xml5ever

- Crate: xml5ever 0.40.0 from crates.io, MIT OR Apache-2.0 (LICENSE-MIT, LICENSE-APACHE).
- Source: the published package `xml5ever-0.40.0.crate`, SHA-256
  `73290529dc9bc6c6155bf77fdd70ce0061f98ad387586aa3104cddab29206961` (the checksum in
  Cargo.lock before the patch entry), upstream git commit
  `a193ea7f2492d1e51eb32955a09c241345348dba`.
- Copied whole and unchanged, byte for byte as published (its benchmark data included).
- Used through `[patch.crates-io]` in the workspace and fuzz manifests. The directory is
  excluded from the workspace, so its own examples and benches are not built.
- Why: the HTML reader reads XHTML with xml5ever, and xml5ever does work that grows faster
  than the input on hostile pages without telling anyone (task A6). The next commit adds a
  work counter, as for html5ever (vendor/html5ever/VENDORED.md).
