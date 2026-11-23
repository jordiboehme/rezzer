// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Collections of files: the names a folder run gives its units and levels.

mod names;

pub use names::{
    RESERVED_AT_OUTPUT_ROOT, RESERVED_IN_LEVEL, Sibling, SiblingKind, crystalline_slug, level_name,
    plan_names,
};
