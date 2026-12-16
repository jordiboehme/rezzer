// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The document properties of a page: which of the page's own facts gives each property
//! (spec 6.1 and 6.6, Rezzer's calls 11, 16, 60 and 63). Every candidate stays in the page
//! facet; the dates are listed there with their sources.

use rezzer_html::PageProps;
use rezzer_model::{Entity, Page, PageDate, Properties, Value};

use crate::work;

/// What `title_from` says when the title is the first heading of the main content.
pub(crate) const FIRST_HEADING: &str = "first heading";

/// What `title_from` says when the title is the `Subject` of an MHTML archive.
pub(crate) const MHTML_SUBJECT: &str = "mhtml subject";

/// What `title_from` says when the title is the Open Graph title.
pub(crate) const OG_TITLE: &str = "og:title";

/// The sources of the date a page was published, in the order they count (spec 6.6): Open
/// Graph, then the main entity's `datePublished`, then Highwire, Dublin Core and the plain
/// `date` name.
const PUBLISHED: [(List, &str); 7] = [
    (List::OpenGraph, "article:published_time"),
    (List::JsonLd, "datePublished"),
    (List::Meta, "citation_publication_date"),
    (List::Meta, "citation_date"),
    (List::Meta, "DC.date"),
    (List::Meta, "dcterms.created"),
    (List::Meta, "date"),
];

/// The sources of the date a page was changed, in the order they count (spec 6.6).
const MODIFIED: [(List, &str); 4] = [
    (List::OpenGraph, "article:modified_time"),
    (List::JsonLd, "dateModified"),
    (List::Meta, "dcterms.modified"),
    (List::Meta, "last-modified"),
];

/// The `meta` names of the authors before the main entity, and after it, each list in the
/// order it counts: the first source that gives a name wins (spec 6.6).
const AUTHORS_BEFORE: [&str; 2] = ["author", "citation_author"];
const AUTHORS_AFTER: [&str; 2] = ["DC.creator", "dcterms.creator"];

/// The schema.org types of a main entity (spec 6.6): an article, a blog posting, a news
/// article, a web page, a report or another `CreativeWork` type. Reason for a list: Rezzer
/// does not load the schema.org type tree (a context is never fetched); these are the
/// `CreativeWork` types pages use for themselves.
const MAIN_TYPES: [&str; 36] = [
    "CreativeWork",
    "Article",
    "NewsArticle",
    "AnalysisNewsArticle",
    "BackgroundNewsArticle",
    "OpinionNewsArticle",
    "ReportageNewsArticle",
    "ReviewNewsArticle",
    "BlogPosting",
    "LiveBlogPosting",
    "SocialMediaPosting",
    "DiscussionForumPosting",
    "TechArticle",
    "ScholarlyArticle",
    "MedicalScholarlyArticle",
    "Report",
    "WebPage",
    "AboutPage",
    "CheckoutPage",
    "CollectionPage",
    "ContactPage",
    "FAQPage",
    "ItemPage",
    "MedicalWebPage",
    "ProfilePage",
    "QAPage",
    "RealEstateListing",
    "SearchResultsPage",
    "Book",
    "Chapter",
    "Thesis",
    "Recipe",
    "HowTo",
    "Review",
    "Course",
    "Dataset",
];

#[derive(Clone, Copy)]
enum List {
    Meta,
    OpenGraph,
    /// The main entity's properties (the key a schema.org term), JSON-LD or microdata.
    JsonLd,
}

/// Fills the properties from what the page says about itself, and the page's dates.
///
/// - Title: the `title` element (`title_from` stays empty), else `og:title`, else the first
///   level 1 heading of the main content, else `subject` (an MHTML archive's `Subject`), else
///   none (the renderer names the file).
/// - Language: `xml:lang` on the root when the page was parsed as XML, else `lang` on `html`,
///   else the first `Content-Language` tag. `parser` names the parser that built the tree.
/// - Authors, created, modified, description and keywords by spec 6.6.
pub(crate) fn fill(
    props: &mut Properties,
    page: &mut Page,
    pp: PageProps,
    parser: &str,
    subject: Option<String>,
) {
    work::add(1);
    let og = |key: &str| find(&page.open_graph, key);
    if let Some(title) = pp.title {
        props.title = Some(title);
    } else if let Some(t) = og("og:title") {
        props.title = Some(t.to_string());
        props.title_from = Some(OG_TITLE.to_string());
    } else if let Some(heading) = pp.first_heading {
        props.title = Some(heading);
        props.title_from = Some(FIRST_HEADING.to_string());
    } else if let Some(subject) = subject {
        props.title = Some(subject);
        props.title_from = Some(MHTML_SUBJECT.to_string());
    }
    let xml_lang = pp.xml_lang.filter(|_| parser == "xml");
    props.language = xml_lang.or(pp.lang).or(pp.content_language);

    let main = main_entity(&page.entities);
    let main_index = main
        .and_then(|m| page.entities.iter().position(|e| std::ptr::eq(e, m)))
        .and_then(|i| u32::try_from(i).ok());
    props.description = find(&page.meta, "description")
        .or_else(|| og("og:description"))
        .or_else(|| main.and_then(|e| entity_text(e, "description").next()))
        .map(str::to_owned);
    props.authors = authors(page, main);
    props.keywords = keywords(page);

    // The main entity of the other structured data source (microdata beside a JSON-LD main
    // entity, or JSON-LD beside a microdata one): its dates are listed after all others, so
    // the Overview shows where the two sources disagree, but never used.
    let beside = main.and_then(|m| main_entity_of(&page.entities, Some(other_source(&m.source))));
    let mut dates = Vec::new();
    props.created = dates_of(page, main, "published", &PUBLISHED, &mut dates);
    listed_only(beside, "published", &PUBLISHED, &mut dates);
    props.modified = dates_of(page, main, "modified", &MODIFIED, &mut dates);
    listed_only(beside, "modified", &MODIFIED, &mut dates);
    page.dates = dates;
    page.main_entity = main_index;
}

/// The page's main entity (spec 6.6: the first entity whose type is a `CreativeWork` type of
/// [`MAIN_TYPES`]), read so that a thing the page only mentions is never taken for the page:
///
/// 1. the first such entity no other entity refers to (a top entity of a block), and when it
///    names a `mainEntity` of such a type, that one (a page whose main entity is the article);
/// 2. else the first such entity some entity names as its `mainEntity` (a graph where the page
///    and the article name each other);
/// 3. else none. A review inside a product or a posting inside a list is about what holds it,
///    not about the page: a wrong author or date is worse than none.
///
/// The list holds the JSON-LD entities before the microdata items, so a JSON-LD main entity
/// comes first. A microdata type counts only when its full address
/// ([`Entity::type_addresses`]) is a schema.org address, and a JSON-LD type only when its block
/// is not under another vocabulary ([`Entity::foreign_context`]): the `Article` of another
/// vocabulary is not schema.org's.
fn main_entity(entities: &[Entity]) -> Option<&Entity> {
    main_entity_of(entities, None)
}

/// The other structured data source of `source`: `microdata` for `json-ld` and the reverse.
fn other_source(source: &str) -> &'static str {
    if source == "microdata" {
        "json-ld"
    } else {
        "microdata"
    }
}

/// [`main_entity`] among the entities of one source (`json-ld` or `microdata`), or of all.
/// References from any entity count for the rule.
fn main_entity_of<'e>(entities: &'e [Entity], source: Option<&str>) -> Option<&'e Entity> {
    let main = |e: &Entity| {
        work::add(1);
        // An entity under another vocabulary ([`Entity::foreign_context`]) has no schema.org
        // type, even when a type is written `Article`.
        source.is_none_or(|s| e.source == s)
            && !e.foreign_context
            && e.types.iter().enumerate().any(|(i, t)| {
                MAIN_TYPES.contains(&htmlparts::schema_term(t))
                    && (e.source != "microdata"
                        || e.type_addresses
                            .get(i)
                            .is_some_and(|a| schema_org_address(a)))
            })
    };
    let mut referred = vec![false; entities.len()];
    let mut named_main = vec![false; entities.len()];
    for e in entities {
        for p in &e.properties {
            work::add(1);
            if let Some(j) = p.entity.and_then(|j| usize::try_from(j).ok())
                && j < entities.len()
            {
                referred[j] = true;
                if htmlparts::schema_term(&p.key) == "mainEntity" {
                    named_main[j] = true;
                }
            }
        }
    }
    let named = |e: &Entity| {
        e.properties.iter().find_map(|p| {
            let j = usize::try_from(p.entity?).ok()?;
            (htmlparts::schema_term(&p.key) == "mainEntity")
                .then(|| entities.get(j))
                .flatten()
                .filter(|t| main(t))
        })
    };
    if let Some(top) = entities
        .iter()
        .zip(&referred)
        .find(|(e, r)| !**r && main(e))
        .map(|(e, _)| e)
    {
        return Some(named(top).unwrap_or(top));
    }
    entities
        .iter()
        .zip(&named_main)
        .find(|(e, n)| **n && main(e))
        .map(|(e, _)| e)
}

/// True for a schema.org address (`https://schema.org/Article`, with `http:` too, any case):
/// [`htmlparts::schema_term`] takes its prefix off.
fn schema_org_address(a: &str) -> bool {
    htmlparts::schema_term(a).len() < a.len()
}

/// The text values of an entity's property `term` (a schema.org term, with or without the
/// prefix), in order; references are left out.
fn entity_text<'a>(e: &'a Entity, term: &'a str) -> impl Iterator<Item = &'a str> {
    e.properties
        .iter()
        .filter(move |p| p.entity.is_none() && htmlparts::schema_term(&p.key) == term)
        .map(|p| p.value.as_str())
}

/// The first value of `key` (any case) in a list of pairs.
fn find<'a>(list: &'a [(String, String)], key: &str) -> Option<&'a str> {
    list.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

/// Every value of `key` (any case) in a list of pairs, in document order.
fn all<'a>(list: &'a [(String, String)], key: &'a str) -> impl Iterator<Item = &'a str> {
    list.iter()
        .filter(move |(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

/// The names of the first source that gives one, each once: the `meta` names of
/// [`AUTHORS_BEFORE`], the main entity's `author` (the name of the entity it names, a text, or
/// the `name` of an untyped object), then [`AUTHORS_AFTER`]. An address is no name (Open
/// Graph's `article:author` often is one, and so may a `meta name=author` or a JSON-LD
/// `author`).
fn authors(page: &Page, main: Option<&Entity>) -> Vec<String> {
    let meta = &page.meta;
    let from_meta = |key| -> Vec<String> { names(all(meta, key)) };
    for key in AUTHORS_BEFORE {
        let names = from_meta(key);
        if !names.is_empty() {
            return names;
        }
    }
    if let Some(e) = main {
        let values = e.properties.iter().filter_map(|p| {
            let k = htmlparts::schema_term(&p.key);
            if k == "author" {
                match p.entity {
                    Some(j) => page.entities.get(j as usize)?.name.as_deref(),
                    None => Some(p.value.as_str()),
                }
            } else if p.entity.is_none()
                && k.strip_prefix("author.")
                    .is_some_and(|rest| htmlparts::schema_term(rest) == "name")
            {
                Some(p.value.as_str())
            } else {
                None
            }
        });
        let names = names(values);
        if !names.is_empty() {
            return names;
        }
    }
    for key in AUTHORS_AFTER {
        let names = from_meta(key);
        if !names.is_empty() {
            return names;
        }
    }
    Vec::new()
}

/// The values that are names, each once, in order.
fn names<'a>(values: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for v in values {
        work::add(1);
        if !is_address(v) && !names.iter().any(|n| n == v) {
            names.push(v.to_string());
        }
    }
    names
}

/// True for an address (the shared test [`htmlparts::address_form`]: `scheme://...` white
/// space or not, a `data:` or script address), a stored `data:` or `mailto:` address, or a mail
/// address: none is the name of a person. Read as a browser reads an address: characters up to
/// the space around it and tabs and line breaks in it do not count.
fn is_address(v: &str) -> bool {
    if htmlparts::address_form(v) {
        return true;
    }
    let start: String = v
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .take(7)
        .flat_map(char::to_lowercase)
        .collect();
    if start.starts_with("mailto:") || start.starts_with("data:") {
        return true;
    }
    !v.contains(char::is_whitespace)
        && matches!(v.split_once('@'), Some((local, domain)) if !local.is_empty() && domain.contains('.'))
}

/// The `keywords` meta values split at commas, then the `article:tag` values, each once (any
/// case; the first spelling is kept).
fn keywords(page: &Page) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let words = all(&page.meta, "keywords")
        .flat_map(|v| v.split(','))
        .chain(all(&page.open_graph, "article:tag"));
    for w in words {
        work::add(1);
        let w = w.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
        if !w.is_empty() && !out.iter().any(|k| k.eq_ignore_ascii_case(&w)) {
            out.push(w);
        }
    }
    out
}

/// Lists every date of one key with its source (the name as the page writes it, for the main
/// entity its source: `json-ld` or `microdata`), in source order and document order within a
/// source, and gives the first that is an ISO 8601 or RFC 3339 date. A date in another form
/// stays text in the list.
fn dates_of(
    page: &Page,
    main: Option<&Entity>,
    key: &str,
    sources: &[(List, &str)],
    out: &mut Vec<PageDate>,
) -> Option<Value> {
    let mut first = None;
    let mut add = |value: &str, source: &str| {
        work::add(1);
        out.push(PageDate {
            key: key.to_string(),
            value: value.to_string(),
            source: source.to_string(),
        });
        if first.is_none() {
            first = iso_date(value);
        }
    };
    for (list, name) in sources {
        let list = match list {
            List::Meta => &page.meta,
            List::OpenGraph => &page.open_graph,
            List::JsonLd => {
                if let Some(e) = main {
                    for v in entity_text(e, name) {
                        add(v, &e.source);
                    }
                }
                continue;
            }
        };
        for (k, v) in list.iter().filter(|(k, _)| k.eq_ignore_ascii_case(name)) {
            add(v, k);
        }
    }
    first
}

/// Lists the dates of `entity` for `key` (the structured data step of `sources`) after the
/// others, with the entity's source; they give no property.
fn listed_only(
    entity: Option<&Entity>,
    key: &str,
    sources: &[(List, &str)],
    out: &mut Vec<PageDate>,
) {
    let Some(e) = entity else {
        return;
    };
    for (list, name) in sources {
        if matches!(list, List::JsonLd) {
            for v in entity_text(e, name) {
                work::add(1);
                out.push(PageDate {
                    key: key.to_string(),
                    value: v.to_string(),
                    source: e.source.clone(),
                });
            }
        }
    }
}

/// An ISO 8601 or RFC 3339 date (`2026-10-01`) or date and time (`2026-10-01T08:00`, with
/// seconds, a fraction and a zone `Z` or `+02:00` when written) on a day the calendar has.
/// `None` for any other form.
pub(crate) fn iso_date(s: &str) -> Option<Value> {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let part = b.get(r)?;
        part.iter()
            .all(u8::is_ascii_digit)
            .then(|| part.iter().fold(0u32, |n, d| n * 10 + u32::from(d - b'0')))
    };
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1..=days).contains(&day) {
        return None;
    }
    if b.len() == 10 {
        return Some(Value::Date { value: s.into() });
    }
    // The time: `T` (or `t`, or a space as RFC 3339 allows), `HH:MM`, then `:SS` with an
    // optional fraction, then an optional zone.
    if !matches!(b[10], b'T' | b't' | b' ') || b.get(13) != Some(&b':') {
        return None;
    }
    let (h, m) = (num(11..13)?, num(14..16)?);
    if h > 23 || m > 59 {
        return None;
    }
    let mut at = 16;
    if b.get(at) == Some(&b':') {
        // 60 is a leap second (RFC 3339).
        if num(at + 1..at + 3)? > 60 {
            return None;
        }
        at += 3;
        if b.get(at) == Some(&b'.') {
            let digits = b[at + 1..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
            if digits == 0 {
                return None;
            }
            at += 1 + digits;
        }
    }
    let zone_ok = match b.get(at) {
        None => true,
        Some(b'Z' | b'z') => at + 1 == b.len(),
        Some(b'+' | b'-') => {
            at + 6 == b.len()
                && b[at + 3] == b':'
                && num(at + 1..at + 3).is_some_and(|zh| zh <= 23)
                && num(at + 4..at + 6).is_some_and(|zm| zm <= 59)
        }
        _ => false,
    };
    zone_ok.then(|| Value::DateTime { value: s.into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page_props() -> PageProps {
        PageProps {
            title: Some("Title".into()),
            first_heading: Some("Heading".into()),
            lang: Some("de".into()),
            xml_lang: Some("fr".into()),
            content_language: Some("nl".into()),
            no_element: false,
        }
    }

    fn fill_with(pp: PageProps, parser: &str) -> Properties {
        let mut p = Properties::default();
        fill(&mut p, &mut Page::default(), pp, parser, None);
        p
    }

    #[test]
    fn the_title_element_comes_first() {
        let p = fill_with(page_props(), "html");
        assert_eq!(p.title.as_deref(), Some("Title"));
        assert_eq!(p.title_from, None);
        let p = fill_with(
            PageProps {
                title: None,
                ..page_props()
            },
            "html",
        );
        assert_eq!(p.title.as_deref(), Some("Heading"));
        assert_eq!(p.title_from.as_deref(), Some(FIRST_HEADING));
    }

    #[test]
    fn the_language_order_depends_on_the_parser() {
        let lang = |pp: PageProps, parser: &str| fill_with(pp, parser).language;
        assert_eq!(lang(page_props(), "xml").as_deref(), Some("fr"));
        assert_eq!(lang(page_props(), "html").as_deref(), Some("de"));
        assert_eq!(lang(page_props(), "xml-then-html").as_deref(), Some("de"));
        let no_lang = PageProps {
            lang: None,
            ..page_props()
        };
        assert_eq!(lang(no_lang.clone(), "html").as_deref(), Some("nl"));
        assert_eq!(lang(no_lang, "xml").as_deref(), Some("fr"));
    }

    #[test]
    fn addresses_are_no_authors() {
        for a in [
            "https://e.org/x",
            "mailto:jo@e.org",
            "jo@e.org",
            "HTTP://E.ORG",
        ] {
            assert!(is_address(a), "{a}");
        }
        assert!(is_address("https://e.org/my page"));
        for n in [
            "Jo Doe",
            "@jo",
            "Doe: John",
            "Note:x",
            "jo@localhost",
            "Jo at e.org",
        ] {
            assert!(!is_address(n), "{n}");
        }
    }
}
