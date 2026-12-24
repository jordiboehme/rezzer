// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The integration tests of this crate as one program: a file directly in `tests/` is a program
//! of its own and links the whole crate again. A new test file goes into this folder and gets
//! its `mod` line below; `scripts/ci/check-test-modules.sh` finds a missing one.

mod css;
mod data_url;
mod encoding;
mod forms;
mod fragment;
mod head;
mod hidden;
mod jsonld;
mod landmarks;
mod layout_tables;
mod listed;
mod math;
mod microdata;
mod pictures;
mod provenance;
mod shadow;
mod tables;
mod tree;
mod url;
mod url_needs_base;
mod walk_blocks;
mod walk_inlines;
mod xhtml;
