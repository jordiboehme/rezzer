// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! XML text in one piece. A text can be written with CDATA sections, comments, processing
//! instructions or character references in it (`<v>4<![CDATA[2]]></v>` and `<v>4&#50;</v>` are
//! 42). calamine 0.40 reads only the plain text around them, or only the first piece: a wrong
//! value. So it gets such a part rewritten with
//! every text in one piece.

/// Looks for markup that can cut a text in pieces: `<!`, `&#` or a `<?` that is not at the
/// start.
/// The bytes come in any number of chunks.
#[derive(Debug, Default)]
pub(crate) struct PieceFinder {
    before: u8,
    /// Bytes seen, as far as it matters: the XML declaration stands within the first few.
    seen: usize,
    pub found: bool,
}

/// The `?` of an XML declaration is the second byte, or the fifth after a byte order mark.
const DECLARATION_END: usize = 5;

impl PieceFinder {
    pub fn look(&mut self, chunk: &[u8]) {
        if self.found {
            return;
        }
        for &b in chunk {
            self.seen = self.seen.saturating_add(1);
            let cuts = match self.before {
                b'<' => b == b'!' || (b == b'?' && self.seen > DECLARATION_END),
                b'&' => b == b'#',
                _ => false,
            };
            if cuts {
                self.found = true;
                return;
            }
            self.before = b;
        }
    }
}

/// `xml` without comments and processing instructions, with CDATA sections as escaped text and
/// with references to plain ASCII characters as these characters. `None` when the markup is broken or has a DOCTYPE: the readers then see it as it is
/// and say so.
pub(crate) fn whole_text(xml: &str) -> Option<String> {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    loop {
        let Some(at) = rest.find('<') else {
            push_text(rest, &mut out)?;
            return Some(out);
        };
        push_text(&rest[..at], &mut out)?;
        let markup = &rest[at..];
        let len = if let Some(text) = markup.strip_prefix("<![CDATA[") {
            let end = text.find("]]>")?;
            for c in text[..end].chars() {
                match c {
                    '&' => out.push_str("&amp;"),
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    c => out.push(c),
                }
            }
            "<![CDATA[".len() + end + "]]>".len()
        } else if let Some(comment) = markup.strip_prefix("<!--") {
            "<!--".len() + comment.find("-->")? + "-->".len()
        } else if markup.starts_with("<?") {
            let len = markup.find("?>")? + "?>".len();
            // The XML declaration stays.
            if out.trim_start_matches('\u{feff}').is_empty() {
                out.push_str(&markup[..len]);
            }
            len
        } else if markup.starts_with("<!") {
            return None;
        } else {
            let len = tag_len(markup)?;
            out.push_str(&markup[..len]);
            len
        };
        rest = &markup[len..];
    }
}

/// Adds text between two tags. A numeric reference to a printable ASCII character becomes the
/// character; one to a character of the markup (`<`, `>`, `&` and quotes), to a control
/// character or to any other script stays, as named ones do. `None` for a `&` that starts no
/// reference.
fn push_text(text: &str, out: &mut String) -> Option<()> {
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let reference = &rest[at + 1..];
        let len = reference
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'#')
            .count();
        if len == 0 || reference.as_bytes().get(len) != Some(&b';') {
            return None;
        }
        let name = &reference[..len];
        let code = name
            .strip_prefix('#')
            .and_then(|n| match n.strip_prefix('x') {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => n.parse().ok(),
            });
        match code.and_then(char::from_u32) {
            Some(c @ ' '..='~') if !matches!(c, '<' | '>' | '&' | '"' | '\'') => out.push(c),
            _ => out.push_str(&rest[at..at + len + 2]),
        }
        rest = &reference[len + 1..];
    }
    out.push_str(rest);
    Some(())
}

/// The length of the tag at the start of `markup`; `>` in a quoted attribute value is part of
/// the value.
fn tag_len(markup: &str) -> Option<usize> {
    let mut quote = None;
    for (i, b) in markup.bytes().enumerate() {
        match (quote, b) {
            (None, b'>') => return Some(i + 1),
            (None, b'"' | b'\'') => quote = Some(b),
            (Some(q), b) if q == b => quote = None,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_become_one_piece() {
        for (xml, want) in [
            ("<v>4<![CDATA[2]]></v>", "<v>42</v>"),
            ("<v><![CDATA[]]></v>", "<v></v>"),
            ("<f>a<![CDATA[<&>]]>b</f>", "<f>a&lt;&amp;&gt;b</f>"),
            ("<v>5<!-- <v>9</v> -->6</v>", "<v>56</v>"),
            ("<v>7<?x > ?>8</v>", "<v>78</v>"),
            ("<v><![CDATA[<!-- x -->]]></v>", "<v>&lt;!-- x --&gt;</v>"),
            ("<v>4&#50;</v>", "<v>42</v>"),
            ("<v>&#x34;&#0050;</v>", "<v>42</v>"),
            ("<v>1.5&#x65;3</v>", "<v>1.5e3</v>"),
            ("<v>&#x2D;5<!-- -->&#48;</v>", "<v>-50</v>"),
            // Markup, control characters and other scripts stay references, also in a CDATA
            // section, where they are no references at all.
            (
                "<t>&#60;&#62;&#38;&#34;&#39;&#10;&#x7f;&#228;&lt;&amp;#50;</t>",
                "<t>&#60;&#62;&#38;&#34;&#39;&#10;&#x7f;&#228;&lt;&amp;#50;</t>",
            ),
            ("<v><![CDATA[&#50;]]></v>", "<v>&amp;#50;</v>"),
            // Only texts, no attributes.
            ("<c r=\"A&#49;\">1</c>", "<c r=\"A&#49;\">1</c>"),
            ("<c a=\"x>y\" b='\"'>1</c>", "<c a=\"x>y\" b='\"'>1</c>"),
            (
                "<?xml version=\"1.0\"?><v/><?x?>",
                "<?xml version=\"1.0\"?><v/>",
            ),
            (
                "\u{feff}<?xml version=\"1.0\"?><v/>",
                "\u{feff}<?xml version=\"1.0\"?><v/>",
            ),
        ] {
            assert_eq!(whole_text(xml).as_deref(), Some(want), "{xml}");
        }
        for broken in [
            "<v>1<![CDATA[2</v>",
            "<v>1<!-- 2</v>",
            "<v>1<?x</v>",
            "<v a=\"",
            "<v>&&#35;50;</v>",
            "<v>4&#50</v>",
            "<!DOCTYPE v><v/>",
        ] {
            assert_eq!(whole_text(broken), None, "{broken}");
        }
    }

    #[test]
    fn pieces_are_found_across_chunks() {
        let found = |xml: &str, size: usize| {
            let mut f = PieceFinder::default();
            xml.as_bytes().chunks(size).for_each(|c| f.look(c));
            f.found
        };
        for size in [1, 2, 3, 100] {
            assert!(found("<v>4<![CDATA[2]]></v>", size));
            assert!(found("<v>4<!-- --></v>", size));
            assert!(found("<?xml version=\"1.0\"?><v>4<?x?></v>", size));
            assert!(found("<v>4&#50;</v>", size));
            assert!(!found("<?xml version=\"1.0\"?><v>a?!#&amp;</v>", size));
            assert!(!found("\u{feff}<?xml version=\"1.0\"?><v>4</v>", size));
        }
    }
}
