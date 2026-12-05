// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The vision selection and the targets a reader reports.

use std::sync::Arc;

use rezzer_model::{Png, VisionSelection};

#[test]
fn selection_parses_needs_all_and_ids() {
    assert_eq!(VisionSelection::parse("needs"), Ok(VisionSelection::Needs));
    assert_eq!(VisionSelection::parse("all"), Ok(VisionSelection::All));
    assert_eq!(
        VisionSelection::parse("page-3, page-7-pic-2"),
        Ok(VisionSelection::Ids(vec![
            "page-3".to_string(),
            "page-7-pic-2".to_string()
        ]))
    );
    // Empty items are dropped.
    assert_eq!(
        VisionSelection::parse(",page-1,,"),
        Ok(VisionSelection::Ids(vec!["page-1".to_string()]))
    );
    assert!(VisionSelection::parse("").is_err());
    assert!(VisionSelection::parse(",").is_err());
    assert!(VisionSelection::parse(" , ").is_err());
}

#[test]
fn a_png_prints_only_its_length() {
    let png = Png(Arc::from(&b"\x89PNG\r\n\x1a\nmore"[..]));
    assert_eq!(format!("{png:?}"), "Png(12 bytes)");
}
