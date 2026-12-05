// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Maps the facts of an HTML document into Rezzer's document model.

#![forbid(unsafe_code)]

mod work;

pub use work::work_steps;

use rezzer_model::text::SlugState;

/// State a caller owns across `read_body` and `read_fragment` calls, so heading slugs and
/// picture numbers stay unique in one document.
#[derive(Debug, Clone, Default)]
pub struct BodyState {
    /// Unique heading slugs handed out so far.
    pub slugs: SlugState,
    /// Pictures numbered so far.
    pub pictures: u32,
}
