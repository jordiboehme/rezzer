// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The HTML reader of Rezzer: one page in, through [`rezzer_html::read_body`], one document
//! out. An MHTML archive is read the same way: its root page with the archive's parts.

#![forbid(unsafe_code)]

mod mhtml;
mod props;
mod work;

#[doc(hidden)]
pub use mhtml::{MAX_DATE_CHARS, MAX_TOOL_CHARS};

pub use work::work_steps;

use rezzer_html::{Body, BodyInput, BodyState, Chrome};
use rezzer_limits::Budget;
use rezzer_model::{
    Completeness, Document, FormatId, Loss, LossReason, ReadOptions, ReadOutcome, Reader,
    ReaderInfo, Severity, Source, source_info,
};

/// What the one loss of a page without any element says.
const NO_ELEMENT: &str = "the file holds no HTML element; it is no HTML page after all";

/// Reads HTML and XHTML pages: the main content first, the page chrome after it, the page's
/// facts in the `page` facet.
#[derive(Debug, Clone, Copy, Default)]
pub struct HtmlReader;

impl Reader for HtmlReader {
    fn id(&self) -> &'static str {
        "html"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Html, FormatId::Mhtml]
    }

    fn read(&self, src: &Source, opts: &ReadOptions, budget: &Budget) -> ReadOutcome {
        read_with_caps(src, opts, budget, &htmlparts::Caps::default())
    }
}

/// [`HtmlReader::read`] with other caps: for the tests that move a cap.
#[doc(hidden)]
pub fn read_with_caps(
    src: &Source,
    opts: &ReadOptions,
    budget: &Budget,
    caps: &htmlparts::Caps,
) -> ReadOutcome {
    if src.format == FormatId::Mhtml {
        return mhtml::read(src, opts, budget, caps);
    }
    let mime = src.mime.as_deref();
    let input = BodyInput {
        bytes: src.bytes(),
        name: &src.name,
        transport_charset: mime.and_then(htmlparts::charset_param),
        declared_mime: mime,
        base: None,
        resolver: None,
        // A page read alone has no parts to name.
        container: "",
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome: Chrome::Move,
        extract_assets: opts.extract_assets,
        caps,
    };
    let body = rezzer_html::read_body(&input, &mut BodyState::default(), budget);
    outcome(src, body, None)
}

/// The document of a source, with the reader named.
fn document(src: &Source, encoding: Option<String>) -> Document {
    let mut info = source_info(src);
    info.encoding = encoding;
    info.reader = Some(ReaderInfo {
        id: HtmlReader.id().to_string(),
        version: HtmlReader.version().to_string(),
    });
    Document::new(info)
}

/// A read that failed, with its one Error loss.
fn failed(src: &Source, what: String, why: LossReason) -> ReadOutcome {
    work::add(1);
    let mut doc = document(src, None);
    doc.losses.push(Loss {
        location: "document".into(),
        what,
        why,
        severity: Severity::Error,
    });
    ReadOutcome {
        document: doc,
        completeness: Completeness::Failed,
        blobs: Vec::new(),
        targets: Vec::new(),
    }
}

/// Moves what `read_body` read into the document. `subject` is an MHTML archive's `Subject`,
/// the last title candidate.
fn outcome(src: &Source, body: Body, subject: Option<String>) -> ReadOutcome {
    let mut doc = document(src, Some(body.encoding));
    work::add(1);
    let completeness = if body.props.no_element {
        doc.losses.push(Loss {
            location: "document".into(),
            what: NO_ELEMENT.into(),
            why: LossReason::Damaged,
            severity: Severity::Error,
        });
        Completeness::Failed
    } else if body.cut {
        Completeness::Partial
    } else {
        Completeness::Complete
    };
    doc.body = body.blocks;
    doc.assets = body.assets;
    doc.losses.extend(body.losses);
    doc.facets.embedded = body.embedded;
    doc.facets.fields = body.fields;
    doc.facets.graphs = body.graphs;
    let mut page = body.page;
    let parser = page.parser.clone();
    props::fill(&mut doc.properties, &mut page, body.props, &parser, subject);
    doc.facets.page = Some(page);
    ReadOutcome {
        document: doc,
        completeness,
        blobs: body.blobs,
        targets: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rezzer_html::PageProps;
    use rezzer_model::{Bytes, Confidence, Detection};

    use super::*;

    fn src() -> Source {
        Source {
            path: None,
            name: "page.html".into(),
            mime: None,
            bytes: Bytes::Owned(Arc::new(Vec::new())),
            sha256: "00".repeat(32),
            size: 0,
            format: FormatId::Html,
            detection: Detection {
                confidence: Confidence::Likely,
                evidence: "html".into(),
            },
            modified: None,
            created: None,
            downloaded_from: None,
            file_tags: Vec::new(),
        }
    }

    #[test]
    fn a_tree_without_elements_fails_with_one_damaged_error() {
        let body = Body {
            props: PageProps {
                no_element: true,
                ..PageProps::default()
            },
            ..Body::default()
        };
        let out = outcome(&src(), body, None);
        assert_eq!(out.completeness, Completeness::Failed);
        let errors: Vec<_> = out
            .document
            .losses
            .iter()
            .filter(|l| l.severity == Severity::Error)
            .collect();
        assert_eq!(errors.len(), 1, "{:?}", out.document.losses);
        assert_eq!(errors[0].why, LossReason::Damaged);
    }

    #[test]
    fn a_cut_body_is_partial_and_a_whole_one_complete() {
        let cut = Body {
            cut: true,
            ..Body::default()
        };
        assert_eq!(
            outcome(&src(), cut, None).completeness,
            Completeness::Partial
        );
        assert_eq!(
            outcome(&src(), Body::default(), None).completeness,
            Completeness::Complete
        );
    }
}
