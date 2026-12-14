// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The document properties of a page: which of the page's own facts gives the title and the
//! language (spec 6.1, Rezzer's calls 11, 60 and 63).

use rezzer_html::PageProps;
use rezzer_model::Properties;

use crate::work;

/// What `title_from` says when the title is the first heading of the main content.
pub(crate) const FIRST_HEADING: &str = "first heading";

/// Fills the title and the language. The title is the `title` element (`title_from` stays
/// empty), else the first level 1 heading of the main content. The language is `xml:lang` on
/// the root when the page was parsed as XML, else `lang` on `html`, else the first
/// `Content-Language` tag. `parser` is the name of the parser that built the tree.
pub(crate) fn fill(props: &mut Properties, page: PageProps, parser: &str) {
    work::add(1);
    if let Some(title) = page.title {
        props.title = Some(title);
    } else if let Some(heading) = page.first_heading {
        props.title = Some(heading);
        props.title_from = Some(FIRST_HEADING.to_string());
    }
    let xml_lang = page.xml_lang.filter(|_| parser == "xml");
    props.language = xml_lang.or(page.lang).or(page.content_language);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> PageProps {
        PageProps {
            title: Some("Title".into()),
            first_heading: Some("Heading".into()),
            lang: Some("de".into()),
            xml_lang: Some("fr".into()),
            content_language: Some("nl".into()),
            no_element: false,
        }
    }

    #[test]
    fn the_title_element_comes_first() {
        let mut p = Properties::default();
        fill(&mut p, page(), "html");
        assert_eq!(p.title.as_deref(), Some("Title"));
        assert_eq!(p.title_from, None);
        let mut p = Properties::default();
        fill(
            &mut p,
            PageProps {
                title: None,
                ..page()
            },
            "html",
        );
        assert_eq!(p.title.as_deref(), Some("Heading"));
        assert_eq!(p.title_from.as_deref(), Some(FIRST_HEADING));
    }

    #[test]
    fn the_language_order_depends_on_the_parser() {
        let lang = |page: PageProps, parser: &str| {
            let mut p = Properties::default();
            fill(&mut p, page, parser);
            p.language
        };
        assert_eq!(lang(page(), "xml").as_deref(), Some("fr"));
        assert_eq!(lang(page(), "html").as_deref(), Some("de"));
        assert_eq!(lang(page(), "xml-then-html").as_deref(), Some("de"));
        let no_lang = PageProps {
            lang: None,
            ..page()
        };
        assert_eq!(lang(no_lang.clone(), "html").as_deref(), Some("nl"));
        assert_eq!(lang(no_lang, "xml").as_deref(), Some("fr"));
        let none = PageProps {
            lang: None,
            xml_lang: None,
            content_language: None,
            ..page()
        };
        assert_eq!(lang(none, "xml"), None);
    }
}
