// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The pages Rezzer writes itself in a converted collection: the overview of each level
//! (`_overview.md`), the not-read pages at the run root (`_not-read.md`, then
//! `_not-read-<n>.md`) and the thread overviews of a run (`_threads/<key>.md`). They hold
//! counted facts only, never prose (spec sections 6 and 7): every body line is a heading, a
//! table row, a link line or one of the fixed labels below; a thread overview adds its Mermaid
//! reply graph.
//!
//! Every value that comes from a file (a title, an address, a name, a reason) is quoted in the
//! frontmatter and escaped in the body (link text and table cells through `label`, link
//! destinations through `destination`). Links are relative paths.
//!
//! The frontmatter's `generated:` line is the only line that changes from run to run, so a
//! page written again with nothing changed compares equal (`Folder::write_atomic` with
//! `ReplaceIfChanged` leaves the old file as it is).

use crate::blocks::heading_line;
use crate::frontmatter::{quote, quoted_list, token};
use crate::parts::{destination, label};
use crate::split::{TITLE_CAP, capped};

/// The first body line of an overview written by a run that did not finish (stopped, or its
/// walk was cut by the entry limit): its counts are what the journal held then.
pub const LABEL_NOT_FINISHED: &str = "Run not finished: counts so far.";
/// The line after a capped list: `{n}` entries are left out.
pub const LABEL_AND_MORE: &str = "and {n} more";
/// A section with nothing to list.
pub const LABEL_NONE: &str = "None.";
/// The line after the children an overview shows, when the level has more: `rezzer list`
/// pages through all of them.
pub const LABEL_CONTENTS_MORE: &str = "and {n} more; {command}";
/// The first body line (after [`LABEL_NOT_FINISHED`], when that stands) of an overview at or
/// under a folder this run could not read: the counts there come from the journal of an
/// earlier run.
pub const LABEL_NOT_READ_THIS_RUN: &str =
    "Folder not read in this run: counts are from an earlier run.";
/// The line that says which not-read page this is.
pub const LABEL_PAGE: &str = "Page {n} of {m}";
/// The line after the heading of an overview whose level holds mail: the mail facts are those
/// of the run `{address}` only, never of mails other runs saw (spec section 7).
pub const LABEL_COUNTED_IN_RUN: &str = "Counted in run {address}.";
/// The line of a thread overview that says where the whole thread is: its mails of every run
/// carry the thread key in their frontmatter. `{command}` is the frontmatter line in a code span.
pub const LABEL_ALL_MAILS_OF_THREAD: &str = "All mails of this thread: frontmatter {command}";
/// The link text to the next not-read page.
pub const LABEL_NEXT_PAGE: &str = "Next page";
/// The link text to the previous not-read page.
pub const LABEL_PREVIOUS_PAGE: &str = "Previous page";

/// Every line label above that stands on a line of its own, with its holes: `{n}` and `{m}`
/// are numbers, `{address}` an address, `{command}` a command in a code span.
pub const LABELS: &[&str] = &[
    LABEL_NOT_FINISHED,
    LABEL_AND_MORE,
    LABEL_NONE,
    LABEL_CONTENTS_MORE,
    LABEL_PAGE,
    LABEL_NOT_READ_THIS_RUN,
    LABEL_COUNTED_IN_RUN,
    LABEL_ALL_MAILS_OF_THREAD,
];

/// The heading of an overview, before the level's title.
pub const HEADING_OVERVIEW: &str = "Overview of ";
/// The heading of a thread overview, before the subject of its first mail (or the thread key).
pub const HEADING_THREAD: &str = "Thread ";
/// The heading of a not-read page, before the run's title.
pub const HEADING_NOT_READ_IN: &str = "Not read in ";
/// The section headings of an overview, in order.
pub const SECTION_COUNTS: &str = "Counts";
/// The mail sections, after [`SECTION_COUNTS`], only in an overview whose level holds mail.
pub const SECTION_MAIL: &str = "Mail";
pub const SECTION_MAIL_TIME_RANGE: &str = "Mail time range";
pub const SECTION_TOP_SENDERS: &str = "Top senders";
pub const SECTION_TOP_RECIPIENTS: &str = "Top recipients";
pub const SECTION_ATTACHMENT_TYPES: &str = "Attachment types";
pub const SECTION_FORMATS: &str = "Formats";
pub const SECTION_TIME_RANGE: &str = "Time range";
pub const SECTION_LARGEST: &str = "Largest";
pub const SECTION_NEWEST_OLDEST: &str = "Newest and oldest";
pub const SECTION_CONTENTS: &str = "Contents";
pub const SECTION_NOT_READ: &str = "Not read";
/// The sections of a thread overview, in order.
pub const SECTION_MAILS: &str = "Mails";
pub const SECTION_PARTICIPANTS: &str = "Participants";
pub const SECTION_REPLY_GRAPH: &str = "Reply graph";

/// Table labels: column heads and row names.
pub const COL_FACT: &str = "Fact";
pub const COL_COUNT: &str = "Count";
pub const COL_FORMAT: &str = "Format";
pub const COL_UNITS: &str = "Units";
pub const COL_FIRST_DATE: &str = "First date";
pub const COL_LAST_DATE: &str = "Last date";
pub const COL_UNIT: &str = "Unit";
pub const COL_SIZE: &str = "Size (bytes)";
pub const COL_DATE: &str = "Date";
pub const COL_WHICH: &str = "Which";
pub const COL_NAME: &str = "Name";
pub const COL_KIND: &str = "Kind";
pub const COL_LOSSES: &str = "Losses";
pub const COL_LIST: &str = "List";
pub const COL_ADDRESS: &str = "Address";
pub const COL_SOURCE: &str = "Source";
pub const COL_WHAT: &str = "What";
pub const COL_WHY: &str = "Why";
pub const COL_MAILS: &str = "Mails";
pub const COL_TYPE: &str = "Type";
pub const COL_ATTACHMENTS: &str = "Attachments";
pub const COL_MAIL: &str = "Mail";
pub const COL_FROM: &str = "From";
pub const COL_REPLIES_TO: &str = "Replies to";
pub const ROW_UNITS: &str = "Units";
pub const ROW_LEVELS: &str = "Levels";
pub const ROW_TOTAL_SIZE: &str = "Total size (bytes)";
pub const ROW_LOSSES: &str = "Losses";
pub const ROW_NOT_READ: &str = "Not read";
/// Units and levels whose source is gone but whose outputs could not be moved to
/// `.rezzer/removed/` yet: their files are still in the folder. Listed on the not-read pages.
pub const ROW_REMOVED_NOT_MOVED: &str = "Removed, not moved yet";
pub const ROW_NEWEST: &str = "Newest";
pub const ROW_OLDEST: &str = "Oldest";
pub const ROW_MAILS: &str = "Mails";
pub const ROW_THREADS: &str = "Threads";
pub const ROW_COPIES: &str = "Copies";
pub const ROW_ATTACHMENTS: &str = "Attachments";
pub const ROW_SENDERS: &str = "Senders";
pub const ROW_RECIPIENTS: &str = "Recipients";

/// How many entries a list in an overview shows before [`LABEL_AND_MORE`] (spec section 6).
pub const LIST_CAP: usize = 20;

/// How many children an overview shows (Q15). Spec section 6 asks for the first page of the
/// children listing (100), but with long names that page and the capped lists pass the part
/// size of 10,000 tokens, Crystalline's budget for a source engram: the worst-case test (100
/// children with 120-byte names, every list full) measured 14,885. With 50 it stays under the
/// budget; the rest is one `rezzer list` away.
pub const OVERVIEW_ITEMS: usize = 50;

/// The file name of not-read page `page` (1-based): `_not-read.md`, then `_not-read-<n>.md`.
pub fn not_read_file(page: usize) -> String {
    if page <= 1 {
        "_not-read.md".to_string()
    } else {
        format!("_not-read-{page}.md")
    }
}

/// A child of a level, or a unit below it, as an overview lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildRef {
    /// The name shown: the leaf (a unit deeper down is told apart by its link).
    pub name: String,
    /// The relative path from the level's folder to the child's file or overview.
    pub href: String,
    /// `"unit"` or `"level"`.
    pub kind: &'static str,
    /// Bytes: the unit's size, or a level's total.
    pub size: u64,
    /// The unit's date, or a level's last date.
    pub date: Option<String>,
    /// The unit's losses, or a level's total.
    pub losses: u64,
    /// The mail a mail unit stands for, when its document is in place: the contents link it
    /// by wikilink, so the link resolves on import whatever folder the run is in.
    pub mail: Option<MailChild>,
}

/// The mail of a child (see [`ChildRef::mail`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailChild {
    /// The mail's key: its document is `mail/<key>.md`.
    pub key: String,
    /// The mail's subject, the link's text.
    pub subject: Option<String>,
}

/// What Rezzer counted of the mail at and below a level, from the run's journal (spec
/// section 7). Counted as the run's summary counts them, so the run root's overview and the
/// summary agree.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MailLevelFacts {
    /// The run whose journal this counts ([`LABEL_COUNTED_IN_RUN`]).
    pub run: String,
    /// The distinct mails held at and below the level, by a read copy or a copy line. A mail
    /// held in two mailboxes counts in each and once in their store, so the counts of the
    /// mailboxes may sum above the store's; at the run root this is the summary's count.
    pub mails: u64,
    /// Distinct thread keys of those mails (from the copy each was read from).
    pub threads: u64,
    /// The copies met beside the one read: the copy lines at and below the level and the
    /// copies folded into its lines.
    pub copies: u64,
    /// The earliest and the latest `Date` by instant, each as the mail writes it.
    pub first_date: Option<String>,
    pub last_date: Option<String>,
    /// The `From` addresses with the number of mails each sent, count descending, then
    /// address bytes; at most [`LIST_CAP`].
    pub top_senders: Vec<(String, u64)>,
    /// How many distinct `From` addresses there are, so the list says how many it leaves out.
    pub senders: u64,
    /// The `To` and `Cc` addresses as `top_senders`.
    pub top_recipients: Vec<(String, u64)>,
    /// How many distinct `To` and `Cc` addresses there are.
    pub recipients: u64,
    /// Attachments per media type, count descending, then type bytes (all types; the
    /// overview shows [`LIST_CAP`]).
    pub attachments_by_type: Vec<(String, u64)>,
    /// Distinct attachment documents those mails name, at any depth.
    pub attachments: u64,
}

/// What Rezzer counted for one level: the whole subtree, except `children`, which is the first
/// page of the level's direct children.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelFacts {
    pub address: String,
    pub title: String,
    pub resource: String,
    pub units: u64,
    pub levels: u64,
    pub total_size: u64,
    pub losses: u64,
    pub not_read: u64,
    /// The relative path to the first not-read page, when `not_read` is not 0.
    pub not_read_href: Option<String>,
    /// Units per format name, counts descending, then name bytes.
    pub by_format: Vec<(String, u64)>,
    pub first_date: Option<String>,
    pub last_date: Option<String>,
    /// The largest units, size descending, then name bytes; at most [`LIST_CAP`]. A mail is
    /// listed once, by its largest unit.
    pub largest: Vec<ChildRef>,
    /// How many units `largest` picks from: each mail once (its copies are one mail).
    pub largest_total: u64,
    pub newest: Option<ChildRef>,
    pub oldest: Option<ChildRef>,
    /// The first page of the direct children, in the order of `rezzer list`: levels and other
    /// files in address order, then the mails by date.
    pub children: Vec<ChildRef>,
    /// How many direct children the level has.
    pub children_total: u64,
    /// How many pages the children listing has.
    pub pages: u64,
    /// Units and levels below whose source is gone but whose outputs are still in place
    /// ([`ROW_REMOVED_NOT_MOVED`]); they are on the not-read pages, not in `units`.
    pub removed: u64,
    /// The level is at or under a folder this run could not read
    /// ([`LABEL_NOT_READ_THIS_RUN`]).
    pub contents_unknown: bool,
    /// The mail at and below the level, when it holds any mail unit.
    pub mail: Option<MailLevelFacts>,
}

/// One mail of a thread overview (see [`ThreadFacts`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadMail {
    /// The mail's key: its document is `mail/<key>.md`.
    pub key: String,
    /// The `Date` as the mail writes it.
    pub date: Option<String>,
    /// The first `From` address.
    pub from: Option<String>,
    pub subject: Option<String>,
    /// The key of the mail its `In-Reply-To` names.
    pub replies_to: Option<String>,
}

/// What Rezzer counted of one thread in one run (spec section 7): the mails of this run that
/// carry the thread key, never those of other runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadFacts {
    /// The thread key (`mail_thread` in the mail documents).
    pub key: String,
    /// The run whose journal this counts.
    pub run: String,
    /// The mails in date order, at most [`LIST_CAP`].
    pub mails: Vec<ThreadMail>,
    /// How many mails of the thread are left out of `mails`.
    pub more: u64,
    /// The `From`, `To` and `Cc` addresses, by the number of mails that name them, then
    /// address bytes; at most [`LIST_CAP`].
    pub participants: Vec<String>,
    /// How many addresses are left out of `participants`.
    pub more_participants: u64,
    /// The earliest and the latest `Date` by instant, each as the mail writes it.
    pub first_date: Option<String>,
    pub last_date: Option<String>,
}

/// A line of the not-read pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotReadLine {
    /// The address of the unit, or of the level that holds the entry.
    pub address: String,
    /// The path in the source.
    pub source: String,
    /// What was not read (`file`, `folder`, `symbolic link` and so on).
    pub what: String,
    /// Why.
    pub why: String,
}

fn label_with(template: &str, holes: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (hole, value) in holes {
        out = out.replace(hole, value);
    }
    out
}

/// The `generated:` line, as the document renderer writes it.
fn generated(generated_at: &str, rezzer_version: &str) -> String {
    format!(
        "generated: {{ by: {}, at: {} }}\n",
        token(&format!("rezzer/{rezzer_version}")),
        token(generated_at)
    )
}

/// A table cell from a file's text: escaped, on one line.
fn cell(text: &str) -> String {
    label(text, false)
}

/// A subject, an address or a name from a mail in an overview: at most [`TITLE_CAP`]
/// characters, cut with `...` ([`capped`]). A Subject or a display name has no length limit of
/// its own, and an overview is the agent's map of counted facts and capped lists, so one long
/// subject must not make it megabytes long (whole-branch review I-2). The mail's own document
/// keeps the whole subject. Cut before escaping, so an escape is never split.
fn short(text: &str) -> String {
    capped(text, TITLE_CAP)
}

/// A link with escaped text and an encoded relative destination.
fn link(text: &str, href: &str) -> String {
    format!("[{}]({})", label(text, false), destination(href))
}

fn table(out: &mut String, head: &[&str], rows: &[Vec<String>]) {
    out.push_str(&format!("| {} |\n", head.join(" | ")));
    out.push_str(&format!(
        "| {} |\n",
        head.iter().map(|_| "---").collect::<Vec<_>>().join(" | ")
    ));
    for row in rows {
        out.push_str(&format!("| {} |\n", row.join(" | ")));
    }
}

/// `text` as an inline code span that reads back exactly: the fence is one backtick longer
/// than the longest backtick run in it, and a space pads both ends when the text starts or
/// ends with a backtick (CommonMark takes one such space off each end). A control character
/// becomes a space, as a code span cannot hold a line break.
fn code_span(text: &str) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest + 1);
    let pad = if text.starts_with('`') || text.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{text}{pad}{fence}")
}

fn section(out: &mut String, title: &str) {
    out.push('\n');
    out.push_str(&heading_line(2, title));
    out.push_str("\n\n");
}

fn more(out: &mut String, left_out: u64) {
    if left_out > 0 {
        out.push('\n');
        out.push_str(&label_with(
            LABEL_AND_MORE,
            &[("{n}", &left_out.to_string())],
        ));
        out.push('\n');
    }
}

fn none(out: &mut String) {
    out.push_str(LABEL_NONE);
    out.push('\n');
}

fn child_link(c: &ChildRef) -> String {
    link(&c.name, &c.href)
}

/// The link to a child in the contents: for a mail `[[mail/<key>]]`, so it resolves on import,
/// then its subject escaped as any text from a file. The wikilink has no `|` text part: in a
/// table cell a bar splits the row. Any other child gets a relative link.
fn contents_link(c: &ChildRef) -> String {
    let Some(mail) = &c.mail else {
        return child_link(c);
    };
    let link = format!("[[mail/{}]]", mail.key);
    let subject = cell(&short(mail.subject.as_deref().unwrap_or_default()));
    let subject = subject.trim();
    if subject.is_empty() {
        link
    } else {
        format!("{link} {subject}")
    }
}

/// A table of names with counts, at most [`LIST_CAP`] rows, then how many of `total` are left
/// out; [`LABEL_NONE`] when empty.
fn counted_list(out: &mut String, head: &[&str], list: &[(String, u64)], total: u64) {
    if list.is_empty() {
        none(out);
        return;
    }
    let rows: Vec<Vec<String>> = list
        .iter()
        .take(LIST_CAP)
        .map(|(name, n)| vec![cell(&short(name)), n.to_string()])
        .collect();
    table(out, head, &rows);
    more(out, total.max(list.len() as u64) - rows.len() as u64);
}

/// The mail sections of an overview.
fn mail_sections(out: &mut String, m: &MailLevelFacts) {
    section(out, SECTION_MAIL);
    table(
        out,
        &[COL_FACT, COL_COUNT],
        &[
            vec![ROW_MAILS.into(), m.mails.to_string()],
            vec![ROW_THREADS.into(), m.threads.to_string()],
            vec![ROW_COPIES.into(), m.copies.to_string()],
            vec![ROW_ATTACHMENTS.into(), m.attachments.to_string()],
            vec![ROW_SENDERS.into(), m.senders.to_string()],
            vec![ROW_RECIPIENTS.into(), m.recipients.to_string()],
        ],
    );
    section(out, SECTION_MAIL_TIME_RANGE);
    match (&m.first_date, &m.last_date) {
        (None, None) => none(out),
        (first, last) => table(
            out,
            &[COL_FIRST_DATE, COL_LAST_DATE],
            &[vec![
                cell(first.as_deref().unwrap_or_default()),
                cell(last.as_deref().unwrap_or_default()),
            ]],
        ),
    }
    section(out, SECTION_TOP_SENDERS);
    counted_list(out, &[COL_ADDRESS, COL_MAILS], &m.top_senders, m.senders);
    section(out, SECTION_TOP_RECIPIENTS);
    counted_list(
        out,
        &[COL_ADDRESS, COL_MAILS],
        &m.top_recipients,
        m.recipients,
    );
    section(out, SECTION_ATTACHMENT_TYPES);
    let types = m.attachments_by_type.len() as u64;
    counted_list(
        out,
        &[COL_TYPE, COL_ATTACHMENTS],
        &m.attachments_by_type,
        types,
    );
}

/// The overview of one level: frontmatter, then the fixed sections of counted facts. With
/// `finished == false`, [`LABEL_NOT_FINISHED`] is the first body line.
pub fn render_level_overview(
    facts: &LevelFacts,
    finished: bool,
    generated_at: &str,
    rezzer_version: &str,
) -> String {
    let f = facts;
    let title = format!("{HEADING_OVERVIEW}{}", f.title);
    let mut out = String::from("---\ntype: source\n");
    out.push_str(&format!("title: {}\n", quote(&title)));
    let description = format!(
        "Counted facts of {}: {} units, {} levels, {} not read",
        f.address, f.units, f.levels, f.not_read
    );
    out.push_str(&format!("description: {}\n", quote(&description)));
    out.push_str(&format!("resource: {}\n", quote(&f.resource)));
    out.push_str(&format!(
        "tags: {}\n",
        quoted_list(&["overview".to_string()])
    ));
    out.push_str(&generated(generated_at, rezzer_version));
    out.push_str("status: stable\n");
    out.push_str(&format!("address: {}\n", quote(&f.address)));
    out.push_str(&format!("units: {}\n", f.units));
    out.push_str(&format!("levels: {}\n", f.levels));
    out.push_str(&format!("losses: {}\n", f.losses));
    out.push_str(&format!("not_read: {}\n", f.not_read));
    out.push_str(&format!("removed_not_moved: {}\n", f.removed));
    out.push_str(&format!("total_size: {}\n", f.total_size));
    out.push_str(&format!("children: {}\n", f.children_total));
    out.push_str(&format!("pages: {}\n", f.pages));
    out.push_str(&format!("run_finished: {finished}\n"));
    out.push_str(&format!("contents_read: {}\n", !f.contents_unknown));
    if let Some(m) = &f.mail {
        out.push_str(&format!("run: {}\n", quote(&m.run)));
        out.push_str(&format!("mails: {}\n", m.mails));
        out.push_str(&format!("threads: {}\n", m.threads));
        out.push_str(&format!("copies: {}\n", m.copies));
        out.push_str(&format!("attachments: {}\n", m.attachments));
    }
    out.push_str("---\n\n");
    if !finished {
        out.push_str(LABEL_NOT_FINISHED);
        out.push_str("\n\n");
    }
    if f.contents_unknown {
        out.push_str(LABEL_NOT_READ_THIS_RUN);
        out.push_str("\n\n");
    }
    out.push_str(&heading_line(1, &label(&title, false)));
    out.push('\n');
    if let Some(m) = &f.mail {
        out.push('\n');
        out.push_str(&label_with(
            LABEL_COUNTED_IN_RUN,
            &[("{address}", &label(&m.run, false))],
        ));
        out.push('\n');
    }

    section(&mut out, SECTION_COUNTS);
    // The counts checked on the not-read pages link there. The subtree totals stay plain,
    // because the child overviews they sum are linked in the contents; so do the losses,
    // which are inside units that were read and are named in each unit's own file.
    let checked = |n: u64| match &f.not_read_href {
        Some(href) if n > 0 => link(&n.to_string(), href),
        _ => n.to_string(),
    };
    table(
        &mut out,
        &[COL_FACT, COL_COUNT],
        &[
            vec![ROW_UNITS.into(), f.units.to_string()],
            vec![ROW_LEVELS.into(), f.levels.to_string()],
            vec![ROW_TOTAL_SIZE.into(), f.total_size.to_string()],
            vec![ROW_LOSSES.into(), f.losses.to_string()],
            vec![ROW_NOT_READ.into(), checked(f.not_read)],
            vec![ROW_REMOVED_NOT_MOVED.into(), checked(f.removed)],
        ],
    );
    if let Some(m) = &f.mail {
        mail_sections(&mut out, m);
    }

    section(&mut out, SECTION_FORMATS);
    if f.by_format.is_empty() {
        none(&mut out);
    } else {
        let rows: Vec<Vec<String>> = f
            .by_format
            .iter()
            .take(LIST_CAP)
            .map(|(name, n)| vec![cell(name), n.to_string()])
            .collect();
        table(&mut out, &[COL_FORMAT, COL_UNITS], &rows);
        more(&mut out, (f.by_format.len() - rows.len()) as u64);
    }

    // A mail unit has no date of its own: on a level with mail, an empty time range is left
    // out, since the mail time range above holds the dates of its mails.
    match (&f.first_date, &f.last_date) {
        (None, None) if f.mail.is_some() => {}
        (None, None) => {
            section(&mut out, SECTION_TIME_RANGE);
            none(&mut out);
        }
        (first, last) => {
            section(&mut out, SECTION_TIME_RANGE);
            table(
                &mut out,
                &[COL_FIRST_DATE, COL_LAST_DATE],
                &[vec![
                    cell(first.as_deref().unwrap_or_default()),
                    cell(last.as_deref().unwrap_or_default()),
                ]],
            );
        }
    }

    section(&mut out, SECTION_LARGEST);
    if f.largest.is_empty() {
        none(&mut out);
    } else {
        let rows: Vec<Vec<String>> = f
            .largest
            .iter()
            .take(LIST_CAP)
            .map(|c| vec![contents_link(c), c.size.to_string()])
            .collect();
        table(&mut out, &[COL_UNIT, COL_SIZE], &rows);
        let all = f.largest_total.max(f.largest.len() as u64);
        more(&mut out, all - rows.len() as u64);
    }

    let dated: Vec<Vec<String>> = [(ROW_NEWEST, &f.newest), (ROW_OLDEST, &f.oldest)]
        .into_iter()
        .filter_map(|(which, c)| {
            c.as_ref().map(|c| {
                vec![
                    which.to_string(),
                    contents_link(c),
                    cell(c.date.as_deref().unwrap_or_default()),
                ]
            })
        })
        .collect();
    // Left out on a level with mail when empty, as the time range is.
    if !dated.is_empty() {
        section(&mut out, SECTION_NEWEST_OLDEST);
        table(&mut out, &[COL_WHICH, COL_UNIT, COL_DATE], &dated);
    } else if f.mail.is_none() {
        section(&mut out, SECTION_NEWEST_OLDEST);
        none(&mut out);
    }

    section(&mut out, SECTION_CONTENTS);
    if f.children.is_empty() {
        none(&mut out);
    } else {
        let rows: Vec<Vec<String>> = f
            .children
            .iter()
            .take(OVERVIEW_ITEMS)
            .map(|c| {
                vec![
                    contents_link(c),
                    c.kind.to_string(),
                    c.size.to_string(),
                    cell(c.date.as_deref().unwrap_or_default()),
                    c.losses.to_string(),
                ]
            })
            .collect();
        table(
            &mut out,
            &[COL_NAME, COL_KIND, COL_SIZE, COL_DATE, COL_LOSSES],
            &rows,
        );
        let total = f.children_total.max(f.children.len() as u64);
        let left_out = total - rows.len() as u64;
        if left_out > 0 {
            out.push('\n');
            out.push_str(&label_with(
                LABEL_CONTENTS_MORE,
                &[
                    ("{n}", &left_out.to_string()),
                    (
                        "{command}",
                        &code_span(&format!("rezzer list <DIR> {}", f.address)),
                    ),
                ],
            ));
            out.push('\n');
        }
    }

    section(&mut out, SECTION_NOT_READ);
    match &f.not_read_href {
        Some(href) if f.not_read + f.removed > 0 => {
            // The link names the page it goes to: the first that holds a line of this level.
            let page = href.rsplit('/').next().unwrap_or(href);
            table(
                &mut out,
                &[ROW_NOT_READ, ROW_REMOVED_NOT_MOVED, COL_LIST],
                &[vec![
                    f.not_read.to_string(),
                    f.removed.to_string(),
                    link(page, href),
                ]],
            );
        }
        _ => none(&mut out),
    }
    out
}

/// The Mermaid `flowchart BT` of the shown mails of a thread: a node `m<i>` per mail, labelled
/// `<subject> | <from>` (the key when there is no subject), each cut by [`short`], and an `in-reply-to` edge from a
/// reply to the mail it answers when both are shown.
fn reply_graph(out: &mut String, mails: &[ThreadMail]) {
    out.push_str("```mermaid\nflowchart BT\n");
    for (i, m) in mails.iter().enumerate() {
        let subject = m.subject.as_deref().unwrap_or(&m.key);
        let from = m.from.as_deref().unwrap_or_default();
        out.push_str(&format!(
            "  m{i}[\"{} | {}\"]\n",
            crate::mermaid::label(&short(subject)),
            crate::mermaid::label(&short(from))
        ));
        let target = m
            .replies_to
            .as_deref()
            .filter(|r| *r != m.key)
            .and_then(|r| mails.iter().position(|x| x.key == r));
        if let Some(j) = target {
            out.push_str(&format!("  m{i} -->|in-reply-to| m{j}\n"));
        }
    }
    out.push_str("```\n");
}

/// The overview of one thread in one run, `<run>/_threads/<key>.md`: frontmatter, then the
/// mails of the run in date order, the participants, the time range and a Mermaid reply graph.
/// With `finished == false`, [`LABEL_NOT_FINISHED`] is the first body line.
pub fn render_thread_overview(
    facts: &ThreadFacts,
    finished: bool,
    generated_at: &str,
    rezzer_version: &str,
) -> String {
    let f = facts;
    let mails = f.mails.len() as u64 + f.more;
    let participants = f.participants.len() as u64 + f.more_participants;
    let first_subject = f
        .mails
        .first()
        .and_then(|m| m.subject.as_deref())
        .filter(|s| !s.trim().is_empty());
    let title = format!(
        "{HEADING_THREAD}{}",
        first_subject.map_or_else(|| f.key.clone(), short)
    );
    let mut out = String::from("---\ntype: source\n");
    out.push_str(&format!("title: {}\n", quote(&title)));
    let description = format!(
        "Counted facts of thread {} in run {}: {mails} mails, {participants} participants",
        f.key, f.run
    );
    out.push_str(&format!("description: {}\n", quote(&description)));
    out.push_str(&format!("resource: {}\n", quote(&f.run)));
    out.push_str(&format!(
        "tags: {}\n",
        quoted_list(&["overview".to_string(), "mail".to_string()])
    ));
    out.push_str(&generated(generated_at, rezzer_version));
    out.push_str("status: stable\n");
    out.push_str(&format!("run: {}\n", quote(&f.run)));
    out.push_str(&format!("thread: {}\n", quote(&f.key)));
    out.push_str(&format!("mails: {mails}\n"));
    out.push_str(&format!("participants: {participants}\n"));
    out.push_str(&format!("run_finished: {finished}\n"));
    out.push_str("---\n\n");
    if !finished {
        out.push_str(LABEL_NOT_FINISHED);
        out.push_str("\n\n");
    }
    out.push_str(&heading_line(1, &label(&title, false)));
    out.push_str("\n\n");
    out.push_str(&label_with(
        LABEL_COUNTED_IN_RUN,
        &[("{address}", &label(&f.run, false))],
    ));
    out.push_str("\n\n");
    out.push_str(&label_with(
        LABEL_ALL_MAILS_OF_THREAD,
        &[("{command}", &code_span(&format!("mail_thread: {}", f.key)))],
    ));
    out.push('\n');

    section(&mut out, SECTION_MAILS);
    if f.mails.is_empty() {
        none(&mut out);
    } else {
        let rows: Vec<Vec<String>> = f
            .mails
            .iter()
            .take(LIST_CAP)
            .map(|m| {
                // No `|` text part in a wikilink: in a table cell a bar splits the row.
                let link = format!("[[mail/{}]]", m.key);
                let subject = cell(&short(m.subject.as_deref().unwrap_or_default()));
                let subject = subject.trim();
                vec![
                    cell(m.date.as_deref().unwrap_or_default()),
                    if subject.is_empty() {
                        link
                    } else {
                        format!("{link} {subject}")
                    },
                    cell(&short(m.from.as_deref().unwrap_or_default())),
                    m.replies_to
                        .as_deref()
                        .map(|r| format!("[[mail/{r}]]"))
                        .unwrap_or_default(),
                ]
            })
            .collect();
        table(
            &mut out,
            &[COL_DATE, COL_MAIL, COL_FROM, COL_REPLIES_TO],
            &rows,
        );
    }
    more(&mut out, mails - f.mails.len().min(LIST_CAP) as u64);

    section(&mut out, SECTION_PARTICIPANTS);
    if f.participants.is_empty() {
        none(&mut out);
    } else {
        let rows: Vec<Vec<String>> = f
            .participants
            .iter()
            .take(LIST_CAP)
            .map(|a| vec![cell(&short(a))])
            .collect();
        table(&mut out, &[COL_ADDRESS], &rows);
    }
    more(
        &mut out,
        participants - f.participants.len().min(LIST_CAP) as u64,
    );

    section(&mut out, SECTION_TIME_RANGE);
    match (&f.first_date, &f.last_date) {
        (None, None) => none(&mut out),
        (first, last) => table(
            &mut out,
            &[COL_FIRST_DATE, COL_LAST_DATE],
            &[vec![
                cell(first.as_deref().unwrap_or_default()),
                cell(last.as_deref().unwrap_or_default()),
            ]],
        ),
    }

    section(&mut out, SECTION_REPLY_GRAPH);
    reply_graph(&mut out, &f.mails[..f.mails.len().min(LIST_CAP)]);
    out
}

/// One table row of a not-read page, with its newline. The not-read pages are cut by the
/// size of these rows.
pub fn not_read_row(line: &NotReadLine) -> String {
    format!(
        "| {} | {} | {} | {} |\n",
        cell(&line.address),
        cell(&line.source),
        cell(&line.what),
        cell(&line.why)
    )
}

/// One not-read page (`page` of `pages`, 1-based) with its own frontmatter, the lines as a
/// table, and links to the previous and the next page.
pub fn render_not_read(
    lines: &[NotReadLine],
    page: usize,
    pages: usize,
    run_title: &str,
    generated_at: &str,
    rezzer_version: &str,
) -> String {
    let heading = format!("{HEADING_NOT_READ_IN}{run_title}");
    let title = if page > 1 {
        format!("{heading}, page {page} of {pages}")
    } else {
        heading.clone()
    };
    let mut out = String::from("---\ntype: source\n");
    out.push_str(&format!("title: {}\n", quote(&title)));
    let description = format!(
        "Entries of {run_title} that were not read, page {page} of {pages}: {} entries",
        lines.len()
    );
    out.push_str(&format!("description: {}\n", quote(&description)));
    out.push_str(&format!("resource: {}\n", quote(run_title)));
    out.push_str(&format!(
        "tags: {}\n",
        quoted_list(&["not-read".to_string()])
    ));
    out.push_str(&generated(generated_at, rezzer_version));
    out.push_str("status: stable\n");
    out.push_str(&format!("page: {page}\n"));
    out.push_str(&format!("pages: {pages}\n"));
    out.push_str(&format!("entries: {}\n", lines.len()));
    out.push_str("---\n\n");
    out.push_str(&heading_line(1, &label(&heading, false)));
    out.push('\n');
    if pages > 1 {
        out.push('\n');
        out.push_str(&label_with(
            LABEL_PAGE,
            &[("{n}", &page.to_string()), ("{m}", &pages.to_string())],
        ));
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&format!(
        "| {} |\n| --- | --- | --- | --- |\n",
        [COL_ADDRESS, COL_SOURCE, COL_WHAT, COL_WHY].join(" | ")
    ));
    for line in lines {
        out.push_str(&not_read_row(line));
    }
    if page > 1 || page < pages {
        out.push('\n');
    }
    if page > 1 {
        out.push_str(&link(LABEL_PREVIOUS_PAGE, &not_read_file(page - 1)));
        out.push('\n');
    }
    if page < pages {
        out.push_str(&link(LABEL_NEXT_PAGE, &not_read_file(page + 1)));
        out.push('\n');
    }
    out
}
