// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One prolog rule (R26): Rezzer's detection (`rezzer_detect::detect`) and the HTML reader's
//! prolog (`htmlparts::prolog`) walk the same prologs to the same answer. Detection calls a
//! text HTML by its prolog exactly when `prolog` finds an `html` doctype or an `html` root.
//!
//! Left out of that rule, by name: `head_or_body_first` and `head_element_or_div_first`.
//! Detection calls a page whose first element is `head` or `body` HTML (Likely), and one whose
//! first element is a head element or a `div` when its text has HTML structure; `prolog` has
//! no `html` root there, and the reader reads such a page with html5ever either way. Those
//! cases are checked on their own.

use rezzer_detect::detect;
use rezzer_model::{Confidence, FormatId};

const XHTML: &str = "http://www.w3.org/1999/xhtml";

/// The cases of detection's prolog tests (task A3), with names.
fn cases() -> Vec<(&'static str, String)> {
    let licence = format!(
        "<!--\n{}-->\n<!DOCTYPE html>\n<html><body>Hi</body></html>\n",
        "Licensed under some licence, line of text.\n".repeat(400)
    );
    let pad = |n: usize| format!("<!--{}-->", "a".repeat(n - 7));
    let n = 64 * 1024;
    vec![
        ("long_licence_comment", licence),
        (
            "xhtml_doctype",
            format!(
                "<?xml version=\"1.0\"?>\n<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0 Strict//EN\"\n \"http://www.w3.org/TR/xhtml1/DTD/xhtml1-strict.dtd\">\n<html xmlns=\"{XHTML}\"><body/></html>"
            ),
        ),
        ("bom_doctype", "\u{FEFF}  <!doctype HTML>\n<p>x</p>".to_string()),
        (
            "prefixed_xhtml_root",
            format!("<?xml version=\"1.0\"?>\n<h:html xmlns:h=\"{XHTML}\"><h:body/></h:html>"),
        ),
        (
            "prefixed_root_undeclared",
            "<?xml version=\"1.0\"?>\n<h:html><h:body/></h:html>".to_string(),
        ),
        (
            "prefixed_root_other_namespace",
            "<x:html xmlns:x=\"urn:other\"><x:body/></x:html>".to_string(),
        ),
        ("comment_then_root", "<!-- c -->\n<HTML lang=en>".to_string()),
        ("htmlx_root", "<htmlx>text</htmlx>".to_string()),
        (
            "svg_with_foreign_object",
            format!(
                "<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"><foreignObject><html xmlns=\"{XHTML}\"><body>x</body></html></foreignObject></svg>\n"
            ),
        ),
        (
            "xslt_template",
            "<?xml version=\"1.0\"?>\n<xsl:stylesheet version=\"1.0\" xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\">\n<xsl:output method=\"html\"/>\n<xsl:template match=\"/\"><html><body/></html></xsl:template>\n</xsl:stylesheet>\n".to_string(),
        ),
        (
            "markdown_p_align",
            "<p align=\"center\">\n  <img src=\"logo.png\" width=\"120\">\n</p>\n\n# Project\n\nSome text with <html> in a code span.\n\n- one\n- two\n".to_string(),
        ),
        (
            "unclosed_comment",
            "<!-- never closed\n<!DOCTYPE html>\n<html><body>x</body></html>\n".to_string(),
        ),
        (
            "unclosed_xml_declaration",
            "<?xml version=\"1.0\"\n<!DOCTYPE html>\n<html></html>\n".to_string(),
        ),
        (
            "unclosed_doctype",
            "<!DOCTYPE html PUBLIC \"-//x\n<html></html>\n".to_string(),
        ),
        (
            "doctype_past_64_kib",
            format!("{}<!DOCTYPE html><html></html>", pad(n + 1)),
        ),
        (
            "doctype_before_64_kib",
            format!("{}<!DOCTYPE html><html></html>", pad(n - 20)),
        ),
        ("empty_comment", "<!--><html>".to_string()),
        ("empty_comment_dash", "<!---><html>".to_string()),
        (
            "internal_subset",
            "<!DOCTYPE html [ <!ENTITY x \"xhtml\"> ]>".to_string(),
        ),
        (
            "nested_comment_openers",
            format!("{}<!DOCTYPE html>", "<!--".repeat(20_000)),
        ),
    ]
}

#[test]
fn detect_and_htmlparts_agree_on_the_prolog_cases() {
    let mut html = 0;
    for (name, text) in cases() {
        let (format, d) = detect("x", text.as_bytes());
        let p = htmlparts::prolog(&text);
        let by_prolog = p.html_root || p.doctype.as_deref() == Some("html");
        assert_eq!(
            format == FormatId::Html,
            by_prolog,
            "{name}: detect {format:?} ({}), prolog {p:?}",
            d.evidence
        );
        html += usize::from(by_prolog);
    }
    // Both answers occur, so the rule is tested both ways.
    assert!(html >= 8 && html <= cases().len() - 8, "{html} HTML cases");
}

#[test]
fn head_or_body_first() {
    for s in [
        "<head><title>t</title></head><body>x</body>",
        "<!-- a -->\n<body>x</body>",
    ] {
        let (format, d) = detect("x", s.as_bytes());
        assert_eq!((format, d.confidence), (FormatId::Html, Confidence::Likely));
        let p = htmlparts::prolog(s);
        assert!(!p.html_root && !p.xhtml_root && p.doctype.is_none(), "{s}");
    }
}

#[test]
fn head_element_or_div_first() {
    for s in [
        "<meta charset=\"utf-8\"><title>Report</title>\n<h1>Report</h1>\n",
        "<div dir=\"ltr\">Hi,<div><br></div><div>Thanks.</div></div>\n",
    ] {
        let (format, d) = detect("x", s.as_bytes());
        assert_eq!((format, d.confidence), (FormatId::Html, Confidence::Likely));
        let p = htmlparts::prolog(s);
        assert!(!p.html_root && !p.xhtml_root && p.doctype.is_none(), "{s}");
    }
}
