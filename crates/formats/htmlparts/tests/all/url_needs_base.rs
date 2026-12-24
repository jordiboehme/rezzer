// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Which references a base decides: when the base is not known, these have no target.

use htmlparts::{Base, needs_base, resolve, resolve_with};

#[test]
fn a_reference_needs_the_base_when_resolving_reads_it() {
    for r in [
        "",
        "x",
        "#s",
        "?q",
        "/p",
        "//h/x",
        "\\\\h\\x",
        " x ",
        "https:y",
        "HTTPS:/y",
        "https:\\y",
    ] {
        assert!(needs_base("https", r), "{r:?}");
    }
    for r in [
        "https://h/x",
        "https:\\\\h\\x",
        "HTTPS://h/",
        "http:y",
        "ftp:/y",
        "mailto:a@b",
        "file:x",
        "foo:x",
        "javascript:x",
    ] {
        assert!(!needs_base("https", r), "{r:?}");
    }
    // On a base of a non-special scheme only a reference without a scheme needs it.
    assert!(needs_base("foo", "x"));
    assert!(!needs_base("foo", "foo:x"));
    assert!(!needs_base("foo", "https:y"));
}

#[test]
fn what_needs_no_base_resolves_the_same_on_any_base() {
    let bases = ["https://a.example/d/p", "https://b.example/q/"];
    for r in ["https://h/x", "http:y", "ftp:/y", "mailto:a@b", "foo:x"] {
        assert!(!needs_base("https", r));
        let one = Base::new(bases[0]);
        let two = Base::new(bases[1]);
        assert_eq!(
            resolve_with(one.as_ref(), r),
            resolve_with(two.as_ref(), r),
            "{r:?}"
        );
        assert_eq!(resolve(Some(bases[0]), r), resolve(None, r), "{r:?}");
    }
}
