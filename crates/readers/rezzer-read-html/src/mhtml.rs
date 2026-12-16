// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! MHTML pages (RFC 2557, spec 4.5): the archive is read by `mimeparts`, its root page by
//! [`rezzer_html::read_body`] with the archive's parts behind a [`MimeResolver`], and the
//! archive's own facts (parts, the address it was saved from, who saved it and when) go into
//! the page facet. Nothing is looked up outside the archive.

use std::collections::BTreeSet;

use mimeparts::{Message, Part, Problem};
use rezzer_html::{
    BodyInput, BodyState, Chrome, MimeResolver, PartMiss, PartRef, PartResolver, plural,
};
use rezzer_limits::Budget;
use rezzer_model::{
    Loss, LossReason, MhtmlFacts, ReadOptions, ReadOutcome, SavedBy, Severity, Source, SourceUrl,
};

use crate::work;

/// Where the losses about the archive itself are located.
const LOCATION: &str = "mhtml";

/// The longest `Date` value read and kept, in characters. Reason: an RFC 5322 date is at most
/// 31 characters (`Tue, 28 Oct 2026 09:12:44 +0100`); 100 leaves room for a zone comment
/// (`(Central European Standard Time)`). A longer value is no date a saving tool writes, and it
/// is neither read nor kept.
pub const MAX_DATE_CHARS: usize = 100;

/// The longest program name kept from a `From: <Saved by ...>` record, in characters. Reason:
/// the names browsers write are short (`Blink`, `Windows Internet Explorer 8`); 64 keeps every
/// one of them and keeps a long or crafted value out of the facet.
pub const MAX_TOOL_CHARS: usize = 64;

/// Reads an MHTML archive: its root page with its parts, then the archive's facts.
pub(crate) fn read(
    src: &Source,
    opts: &ReadOptions,
    budget: &Budget,
    caps: &htmlparts::Caps,
) -> ReadOutcome {
    let msg = match mimeparts::parse(src.bytes(), &mimeparts::Caps::default()) {
        Ok(m) => m,
        Err(mimeparts::MimeError::NotMime) => {
            return crate::failed(
                src,
                "the file is no MIME message (no header field before the body); it is no MHTML \
                 archive after all"
                    .into(),
                LossReason::Damaged,
            );
        }
        Err(mimeparts::MimeError::Damaged(why)) => {
            return crate::failed(
                src,
                format!("the archive cannot be read: {why}"),
                LossReason::Damaged,
            );
        }
    };
    work::add(1 + msg.parts.len() as u64);
    let Some(root) = msg.root_html().filter(|p| is_page(&p.media_type)) else {
        return crate::failed(
            src,
            "the archive holds no HTML page (no text/html root part); there is nothing to read"
                .into(),
            LossReason::Damaged,
        );
    };
    let Some(bytes) = root.bytes() else {
        return crate::failed(src, root_unread(&msg, root), LossReason::Damaged);
    };

    // The root's own address is its base (spec 11), else the address the page was saved from.
    // A base that is no web address (a `file:` path on the machine that saved the page) only
    // finds parts: the page reads as if it had no address, so no path of that machine is
    // stored in a link, a picture or the page facts.
    let base = root
        .content_location
        .as_deref()
        .or_else(|| msg.header("Snapshot-Content-Location"));
    // The stored form: trimmed, login details removed.
    let web_base = base.and_then(web_address);
    let resolver = Parts {
        inner: MimeResolver { message: &msg },
        private_base: base.filter(|_| web_base.is_none()),
    };
    let input = BodyInput {
        bytes,
        name: &src.name,
        transport_charset: root.charset.as_deref(),
        declared_mime: Some(&root.media_type),
        base: web_base.as_deref(),
        resolver: Some(&resolver),
        container: "archive",
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome: Chrome::Move,
        extract_assets: opts.extract_assets,
        caps,
    };
    let mut body = rezzer_html::read_body(&input, &mut BodyState::default(), budget);
    // The root part's Content-Language is the last language candidate (spec 6.1): it comes
    // after `lang` and the page's own `meta http-equiv=Content-Language`.
    if body.props.content_language.is_none() {
        body.props.content_language = root
            .content_language
            .as_deref()
            .and_then(|v| v.split(',').next())
            .map(str::trim)
            .filter(|t| !t.is_empty() && t.len() as u64 <= budget.limits().max_text_bytes)
            .map(str::to_string);
    }

    body.page.mhtml = Some(MhtmlFacts {
        parts: u32::try_from(msg.parts.len()).unwrap_or(u32::MAX),
        unused_parts: unused(&msg, root, &body.used_parts),
        root_location: root.content_location.as_deref().and_then(web_address),
    });
    // The archive's record of the address comes before a comment in the page (spec 6.2).
    if let Some(url) = msg
        .header("Snapshot-Content-Location")
        .and_then(web_address)
        .or_else(|| root.content_location.as_deref().and_then(web_address))
    {
        body.page.source_url = Some(SourceUrl {
            url,
            from: "mhtml".into(),
        });
    }
    if let Some(saved) = saved(&msg) {
        body.page.saved = Some(saved);
    }
    body.losses.extend(problems(&msg.problems));
    let subject = subject(msg.header("Subject"), budget, &mut body.losses);
    crate::outcome(src, body, subject)
}

/// The parts of the archive, for a page read without a base when its own address is no web
/// address: a relative reference that names no part as written is looked up once more,
/// resolved against that address. The resolved form is used for the lookup only.
struct Parts<'a> {
    inner: MimeResolver<'a>,
    private_base: Option<&'a str>,
}

impl PartResolver for Parts<'_> {
    fn resolve(&self, written: &str, resolved: &str) -> Result<PartRef<'_>, PartMiss> {
        match (self.inner.resolve(written, resolved), self.private_base) {
            (Err(PartMiss::NotFound), Some(base)) if htmlparts::scheme(written).is_none() => {
                let full = htmlparts::resolve(Some(base), written);
                work::add(1 + full.len() as u64 / 64);
                let full = full.split('#').next().unwrap_or(&full);
                self.inner.resolve(written, full)
            }
            (found, _) => found,
        }
    }
}

/// Whether a root part's type is a page Rezzer reads: HTML or XHTML.
fn is_page(media_type: &str) -> bool {
    matches!(media_type, "text/html" | "application/xhtml+xml")
}

/// Why the root part has no bytes, from the problem that names it.
fn root_unread(msg: &Message, root: &Part) -> String {
    for p in &msg.problems {
        work::add(1);
        match p {
            Problem::PartTooLarge { part, size } if *part == root.id => {
                return format!(
                    "the root page of the archive has {size} bytes, over the part limit of {} \
                     bytes; it was not read",
                    mimeparts::Caps::default().max_part_bytes
                );
            }
            Problem::BadTransferEncoding { part } if *part == root.id => {
                return "the root page of the archive is in a transfer encoding Rezzer does not \
                        know; it cannot be decoded"
                    .into();
            }
            _ => {}
        }
    }
    "the root page of the archive was cut by a limit of the archive reader; it was not read".into()
}

/// The parts no reference of the page used: all parts but the root and the used ones.
fn unused(msg: &Message, root: &Part, used: &[String]) -> u32 {
    let used: BTreeSet<&str> = used.iter().map(String::as_str).collect();
    work::add(used.len() as u64);
    let n = msg
        .parts
        .iter()
        .filter(|p| {
            work::add(1);
            p.id != root.id && !used.contains(p.id.as_str())
        })
        .count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// An `http` or `https` address in its stored form (login details removed); `None` for any
/// other scheme: a `file:` address names a path on the machine that saved the page, and a
/// `cid:`, `data:` or `javascript:` address names no page.
fn web_address(written: &str) -> Option<String> {
    work::add(1 + written.len() as u64 / 64);
    let t = written.trim();
    if t.len() > htmlparts::Caps::default().max_link_bytes {
        return None;
    }
    let stored = htmlparts::stored_href(t);
    matches!(
        htmlparts::scheme(&stored).as_deref(),
        Some("http" | "https")
    )
    .then_some(stored)
}

/// The save record of the archive: the tool from `From`, the date from `Date`.
fn saved(msg: &Message) -> Option<SavedBy> {
    let tool = msg.header("From").and_then(tool);
    let written = msg
        .header("Date")
        .map(str::trim)
        .filter(|d| !d.is_empty() && d.chars().count() <= MAX_DATE_CHARS);
    if tool.is_none() && written.is_none() {
        return None;
    }
    Some(SavedBy {
        tool,
        date: written.and_then(rfc3339),
        date_written: written.map(str::to_string),
    })
}

/// The program a `From: <Saved by NAME>` record names; Blink is Chromium's engine. Any other
/// `From` names a person, never a tool, and is not kept.
fn tool(from: &str) -> Option<String> {
    work::add(1 + from.len() as u64 / 64);
    let t = from.trim();
    let inner = t.strip_prefix('<')?.strip_suffix('>')?.trim();
    let name = inner
        .get(..9)
        .filter(|p| p.eq_ignore_ascii_case("saved by "))
        .and_then(|_| inner.get(9..))?
        .trim();
    if name.is_empty()
        || name.chars().count() > MAX_TOOL_CHARS
        || name.chars().any(|c| c == '@' || c.is_control())
    {
        return None;
    }
    Some(if name.eq_ignore_ascii_case("blink") {
        "Chromium".into()
    } else {
        name.to_string()
    })
}

/// An RFC 5322 date-time (`Tue, 28 Oct 2026 09:12:44 +0100`; the weekday, the seconds and
/// comments optional; obsolete zone names and two-digit years read as RFC 5322 4.3 says) as
/// RFC 3339 (`2026-10-28T09:12:44+01:00`). `-0000` (no known local offset) stays `-00:00`, as
/// RFC 3339 4.3 writes it. `None` for any other form, a day the calendar does not have or a
/// military zone letter (RFC 5322 says their meaning is unknown). The weekday is not checked.
pub(crate) fn rfc3339(s: &str) -> Option<String> {
    work::add(1 + s.len() as u64 / 64);
    if s.chars().count() > MAX_DATE_CHARS {
        return None;
    }
    // Comments (nested ones too) are white space.
    let mut text = String::with_capacity(s.len());
    let mut depth = 0u32;
    for c in s.chars() {
        match c {
            '(' => depth += 1,
            ')' if depth > 0 => {
                depth -= 1;
                text.push(' ');
            }
            _ if depth > 0 => {}
            c => text.push(c),
        }
    }
    if depth > 0 {
        return None;
    }
    let rest = match text.split_once(',') {
        Some((day, rest)) => {
            const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
            let day = day.trim();
            if !DAYS.iter().any(|d| d.eq_ignore_ascii_case(day)) {
                return None;
            }
            rest
        }
        None => text.as_str(),
    };
    let mut w = rest.split_ascii_whitespace();
    let digits = |t: &str, min: usize, max: usize| -> Option<u32> {
        (t.len() >= min && t.len() <= max && t.bytes().all(|c| c.is_ascii_digit()))
            .then(|| t.parse().ok())?
    };
    let day = digits(w.next()?, 1, 2)?;
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let name = w.next()?;
    let month = MONTHS.iter().position(|m| m.eq_ignore_ascii_case(name))? as u32 + 1;
    let year_text = w.next()?;
    let year = digits(year_text, 2, 4)?;
    // RFC 5322 4.3: a two-digit year below 50 is 20xx, else 19xx; a three-digit one adds 1900.
    let year = match year_text.len() {
        2 if year < 50 => 2000 + year,
        2 | 3 => 1900 + year,
        _ => year,
    };
    let mut hms = w.next()?.split(':');
    let hour = digits(hms.next()?, 2, 2)?;
    let minute = digits(hms.next()?, 2, 2)?;
    let second = match hms.next() {
        Some(t) => digits(t, 2, 2)?,
        None => 0,
    };
    // RFC 5322 3.3 allows a leap second (60).
    if hms.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let zone = w.next()?;
    if w.next().is_some() {
        return None;
    }
    let offset = match zone.to_ascii_uppercase().as_str() {
        "UT" | "GMT" | "Z" => "+00:00".to_string(),
        "EDT" => "-04:00".into(),
        "EST" | "CDT" => "-05:00".into(),
        "CST" | "MDT" => "-06:00".into(),
        "MST" | "PDT" => "-07:00".into(),
        "PST" => "-08:00".into(),
        z => {
            let (sign, d) = z.split_at_checked(1)?;
            if !matches!(sign, "+" | "-") || d.len() != 4 {
                return None;
            }
            let (zh, zm) = (digits(&d[..2], 2, 2)?, digits(&d[2..], 2, 2)?);
            if zh > 23 || zm > 59 {
                return None;
            }
            format!("{sign}{zh:02}:{zm:02}")
        }
    };
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if day == 0 || day > days {
        return None;
    }
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{offset}"
    ))
}

/// The `Subject` as a title candidate: white space folded, never empty; over the text limit
/// it is left out with an Info Limit loss.
fn subject(value: Option<&str>, budget: &Budget, losses: &mut Vec<Loss>) -> Option<String> {
    let value = value?;
    work::add(1 + value.len() as u64 / 64);
    let folded = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if folded.is_empty() {
        return None;
    }
    let max = budget.limits().max_text_bytes;
    if folded.len() as u64 > max {
        losses.push(Loss {
            location: LOCATION.into(),
            what: format!(
                "the Subject of the archive has {} bytes, more than the text limit of {max}; it \
                 is not used as a title",
                folded.len()
            ),
            why: LossReason::Limit,
            severity: Severity::Info,
        });
        return None;
    }
    Some(folded)
}

/// The problems `mimeparts` found, one Info loss per kind with a count: a cut by a cap is a
/// Limit, damage in the archive is Damaged. The parts a cut left out are named by their ids,
/// the first few only.
fn problems(found: &[Problem]) -> Vec<Loss> {
    /// The part ids one loss names. Reason: a few ids say where to look; the count says how
    /// many, so a loss stays short for an archive cut at thousands of parts.
    const NAMED: usize = 5;
    #[derive(Default)]
    struct Kind {
        n: u64,
        ids: Vec<String>,
        largest: u64,
    }
    impl Kind {
        fn add(&mut self, id: &str, size: u64) {
            self.n += 1;
            self.largest = self.largest.max(size);
            if self.ids.len() < NAMED {
                self.ids.push(id.to_string());
            }
        }
        fn named(&self) -> String {
            let more = self.n.saturating_sub(self.ids.len() as u64);
            let list = self.ids.join(", ");
            if more > 0 {
                format!("{list} and {more} more")
            } else {
                list
            }
        }
    }
    let caps = mimeparts::Caps::default();
    let (mut depth, mut large, mut bad, mut header, mut search) = (
        Kind::default(),
        Kind::default(),
        Kind::default(),
        Kind::default(),
        Kind::default(),
    );
    let mut malformed: std::collections::BTreeMap<&'static str, Kind> = Default::default();
    let mut out = Vec::new();
    let mut push = |what: String, why: LossReason| {
        out.push(Loss {
            location: LOCATION.into(),
            what,
            why,
            severity: Severity::Info,
        });
    };
    let (mut more_parts, mut unterminated) = (None, false);
    let mut headers_total = None;
    let mut inner_cut = None;
    let (mut charset, mut outside, mut note) = (Kind::default(), Kind::default(), Kind::default());
    // The multipart a text outside the parts is in: its part id, or the archive's own.
    let multipart = |part: &Option<String>| part.clone().unwrap_or_else(|| "0".to_string());
    let mut boundaries_cut = None;
    for p in found {
        work::add(1);
        match p {
            Problem::DepthCut { part } => depth.add(part, 0),
            Problem::PartsCut { more } => more_parts = Some(*more),
            Problem::PartTooLarge { part, size } => large.add(part, *size),
            Problem::BadTransferEncoding { part } => bad.add(part, 0),
            Problem::Unterminated => unterminated = true,
            Problem::HeaderTooLarge { part, size } => header.add(part, *size),
            Problem::SearchCut { part, .. } => search.add(part, 0),
            Problem::HeadersTotalCut { part, parts, .. } => headers_total = Some((part, *parts)),
            Problem::Malformed { part, what } => malformed.entry(what).or_default().add(part, 0),
            Problem::InnerNamesCut { kept, more } => inner_cut = Some((*kept, *more)),
            Problem::UnknownCharset { part, .. } => charset.add(part, 0),
            Problem::TextOutside { part, .. } => outside.add(&multipart(part), 0),
            // A fixed note a saving tool writes before the first part for readers without
            // MIME ("This is a multi-part message in MIME format.", Word's Web Archive note)
            // is no content of the page: it gives no loss line. Any other text there is
            // named.
            Problem::PreambleNote { standard: true, .. } => {}
            Problem::PreambleNote { part, .. } => note.add(&multipart(part), 0),
            // The address and Message-ID lists of the archive's header are not read (the
            // reader takes the raw From, Subject and Date fields), so a cut in them loses
            // nothing the output shows.
            Problem::ListCut { .. } => {}
            Problem::InnerBoundariesCut { kept, more } => boundaries_cut = Some((*kept, *more)),
        }
    }
    if depth.n > 0 {
        push(
            format!(
                "{} nested deeper than {} levels and {} not read: {}",
                parts_are(depth.n),
                caps.max_depth,
                were(depth.n),
                depth.named()
            ),
            LossReason::Limit,
        );
    }
    if let Some(more) = more_parts {
        push(
            format!(
                "the archive has more than {} parts; at least {more} more {} not read",
                caps.max_parts,
                were(more)
            ),
            LossReason::Limit,
        );
    }
    if large.n > 0 {
        push(
            format!(
                "{} over the part limit of {} bytes ({} bytes) and {} not read: {}",
                parts_are(large.n),
                caps.max_part_bytes,
                if large.n == 1 {
                    format!("it has {}", large.largest)
                } else {
                    format!("the largest has {}", large.largest)
                },
                were(large.n),
                large.named()
            ),
            LossReason::Limit,
        );
    }
    if bad.n > 0 {
        push(
            format!(
                "{} a transfer encoding that is unknown or damaged; an unknown one is not read, \
                 a damaged one is read as far as it decodes: {}",
                if bad.n == 1 {
                    "1 part has".to_string()
                } else {
                    format!("{} parts have", bad.n)
                },
                bad.named()
            ),
            LossReason::Damaged,
        );
    }
    if unterminated {
        push(
            "the archive's multipart has no closing delimiter; it was read to the end of the file"
                .into(),
            LossReason::Damaged,
        );
    }
    if header.n > 0 {
        push(
            format!(
                "{} longer than {} bytes ({} bytes); the fields past the limit were not read: \
                 {}",
                if header.n == 1 {
                    "1 header block is".to_string()
                } else {
                    format!("{} header blocks are", header.n)
                },
                caps.max_header_bytes,
                if header.n == 1 {
                    format!("it has {}", header.largest)
                } else {
                    format!("the longest has {}", header.largest)
                },
                header.named()
            ),
            LossReason::Limit,
        );
    }
    if search.n > 0 {
        push(
            format!(
                "{} not opened: the search for {} boundaries reached its budget: {}",
                if search.n == 1 {
                    "1 multipart was".to_string()
                } else {
                    format!("{} multiparts were", search.n)
                },
                if search.n == 1 { "its" } else { "their" },
                search.named()
            ),
            LossReason::Limit,
        );
    }
    if let Some((part, parts)) = headers_total {
        push(
            format!(
                "the header fields of the archive passed the limit of {} bytes in all; from part \
                 {part} on, {} not read",
                caps.max_total_header_bytes,
                if parts == 1 {
                    "1 part was".to_string()
                } else {
                    format!("{parts} parts were")
                }
            ),
            LossReason::Limit,
        );
    }
    if let Some((kept, more)) = inner_cut {
        push(
            format!(
                "the multiparts that were not opened hold more than {kept} part names \
                 (Content-ID and Content-Location); {} not kept, so a cid: reference to one of \
                 them reads as a missing part and an address reference as a remote address",
                if more == 1 {
                    "1 more was".to_string()
                } else {
                    format!("{more} more were")
                }
            ),
            LossReason::Limit,
        );
    }
    if let Some((kept, more)) = boundaries_cut {
        push(
            format!(
                "the multiparts that were not opened declare more than {kept} boundaries; {}, \
                 so a cid: reference to a part under them reads as a missing part and an \
                 address reference as a remote address",
                if more == 1 {
                    "1 more was not learned and the part names under it were not looked for"
                        .to_string()
                } else {
                    format!(
                        "{more} more were not learned and the part names under them were not \
                         looked for"
                    )
                }
            ),
            LossReason::Limit,
        );
    }
    if charset.n > 0 {
        push(
            format!(
                "{} a field that names a charset which cannot be decoded; its text is read \
                 with replacement characters or kept as written: {}",
                plural::count(charset.n, "header block has", "header blocks have"),
                charset.named()
            ),
            LossReason::Damaged,
        );
    }
    if outside.n > 0 {
        push(
            format!(
                "{} text outside {} parts that may be damaged structure; {} in no part and \
                 {} not read: {}",
                plural::count(outside.n, "multipart holds", "multiparts hold"),
                plural::its(outside.n),
                plural::pick(outside.n, "it is", "they are"),
                plural::was(outside.n),
                outside.named()
            ),
            LossReason::Damaged,
        );
    }
    if note.n > 0 {
        push(
            format!(
                "{} a note before {} first part (for mail programs without MIME); {} not \
                 read: {}",
                plural::count(note.n, "multipart has", "multiparts have"),
                plural::its(note.n),
                plural::pick(note.n, "it was", "they were"),
                note.named()
            ),
            LossReason::Unsupported,
        );
    }
    for (what, k) in &malformed {
        let (them, their) = if k.n == 1 {
            ("it", "its")
        } else {
            ("them", "their")
        };
        let how = match *what {
            "missing_delimiter" => format!("no delimiter ended {them}"),
            "fallback_delimiter" => format!("a delimiter in the middle of a line ended {them}"),
            "no_blank_line" => format!("{their} header block did not end with a blank line"),
            _ => format!("{their} structure is damaged"),
        };
        push(
            format!(
                "{} damaged ({how}); {} read leniently: {}",
                parts_are(k.n),
                if k.n == 1 { "it was" } else { "they were" },
                k.named()
            ),
            LossReason::Damaged,
        );
    }
    out
}

/// `1 part is` or `n parts are`.
fn parts_are(n: u64) -> String {
    rezzer_html::plural::count(n, "part is", "parts are")
}

/// `was` for one, `were` for more.
fn were(n: u64) -> &'static str {
    rezzer_html::plural::was(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_is_read_up_to_its_length_limit() {
        let date = "Tue, 28 Oct 2026 09:12:44 +0100";
        let pad = |n: usize| format!("{date} ({})", "x".repeat(n - date.len() - 3));
        let at = pad(MAX_DATE_CHARS);
        assert_eq!(at.chars().count(), MAX_DATE_CHARS);
        assert_eq!(rfc3339(&at).as_deref(), Some("2026-10-28T09:12:44+01:00"));
        let over = pad(MAX_DATE_CHARS + 1);
        assert_eq!(rfc3339(&over), None);
    }

    #[test]
    fn a_tool_name_is_kept_up_to_its_length_limit() {
        let at = "b".repeat(MAX_TOOL_CHARS);
        assert_eq!(tool(&format!("<Saved by {at}>")), Some(at));
        let over = "b".repeat(MAX_TOOL_CHARS + 1);
        assert_eq!(tool(&format!("<Saved by {over}>")), None);
    }

    #[test]
    fn one_part_is_said_in_the_singular() {
        let one = problems(&[
            Problem::DepthCut { part: "1.1".into() },
            Problem::PartTooLarge {
                part: "2".into(),
                size: 99,
            },
            Problem::Malformed {
                part: "3".into(),
                what: "missing_delimiter",
            },
            Problem::HeadersTotalCut {
                part: "4".into(),
                offset: 0,
                parts: 1,
                ids: vec!["4".into()],
            },
        ]);
        let said: Vec<&str> = one.iter().map(|l| l.what.as_str()).collect();
        assert_eq!(
            said,
            [
                "1 part is nested deeper than 4 levels and was not read: 1.1",
                "1 part is over the part limit of 67108864 bytes (it has 99 bytes) and was not \
                 read: 2",
                "the header fields of the archive passed the limit of 4194304 bytes in all; from \
                 part 4 on, 1 part was not read",
                "1 part is damaged (no delimiter ended it); it was read leniently: 3",
            ]
        );
        let two = problems(&[
            Problem::DepthCut { part: "1.1".into() },
            Problem::DepthCut { part: "1.2".into() },
        ]);
        assert_eq!(
            two[0].what,
            "2 parts are nested deeper than 4 levels and were not read: 1.1, 1.2"
        );
    }

    #[test]
    fn a_loss_names_a_few_parts_and_counts_the_rest() {
        let cut: Vec<Problem> = (1..=7)
            .map(|i| Problem::DepthCut {
                part: format!("1.{i}"),
            })
            .collect();
        let losses = problems(&cut);
        assert_eq!(losses.len(), 1);
        assert!(
            losses[0]
                .what
                .ends_with("1.1, 1.2, 1.3, 1.4, 1.5 and 2 more"),
            "{}",
            losses[0].what
        );
        let five = problems(&cut[..5]);
        assert!(
            five[0].what.ends_with("1.1, 1.2, 1.3, 1.4, 1.5"),
            "{}",
            five[0].what
        );
    }
}
