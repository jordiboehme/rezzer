// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Page metadata into the document properties and the page facet (spec 6.1, 6.5, 6.6).

use std::sync::Arc;

use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Bytes, Confidence, Detection, Document, FormatId, HeadLink, LossReason, Page, PageDate,
    ReadOptions, Reader, Refresh, Registry, Severity, Source, Value,
};
use rezzer_pipeline::{Config, OutputKind, Pipeline, Request};
use rezzer_read_html::{HtmlReader, read_with_caps};

fn source(bytes: &[u8]) -> Source {
    Source {
        path: None,
        name: "page.html".into(),
        mime: None,
        bytes: Bytes::Owned(Arc::new(bytes.to_vec())),
        sha256: "00".repeat(32),
        size: bytes.len() as u64,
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

fn read(html: &str) -> Document {
    HtmlReader
        .read(
            &source(html.as_bytes()),
            &ReadOptions::default(),
            &Budget::new(Limits::default()),
        )
        .document
}

fn read_caps(html: &str, caps: &htmlparts::Caps) -> Document {
    read_with_caps(
        &source(html.as_bytes()),
        &ReadOptions::default(),
        &Budget::new(Limits::default()),
        caps,
    )
    .document
}

fn page(doc: &Document) -> &Page {
    doc.facets.page.as_ref().expect("the page facet")
}

fn head(inner: &str) -> String {
    format!("<html><head>{inner}</head><body><main><h1>Heading</h1><p>x</p></main></body></html>")
}

fn date(value: &str) -> Option<Value> {
    Some(Value::Date {
        value: value.into(),
    })
}

fn date_time(value: &str) -> Option<Value> {
    Some(Value::DateTime {
        value: value.into(),
    })
}

fn pd(key: &str, value: &str, source: &str) -> PageDate {
    PageDate {
        key: key.into(),
        value: value.into(),
        source: source.into(),
    }
}

/// The model JSON and the Markdown of a read through the pipeline.
fn json_and_markdown(html: &str) -> (String, String) {
    let mut registry = Registry::new();
    registry.register(Box::new(HtmlReader));
    let config = Config {
        cache: false,
        ..Config::default()
    };
    let req = Request {
        output: OutputKind::Json,
        ..Request::default()
    };
    let out = Pipeline::new(config, registry).run_bytes(
        "page.html",
        html.as_bytes().to_vec(),
        None,
        &req,
    );
    (
        out.json.expect("the model JSON"),
        out.markdown_pages.concat(),
    )
}

#[test]
fn title_order_and_title_from() {
    let og = "<meta property=\"og:title\" content=\"OG title\">";
    // The title element: `title_from` stays empty.
    let doc = read(&head(&format!("<title>Own</title>{og}")));
    assert_eq!(doc.properties.title.as_deref(), Some("Own"));
    assert_eq!(doc.properties.title_from, None);
    assert_eq!(page(&doc).title.as_deref(), Some("Own"));
    // Then `og:title`, before the first heading.
    let doc = read(&head(&format!("<title> </title>{og}")));
    assert_eq!(doc.properties.title.as_deref(), Some("OG title"));
    assert_eq!(doc.properties.title_from.as_deref(), Some("og:title"));
    assert_eq!(page(&doc).title, None);
    // Then the first level 1 heading of the main content.
    let doc = read(&head(""));
    assert_eq!(doc.properties.title.as_deref(), Some("Heading"));
    assert_eq!(doc.properties.title_from.as_deref(), Some("first heading"));
    // Then nothing: the renderer names the file.
    let doc = read("<html><head></head><body><p>x</p></body></html>");
    assert_eq!(doc.properties.title, None);
    assert_eq!(doc.properties.title_from, None);
}

#[test]
fn frameset_pages_take_no_title_from_noframes_content() {
    // A browser that shows the frames never shows the `noframes` content: neither its title,
    // its Open Graph title nor its first heading names the page.
    let fs = "<html><head>{HEAD}</head><frameset><frame src=\"a.html\"></frameset><noframes>\
              <head><title>NF title</title><meta property=\"og:title\" content=\"NF og\"></head>\
              <h1>NF heading</h1><p>x</p></noframes></html>";
    let doc = read(&fs.replace("{HEAD}", ""));
    assert_eq!(doc.properties.title, None);
    assert_eq!(doc.properties.title_from, None);
    // The body still holds the `noframes` content.
    assert!(
        serde_json::to_string(&doc.body)
            .unwrap()
            .contains("NF heading")
    );
    // The frameset page's own head counts.
    let doc = read(&fs.replace("{HEAD}", "<title>Frames</title>"));
    assert_eq!(doc.properties.title.as_deref(), Some("Frames"));
    let doc = read(&fs.replace(
        "{HEAD}",
        "<meta property=\"og:title\" content=\"Frames og\">",
    ));
    assert_eq!(doc.properties.title.as_deref(), Some("Frames og"));
    assert_eq!(doc.properties.title_from.as_deref(), Some("og:title"));
    // On a page without frames the same heading in the body is the title.
    let doc = read("<html><body><noframes><p>n</p></noframes><h1>NF heading</h1></body></html>");
    assert_eq!(doc.properties.title.as_deref(), Some("NF heading"));
    // There a heading inside `noframes` is raw text a browser never shows: no title either.
    let doc = read("<html><body><noframes><h1>NF heading</h1></noframes><p>x</p></body></html>");
    assert_eq!(doc.properties.title, None);
}

#[test]
fn site_suffix_is_kept() {
    let doc = read(&head(
        "<title>Rust (programming language) - Wikipedia</title>",
    ));
    assert_eq!(
        doc.properties.title.as_deref(),
        Some("Rust (programming language) - Wikipedia")
    );
    let doc = read(&head(
        "<title>PEP 758 \u{2013} Allow except | peps.python.org</title>",
    ));
    assert_eq!(
        doc.properties.title.as_deref(),
        Some("PEP 758 \u{2013} Allow except | peps.python.org")
    );
}

#[test]
fn og_article_author_url_is_not_an_author() {
    let doc = read(&head(
        "<meta property=\"article:author\" content=\"https://www.facebook.com/someone\">",
    ));
    assert!(
        doc.properties.authors.is_empty(),
        "{:?}",
        doc.properties.authors
    );
    // An address in `meta name=author` is no name either; the names are kept in order.
    let doc = read(&head(
        "<meta name=\"author\" content=\"https://e.org/jo\">\
         <meta name=\"author\" content=\"jo@e.org\"><meta name=\"author\" content=\" Jo  Doe \">\
         <meta name=\"author\" content=\"Ann\"><meta name=\"author\" content=\"Jo Doe\">",
    ));
    assert_eq!(doc.properties.authors, vec!["Jo Doe", "Ann"]);
    // `citation_author` only without a usable `author`, `DC.creator` last.
    let doc = read(&head(
        "<meta name=\"DC.creator\" content=\"Dc\"><meta name=\"citation_author\" content=\"Cit A\">\
         <meta name=\"citation_author\" content=\"Cit B\">",
    ));
    assert_eq!(doc.properties.authors, vec!["Cit A", "Cit B"]);
    let doc = read(&head("<meta name=\"dc.creator\" content=\"Dc\">"));
    assert_eq!(doc.properties.authors, vec!["Dc"]);
}

#[test]
fn two_published_dates_are_both_kept() {
    let doc = read(&head(
        "<meta name=\"citation_publication_date\" content=\"2026-09-30\">\
         <meta property=\"article:published_time\" content=\"2026-10-01T08:00:00+02:00\">\
         <meta property=\"article:modified_time\" content=\"2026-10-02\">\
         <meta http-equiv=\"last-modified\" content=\"2026-10-03\">",
    ));
    assert_eq!(
        doc.properties.created,
        date_time("2026-10-01T08:00:00+02:00")
    );
    assert_eq!(doc.properties.modified, date("2026-10-02"));
    assert_eq!(
        page(&doc).dates,
        vec![
            pd(
                "published",
                "2026-10-01T08:00:00+02:00",
                "article:published_time"
            ),
            pd("published", "2026-09-30", "citation_publication_date"),
            pd("modified", "2026-10-02", "article:modified_time"),
            pd("modified", "2026-10-03", "last-modified"),
        ]
    );
}

#[test]
fn non_iso_date_stays_text_and_is_not_created() {
    let doc = read(&head(
        "<meta property=\"article:published_time\" content=\"October 1, 2026\">\
         <meta name=\"DC.date\" content=\"2026-02-30\"><meta name=\"date\" content=\"2026-10-05\">\
         <meta http-equiv=\"Last-Modified\" content=\"Tue, 15 Nov 1994 12:45:26 GMT\">",
    ));
    // Neither the words nor a day the calendar does not have is a date; the next source is.
    assert_eq!(doc.properties.created, date("2026-10-05"));
    assert_eq!(doc.properties.modified, None);
    assert_eq!(
        page(&doc).dates,
        vec![
            pd("published", "October 1, 2026", "article:published_time"),
            pd("published", "2026-02-30", "DC.date"),
            pd("published", "2026-10-05", "date"),
            pd("modified", "Tue, 15 Nov 1994 12:45:26 GMT", "Last-Modified"),
        ]
    );
    // Only words: no created date at all.
    let doc = read(&head(
        "<meta property=\"article:published_time\" content=\"yesterday\">",
    ));
    assert_eq!(doc.properties.created, None);
    // ISO 8601 and RFC 3339 forms that are dates.
    for (v, want) in [
        ("2026-10-01", date("2026-10-01")),
        ("2026-10-01T08:00Z", date_time("2026-10-01T08:00Z")),
        (
            "2026-10-01 08:00:00.5-05:30",
            date_time("2026-10-01 08:00:00.5-05:30"),
        ),
        ("2024-02-29t23:59:60z", date_time("2024-02-29t23:59:60z")),
        ("2026-10-01T24:00", None),
        ("2026-10-01T08:00+2", None),
        ("2026-13-01", None),
        ("26-10-01", None),
    ] {
        let doc = read(&head(&format!("<meta name=\"date\" content=\"{v}\">")));
        assert_eq!(doc.properties.created, want, "{v}");
    }
}

#[test]
fn description_and_keywords() {
    // An empty description states none; `og:description` follows.
    let doc = read(&head(
        "<meta name=\"description\" content=\" \"><meta property=\"og:description\" content=\"OG d\">",
    ));
    assert_eq!(doc.properties.description.as_deref(), Some("OG d"));
    let doc = read(&head(
        "<meta property=\"og:description\" content=\"OG d\"><meta name=\"Description\" content=\"Own\">",
    ));
    assert_eq!(doc.properties.description.as_deref(), Some("Own"));
    // Keywords split at commas, folded, without duplicates (any case), then the article tags.
    let doc = read(&head(
        "<meta name=\"keywords\" content=\"rust,  web  pages , ,Rust\">\
         <meta name=\"keywords\" content=\"html\">\
         <meta property=\"article:tag\" content=\"HTML\"><meta property=\"article:tag\" content=\"tags\">",
    ));
    assert_eq!(
        doc.properties.keywords,
        vec!["rust", "web pages", "html", "tags"]
    );
}

#[test]
fn refresh_is_read() {
    let doc = read(&head(
        "<base href=\"https://e.org/a/\"><meta http-equiv=\"refresh\" content=\"5; url=https://u:p@e.org/next\">",
    ));
    assert_eq!(
        page(&doc).refresh,
        Some(Refresh {
            seconds: 5,
            target: Some("https://e.org/next".into())
        })
    );
    let doc = read(&head("<meta http-equiv=\"refresh\" content=\"0\">"));
    assert_eq!(
        page(&doc).refresh,
        Some(Refresh {
            seconds: 0,
            target: None
        })
    );
}

#[test]
fn head_link_userinfo_is_removed() {
    let doc = read(&head(
        "<base href=\"https://e.org/dir/\">\
         <link rel=\"alternate\" type=\"application/atom+xml\" href=\"https://u:pw@feeds.e.org/a\">\
         <link rel=\"license\" href=\"../license.html\">\
         <link rel=\"canonical\" href=\"https://jo:secret@e.org/page\">\
         <meta property=\"og:url\" content=\"https://e.org/og\">",
    ));
    let p = page(&doc);
    assert_eq!(
        p.links,
        vec![
            HeadLink {
                rel: "alternate".into(),
                href: "https://feeds.e.org/a".into(),
                resolved: None,
                media_type: Some("application/atom+xml".into()),
                hreflang: None,
                title: None,
            },
            HeadLink {
                rel: "license".into(),
                href: "../license.html".into(),
                resolved: Some("https://e.org/license.html".into()),
                media_type: None,
                hreflang: None,
                title: None,
            },
            HeadLink {
                rel: "canonical".into(),
                href: "https://e.org/page".into(),
                resolved: None,
                media_type: None,
                hreflang: None,
                title: None,
            },
        ]
    );
    // `link rel=canonical` before `og:url`.
    assert_eq!(p.canonical.as_deref(), Some("https://e.org/page"));
    let json = serde_json::to_string(&doc).unwrap();
    assert!(!json.contains("pw@") && !json.contains("secret"), "{json}");
    // Without a canonical link, `og:url` is the page's own address.
    let doc = read(&head(
        "<meta property=\"og:url\" content=\"https://u:p@e.org/og\">",
    ));
    assert_eq!(page(&doc).canonical.as_deref(), Some("https://e.org/og"));
}

/// The ten facts of one secret meta: the token is in no output, the meta says "value
/// withheld" and no length of the token is given anywhere.
fn withheld(attr: &str, name: &str) {
    // 4,321 characters: over the value cap, so a cut would show, and a length no other
    // number on the page has.
    let token = format!("SeCrEtToKeN{}", "q".repeat(4_310));
    let html = head(&format!("<meta {attr}=\"{name}\" content=\"{token}\">"));
    let (json, md) = json_and_markdown(&html);
    for (what, text) in [("JSON", &json), ("Markdown", &md)] {
        assert!(!text.contains("SeCrEtToKeN"), "{name}: token in the {what}");
        assert!(
            !text.contains("4321") && !text.contains("4,321"),
            "{name}: length in the {what}"
        );
    }
    let doc = read(&html);
    let p = page(&doc);
    assert_eq!(
        p.meta,
        vec![(name.to_string(), "value withheld".to_string())],
        "{name}"
    );
    assert_eq!(p.counts.withheld, 1, "{name}");
    for l in &doc.losses {
        assert!(
            !l.what.contains("SeCrEtToKeN") && !l.what.contains("4321"),
            "{l:?}"
        );
    }
    // Past the meta cap it is left out and still never shown.
    let doc = read_caps(
        &html,
        &htmlparts::Caps {
            max_meta: 0,
            ..htmlparts::Caps::default()
        },
    );
    let json = serde_json::to_string(&doc).unwrap();
    assert!(
        !json.contains("SeCrEtToKeN") && !json.contains("4321"),
        "{name}"
    );
    assert!(page(&doc).meta.is_empty());
}

#[test]
fn csrf_and_set_cookie_meta_values_are_withheld_csrf_token() {
    withheld("name", "csrf-token");
}

#[test]
fn csrf_and_set_cookie_meta_values_are_withheld_csrf_param() {
    withheld("name", "csrf-param");
}

#[test]
fn csrf_and_set_cookie_meta_values_are_withheld_underscore_csrf() {
    withheld("name", "_CSRF");
}

#[test]
fn csrf_and_set_cookie_meta_values_are_withheld_set_cookie() {
    withheld("http-equiv", "set-cookie");
}

#[test]
fn rdfa_loss_only_with_vocab_or_prefix() {
    let rdfa = |doc: &Document| {
        doc.losses
            .iter()
            .filter(|l| l.what.contains("RDFa"))
            .cloned()
            .collect::<Vec<_>>()
    };
    let doc = read(
        "<html><body><div vocab=\"https://schema.org/\" typeof=\"Person\"><span property=\"name\">\
         Jo</span></div><p prefix=\"dc: http://purl.org/dc/terms/\">x</p></body></html>",
    );
    let losses = rdfa(&doc);
    assert_eq!(losses.len(), 1, "{:?}", doc.losses);
    assert_eq!(losses[0].why, LossReason::NotImplemented);
    assert_eq!(losses[0].severity, Severity::Info);
    assert!(losses[0].what.contains("2 elements"), "{}", losses[0].what);
    // One element is said in the singular.
    let doc = read("<html prefix=\"og: https://ogp.me/ns#\"><body><p>x</p></body></html>");
    let losses = rdfa(&doc);
    assert_eq!(losses.len(), 1, "{:?}", doc.losses);
    assert!(
        losses[0].what.contains("on 1 element)"),
        "{}",
        losses[0].what
    );
    // `typeof`, `property` and `about` alone (Wikipedia's own markup) give no loss.
    let doc = read(
        "<html><body><span typeof=\"mw:Extension/math\" about=\"#mwt1\" property=\"x\">m</span>\
         </body></html>",
    );
    assert!(rdfa(&doc).is_empty(), "{:?}", doc.losses);
}

#[test]
fn language_order() {
    let page = |root: &str, meta: &str| {
        format!("<html{root}><head>{meta}</head><body><p>x</p></body></html>")
    };
    let cl = "<meta http-equiv=\"Content-Language\" content=\"nl, en\">";
    let lang = |html: &str| read(html).properties.language;
    assert_eq!(lang(&page(" lang=\"de\"", cl)).as_deref(), Some("de"));
    assert_eq!(lang(&page("", cl)).as_deref(), Some("nl"));
    assert_eq!(lang(&page(" lang=\"\"", cl)).as_deref(), Some("nl"));
    assert_eq!(lang(&page("", "")), None);
    // `xml:lang` counts first, but only when the page is parsed as XML.
    let xhtml = "<html xmlns=\"http://www.w3.org/1999/xhtml\" xml:lang=\"fr\" lang=\"de\">\
                 <head><title>T</title></head><body><p>x</p></body></html>";
    assert_eq!(
        lang(&format!("<?xml version=\"1.0\"?>\n{xhtml}")).as_deref(),
        Some("fr")
    );
    assert_eq!(lang(xhtml).as_deref(), Some("de"));
}

#[test]
fn head_caps_give_info_limit_losses() {
    let caps = htmlparts::Caps {
        max_meta: 1,
        max_value_chars: 3,
        ..htmlparts::Caps::default()
    };
    let doc = read_caps(
        &head("<meta name=\"a\" content=\"abcd\"><meta name=\"b\" content=\"x\">"),
        &caps,
    );
    let head_losses: Vec<_> = doc.losses.iter().filter(|l| l.location == "head").collect();
    assert_eq!(head_losses.len(), 2, "{:?}", doc.losses);
    assert!(
        head_losses
            .iter()
            .all(|l| l.why == LossReason::Limit && l.severity == Severity::Info)
    );
    assert_eq!(page(&doc).meta, vec![("a".to_string(), "abc".to_string())]);
    // Under the caps: no loss.
    let doc = read(&head(
        "<meta name=\"a\" content=\"abcd\"><meta name=\"b\" content=\"x\">",
    ));
    assert!(
        doc.losses.iter().all(|l| l.location != "head"),
        "{:?}",
        doc.losses
    );
}

#[test]
fn an_address_with_a_space_is_no_author_and_loses_its_login() {
    let doc = read(&head(
        "<meta name=\"author\" content=\"https://u:pw@e.org/my page\">\
         <meta name=\"author\" content=\"Jo Doe\">\
         <meta property=\"og:url\" content=\"https://u:pw@e.org/my page\">",
    ));
    assert_eq!(doc.properties.authors, vec!["Jo Doe"]);
    // The `og:url` fallback of the canonical address has no login.
    assert_eq!(
        page(&doc).canonical.as_deref(),
        Some("https://e.org/my page")
    );
    let json = serde_json::to_string(&doc).unwrap();
    assert!(!json.contains("pw@"), "{json}");
    // A name with a colon is still a name.
    let doc = read(&head("<meta name=\"author\" content=\"Doe: John\">"));
    assert_eq!(doc.properties.authors, vec!["Doe: John"]);
}

#[test]
fn head_losses_are_singular_for_one() {
    let caps = htmlparts::Caps {
        max_meta: 1,
        max_value_chars: 3,
        max_link_bytes: 24,
        ..htmlparts::Caps::default()
    };
    let doc = read_caps(
        &head(
            "<meta name=\"a\" content=\"abcd\"><meta name=\"b\" content=\"x\">\
             <meta property=\"og:url\" content=\"https://e.org/a/long/address\">",
        ),
        &caps,
    );
    let whats: Vec<_> = doc
        .losses
        .iter()
        .filter(|l| l.location == "head")
        .map(|l| l.what.clone())
        .collect();
    let all = whats.join(" | ");
    assert!(all.contains("1 entry was left out"), "{all}");
    assert!(all.contains("1 text value was cut"), "{all}");
    assert!(all.contains("1 address longer than"), "{all}");
    assert!(all.contains("was left out"), "{all}");
}

#[test]
fn a_control_character_does_not_make_an_address_an_author() {
    let doc = read(&head(
        "<meta name=\"author\" content=\"&#x01;https://u:pw@e.org/my page\">\
         <meta name=\"author\" content=\"&#x0b;javascript:alert(1);steal()\">\
         <meta name=\"author\" content=\"Jo Doe\">",
    ));
    assert_eq!(doc.properties.authors, vec!["Jo Doe"]);
    let json = serde_json::to_string(&doc).unwrap();
    assert!(!json.contains("pw@") && !json.contains("steal"), "{json}");
}

/// A JSON-LD block as a head element.
fn ld(block: &str) -> String {
    format!("<script type=\"application/ld+json\">{block}</script>")
}

#[test]
fn json_ld_dates_join_the_head_dates() {
    // A meta date and a JSON-LD date: both are kept with their source, Open Graph first, then
    // the main entity, then the other meta names.
    let doc = read(&head(&format!(
        "<meta name=\"citation_publication_date\" content=\"2026-09-29\">\
         <meta property=\"article:published_time\" content=\"2026-10-01\">{}",
        ld(
            r#"{"@type": "BlogPosting", "headline": "H", "datePublished": "2026-09-30",
               "dateCreated": "2026-09-28", "dateModified": "2026-10-05T10:00:00Z"}"#
        )
    )));
    assert_eq!(doc.properties.created, date("2026-10-01"));
    assert_eq!(doc.properties.modified, date_time("2026-10-05T10:00:00Z"));
    // Spec 6.6 names `datePublished` and `dateModified` only: `dateCreated` is no source.
    assert_eq!(
        page(&doc).dates,
        vec![
            pd("published", "2026-10-01", "article:published_time"),
            pd("published", "2026-09-30", "json-ld"),
            pd("published", "2026-09-29", "citation_publication_date"),
            pd("modified", "2026-10-05T10:00:00Z", "json-ld"),
        ]
    );
    // Without Open Graph the main entity's date comes before the Highwire date.
    let doc = read(&head(&format!(
        "<meta name=\"citation_publication_date\" content=\"2026-09-29\">{}",
        ld(r#"{"@type": "https://schema.org/NewsArticle",
               "https://schema.org/datePublished": "2026-09-30"}"#)
    )));
    assert_eq!(doc.properties.created, date("2026-09-30"));
    // A date in another form stays text in the list and is not used; the next source is.
    let doc = read(&head(&format!(
        "<meta name=\"date\" content=\"2026-10-07\">{}",
        ld(r#"{"@type": "Article", "datePublished": "1 October 2026"}"#)
    )));
    assert_eq!(doc.properties.created, date("2026-10-07"));
    assert_eq!(
        page(&doc).dates,
        vec![
            pd("published", "1 October 2026", "json-ld"),
            pd("published", "2026-10-07", "date"),
        ]
    );
}

#[test]
fn only_the_main_entity_dates_count() {
    // An organisation is no main entity: its dates are not the page's.
    let doc = read(&head(&ld(
        r#"[{"@type": "Organization", "foundingDate": "1990-01-01", "datePublished": "1999-01-01"},
            {"@type": "WebPage", "datePublished": "2026-10-01"},
            {"@type": "Article", "datePublished": "2020-01-01"}]"#,
    )));
    assert_eq!(doc.properties.created, date("2026-10-01"));
    assert_eq!(
        page(&doc).dates,
        vec![pd("published", "2026-10-01", "json-ld")]
    );
}

#[test]
fn json_ld_author_is_an_author_unless_an_address() {
    // A Person entity, a plain name, a name under an untyped object: authors, in order.
    let doc = read(&head(&ld(
        r#"{"@type": "Article", "author": [{"@type": "Person", "name": "Jo Doe"}, "Ann",
            {"name": "Bo"}, "https://example.org/people/someone", {"@id": "https://example.org/x"},
            {"@type": "Person", "name": "https://example.org/name"}]}"#,
    )));
    assert_eq!(doc.properties.authors, vec!["Jo Doe", "Ann", "Bo"]);
    // `meta name=author` and `citation_author` come first, `DC.creator` after.
    let doc = read(&head(&format!(
        "<meta name=\"author\" content=\"Meta\">{}",
        ld(r#"{"@type": "Article", "author": "Ld"}"#)
    )));
    assert_eq!(doc.properties.authors, vec!["Meta"]);
    let doc = read(&head(&format!(
        "<meta name=\"DC.creator\" content=\"Dc\">{}",
        ld(r#"{"@type": "Article", "author": "Ld"}"#)
    )));
    assert_eq!(doc.properties.authors, vec!["Ld"]);
    // Only addresses: no author from JSON-LD, `DC.creator` follows.
    let doc = read(&head(&format!(
        "<meta name=\"DC.creator\" content=\"Dc\">{}",
        ld(r#"{"@type": "Article", "author": "https://example.org/jo"}"#)
    )));
    assert_eq!(doc.properties.authors, vec!["Dc"]);
}

#[test]
fn json_ld_description_comes_after_open_graph() {
    let block = ld(r#"{"@type": "Article", "description": "From LD"}"#);
    let doc = read(&head(&block));
    assert_eq!(doc.properties.description.as_deref(), Some("From LD"));
    let doc = read(&head(&format!(
        "<meta property=\"og:description\" content=\"OG d\">{block}"
    )));
    assert_eq!(doc.properties.description.as_deref(), Some("OG d"));
}

#[test]
fn a_typed_literal_date_reaches_the_page_dates() {
    let doc = read(&head(&ld(
        r#"{"@type": "Article", "datePublished": {"@value": "2020-01-01", "@type": "Date"}}"#,
    )));
    assert_eq!(doc.properties.created, date("2020-01-01"));
    assert_eq!(
        page(&doc).dates,
        vec![pd("published", "2020-01-01", "json-ld")]
    );
}

#[test]
fn a_nested_creative_work_is_not_the_main_entity() {
    // A product page: the review is about the product, not the page.
    let doc = read(&head(&ld(
        r#"{"@type": "Product", "name": "Kettle", "review": [{"@type": "Review",
            "author": {"@type": "Person", "name": "Reviewer"}, "datePublished": "2026-01-02"}]}"#,
    )));
    assert!(
        doc.properties.authors.is_empty(),
        "{:?}",
        doc.properties.authors
    );
    assert_eq!(doc.properties.created, None);
    assert!(page(&doc).dates.is_empty());
    // A blog index: the first posting of the list is not the page.
    let doc = read(&head(&ld(
        r#"{"@type": "ItemList", "itemListElement": [{"@type": "BlogPosting",
            "author": "Poster", "datePublished": "2026-02-03"}]}"#,
    )));
    assert!(
        doc.properties.authors.is_empty(),
        "{:?}",
        doc.properties.authors
    );
    assert_eq!(doc.properties.created, None);
    // A top entity wins over a nested one that comes first.
    let doc = read(&head(&ld(
        r#"[{"@type": "Product", "review": {"@type": "Review", "datePublished": "2026-01-02"}},
            {"@type": "Article", "datePublished": "2026-03-04"}]"#,
    )));
    assert_eq!(doc.properties.created, date("2026-03-04"));
}

#[test]
fn a_main_entity_named_by_the_page_counts() {
    // A graph where the page and the article name each other: the page's mainEntity is the
    // article.
    let doc = read(&head(&ld(r##"{"@graph": [
            {"@type": "WebPage", "@id": "#page", "mainEntity": {"@id": "#article"}},
            {"@type": "Article", "@id": "#article", "mainEntityOfPage": {"@id": "#page"},
             "author": "Writer", "datePublished": "2026-04-05"}]}"##)));
    assert_eq!(doc.properties.authors, vec!["Writer"]);
    assert_eq!(doc.properties.created, date("2026-04-05"));
}

/// A page with `body` in its main content and `head_inner` in its head.
fn body_page(head_inner: &str, body: &str) -> String {
    format!("<html><head>{head_inner}</head><body><main>{body}</main></body></html>")
}

#[test]
fn microdata_main_entity_gives_dates_authors_and_description() {
    let doc = read(&body_page(
        "",
        r#"<article itemscope itemtype="https://schema.org/BlogPosting">
             <h1 itemprop="headline">Post</h1>
             <p>By <span itemprop="author" itemscope itemtype="https://schema.org/Person">
               <span itemprop="name">Jo Doe</span></span>
             on <time itemprop="datePublished" datetime="2026-10-01">1 Oct</time>,
             changed <time itemprop="dateModified">10 October 2026</time></p>
             <meta itemprop="description" content="About microdata">
           </article>"#,
    ));
    assert_eq!(doc.properties.created, date("2026-10-01"));
    // A date in another form stays text in the list and is not used.
    assert_eq!(doc.properties.modified, None);
    assert_eq!(
        page(&doc).dates,
        vec![
            pd("published", "2026-10-01", "microdata"),
            pd("modified", "10 October 2026", "microdata"),
        ]
    );
    assert_eq!(doc.properties.authors, vec!["Jo Doe"]);
    assert_eq!(
        doc.properties.description.as_deref(),
        Some("About microdata")
    );
}

#[test]
fn json_ld_main_entity_comes_before_microdata() {
    let doc = read(&body_page(
        &ld(r#"{"@type": "Article", "datePublished": "2026-09-30"}"#),
        r#"<article itemscope itemtype="https://schema.org/Article">
             <time itemprop="datePublished" datetime="2026-10-01">x</time></article>"#,
    ));
    assert_eq!(doc.properties.created, date("2026-09-30"));
    // The microdata date is listed after it (the Overview shows both), never used.
    assert_eq!(
        page(&doc).dates,
        vec![
            pd("published", "2026-09-30", "json-ld"),
            pd("published", "2026-10-01", "microdata"),
        ]
    );
}

#[test]
fn a_microdata_item_of_another_vocabulary_is_no_main_entity() {
    // `Article` of another vocabulary is not schema.org's: its date is not the page's.
    let doc = read(&body_page(
        "",
        r#"<div itemscope itemtype="https://example.org/vocab/Article">
             <time itemprop="datePublished" datetime="2026-10-01">x</time></div>"#,
    ));
    assert_eq!(doc.properties.created, None);
    assert!(page(&doc).dates.is_empty());
    assert_eq!(page(&doc).entities[0].types, ["Article"]);
}

#[test]
fn only_a_schema_org_address_makes_a_microdata_main_entity() {
    // A foreign `Article` first, then schema.org's: the second is the main entity.
    let doc = read(&body_page(
        "",
        r#"<div itemscope itemtype="http://example.org/v/Article">
             <time itemprop="datePublished" datetime="2020-01-01">x</time></div>
           <div itemscope itemtype="http://schema.org/Article">
             <time itemprop="datePublished" datetime="2026-10-01">y</time></div>"#,
    ));
    assert_eq!(doc.properties.created, date("2026-10-01"));
    let e = &page(&doc).entities;
    assert_eq!(e[0].type_addresses, ["http://example.org/v/Article"]);
    assert_eq!(e[1].type_addresses, ["http://schema.org/Article"]);
    // A property that happens to be named `itemtype` changes nothing.
    let doc = read(&body_page(
        "",
        r#"<div itemscope itemtype="https://schema.org/Article">
             <span itemprop="itemtype">x</span>
             <time itemprop="datePublished" datetime="2026-10-01">y</time></div>"#,
    ));
    assert_eq!(doc.properties.created, date("2026-10-01"));
}

/// Withheld values give one loss per page: the secret form values and the secret meta values
/// together, each counted, no value and no length.
#[test]
fn one_withheld_loss_covers_form_and_meta_values() {
    let withheld = |doc: &Document| -> Vec<String> {
        doc.losses
            .iter()
            .filter(|l| l.what.contains("withheld"))
            .map(|l| l.what.clone())
            .collect()
    };
    let html = head(
        "<meta name=\"csrf-token\" content=\"TOKENaaa\">\
         <meta http-equiv=\"set-cookie\" content=\"COOKIEbbb\">",
    )
    .replace(
        "</body>",
        "<form><input type=password value=PASSccc><input type=hidden name=h value=HIDddd>\
         </form></body>",
    );
    let doc = read(&html);
    let found = withheld(&doc);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with(
            "4 values were withheld: 2 form values (password, hidden and other secret form \
             fields are listed without their values) and 2 meta values (CSRF token and \
             set-cookie meta tags are listed without their values)"
        ),
        "{found:?}"
    );
    assert_eq!(page(&doc).counts.withheld, 4);
    // The loss speaks of the whole page, not only its forms.
    let loss = doc
        .losses
        .iter()
        .find(|l| l.what.contains("withheld"))
        .unwrap();
    assert_eq!(loss.location, "page");
    // Meta values alone.
    let doc = read(&head("<meta name=\"csrf-param\" content=\"x\">"));
    assert_eq!(
        withheld(&doc),
        [
            "1 meta value was withheld: CSRF token and set-cookie meta tags are listed without \
          their values"
        ]
    );
    // Form values alone keep their sentence.
    let doc = read("<!doctype html><body><form><input type=password value=p></form></body>");
    assert_eq!(
        withheld(&doc),
        [
            "1 form value was withheld: password, hidden and other secret form fields are listed \
          without their values"
        ]
    );
}

/// When the page has a main entity in JSON-LD and another in microdata, the dates of the other
/// one are listed too (source `microdata`), so the Overview shows where they differ; only the
/// main entity's date gives `created`.
#[test]
fn microdata_dates_beside_json_ld_dates_are_listed_not_used() {
    let doc = read(
        "<html><head><script type=\"application/ld+json\">\
         {\"@context\":\"https://schema.org\",\"@type\":\"Article\",\"datePublished\":\"2026-09-30\"}\
         </script></head><body><main><article itemscope itemtype=\"https://schema.org/Article\">\
         <h1 itemprop=headline>H</h1><time itemprop=datePublished datetime=2026-10-01>1 Oct</time>\
         <meta itemprop=dateModified content=2026-10-05></article></main></body></html>",
    );
    assert_eq!(doc.properties.created, date("2026-09-30"));
    assert_eq!(doc.properties.modified, None);
    assert_eq!(
        page(&doc).dates,
        vec![
            pd("published", "2026-09-30", "json-ld"),
            pd("published", "2026-10-01", "microdata"),
            pd("modified", "2026-10-05", "microdata"),
        ]
    );
    // A microdata main entity alone gives the dates as before.
    let doc = read(
        "<html><body><main><article itemscope itemtype=\"https://schema.org/Article\">\
         <time itemprop=datePublished datetime=2026-10-01>1 Oct</time></article></main></body></html>",
    );
    assert_eq!(doc.properties.created, date("2026-10-01"));
    assert_eq!(
        page(&doc).dates,
        vec![pd("published", "2026-10-01", "microdata")]
    );
}

// The page's own claim of its address (`canonical_url`, the Overview's Canonical address) is
// only an absolute http(s) address: a relative one is resolved against an http(s) base, any
// other gives no key and no line. One test per review probe.

/// The `canonical_url` key of the Markdown and the Overview's Canonical address line.
fn canonical_out(html: &str) -> (Option<String>, Option<String>, String) {
    let (_, md) = json_and_markdown(html);
    let key = md
        .lines()
        .find_map(|l| l.strip_prefix("canonical_url: "))
        .map(str::to_string);
    let line = md
        .lines()
        .find_map(|l| l.strip_prefix("- Canonical address: "))
        .map(str::to_string);
    (key, line, md)
}

fn titled(head_inner: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=utf-8><title>T</title>{head_inner}</head>\
         <body><main><h1>H</h1><p>Text.</p></main></body></html>"
    )
}

#[test]
fn canonical_p1_file_link_gives_no_canonical() {
    let html = titled("<link rel=canonical href=\"file:///Users/alice/site/a.html\">");
    let (key, line, md) = canonical_out(&html);
    assert_eq!((key, line), (None, None), "{md}");
    assert!(!md.contains("alice"), "{md}");
    let doc = read(&html);
    assert_eq!(page(&doc).canonical, None);
    // The head link stays listed in the facet.
    assert!(page(&doc).links.iter().any(|l| l.rel == "canonical"));
}

#[test]
fn canonical_p2_file_og_url_gives_no_canonical() {
    let html = titled("<meta property=\"og:url\" content=\"file:///home/alice/secret/a.html\">");
    let (key, line, md) = canonical_out(&html);
    assert_eq!((key, line), (None, None), "{md}");
    assert!(!md.contains("secret"), "{md}");
}

#[test]
fn canonical_p3_og_url_login_is_removed() {
    let html = titled("<meta property=\"og:url\" content=\"https://user:pw@example.com/a\">");
    let (key, line, md) = canonical_out(&html);
    assert_eq!(key.as_deref(), Some("\"https://example.com/a\""), "{md}");
    assert_eq!(line.as_deref(), Some("https://example.com/a"), "{md}");
    assert!(!md.contains("user:pw"), "{md}");
}

#[test]
fn canonical_p4_link_and_source_logins_are_removed() {
    let html = format!(
        "<!-- saved from url=(0035)https://bob:secret@example.com/a?x -->\n{}",
        titled("<link rel=canonical href=\"https://u:p@example.com/c\">")
    );
    let (key, _, md) = canonical_out(&html);
    assert_eq!(key.as_deref(), Some("\"https://example.com/c\""), "{md}");
    assert!(
        md.contains("\nsource_url: \"https://example.com/a?x\"\n"),
        "{md}"
    );
    assert!(!md.contains("secret") && !md.contains("u:p@"), "{md}");
}

#[test]
fn canonical_p5_singlefile_save_date_is_inferred() {
    let html = "<!DOCTYPE html> <html lang=\"en\"><!--\n Page saved with SingleFile \n url: \
                https://example.com/post \n saved date: Mon Nov 03 2025 10:00:00 GMT+0100 \
                (Central European Standard Time)\n--><head><meta charset=utf-8><title>T</title>\
                </head><body><main><h1>H</h1><p>Text.</p></main></body></html>";
    let (_, md) = json_and_markdown(html);
    assert!(
        md.contains("\nsource_date: 2025-11-03\ntemporal_confidence: inferred\n"),
        "{md}"
    );
    assert!(
        md.contains("\nsource_url: \"https://example.com/post\"\n"),
        "{md}"
    );
}

#[test]
fn canonical_p9_relative_script_and_data_give_none_without_a_web_base() {
    for href in ["/a", "javascript:alert(1)", "data:text/html,hi"] {
        let html = titled(&format!("<link rel=canonical href=\"{href}\">"));
        let (key, line, md) = canonical_out(&html);
        assert_eq!((key, line), (None, None), "{href}: {md}");
    }
    // A relative one with a web base is resolved against it.
    let html = titled("<base href=\"https://ex.org/d/\"><link rel=canonical href=\"a\">");
    let (key, _, md) = canonical_out(&html);
    assert_eq!(key.as_deref(), Some("\"https://ex.org/d/a\""), "{md}");
    // A relative og:url too.
    let html = titled("<base href=\"https://ex.org/d/\"><meta property=\"og:url\" content=\"/b\">");
    let (key, _, md) = canonical_out(&html);
    assert_eq!(key.as_deref(), Some("\"https://ex.org/b\""), "{md}");
    // A file: base resolves nothing into a canonical address.
    let html = titled("<base href=\"file:///home/x/\"><link rel=canonical href=\"a\">");
    let (key, _, md) = canonical_out(&html);
    assert_eq!(key, None, "{md}");
}

#[test]
fn canonical_p10_file_link_with_web_base_gives_none() {
    let html = "<!doctype html><html><head><base href=\"https://ex.org/d/\">\
                <link rel=canonical href=\"file:///C:/Users/bob/a.html\"></head>\
                <body><p>x</p></body></html>";
    let (key, line, md) = canonical_out(html);
    assert_eq!((key, line), (None, None), "{md}");
    assert!(!md.contains("bob"), "{md}");
}

fn overview_line(md: &str, key: &str) -> Option<String> {
    let prefix = format!("- {key}: ");
    md.lines()
        .find_map(|l| l.strip_prefix(prefix.as_str()))
        .map(str::to_string)
}

/// Probe p14: the Alternates and Feeds lines list only web addresses; a `file:` path and a
/// `javascript:` stub are left out, and so is a relative address without a web base.
#[test]
fn alternates_p14_and_feeds_list_only_web_addresses() {
    let html = titled(
        "<link rel=\"alternate\" hreflang=\"de\" href=\"https://ex.de/a\">\
         <link rel=\"alternate\" hreflang=\"fr\" href=\"file:///Users/alice/fr.html\">\
         <link rel=\"alternate\" hreflang=\"x-default|evil\" href=\"javascript:alert(1)\">\
         <link rel=\"alternate\" hreflang=\"it\" href=\"/it\">\
         <link rel=\"alternate\" type=\"application/rss+xml\" href=\"file:///Users/alice/f.xml\">\
         <link rel=\"alternate\" type=\"application/rss+xml\" href=\"/rel.xml\">\
         <link rel=\"alternate\" type=\"application/rss+xml\" href=\"https://ex.de/f.xml\">",
    );
    let (_, md) = json_and_markdown(&html);
    assert_eq!(
        overview_line(&md, "Alternates").as_deref(),
        Some("de https://ex.de/a"),
        "{md}"
    );
    assert_eq!(
        overview_line(&md, "Feeds").as_deref(),
        Some("https://ex.de/f.xml (application/rss+xml)"),
        "{md}"
    );
    let overview = md.split("## Overview").nth(1).unwrap_or_default();
    let overview = overview.split("\n## ").next().unwrap_or_default();
    for bad in ["alice", "javascript", "rel.xml", "/it"] {
        assert!(!overview.contains(bad), "{bad}: {md}");
    }
    // With a web base, relative ones resolve against it; a login is removed.
    let html = "<!doctype html><html><head><base href=\"https://u:pw@ex.org/d/\">\
                <link rel=\"alternate\" hreflang=\"it\" href=\"it\">\
                <link rel=\"alternate\" type=\"application/atom+xml\" href=\"f.xml\">\
                <title>T</title></head><body><p>x</p></body></html>";
    let (_, md) = json_and_markdown(html);
    assert_eq!(
        overview_line(&md, "Alternates").as_deref(),
        Some("it https://ex.org/d/it"),
        "{md}"
    );
    assert_eq!(
        overview_line(&md, "Feeds").as_deref(),
        Some("https://ex.org/d/f.xml (application/atom+xml)"),
        "{md}"
    );
    assert!(!md.contains("u:pw"), "{md}");
}

/// The figures of the page are counted in the page facet, a nested one too, and shown in the
/// Overview with their scope; a page without one has no line.
#[test]
fn figures_are_counted_in_the_whole_page() {
    let html = "<!doctype html><html><head><title>T</title></head><body><main>\
                <figure><img src=\"a.png\" alt=\"A\"><figcaption>One</figcaption></figure>\
                <figure><figure><p>Inner</p></figure><figcaption>Two</figcaption></figure>\
                </main></body></html>";
    assert_eq!(page(&read(html)).counts.figures, 3);
    let (_, md) = json_and_markdown(html);
    assert_eq!(
        overview_line(&md, "Figures").as_deref(),
        Some("3 in the whole page"),
        "{md}"
    );
    let (_, md) = json_and_markdown(&titled(""));
    assert_eq!(overview_line(&md, "Figures"), None, "{md}");
}

fn ld_page(block: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=utf-8><title>T</title>\
         <script type=\"application/ld+json\">{block}</script></head>\
         <body><main><h1>H</h1><p>Text.</p></main></body></html>"
    )
}

/// Probes p15 to p17: an entity whose context names another vocabulary, or holds an inline
/// context Rezzer does not read, is no schema.org entity: no main entity, no author or
/// publisher, no frontmatter authors and no dates from it.
#[test]
fn another_vocabulary_gives_no_main_entity_and_no_authors() {
    for block in [
        // p15: another @vocab, inline.
        r#"{"@context":{"@vocab":"https://example.org/v/"},"@type":"Article","name":"A","author":{"@type":"Person","name":"X"},"datePublished":"2020-01-02"}"#,
        // p16: schema.org with an inline object of term definitions, not read.
        r#"{"@context":["https://schema.org",{"ex":"https://example.org/"}],"@type":"WebPage","mainEntity":{"@type":"Article","name":"A","author":{"@type":"Person","name":"X"}}}"#,
        // p17: a string context of another vocabulary, the article in a @graph.
        r##"{"@context":"https://example.org/ctx","@graph":[{"@type":"WebPage","mainEntity":{"@id":"#a"}},{"@id":"#a","@type":"Article","name":"A","author":{"@type":"Person","name":"X"}}]}"##,
    ] {
        let html = ld_page(block);
        let doc = read(&html);
        assert_eq!(page(&doc).main_entity, None, "{block}");
        assert!(doc.properties.authors.is_empty(), "{block}");
        assert_eq!(doc.properties.created, None, "{block}");
        let (_, md) = json_and_markdown(&html);
        assert_eq!(overview_line(&md, "Main entity"), None, "{md}");
        assert!(!md.contains("authors:"), "{md}");
    }
}

/// Probe p18 and an inline context that keeps schema.org as its @vocab: schema.org.
#[test]
fn schema_org_contexts_give_the_main_entity_and_its_authors() {
    for block in [
        r#"{"@context":"https://schema.org","@type":"Article","name":"A","author":{"@type":"Person","name":"X"},"publisher":{"@type":"Organization","name":"P"}}"#,
        r#"{"@context":{"@vocab":"https://schema.org/"},"@type":"Article","name":"A","author":{"@type":"Person","name":"X"},"publisher":{"@type":"Organization","name":"P"}}"#,
    ] {
        let html = ld_page(block);
        let doc = read(&html);
        assert_eq!(page(&doc).main_entity, Some(0), "{block}");
        assert_eq!(doc.properties.authors, vec!["X"], "{block}");
        let (_, md) = json_and_markdown(&html);
        assert_eq!(
            overview_line(&md, "Main entity").as_deref(),
            Some("Article: A, author X, publisher P"),
            "{md}"
        );
    }
}

/// A code block whose element has a class Rezzer does not read for a language (`brush: js`,
/// spec 8.3) is counted, and the Overview says "language not read" then; "no language" only
/// where no code block had such a class. An empty `pre` gives no block and is not counted.
#[test]
fn code_blocks_with_a_class_not_read_say_so() {
    let html = "<!doctype html><html><head><title>T</title></head><body><main>\
                <pre class=\"brush: js\">a()</pre>\
                <pre><code class=\"hljs\">b()</code></pre>\
                <pre>c()</pre>\
                <pre class=\"language-rust\">d()</pre>\
                <pre class=\"brush: js\"> </pre>\
                </main></body></html>";
    assert_eq!(page(&read(html)).counts.code_language_unread, 2);
    let (_, md) = json_and_markdown(html);
    assert_eq!(
        overview_line(&md, "Code blocks").as_deref(),
        Some("4 (language not read 3, rust 1)"),
        "{md}"
    );
    let html = "<!doctype html><html><head><title>T</title></head><body><main>\
                <pre>c()</pre></main></body></html>";
    assert_eq!(page(&read(html)).counts.code_language_unread, 0);
    let (_, md) = json_and_markdown(html);
    assert_eq!(
        overview_line(&md, "Code blocks").as_deref(),
        Some("1 (no language 1)"),
        "{md}"
    );
}
