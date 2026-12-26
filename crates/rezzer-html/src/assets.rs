// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pictures whose bytes the page carries (spec 12.2): `data:` URLs and the parts of an archive
//! or mail (`cid:`, `Content-Location`) become assets.
//!
//! - A `data:` URL is decoded under `Caps::max_data_url_bytes` (its size is known before
//!   decoding); a part comes from the caller's [`PartResolver`], by the address as written
//!   and as resolved against the base (its fragment stripped), and its id is reported used
//! - The type is read from the bytes (PNG, JPEG, GIF, WebP, AVIF, JPEG XL, SVG, BMP, ICO),
//!   never from the declared type: bytes of no such type give no asset
//! - One asset per content (spec R44): the outcome of an address is kept, so an address named
//!   many times is resolved, decoded and hashed once; a part is one asset by its id; and
//!   bytes equal to those of an earlier asset (by SHA-256) are that asset. The bytes of each
//!   decode and of each blob are charged to the budget's unpacked bytes
//! - Ids are `{asset_prefix}pic{n}`, `n` counting on across the bodies of one document
//! - A picture needs vision unless it is decorative (spec 12.1)
//! - Each PNG and JPEG asset is scanned for barcodes once, when it is made ([`rezzer_picture::codes`]);
//!   an asset of another kind, and one whose scan did not run or end, gets one loss at its
//!   first picture
//!
//! What gives no asset is said: a part over the part cap (Limit), a `cid:` part that is not
//! there (`part-missing`), bytes that are no picture, a `data:` URL that does not decode, and
//! the unpacked limit.
//!
//! Spacers and addresses the page does not carry (spec 12.2):
//!
//! - A PNG, GIF, WebP or BMP whose own header gives a width or height of
//!   [`SPACER_MAX_PIXELS`] or less is a spacer: counted, not an asset
//! - An address that names no part is remote (`http:`, `https:` and other schemes of a host,
//!   `//host`) or local (relative with no base, `file:`). A relative address under a known
//!   base is resolved, as a browser does, and is remote or local by the base. A local address
//!   is kept as written: the model holds no path resolved against the page's folder. Neither
//!   is fetched or read; each distinct address is listed once
//! - A remote picture whose `width` and `height` are both 1 is a tracking pixel: counted, not
//!   listed
//! - A picture with no address, an address that names no file (`about:`, `blob:`,
//!   `javascript:`) or one that cannot be used, and a relative one under a base that was not
//!   used keep their alt text and are counted

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use htmlparts::{Caps, HInline, HPicture};
use pictureinfo::Kind;
use rezzer_limits::Budget;
use rezzer_model::{Asset, Blob, LossReason};
use rezzer_picture::codes::{self, ScanStop};
use sha2::{Digest, Sha256};

use crate::losses::Losses;
use crate::plural::{count, is, its, pick, was};
use crate::{PartCut, PartMiss, PartRef, PartResolver};

/// Where losses about pictures are.
pub(crate) const PICTURES: &str = "pictures";

/// The name of a picture kind that a page's scan leaves out; `None` for PNG and JPEG.
fn kind_not_scanned(mime: &str) -> Option<&'static str> {
    match mime {
        "image/gif" => Some("GIF"),
        "image/webp" => Some("WebP"),
        "image/bmp" => Some("BMP"),
        _ => codes::kind_not_scanned(mime),
    }
}

/// Picture numbers named in a loss about many pictures; the rest are counted. Reason: as
/// the PDF reader's page lists, ten numbers show where to look without a wall of them.
const MAX_NUMBERS: usize = 10;

/// `n` and `word`, with an `s` for more than one (the plural helper, for a noun whose plural
/// takes an `s`).
pub(crate) fn count_of(n: usize, word: &str) -> String {
    count(n, word, &format!("{word}s"))
}

/// `n pictures name` or `1 picture names`.
fn name(n: usize) -> String {
    count(n, "picture names", "pictures name")
}

/// `n pictures were` or `1 picture was`.
fn were(n: usize) -> String {
    count(n, "picture was", "pictures were")
}

/// Addresses named one by one in a loss; the rest are counted. Reason: a loss is a line for
/// the reader; a page of a thousand missing parts says the first few and the count.
const MAX_NAMED: usize = 8;

/// The largest width or height of a spacer, in pixels (Rezzer's call 32). Reason: the size is
/// positive evidence from the picture's own header; a spacer GIF or a layout pixel is 1 or 2
/// pixels in one direction at least, while the smallest real icons are 8 pixels and more. A
/// share of the page's picture sizes would call a small icon a spacer on a page of
/// thumbnails, so the cutoff is not taken from the page.
pub(crate) const SPACER_MAX_PIXELS: u64 = 2;

/// How many bytes count as one step of work for hashing, decoding and copying: these run at
/// some bytes per nanosecond, while a step is a few nanoseconds of tree work.
const BYTES_PER_STEP: u64 = 64;

/// Bytes of a BMP file header. Reason: a file cut inside its own header is no picture.
const BMP_HEAD: usize = 14;

/// The picture type of the bytes, by their own signature ([`pictureinfo::sniff`]); `None` for
/// anything else. Bytes an SVG reader accepts are SVG and never another picture, so they
/// always go through the cleaner. Text in UTF-16 or UTF-32, which an SVG reader may read as SVG,
/// carries no picture signature (`no_picture_signature_is_wide_text`).
pub(crate) fn picture_type(b: &[u8]) -> Option<Kind> {
    let kind = pictureinfo::sniff(b)?;
    (kind != Kind::Bmp || b.len() >= BMP_HEAD).then_some(kind)
}

/// Whether a part's bytes contradict its declared type, by the rule the mail reader follows:
/// plain text (valid UTF-8 without a NUL byte) is never a raster picture, even when it starts
/// with a picture signature such as `GIF89a`; and an SVG file (text) is no picture of a type
/// declared as another picture type, except a type that is text by design (`+xml`, XBM,
/// XPM). Bytes of no picture type are not judged here: they are no picture anyway.
pub(crate) fn contradicts(declared: &str, bytes: &[u8]) -> bool {
    let essence = declared
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match picture_type(bytes) {
        None => false,
        Some(Kind::Svg) => {
            essence.starts_with("image/")
                && !essence.ends_with("+xml")
                && !matches!(essence.as_str(), "image/x-xbitmap" | "image/x-xpixmap")
        }
        Some(_) => {
            crate::work::add(bytes.len() as u64 / BYTES_PER_STEP);
            !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok()
        }
    }
}

pub(crate) use crate::sniff::media_type;

/// What became of one media address (see [`Pictures::media`]).
pub(crate) enum MediaFound {
    /// An asset: its id, and the address in its stored form.
    Asset(String, String),
    Remote(String),
    Local(String),
    /// An address that cannot be used (a scheme other than http, https or file, such as
    /// `blob:`, a script address, login details in its path, an unknown base).
    Unusable,
    /// Bytes the page carries that gave no asset, with why.
    Unread(String, &'static str),
}

/// The width and height a PNG, GIF, WebP or BMP gives in its own header; `None` for any
/// other type and for a header too short to give them (no evidence). The size of a JPEG is
/// not asked for: no JPEG is a spacer or broken by its size.
fn pixel_size(b: &[u8], kind: Kind) -> Option<(u64, u64)> {
    if kind == Kind::Jpeg {
        return None;
    }
    let before = pictureinfo::work_steps().unwrap_or(0);
    let header = pictureinfo::header(b, kind);
    crate::work::add(pictureinfo::work_steps().unwrap_or(0) - before);
    header.map(|h| (h.width, h.height))
}

/// True when the picture's own header says it is a spacer (see [`SPACER_MAX_PIXELS`]).
/// A width or height of 0 is no spacer: such a picture cannot be drawn, it is broken.
fn is_spacer(b: &[u8], kind: Kind) -> bool {
    pixel_size(b, kind).is_some_and(|(w, h)| w.min(h) > 0 && w.min(h) <= SPACER_MAX_PIXELS)
}

/// True when the picture's own header gives a width or height of 0.
fn zero_size(b: &[u8], kind: Kind) -> bool {
    pixel_size(b, kind).is_some_and(|(w, h)| w.min(h) == 0)
}

/// True when a `width` or `height` attribute is 1 pixel, by the HTML rules for parsing
/// dimension values: white space first, digits, an optional fraction; a `%` makes it a
/// percentage; anything after is ignored (`1px` is 1).
fn one_pixel(v: Option<&str>) -> bool {
    let Some(v) = v else {
        return false;
    };
    let v = v.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
    let int = v.bytes().take_while(u8::is_ascii_digit).count();
    if int == 0 || v[..int].trim_start_matches('0') != "1" {
        return false;
    }
    let mut rest = &v[int..];
    if let Some(f) = rest.strip_prefix('.') {
        let n = f.bytes().take_while(u8::is_ascii_digit).count();
        if f[..n].bytes().any(|c| c != b'0') {
            return false;
        }
        rest = &f[n..];
    }
    !rest.starts_with('%')
}

/// True when `src` is a `data:` URL. As URL parsing does, leading C0 controls and space
/// are skipped and ASCII tab and newline are removed anywhere in the scheme
/// (`da\tta:` is `data:`).
pub(crate) fn is_data(src: &str) -> bool {
    let mut want = b"data:".iter();
    let mut next = want.next();
    for b in src
        .bytes()
        .skip_while(|&b| b <= b' ')
        .filter(|b| !matches!(b, b'\t' | b'\n' | b'\r'))
    {
        match next {
            Some(w) if b.eq_ignore_ascii_case(w) => next = want.next(),
            Some(_) => return false,
            None => return true,
        }
    }
    next.is_none()
}

/// True when `src` is a `cid:` address (white space and tab or newline skipped as for
/// [`is_data`]).
fn is_cid(src: &str) -> bool {
    let head: String = src
        .chars()
        .skip_while(|&c| c <= ' ')
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .take(4)
        .collect();
    head.eq_ignore_ascii_case("cid:")
}

/// The text of a caption, white space folded.
fn caption_text(list: &[HInline]) -> String {
    let mut out = String::new();
    let mut stack: Vec<&[HInline]> = vec![list];
    while let Some(items) = stack.pop() {
        for (k, i) in items.iter().enumerate() {
            crate::work::add(1);
            match i {
                HInline::Text { text, .. } => out.push_str(text),
                HInline::Break => out.push(' '),
                HInline::Math { latex, text, .. } => {
                    out.push_str(latex.as_deref().unwrap_or(text));
                }
                HInline::Link { inlines, .. } => {
                    // The rest of this list after the link's text.
                    stack.push(&items[k + 1..]);
                    stack.push(inlines);
                    break;
                }
                HInline::Id(_) | HInline::Picture(_) | HInline::Control(_) => {}
            }
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// An address no part has: remote or local, with its stored form. `resolved` is the address
/// resolved against the page's base (the address itself, cleaned, when there is none).
pub(crate) fn elsewhere(src: &str, resolved: &str) -> (Outcome, &'static str, String) {
    let remote = || (Outcome::Remote, "remote", htmlparts::stored_href(resolved));
    // A local address is kept as written: resolved against a `file:` base it would hold a
    // path on the machine that saved the page.
    let local = || (Outcome::Local, "local", htmlparts::stored_href(src));
    // A Windows drive path (`C:\pics\x.png`, `c:/x.png`): a file on the machine that wrote
    // the page, which an address parser reads as a scheme of one letter.
    let s = src.trim_start_matches(|c: char| c <= ' ').as_bytes();
    if s.len() > 2 && s[0].is_ascii_alphabetic() && s[1] == b':' && matches!(s[2], b'/' | b'\\') {
        return local();
    }
    // Remote are only `http`, `https` and a scheme-relative `//host` (spec 12.2); any other
    // scheme names no picture a reader fetches (`about:blank`, `blob:`, `mailto:`).
    match htmlparts::scheme(resolved).as_deref() {
        Some("file") => local(),
        Some("http" | "https") => remote(),
        Some(_) => (Outcome::Unusable, "", String::new()),
        None if resolved.trim_start().starts_with("//") => remote(),
        None => local(),
    }
}

/// Whether a local address as written starts at a root: one `/` (or `\`) and no host
/// (`/w/load.php`). It names a path from the root of the site the page came from, or, for a
/// page saved to disk, from the root of that disk; neither is next to the page. A scheme
/// relative `//host` address is remote and never local.
pub(crate) fn from_root(address: &str) -> bool {
    let s = address.trim_start_matches(|c: char| c <= ' ');
    let mut c = s.chars();
    matches!(c.next(), Some('/' | '\\')) && !matches!(c.next(), Some('/' | '\\'))
}

/// Where local files are, for a loss: `n` of them, `root` of those at an address from a
/// root ([`from_root`]), `near` what the others are (one, many: "at an address relative to
/// the page"). "3 pictures at addresses relative to the page", "1 picture at an address from
/// the root of the site or disk the page came from (starting with "/")", or both parts.
pub(crate) fn local_where(
    n: u32,
    root: u32,
    (one, many): (&str, &str),
    near: (&str, &str),
) -> String {
    let root = root.min(n);
    let near_n = n - root;
    let near_says = |k: u32| pick(k, near.0, near.1).to_string();
    let root_says = |k: u32, inner: bool| {
        let from = format!(
            "at {} from the root of the site or disk the page came from",
            pick(k, "an address", "addresses")
        );
        if inner {
            format!("{from}, starting with \"/\"")
        } else {
            format!("{from} (starting with \"/\")")
        }
    };
    match (near_n, root) {
        (_, 0) => format!("{} {}", count(n, one, many), near_says(n)),
        (0, _) => format!("{} {}", count(n, one, many), root_says(n, false)),
        _ => format!(
            "{} ({near_n} {}, {root} {})",
            count(n, one, many),
            near_says(near_n),
            root_says(root, true)
        ),
    }
}

fn sha256(bytes: &[u8]) -> String {
    crate::work::add(bytes.len() as u64 / BYTES_PER_STEP);
    rezzer_model::text::hex(&Sha256::digest(bytes))
}

/// What became of an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The asset at this index of [`Pictures::assets`].
    Asset(usize),
    /// A part over the part cap.
    Cut,
    /// A part whose bytes were not kept for another reason.
    PartUnread(PartCut),
    /// A `cid:` part that is not there.
    Missing,
    /// Bytes of no picture type.
    NotPicture,
    /// A part whose bytes contradict its declared type ([`contradicts`]).
    Contradicted,
    /// A `data:` URL that does not decode.
    Malformed,
    /// A `data:` URL over `Caps::max_data_url_bytes`.
    TooLarge,
    /// The unpacked limit was reached before it.
    Unpacked,
    /// No part has the address (only while parts are looked up): remote or local.
    Elsewhere,
    /// The time limit stopped the reading of picture addresses before it.
    Unread,
    /// A picture whose own header makes it a spacer.
    Spacer,
    /// An address of a host, never fetched.
    Remote,
    /// A path next to the page or on the reader's machine, never read.
    Local,
    /// A remote picture of 1 by 1 (a place, not an address).
    Tracking,
    /// A relative address under a base that was not used.
    NoBase,
    /// An address that names no picture to fetch or cannot be used.
    Unusable,
    /// Bytes whose own header gives a size of 0: a picture that cannot be drawn.
    Broken,
    /// SVG bytes that do not parse as an SVG file: never written, as they may hold a script.
    SvgUnreadable,
    /// SVG bytes whose doctype has an internal subset, which the XML parser does not read yet:
    /// the reading ends there, so nothing is known of what stands behind it.
    SvgSubset,
    /// SVG bytes that draw nothing once cleaned.
    SvgEmpty,
    /// SVG bytes whose written file would pass `Caps::max_svg_bytes`.
    SvgOverTotal,
    /// SVG bytes a read cap of the XML parser cut.
    SvgCapped,
}

/// Why an address was not resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unresolved {
    /// It needs the page's base, which was not used.
    NoBase,
    /// Login details in its path or an invalid host.
    Unusable,
}

/// The kinds of losses located at their first picture.
const LOSS_KINDS: usize = 11;

/// The index of an outcome's loss in [`Pictures::first_place`]; `None` for an outcome that
/// gives no loss of its own.
fn loss_kind(o: Outcome) -> Option<usize> {
    Some(match o {
        Outcome::Cut | Outcome::PartUnread(_) => 0,
        Outcome::NotPicture => 1,
        Outcome::Malformed => 2,
        Outcome::TooLarge => 3,
        Outcome::Unpacked => 4,
        Outcome::Unread => 5,
        Outcome::Remote => 6,
        Outcome::Local => 7,
        Outcome::SvgUnreadable => 8,
        Outcome::Contradicted => 9,
        Outcome::SvgSubset => 10,
        Outcome::Asset(_)
        | Outcome::SvgEmpty
        | Outcome::SvgOverTotal
        | Outcome::SvgCapped
        | Outcome::Missing
        | Outcome::Elsewhere
        | Outcome::Spacer
        | Outcome::Tracking
        | Outcome::NoBase
        | Outcome::Unusable
        | Outcome::Broken => return None,
    })
}

/// The remote and local addresses the caller listed, for the losses.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ListingNote {
    pub(crate) remote: u32,
    pub(crate) local: u32,
    /// The page's address total left later remote (local) addresses out of the list.
    pub(crate) remote_cut: bool,
    pub(crate) local_cut: bool,
}

/// How many addresses of one kind are listed, and that the rest were left out when `cut`.
fn listed_says(n: u32, cut: bool, how: &str) -> String {
    let listed = count(n, "address is", "addresses are");
    if cut {
        format!(
            "{listed} listed{how}, the rest were left out of the list (the limit of stored \
             addresses)"
        )
    } else {
        format!("{listed} listed{how}")
    }
}

/// What is known of an address as written (see [`Pictures::by_written`]).
struct Memo {
    outcome: Outcome,
    kind: &'static str,
    target: Rc<str>,
    /// A remote or local address was given to the caller to list.
    listed: bool,
}

/// One picture as found: what became of it, the kind of its note, and its address in the
/// stored form (a `data:` URL reduced to its type and size).
pub(crate) struct Found {
    pub(crate) outcome: Outcome,
    /// The `PictureNote.kind`: `data`, `part`, `part-missing`, `remote` or `local`; empty
    /// for a picture with no note.
    pub(crate) kind: &'static str,
    /// The address in its stored form, for the note and the mark in the text.
    pub(crate) target: String,
    /// True when the target is a `data:` form: no address the page stores.
    pub(crate) data: bool,
    /// The `src` the parser dropped for its size (`data:<type>`), when another candidate was
    /// read instead.
    pub(crate) dropped: Option<String>,
    /// The stored address of a `cid:` part that is not there, the first time it is met.
    pub(crate) missing: Option<String>,
    /// A remote or local address the first time a place that is no tracking pixel names
    /// it: the caller lists it.
    pub(crate) list: Option<String>,
}

/// What one asset's barcode scan tells for the losses: why it did not run or did not end,
/// whether only the first frame of an animated picture was scanned, whether the picture may be
/// cut, and whether the shorter parts of a very long picture were left out.
#[derive(Debug, Clone, Default)]
struct ScanNote {
    stop: Option<ScanStop>,
    first_frame_only: bool,
    may_be_cut: bool,
    parts_left_out: bool,
}

impl ScanNote {
    fn stopped(stop: ScanStop) -> ScanNote {
        ScanNote {
            stop: Some(stop),
            ..ScanNote::default()
        }
    }
}

/// The pictures of one body.
pub(crate) struct Pictures<'a> {
    resolver: Option<&'a dyn PartResolver>,
    /// What holds the resolver's parts, as losses name it (`archive`, `mail`).
    pub(crate) container: String,
    caps: &'a Caps,
    budget: &'a Budget,
    prefix: String,
    extract: bool,
    /// The last picture number given (`BodyState::pictures`).
    pub(crate) next: u32,
    pub(crate) assets: Vec<Asset>,
    pub(crate) blobs: Vec<Blob>,
    pub(crate) used: BTreeSet<String>,
    /// For each asset: its caption was looked for (the first place with a caption gives it).
    captioned: Vec<bool>,
    /// For each asset: the note number of its first place (1-based), where a loss about the
    /// asset itself is located.
    first_note: Vec<Option<usize>>,
    /// For each asset: what its barcode scan tells for the losses.
    scans: Vec<ScanNote>,
    /// The bounds of one picture's barcode scan and the memory room of its decode, from the
    /// read's memory limit ([`codes::limits_for`]).
    code_limits: barcodes::Limits,
    code_room: u64,
    /// The scan time of the read, set at the first scan.
    scan_clock: Option<codes::ScanClock>,
    /// What stopped the barcode scans (`cancelled`, `time` or `scan time`): no later picture
    /// is scanned.
    scan_stopped: Option<&'static str>,
    /// A missing part met by the last [`Pictures::part`], for the caller to list.
    missing: Option<String>,
    /// The note number of the first place of each kind of picture that gave no asset (see
    /// [`Pictures::noted`]), for the location of its loss.
    first_place: [Option<usize>; LOSS_KINDS],
    /// What became of each address as written, with its note kind and stored form: an
    /// address named many times is resolved, decoded and hashed once. The key is the walk's
    /// own `src`, moved here, not a copy. The stored form of a part address (it copies the
    /// base) is kept only when it makes a note, charged to the page's address total; past
    /// the total it is not kept, and the note stores no address either.
    by_written: HashMap<String, Memo>,
    /// The SHA-256 of each remote or local address listed: two written forms of one
    /// address are listed once.
    listed: HashSet<[u8; 32]>,
    /// The outcome of each resolved part address (two written forms may name one part),
    /// keyed by the SHA-256 of the address: a resolved address copies the base, and keeping
    /// it for each distinct address would hold the base once per picture.
    by_address: HashMap<[u8; 32], (Outcome, &'static str)>,
    /// The text of each shared caption (keyed by its list, which the entry keeps alive so
    /// the pointer is not reused): read once, whatever the number of its pictures.
    caption_texts: HashMap<usize, (Rc<[HInline]>, String)>,
    /// Bytes of the captions given to assets, against `Caps::max_caption_bytes`, and the
    /// assets whose caption was left off past it.
    caption_bytes: usize,
    captions_over: u32,
    /// The asset of each part id.
    by_part: HashMap<String, Outcome>,
    /// The asset of each content.
    by_hash: HashMap<String, usize>,
    /// Parts over the part cap: the first few addresses with their size.
    cut: Vec<(String, u64)>,
    /// Places of pictures that gave no asset, by why (each place counts, also of an address
    /// met before).
    cut_count: u32,
    /// The distinct parts over the part cap, and their ids.
    cut_parts: u32,
    cut_ids: HashSet<String>,
    /// Parts without bytes for another reason: by reason, the places, the distinct parts and
    /// the first few addresses.
    unread_places: BTreeMap<PartCut, u32>,
    unread_parts: BTreeMap<PartCut, (u32, Vec<String>)>,
    /// The ids of the parts counted in `unread_parts`.
    unread_ids: HashSet<String>,
    not_pictures: u32,
    /// Places of pictures whose part holds bytes that contradict its declared type.
    contradicted: u32,
    malformed: u32,
    too_large: u32,
    /// The unpacked limit that stopped extraction, and the pictures left out after it.
    unpacked: Option<u64>,
    unpacked_left: u32,
    /// Part addresses resolved so far, for the clock.
    resolved: u64,
    /// The limit (`time` or `cancelled`) that stopped the reading of picture addresses; the
    /// places left unread.
    stopped: Option<&'static str>,
    unread: u32,
    /// Places of spacers and of tracking pixels.
    pub(crate) spacers: u32,
    pub(crate) tracking: u32,
    /// Places of remote and of local pictures (tracking pixels not among them).
    remote: u32,
    local: u32,
    /// Of `local`: the places whose address starts at a root ([`from_root`]).
    local_root: u32,
    /// Pictures with no address, under a base that was not used, and with an address that
    /// cannot be used.
    no_address: u32,
    no_base: u32,
    unusable: u32,
    /// Pictures whose header gives a size of 0.
    broken: u32,
    /// SVG files the page carries: those that do not parse, those with an internal subset and
    /// those that draw nothing, and what the cleaning left out of the others (as for inline SVG).
    svg_unreadable: u32,
    svg_subset: u32,
    svg_empty: u32,
    /// SVG files over `Caps::max_svg_bytes` once written, and those a parse cap cut (with the
    /// names of the caps).
    svg_over_total: u32,
    svg_capped: u32,
    svg_caps: BTreeSet<&'static str>,
    pub(crate) svg_scripts: u32,
    pub(crate) svg_refs_out: u32,
    pub(crate) svg_left_out: u32,
}

impl<'a> Pictures<'a> {
    pub(crate) fn new(
        resolver: Option<&'a dyn PartResolver>,
        caps: &'a Caps,
        budget: &'a Budget,
        prefix: &str,
        extract: bool,
        next: u32,
    ) -> Self {
        Pictures {
            resolver,
            container: String::new(),
            caps,
            budget,
            prefix: prefix.to_string(),
            extract,
            next,
            assets: Vec::new(),
            blobs: Vec::new(),
            used: BTreeSet::new(),
            captioned: Vec::new(),
            first_note: Vec::new(),
            scans: Vec::new(),
            code_limits: codes::limits_for(budget.limits().max_memory_bytes).0,
            code_room: codes::limits_for(budget.limits().max_memory_bytes).1,
            scan_clock: None,
            scan_stopped: None,
            missing: None,
            first_place: [None; LOSS_KINDS],
            by_written: HashMap::new(),
            listed: HashSet::new(),
            by_address: HashMap::new(),
            caption_texts: HashMap::new(),
            caption_bytes: 0,
            captions_over: 0,
            by_part: HashMap::new(),
            by_hash: HashMap::new(),
            cut: Vec::new(),
            cut_count: 0,
            cut_parts: 0,
            cut_ids: HashSet::new(),
            unread_places: BTreeMap::new(),
            unread_parts: BTreeMap::new(),
            unread_ids: HashSet::new(),
            not_pictures: 0,
            contradicted: 0,
            malformed: 0,
            too_large: 0,
            unpacked: None,
            unpacked_left: 0,
            resolved: 0,
            stopped: None,
            unread: 0,
            spacers: 0,
            tracking: 0,
            remote: 0,
            local: 0,
            local_root: 0,
            no_address: 0,
            no_base: 0,
            unusable: 0,
            broken: 0,
            svg_unreadable: 0,
            svg_subset: 0,
            svg_empty: 0,
            svg_over_total: 0,
            svg_capped: 0,
            svg_caps: BTreeSet::new(),
            svg_scripts: 0,
            svg_refs_out: 0,
            svg_left_out: 0,
        }
    }

    /// Reads one picture's address. `resolve` gives an address resolved against the page's
    /// base with no fragment; it is called on the clock, once per address as written.
    /// `keep` charges a stored form to the page's address total. `None` for a picture with
    /// no address and no `data:` URL the parser dropped (counted).
    pub(crate) fn read(
        &mut self,
        p: &mut HPicture,
        resolve: impl FnOnce(&str) -> Result<String, Unresolved>,
        keep: impl FnOnce(usize) -> bool,
    ) -> Option<Found> {
        let dropped = p.data_cut.as_ref().map(|c| format!("data:{}", c.mime));
        // An empty `src` names nothing: a browser then takes the `srcset`.
        let src = p
            .src
            .take()
            .filter(|s| !s.trim_ascii().is_empty())
            .or_else(|| p.srcset.first().cloned());
        let Some(src) = src else {
            // Dropped by the parser for its size (said with the parse caps) and no other
            // candidate: the picture stays marked with its type.
            let Some(target) = dropped else {
                self.no_address = self.no_address.saturating_add(1);
                return None;
            };
            return Some(Found {
                outcome: Outcome::TooLarge,
                kind: "data",
                target,
                data: true,
                dropped: None,
                missing: None,
                list: None,
            });
        };
        crate::work::add(1);
        let memo = if self.by_written.contains_key(&src) {
            self.by_written.get_mut(&src)?
        } else {
            let (o, k, t) = self.first(&src, p, resolve);
            let t: Rc<str> = if k == "data" || t.is_empty() || keep(t.len()) {
                t.into()
            } else {
                Rc::from("")
            };
            self.by_written.entry(src).or_insert(Memo {
                outcome: o,
                kind: k,
                target: t,
                listed: false,
            })
        };
        let (mut outcome, kind, target) = (memo.outcome, memo.kind, memo.target.to_string());
        if outcome == Outcome::Remote
            && one_pixel(p.width.as_deref())
            && one_pixel(p.height.as_deref())
        {
            outcome = Outcome::Tracking;
        }
        let list = if matches!(outcome, Outcome::Remote | Outcome::Local)
            && !memo.listed
            && !target.is_empty()
        {
            memo.listed = true;
            let key: [u8; 32] = Sha256::digest(target.as_bytes()).into();
            self.listed.insert(key).then(|| target.clone())
        } else {
            None
        };
        self.count(outcome);
        self.count_root(outcome, &target);
        self.joined(outcome, p);
        Some(Found {
            outcome,
            kind,
            data: kind == "data",
            target,
            dropped,
            missing: self.missing.take(),
            list,
        })
    }

    /// The serialised bytes of an inline SVG picture: an SVG asset (one per content) under
    /// the unpacked limit.
    pub(crate) fn svg(&mut self, markup: String, p: &HPicture) -> Outcome {
        let bytes = markup.into_bytes();
        crate::work::add(bytes.len() as u64 / BYTES_PER_STEP);
        let outcome = match self.check(&bytes, false) {
            Err(o) => o,
            Ok((_, sha, _)) if self.by_hash.contains_key(&sha) => {
                let i = self.by_hash[&sha];
                self.join(i, p);
                Outcome::Asset(i)
            }
            Ok((mime, sha, _)) => {
                if !self.unpack(bytes.len()) {
                    Outcome::Unpacked
                } else if self.extract {
                    self.add(mime, sha, p, &[], Some(bytes))
                } else {
                    self.add(mime, sha, p, &bytes, None)
                }
            }
        };
        self.count(outcome);
        outcome
    }

    /// An address an inline SVG names outside the page (`use`): remote or local, counted as a
    /// picture of that kind; the stored form to list the first time it is met.
    pub(crate) fn reference(
        &mut self,
        written: &str,
        resolved: Result<String, Unresolved>,
    ) -> Option<(bool, String)> {
        crate::work::add(1);
        let (outcome, _, target) = match resolved {
            Ok(r) => elsewhere(written, &r),
            Err(Unresolved::NoBase) => (Outcome::NoBase, "", String::new()),
            Err(Unresolved::Unusable) => (Outcome::Unusable, "", String::new()),
        };
        self.count(outcome);
        self.count_root(outcome, &target);
        if !matches!(outcome, Outcome::Remote | Outcome::Local) || target.is_empty() {
            return None;
        }
        let key: [u8; 32] = Sha256::digest(target.as_bytes()).into();
        self.listed
            .insert(key)
            .then_some((outcome == Outcome::Remote, target))
    }

    /// One address of an `audio` or `video` element (`track` for a caption track): a `data:`
    /// URL or a part of a known media type is an asset (`{prefix}media{n}`, needing vision
    /// unless it is a caption track); a remote or local address is given to list; others
    /// cannot be used. Resolving reads the clock as for pictures.
    pub(crate) fn media(
        &mut self,
        src: &str,
        resolve: impl FnOnce(&str) -> Result<String, Unresolved>,
        kind: &str,
        track: bool,
    ) -> MediaFound {
        crate::work::add(1);
        if is_data(src) {
            let target = htmlparts::stored_href(src);
            return match htmlparts::decode_data_url(src, self.caps.max_data_url_bytes) {
                Ok(bytes) => self.media_bytes(&bytes, kind, track, target),
                Err(htmlparts::DataUrlError::TooLarge { .. }) => {
                    MediaFound::Unread(target, "over the size limit of data: URLs")
                }
                Err(_) => MediaFound::Unread(target, "does not decode"),
            };
        }
        if self.stopped.is_some() {
            return MediaFound::Unread(String::new(), "not read, the read was stopped");
        }
        self.resolved = self.resolved.saturating_add(1);
        if (self.resolved - 1).is_multiple_of(crate::map::LINK_TIME_EVERY)
            && let Err(hit) = self.budget.check_time()
        {
            self.stopped = Some(hit.limit);
            return MediaFound::Unread(String::new(), "not read, the read was stopped");
        }
        let resolved = resolve(src);
        if let Ok(r) = &resolved {
            crate::work::add(r.len() as u64 / BYTES_PER_STEP);
        }
        if self.resolver.is_some() || is_cid(src) {
            let r = match &resolved {
                Ok(r) => r.split('#').next().unwrap_or(r),
                Err(_) => src,
            };
            let cid = htmlparts::scheme(r).as_deref() == Some("cid");
            let got = match self.resolver {
                Some(res) => res.resolve(src, r),
                None => Err(PartMiss::NotFound),
            };
            match got {
                Ok(part) => {
                    let target = htmlparts::stored_href(r);
                    let found = self.media_bytes(part.bytes, kind, track, target);
                    if matches!(found, MediaFound::Asset(..)) {
                        self.used.insert(part.id.clone());
                    }
                    return found;
                }
                Err(PartMiss::Cut { .. }) => {
                    return MediaFound::Unread(
                        htmlparts::stored_href(r),
                        "over the part size limit",
                    );
                }
                Err(PartMiss::Unread { why, .. }) => {
                    return MediaFound::Unread(htmlparts::stored_href(r), why.short());
                }
                Err(PartMiss::NotFound) if cid => {
                    return MediaFound::Unread(htmlparts::stored_href(r), "part missing");
                }
                Err(PartMiss::NotFound) => {}
            }
        }
        match resolved {
            Ok(r) => match elsewhere(src, &r) {
                (Outcome::Remote, _, t) if !t.is_empty() => MediaFound::Remote(t),
                (Outcome::Local, _, t) if !t.is_empty() => MediaFound::Local(t),
                _ => MediaFound::Unusable,
            },
            Err(_) => MediaFound::Unusable,
        }
    }

    /// Media bytes the page carries: an asset when their type is known, one per content.
    fn media_bytes(&mut self, bytes: &[u8], kind: &str, track: bool, target: String) -> MediaFound {
        let Some(mime) = media_type(bytes, kind, track) else {
            return MediaFound::Unread(target, "not a media file of a type Rezzer knows");
        };
        let sha = sha256(bytes);
        if let Some(&i) = self.by_hash.get(&sha) {
            return MediaFound::Asset(self.assets[i].id.clone(), target);
        }
        if !self.unpack(bytes.len()) {
            return MediaFound::Unread(target, "over the limit of unpacked bytes");
        }
        self.next = self.next.saturating_add(1);
        let id = format!("{}media{}", self.prefix, self.next);
        self.assets.push(Asset {
            id: id.clone(),
            path: None,
            sha256: sha.clone(),
            mime: mime.into(),
            caption: None,
            alt: None,
            needs_vision: !track,
            ..Asset::default()
        });
        if self.extract {
            crate::work::add(bytes.len() as u64 / BYTES_PER_STEP);
            self.blobs.push(Blob {
                asset: id.clone(),
                bytes: bytes.to_vec(),
            });
        }
        self.captioned.push(false);
        // Audio and video are no pictures: no barcode scan and no loss about it.
        self.first_note.push(None);
        self.scans.push(ScanNote::default());
        self.by_hash.insert(sha, self.assets.len() - 1);
        MediaFound::Asset(id, target)
    }

    /// Notes that the place of a picture with this outcome is note `n` (1-based) of the
    /// body: the first place of each kind locates its loss.
    pub(crate) fn noted(&mut self, outcome: Outcome, n: usize) {
        if let Some(k) = loss_kind(outcome) {
            self.first_place[k].get_or_insert(n);
        }
        if let Outcome::Asset(i) = outcome
            && let Some(first) = self.first_note.get_mut(i)
        {
            first.get_or_insert(n);
        }
    }

    /// The location of the loss of kind `k`: its first picture, else the pictures.
    fn place(&self, k: usize) -> String {
        match self.first_place[k] {
            Some(n) => format!("picture {n}"),
            None => PICTURES.to_string(),
        }
    }

    /// An address as written met for the first time: what becomes of it, the kind of its
    /// note and its stored form.
    fn first(
        &mut self,
        src: &str,
        p: &HPicture,
        resolve: impl FnOnce(&str) -> Result<String, Unresolved>,
    ) -> (Outcome, &'static str, String) {
        if is_data(src) {
            let target = htmlparts::stored_href(src);
            return (self.data(src, p), "data", target);
        }
        if self.stopped.is_some() {
            return (Outcome::Unread, "", String::new());
        }
        // Resolving copies the base: the clock is read at the first and then every
        // `LINK_TIME_EVERY` addresses, as for links (see there for the reason).
        self.resolved = self.resolved.saturating_add(1);
        if (self.resolved - 1).is_multiple_of(crate::map::LINK_TIME_EVERY)
            && let Err(hit) = self.budget.check_time()
        {
            self.stopped = Some(hit.limit);
            return (Outcome::Unread, "", String::new());
        }
        let resolved = resolve(src);
        if let Ok(r) = &resolved {
            crate::work::add(r.len() as u64 / BYTES_PER_STEP);
        }
        // Only parts give bytes: with no parts only a `cid:` address says something (its
        // part is missing).
        if self.resolver.is_some() || is_cid(src) {
            // A part is named without the fragment.
            let r = match &resolved {
                Ok(r) => r.split('#').next().unwrap_or(r),
                Err(_) => src,
            };
            let key: [u8; 32] = Sha256::digest(r.as_bytes()).into();
            let (outcome, kind) = match self.by_address.get(&key) {
                Some(&found) => found,
                None => {
                    let found = self.part(src, r, p);
                    self.by_address.insert(key, found);
                    found
                }
            };
            if outcome != Outcome::Elsewhere {
                // The stored form is made only for a note; the caller charges it.
                return (outcome, kind, htmlparts::stored_href(r));
            }
        }
        match resolved {
            Ok(r) => elsewhere(src, &r),
            Err(Unresolved::NoBase) => (Outcome::NoBase, "", String::new()),
            Err(Unresolved::Unusable) => (Outcome::Unusable, "", String::new()),
        }
    }

    /// Counts a local place whose address (as written) starts at a root, besides
    /// [`Pictures::count`].
    fn count_root(&mut self, outcome: Outcome, target: &str) {
        if outcome == Outcome::Local && from_root(target) {
            self.local_root = self.local_root.saturating_add(1);
        }
    }

    /// Counts a place of a picture that gave no asset, by why.
    fn count(&mut self, outcome: Outcome) {
        let n = match outcome {
            Outcome::Cut => &mut self.cut_count,
            Outcome::PartUnread(why) => self.unread_places.entry(why).or_insert(0),
            Outcome::NotPicture => &mut self.not_pictures,
            Outcome::Contradicted => &mut self.contradicted,
            Outcome::Malformed => &mut self.malformed,
            Outcome::TooLarge => &mut self.too_large,
            Outcome::Unpacked => &mut self.unpacked_left,
            Outcome::Unread => &mut self.unread,
            Outcome::Spacer => &mut self.spacers,
            Outcome::Tracking => &mut self.tracking,
            Outcome::Remote => &mut self.remote,
            Outcome::Local => &mut self.local,
            Outcome::NoBase => &mut self.no_base,
            Outcome::Unusable => &mut self.unusable,
            Outcome::Broken => &mut self.broken,
            Outcome::SvgUnreadable => &mut self.svg_unreadable,
            Outcome::SvgSubset => &mut self.svg_subset,
            Outcome::SvgEmpty => &mut self.svg_empty,
            Outcome::SvgOverTotal => &mut self.svg_over_total,
            Outcome::SvgCapped => &mut self.svg_capped,
            Outcome::Asset(_) | Outcome::Missing | Outcome::Elsewhere => return,
        };
        *n = n.saturating_add(1);
    }

    fn joined(&mut self, outcome: Outcome, p: &HPicture) {
        if let Outcome::Asset(i) = outcome {
            self.join(i, p);
        }
    }

    /// A `data:` URL met for the first time. Its decoded bytes are charged as unpacked, and
    /// they are the blob.
    fn data(&mut self, src: &str, p: &HPicture) -> Outcome {
        let bytes = match htmlparts::decode_data_url(src, self.caps.max_data_url_bytes) {
            Ok(b) => b,
            Err(htmlparts::DataUrlError::TooLarge { .. }) => return Outcome::TooLarge,
            Err(_) => return Outcome::Malformed,
        };
        crate::work::add(bytes.len() as u64 / BYTES_PER_STEP);
        let (mime, sha, cleaned) = match self.check(&bytes, true) {
            Ok(found) => found,
            Err(o) => return o,
        };
        let bytes = cleaned.unwrap_or(bytes);
        // Equal bytes are an asset already: charged once, also past the limit.
        if let Some(&i) = self.by_hash.get(&sha) {
            return Outcome::Asset(i);
        }
        if !self.unpack(bytes.len()) {
            return Outcome::Unpacked;
        }
        if self.extract {
            self.add(mime, sha, p, &[], Some(bytes))
        } else {
            self.add(mime, sha, p, &bytes, None)
        }
    }

    /// A part address met for the first time.
    fn part(&mut self, written: &str, resolved: &str, p: &HPicture) -> (Outcome, &'static str) {
        let cid = htmlparts::scheme(resolved).as_deref() == Some("cid");
        let got = match self.resolver {
            Some(r) => r.resolve(written, resolved),
            None => Err(PartMiss::NotFound),
        };
        let part = match got {
            Ok(part) => part,
            Err(PartMiss::Cut { size, part }) => {
                // Two addresses of one part (its Content-ID and its location) name one part.
                if self.cut_ids.insert(part) {
                    self.cut_parts = self.cut_parts.saturating_add(1);
                    if self.cut.len() < MAX_NAMED {
                        self.cut.push((htmlparts::stored_href(resolved), size));
                    }
                }
                return (Outcome::Cut, "part");
            }
            Err(PartMiss::Unread { why, part }) => {
                // Two addresses of one part (its Content-ID and its location) name one part.
                if self.unread_ids.insert(part) {
                    let (n, named) = self.unread_parts.entry(why).or_default();
                    *n = n.saturating_add(1);
                    if named.len() < MAX_NAMED {
                        named.push(htmlparts::stored_href(resolved));
                    }
                }
                return (Outcome::PartUnread(why), "part");
            }
            Err(PartMiss::NotFound) if cid => {
                self.missing = Some(htmlparts::stored_href(resolved));
                return (Outcome::Missing, "part-missing");
            }
            Err(PartMiss::NotFound) => return (Outcome::Elsewhere, ""),
        };
        if let Some(&o) = self.by_part.get(&part.id) {
            return (o, "part");
        }
        let outcome = match self.check_part(&part) {
            Err(o) => o,
            Ok((_, sha, _)) if self.by_hash.contains_key(&sha) => self.add("", sha, p, &[], None),
            Ok((mime, sha, cleaned)) => {
                let bytes = cleaned.as_deref().unwrap_or(part.bytes);
                // The blob is a copy of the part: charged when it is made.
                if self.extract && !self.unpack(bytes.len()) {
                    Outcome::Unpacked
                } else {
                    let blob = self.extract.then(|| {
                        crate::work::add(bytes.len() as u64 / BYTES_PER_STEP);
                        bytes.to_vec()
                    });
                    self.add(mime, sha, p, bytes, blob)
                }
            }
        };
        // A spacer part is read and understood: used, so a mail reader does not list it as
        // an attachment.
        if matches!(outcome, Outcome::Asset(_) | Outcome::Spacer) {
            self.used.insert(part.id.clone());
        }
        self.by_part.insert(part.id, outcome);
        (outcome, "part")
    }

    /// [`Pictures::check`] for a part: its bytes must not contradict its declared type.
    #[allow(clippy::type_complexity)]
    fn check_part(
        &mut self,
        part: &PartRef<'_>,
    ) -> Result<(&'static str, String, Option<Vec<u8>>), Outcome> {
        if contradicts(&part.media_type, part.bytes) {
            return Err(Outcome::Contradicted);
        }
        self.check(part.bytes, true)
    }

    /// Whether the page came with parts (an archive or a mail).
    pub(crate) fn has_parts(&self) -> bool {
        self.resolver.is_some()
    }

    /// The part a frame names (spec 12.6), marked used: a frame part is listed, never read.
    /// Its stored address is its `Content-Location` when that is a web address, else the
    /// address as written (a `file:` location names a path on the machine that saved the
    /// page). `None` when no part has the address or its bytes were not kept.
    pub(crate) fn frame_part(&mut self, written: &str, resolved: &str) -> Option<String> {
        let part = self.resolver?.resolve(written, resolved).ok()?;
        self.used.insert(part.id.clone());
        let web = part
            .location
            .filter(|l| matches!(htmlparts::scheme(l).as_deref(), Some("http" | "https")));
        Some(htmlparts::stored_href(web.unwrap_or(written)))
    }

    /// Charges `n` unpacked bytes; false once the limit is reached (said once).
    fn unpack(&mut self, n: usize) -> bool {
        if self.unpacked.is_some() {
            return false;
        }
        match self.budget.add_unpacked(n as u64) {
            Ok(()) => true,
            Err(hit) => {
                self.unpacked = Some(hit.max);
                false
            }
        }
    }

    /// The type of picture bytes and their hash; the outcome when they are no picture or a
    /// spacer. With `clean`, SVG bytes are read and written again by the allowlist
    /// ([`htmlparts::clean_svg`]): the cleaned bytes are returned and hashed, as only they
    /// may become an asset.
    #[allow(clippy::type_complexity)]
    fn check(
        &mut self,
        bytes: &[u8],
        clean: bool,
    ) -> Result<(&'static str, String, Option<Vec<u8>>), Outcome> {
        let Some(kind) = picture_type(bytes) else {
            return Err(Outcome::NotPicture);
        };
        if clean && kind == Kind::Svg {
            let cleaned = self.clean_svg(bytes)?;
            let sha = sha256(&cleaned);
            return Ok((kind.mime(), sha, Some(cleaned)));
        }
        // Before hashing and before any unpacked charge: a spacer is never an asset, and a
        // picture of no size is broken.
        if is_spacer(bytes, kind) {
            return Err(Outcome::Spacer);
        }
        if zero_size(bytes, kind) {
            return Err(Outcome::Broken);
        }
        Ok((kind.mime(), sha256(bytes), None))
    }

    /// SVG bytes cleaned by the allowlist, what was left out counted; the outcome when they
    /// do not parse, draw nothing, or the time ran out while reading them.
    fn clean_svg(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Outcome> {
        let budget = self.budget;
        let mut hit = None;
        let mut tick = || match budget.check_time() {
            Ok(()) => true,
            Err(h) => {
                hit = Some(h.limit);
                false
            }
        };
        let file = htmlparts::clean_svg(bytes, self.caps, &mut tick);
        self.svg_scripts = self.svg_scripts.saturating_add(file.scripts);
        self.svg_refs_out = self.svg_refs_out.saturating_add(file.refs_out);
        self.svg_left_out = self.svg_left_out.saturating_add(file.left_out);
        if file.stopped {
            self.stopped = Some(hit.unwrap_or("time"));
            return Err(Outcome::Unread);
        }
        if let Some(cap) = file.cap {
            self.svg_caps.insert(cap);
            return Err(Outcome::SvgCapped);
        }
        if file.over_room {
            return Err(Outcome::SvgOverTotal);
        }
        if file.unreadable {
            // The parser checks the encoding first and then ends at the subset, so a file with
            // both a subset and wrong bytes is damaged, and any other is only not read.
            if pictureinfo::svg_has_internal_subset(bytes) && std::str::from_utf8(bytes).is_ok() {
                return Err(Outcome::SvgSubset);
            }
            return Err(Outcome::SvgUnreadable);
        }
        match file.markup {
            Some(m) => Ok(m.into_bytes()),
            None => Err(Outcome::SvgEmpty),
        }
    }

    /// The asset of checked bytes: an earlier asset with the same bytes, else a new one with
    /// its blob, scanned for codes. The bytes are the blob's when there is one, else `bytes`.
    fn add(
        &mut self,
        mime: &str,
        sha: String,
        p: &HPicture,
        bytes: &[u8],
        blob: Option<Vec<u8>>,
    ) -> Outcome {
        if let Some(&i) = self.by_hash.get(&sha) {
            return Outcome::Asset(i);
        }
        self.next = self.next.saturating_add(1);
        let id = format!("{}pic{}", self.prefix, self.next);
        self.assets.push(Asset {
            id: id.clone(),
            path: None,
            sha256: sha.clone(),
            mime: mime.into(),
            caption: None,
            alt: None,
            needs_vision: false,
            ..Asset::default()
        });
        let i = self.assets.len() - 1;
        self.first_note.push(None);
        let scanned = self.scan_codes(i, mime, blob.as_deref().unwrap_or(bytes));
        self.scans.push(scanned);
        if let Some(bytes) = blob {
            self.blobs.push(Blob { asset: id, bytes });
        }
        self.captioned.push(false);
        self.by_hash.insert(sha, i);
        self.join(i, p);
        Outcome::Asset(i)
    }

    /// Scans the new asset at `i` for codes (only once per asset, as an asset is made once
    /// per content): what is read goes into the asset; why it did not run or end, and
    /// whether only a first frame was read, are returned for the losses.
    ///
    /// The time: one reading of the budget's clock before each PNG or JPEG scan gives the
    /// scan time of the read ([`codes::ScanClock`], as the PDF reader has it), so a cancel,
    /// the read's time limit or the used-up scan time stop the scans between assets. A
    /// picture's scan gets at most the scan time left; the barcode reader checks it, and the
    /// budget's cancel, before each of its decoder calls (one call can run past it). The pixel
    /// decode before it is bounded by the pixel limit, the memory room and the data floor,
    /// not by the time.
    fn scan_codes(&mut self, i: usize, mime: &str, bytes: &[u8]) -> ScanNote {
        if let Some(kind) = kind_not_scanned(mime) {
            return ScanNote::stopped(ScanStop::NotScanned(kind));
        }
        if let Some(limit) = self.scan_stopped {
            return ScanNote::stopped(ScanStop::Stopped(limit));
        }
        let budget = self.budget;
        let elapsed = budget.elapsed();
        let clock = self
            .scan_clock
            .get_or_insert_with(|| codes::ScanClock::new(budget.limits().max_time, elapsed));
        let time = if budget.is_cancelled() {
            Err("cancelled")
        } else {
            clock.next(elapsed)
        };
        let time = match time {
            Ok(t) => t,
            Err(limit) => {
                // What the scans give depends on the machine's load: not to be cached.
                budget.note_time_stop();
                self.scan_stopped = Some(limit);
                return ScanNote::stopped(ScanStop::Stopped(limit));
            }
        };
        let limits = barcodes::Limits {
            time,
            parts_time: clock.parts(),
            ..self.code_limits
        };
        let found = codes::scan_with(bytes, mime, &limits, self.code_room, &|| {
            budget.is_cancelled()
        });
        clock.spent_on_parts(found.parts_time);
        if found.parts_left_out {
            budget.note_time_stop();
        }
        match found.stop {
            Some(ScanStop::Time) => budget.note_time_stop(),
            Some(ScanStop::Stopped(limit)) => self.scan_stopped = Some(limit),
            // A cancel during the scan (`CancelledDuring`) needs no mark: a cancel stays, so
            // the next picture's own question finds it.
            _ => {}
        }
        if let Some(a) = self.assets.get_mut(i) {
            a.codes = found.codes;
            a.code_unread = found.code_unread;
        }
        ScanNote {
            stop: found.stop,
            first_frame_only: found.first_frame_only,
            may_be_cut: found.may_be_cut,
            parts_left_out: found.parts_left_out,
        }
    }

    /// A place of the asset: it needs vision when one place is not decorative; its alt text
    /// and caption are the first a place gives.
    pub(crate) fn join(&mut self, i: usize, p: &HPicture) {
        let Some(a) = self.assets.get_mut(i) else {
            return;
        };
        a.needs_vision |= !p.decorative;
        if a.alt.is_none() {
            a.alt.clone_from(&p.alt);
        }
        // The first place with a caption that has text gives it; a shared caption is read
        // once (`caption_texts`), and each asset's copy is charged to the page total.
        let Some(c) = p.caption.as_ref() else {
            return;
        };
        if self.captioned.get(i).copied().unwrap_or(true) {
            return;
        }
        let key = c.as_ptr() as *const u8 as usize;
        let text = &self
            .caption_texts
            .entry(key)
            .or_insert_with(|| (Rc::clone(c), caption_text(c)))
            .1;
        if text.is_empty() {
            return;
        }
        self.captioned[i] = true;
        match self.caption_bytes.checked_add(text.len()) {
            Some(t) if t <= self.caps.max_caption_bytes => {
                crate::work::add(text.len() as u64 / BYTES_PER_STEP);
                self.caption_bytes = t;
                a.caption = Some(text.clone());
            }
            _ => self.captions_over = self.captions_over.saturating_add(1),
        }
    }

    /// The id and alt text of the asset at `i`.
    pub(crate) fn asset(&self, i: usize) -> Option<(&str, Option<&str>)> {
        self.assets
            .get(i)
            .map(|a| (a.id.as_str(), a.alt.as_deref()))
    }

    /// The losses of the barcode scans. A fact about one asset (damaged, too large, over the
    /// memory room, the scan's own time, an internal stop) is one loss at its first picture.
    /// A fact about a kind of picture (not scanned, only a first frame) or about the read
    /// (stopped before the scan) is one loss for all its assets, with their count and picture
    /// numbers, at the first of them. In the order of the assets.
    fn code_losses(&self, l: &mut Losses) {
        let place = |i: usize| match self.first_note.get(i).copied().flatten() {
            Some(n) => format!("picture {n}"),
            None => PICTURES.to_string(),
        };
        // Facts of many assets: the key, and the assets in order.
        let mut kinds: Vec<(&'static str, Vec<usize>)> = Vec::new();
        let mut stops: Vec<(&'static str, Vec<usize>)> = Vec::new();
        let mut animated: Vec<usize> = Vec::new();
        let mut long: Vec<usize> = Vec::new();
        let group =
            |list: &mut Vec<(&'static str, Vec<usize>)>, key: &'static str, i: usize| match list
                .iter_mut()
                .find(|(k, _)| *k == key)
            {
                Some((_, v)) => v.push(i),
                None => list.push((key, vec![i])),
            };
        for (i, note) in self.scans.iter().enumerate() {
            if note.first_frame_only {
                animated.push(i);
            }
            if note.parts_left_out {
                long.push(i);
            }
            if note.may_be_cut {
                l.info(
                    &place(i),
                    "the picture ends without its end marker and may be cut; it was scanned \
                     for codes as far as its data goes"
                        .to_string(),
                    LossReason::Damaged,
                );
            }
            let Some(stop) = &note.stop else {
                continue;
            };
            let (what, why) = match stop {
                ScanStop::NotScanned(kind) => {
                    group(&mut kinds, kind, i);
                    continue;
                }
                ScanStop::Stopped(limit) => {
                    group(&mut stops, limit, i);
                    continue;
                }
                ScanStop::TooLarge { pixels, max } => (
                    format!(
                        "the picture has {pixels} pixels, more than the {max} a barcode scan \
                         may take; it was not decoded or scanned for codes"
                    ),
                    LossReason::Limit,
                ),
                ScanStop::OverRoom { need, room } => (
                    format!(
                        "decoding and scanning the picture needs about {need} bytes, more than \
                         the {room} bytes of memory a barcode scan may use; it was not decoded \
                         or scanned for codes"
                    ),
                    LossReason::Limit,
                ),
                ScanStop::Damaged => (
                    "the picture does not decode (its data is damaged, cut short or less than \
                     its size needs); it was not scanned for codes"
                        .to_string(),
                    LossReason::Damaged,
                ),
                ScanStop::DecoderLimit => (
                    "the picture's decoder reached its memory limit; it was not scanned for \
                     codes"
                        .to_string(),
                    LossReason::Limit,
                ),
                ScanStop::Time => (
                    "the barcode scan of the picture reached its time limit; the codes read \
                     until then are kept, others may be missing"
                        .to_string(),
                    LossReason::Limit,
                ),
                ScanStop::CancelledDuring => (
                    "the read was cancelled while the picture was scanned for codes; the codes \
                     read until then are kept, others may be missing"
                        .to_string(),
                    LossReason::Limit,
                ),
                ScanStop::OverUnpacked => (
                    "the unpacked bytes of the read reached their limit; the picture was not \
                     decoded or scanned for codes"
                        .to_string(),
                    LossReason::Limit,
                ),
                ScanStop::BadSize | ScanStop::Internal => (
                    "the barcode reader stopped with an internal error; the picture was not \
                     scanned for codes to the end"
                        .to_string(),
                    LossReason::Internal,
                ),
            };
            l.info(&place(i), what, why);
        }
        for (kind, list) in &kinds {
            l.info(
                &place(list[0]),
                format!(
                    "pictures of a kind not scanned for codes: {} ({}); only {} pictures are \
                     read for barcodes and QR codes",
                    count_of(list.len(), &format!("{kind} picture")),
                    self.numbers(list),
                    if kind.contains("JPEG") {
                        "baseline and progressive 8-bit JPEG and PNG"
                    } else {
                        "PNG and JPEG"
                    }
                ),
                LossReason::Unsupported,
            );
        }
        for (limit, list) in &stops {
            let n = list.len();
            let what = match *limit {
                "cancelled" => format!(
                    "the read was cancelled before {} scanned for codes ({}); {} not scanned",
                    were(n),
                    self.numbers(list),
                    pick(n, "it was", "they were")
                ),
                "scan time" => format!(
                    "the time for barcode scans (a quarter of the read's time, ending an eighth \
                     before its end) was used up; {} not scanned for codes ({})",
                    were(n),
                    self.numbers(list)
                ),
                _ => format!(
                    "the read reached its time limit before {} scanned for codes ({}); {} not \
                     scanned",
                    were(n),
                    self.numbers(list),
                    pick(n, "it was", "they were")
                ),
            };
            l.info(&place(list[0]), what, LossReason::Limit);
        }
        if let Some(&first) = long.first() {
            l.info(
                &place(first),
                format!(
                    "{} ({}): scanned for codes as a whole; the time for scanning very long \
                     pictures again in shorter parts was used up, so codes may be missing",
                    count_of(long.len(), "very long picture"),
                    self.numbers(&long)
                ),
                LossReason::Limit,
            );
        }
        if let Some(&first) = animated.first() {
            l.info(
                &place(first),
                format!(
                    "{} ({}): only the first frame was scanned for codes, the later frames \
                     were not",
                    count_of(animated.len(), "animated picture"),
                    self.numbers(&animated)
                ),
                LossReason::Unsupported,
            );
        }
    }

    /// The picture numbers of the assets `list`, the first ten named: `picture 3`,
    /// `pictures 1, 2, 4 and 7 more`; an asset with no note of its own is counted in the
    /// rest.
    fn numbers(&self, list: &[usize]) -> String {
        let nums: Vec<usize> = list
            .iter()
            .filter_map(|&i| self.first_note.get(i).copied().flatten())
            .collect();
        let named: Vec<String> = nums
            .iter()
            .take(MAX_NUMBERS)
            .map(usize::to_string)
            .collect();
        let more = list.len() - named.len();
        let word = if list.len() == 1 {
            "picture"
        } else {
            "pictures"
        };
        match (named.is_empty(), more) {
            (true, _) => format!("{} with no place of {} own", list.len(), its(list.len())),
            (false, 0) => format!("{word} {}", named.join(", ")),
            (false, m) => format!("{word} {} and {m} more", named.join(", ")),
        }
    }

    /// The losses of the pictures that gave no asset.
    pub(crate) fn losses(&self, l: &mut Losses, listed: ListingNote) {
        if let Some(limit) = self.stopped
            && self.unread > 0
        {
            l.note_stop(limit);
            let why = l.stop_reason();
            l.cut(
                &self.place(5),
                format!(
                    "{why} while reading the picture addresses; {} after that point {} not \
                     read, {} alt text is kept",
                    count(self.unread, "picture", "pictures"),
                    was(self.unread),
                    its(self.unread)
                ),
            );
        }
        if self.cut_count > 0 {
            let named: Vec<String> = self
                .cut
                .iter()
                .map(|(a, size)| format!("{a} ({size} bytes)"))
                .collect();
            let more = self.cut_parts as usize - self.cut.len();
            let tail = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            l.info(
                &self.place(0),
                format!(
                    "{} {} over the part size limit; {} not extracted, {} alt text is kept: \
                     {}{tail}",
                    name(self.cut_count as usize),
                    count_of(self.cut_parts as usize, "part"),
                    pick(self.cut_count, "it was", "they were"),
                    its(self.cut_count),
                    named.join(", ")
                ),
                LossReason::Limit,
            );
        }
        for (why, places) in &self.unread_places {
            let (parts, named) = self.unread_parts.get(why).cloned().unwrap_or_default();
            let more = (parts as usize).saturating_sub(named.len());
            let tail = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            l.info(
                &self.place(0),
                format!(
                    "{} {} {}; {} not extracted, {} alt text is kept: {}{tail}",
                    name(*places as usize),
                    count_of(parts as usize, "part"),
                    why.says(parts == 1, &self.container),
                    pick(*places, "it was", "they were"),
                    its(*places),
                    named.join(", ")
                ),
                why.reason(),
            );
        }
        if self.not_pictures > 0 {
            l.info(
                &self.place(1),
                format!(
                    "{} bytes that are not a picture of a type Rezzer reads (PNG, JPEG, GIF, \
                     WebP, AVIF, JPEG XL, SVG, BMP, ICO); {} not extracted, {} alt text is kept",
                    count(self.not_pictures, "picture holds", "pictures hold"),
                    pick(self.not_pictures, "it was", "they were"),
                    its(self.not_pictures)
                ),
                LossReason::Unsupported,
            );
        }
        if self.contradicted > 0 {
            l.info(
                &self.place(9),
                format!(
                    "{} parts whose bytes contradict their declared type (plain text, or an SVG \
                     file in a part declared as another picture type); {} not extracted, {} \
                     alt text is kept",
                    name(self.contradicted as usize),
                    pick(self.contradicted, "it was", "they were"),
                    its(self.contradicted),
                ),
                LossReason::Damaged,
            );
        }
        if self.malformed > 0 {
            l.info(
                &self.place(2),
                format!(
                    "{} stored in the page (data: URL) {} not decode; {} alt text is kept",
                    count(self.malformed, "picture", "pictures"),
                    pick(self.malformed, "does", "do"),
                    its(self.malformed)
                ),
                LossReason::Damaged,
            );
        }
        if self.svg_unreadable > 0 {
            l.info(
                &self.place(8),
                format!(
                    "{} not parse as an SVG file (well-formed XML, an svg root in the SVG \
                     namespace, UTF-8); {} not extracted, as an SVG file is written only once \
                     it is cleaned of scripts; {} alt text is kept",
                    count(self.svg_unreadable, "SVG picture does", "SVG pictures do"),
                    pick(self.svg_unreadable, "it was", "they were"),
                    its(self.svg_unreadable)
                ),
                LossReason::Damaged,
            );
        }
        if self.svg_subset > 0 {
            l.info(
                &self.place(10),
                format!(
                    "{} a doctype with an internal subset (declarations in square brackets), \
                     which Rezzer does not read yet; {} not extracted, as an SVG file is written \
                     only once it is cleaned of scripts; {} alt text is kept",
                    count(self.svg_subset, "SVG picture has", "SVG pictures have"),
                    pick(self.svg_subset, "it was", "they were"),
                    its(self.svg_subset)
                ),
                LossReason::Unsupported,
            );
        }
        if self.svg_over_total > 0 {
            l.info(
                PICTURES,
                format!(
                    "{} the page carries {} over the limit of {} SVG bytes once written; {} \
                     not extracted, {} alt text is kept",
                    count(self.svg_over_total, "SVG file", "SVG files"),
                    is(self.svg_over_total),
                    self.caps.max_svg_bytes,
                    pick(self.svg_over_total, "it was", "they were"),
                    its(self.svg_over_total)
                ),
                LossReason::Limit,
            );
        }
        if self.svg_capped > 0 {
            let caps: Vec<&str> = self.svg_caps.iter().copied().collect();
            l.info(
                PICTURES,
                format!(
                    "{} the page carries went past a read limit ({}); part of {} is missing, \
                     so {} not extracted, {} alt text is kept",
                    count(self.svg_capped, "SVG file", "SVG files"),
                    caps.join(", "),
                    pick(self.svg_capped, "it", "each"),
                    pick(self.svg_capped, "it was", "they were"),
                    its(self.svg_capped)
                ),
                LossReason::Limit,
            );
        }
        if self.svg_empty > 0 {
            l.info(
                PICTURES,
                format!(
                    "{} stored in the page or its parts {} nothing Rezzer keeps (no shape or \
                     text outside definitions); no asset was made, {} alt text is kept",
                    count(self.svg_empty, "SVG picture", "SVG pictures"),
                    pick(self.svg_empty, "draws", "draw"),
                    its(self.svg_empty)
                ),
                LossReason::NotImplemented,
            );
        }
        if self.too_large > 0 {
            l.info(
                &self.place(3),
                format!(
                    "{} stored in the page (data: URL) {} over the limit of {} bytes and {} \
                     not decoded; {} alt text is kept",
                    count(self.too_large, "picture", "pictures"),
                    is(self.too_large),
                    self.caps.max_data_url_bytes,
                    was(self.too_large),
                    its(self.too_large)
                ),
                LossReason::Limit,
            );
        }
        if self.captions_over > 0 {
            l.info(
                PICTURES,
                format!(
                    "the picture captions reached the limit of {} bytes; {} given no caption \
                     of {} own, the caption stays in the text",
                    self.caps.max_caption_bytes,
                    count(self.captions_over, "picture was", "pictures were"),
                    its(self.captions_over)
                ),
                LossReason::Limit,
            );
        }
        if self.spacers > 0 || self.tracking > 0 {
            let mut what = Vec::new();
            if self.spacers > 0 {
                what.push(format!(
                    "{} ({SPACER_MAX_PIXELS} pixels wide or high or less by {} own header)",
                    count(self.spacers, "spacer picture", "spacer pictures"),
                    its(self.spacers)
                ));
            }
            if self.tracking > 0 {
                what.push(format!(
                    "{} (remote, 1 by 1 pixel)",
                    count(self.tracking, "tracking picture", "tracking pictures")
                ));
            }
            let all = self.spacers.saturating_add(self.tracking);
            l.info(
                PICTURES,
                format!(
                    "{} {} left out: {} counted, not extracted or listed; a non-empty alt \
                     text is kept",
                    what.join(" and "),
                    was(all),
                    pick(all, "it is", "they are")
                ),
                LossReason::Unsupported,
            );
        }
        if self.remote > 0 {
            l.info(
                &self.place(6),
                format!(
                    "{} at {} {} not fetched; {}",
                    count(self.remote, "picture", "pictures"),
                    pick(self.remote, "a remote address", "remote addresses"),
                    was(self.remote),
                    listed_says(listed.remote, listed.remote_cut, "")
                ),
                LossReason::NotImplemented,
            );
        }
        if self.local > 0 {
            l.info(
                &self.place(7),
                format!(
                    "{} {} not read; {}",
                    local_where(
                        self.local,
                        self.local_root,
                        ("picture", "pictures"),
                        (
                            "at an address relative to the page or on the machine that saved it",
                            "at addresses relative to the page or on the machine that saved it"
                        )
                    ),
                    is(self.local),
                    listed_says(listed.local, listed.local_cut, " as written")
                ),
                LossReason::NotImplemented,
            );
        }
        if self.no_address > 0 {
            l.info(
                PICTURES,
                format!(
                    "{} no address (no src or srcset; lazy loading attributes such as data-src \
                     are not read); {} alt text is kept",
                    count(self.no_address, "picture has", "pictures have"),
                    its(self.no_address)
                ),
                LossReason::NotImplemented,
            );
        }
        if self.no_base > 0 {
            l.info(
                PICTURES,
                format!(
                    "{} relative to a base address that was not used; where {} is not \
                     known, {} alt text is kept",
                    count(self.no_base, "picture is", "pictures are"),
                    pick(self.no_base, "it is", "they are"),
                    its(self.no_base)
                ),
                LossReason::Limit,
            );
        }
        if self.unusable > 0 || self.broken > 0 {
            // One loss, each reason in its own clause with its own count.
            let mut what = Vec::new();
            if self.unusable > 0 {
                what.push(format!(
                    "{} be used: the address names no picture to fetch (a scheme other than \
                     http, https or file, such as about:, blob: or mailto:), holds login details \
                     in its path or names an invalid host",
                    count(self.unusable, "picture cannot", "pictures cannot")
                ));
            }
            if self.broken > 0 {
                what.push(format!(
                    "{} be drawn: {} own header gives a size of 0",
                    count(self.broken, "picture cannot", "pictures cannot"),
                    its(self.broken)
                ));
            }
            let all = self.unusable.saturating_add(self.broken);
            l.info(
                PICTURES,
                format!("{}; {} alt text is kept", what.join("; "), its(all)),
                LossReason::Unsupported,
            );
        }
        self.code_losses(l);
        if let Some(max) = self.unpacked {
            l.info(
                &self.place(4),
                format!(
                    "the pictures reached the limit of {max} unpacked bytes; {} not \
                     extracted, {} alt text is kept",
                    count(self.unpacked_left, "picture was", "pictures were"),
                    its(self.unpacked_left)
                ),
                LossReason::Limit,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The type the pipeline and the mail reader give the bytes when they are declared `kind`.
    fn detected(bytes: &[u8], kind: Kind) -> Option<&'static str> {
        rezzer_detect::confirmed_picture_type(bytes)
            .or_else(|| rezzer_detect::confirmed_declared_type(kind.mime(), bytes))
    }

    /// Asserts that `pictureinfo`, this crate and `rezzer-detect` type the bytes alike.
    fn agree(what: &str, bytes: &[u8]) -> Option<Kind> {
        let sniffed = pictureinfo::sniff(bytes);
        assert_eq!(picture_type(bytes), sniffed, "{what}");
        for kind in Kind::ALL {
            let want = sniffed.filter(|s| {
                // The four types that need no declaration, else the declared type itself.
                matches!(s, Kind::Png | Kind::Jpeg | Kind::Gif | Kind::WebP) || *s == kind
            });
            let want = want.map(Kind::mime);
            assert_eq!(detected(bytes, kind), want, "{what} as {kind:?}");
        }
        sniffed
    }

    /// A picture of 32,736 by 20 pixels with bars all over it, as PNG.
    fn long_png() -> Vec<u8> {
        let (w, h) = (32_736u32, 20u32);
        let bars: Vec<u8> = (0..w * h)
            .map(|i| if (i % w) % 40 < 4 { 0 } else { 255 })
            .collect();
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(png::ColorType::Grayscale);
        e.set_depth(png::BitDepth::Eight);
        let mut writer = e.write_header().expect("header");
        writer.write_image_data(&bars).expect("pixels");
        writer.finish().expect("end");
        out
    }

    /// When the time for the parts of very long pictures is used up, the pictures are scanned as
    /// a whole, one loss names them, and what the read gives is not kept.
    #[test]
    fn parts_left_out_are_one_loss_with_the_pictures() {
        let budget = Budget::new(rezzer_limits::Limits::default());
        let caps = Caps::default();
        let mut p = Pictures::new(None, &caps, &budget, "", false, 1);
        let mut clock = codes::ScanClock::new(budget.limits().max_time, budget.elapsed());
        let (pool, png) = (clock.parts(), long_png());
        p.scan_clock = Some(clock);
        p.scan_codes(0, "image/png", &png);
        let left = p.scan_clock.expect("a clock").parts();
        assert!(left < pool, "what the parts take is noted");
        clock.spent_on_parts(pool);
        p.scan_clock = Some(clock);
        for n in [1, 2] {
            let note = p.scan_codes(0, "image/png", &png);
            assert!(note.stop.is_none() && note.parts_left_out, "{note:?}");
            p.scans.push(note);
            p.first_note.push(Some(n));
        }
        assert!(budget.time_stopped());
        let mut l = Losses::new("");
        p.code_losses(&mut l);
        let told = format!("{l:?}");
        assert_eq!(told.matches("very long pictures (").count(), 1, "{told}");
        assert!(
            told.contains("2 very long pictures (pictures 1, 2)"),
            "{told}"
        );
        assert!(told.contains("shorter parts was used up"), "{told}");
    }

    #[test]
    fn the_three_picture_checks_agree_on_the_corpus() {
        let png: [&[u8]; 5] = [
            include_bytes!("../../../tests/corpus/vision/diag1.png"),
            include_bytes!("../../../tests/corpus/vision/diag2.png"),
            include_bytes!("../../../tests/corpus/vision/diag3.png"),
            include_bytes!("../../../tests/corpus/vision/test1.png"),
            include_bytes!("../../../tests/corpus/vision/test2.png"),
        ];
        for bytes in png {
            assert_eq!(agree("corpus png", bytes), Some(Kind::Png));
        }
        // Every part of a web archive with a PNG and of a mail with a GIF.
        let messages: [(&str, &[u8], &[Kind]); 2] = [
            (
                "mhtml",
                include_bytes!("../../../tests/corpus/html/python-pep-758.mhtml"),
                &[Kind::Png],
            ),
            (
                "eml",
                include_bytes!("../../../tests/corpus/mail/eml-cpython-msg07-gif-attachment.eml"),
                &[Kind::Gif],
            ),
        ];
        for (what, bytes, want) in messages {
            let message = mimeparts::parse(bytes, &mimeparts::Caps::default()).unwrap();
            let kinds: Vec<Kind> = message
                .parts
                .iter()
                .filter_map(|p| agree(&format!("{what} part {}", p.id), p.bytes()?))
                .collect();
            assert_eq!(kinds, want, "{what}");
            assert_eq!(agree(what, bytes), None);
        }
    }

    #[test]
    fn the_three_picture_checks_agree_on_each_kind() {
        for (bytes, kind) in SIGNATURES {
            assert_eq!(agree("built", bytes), Some(kind));
        }
    }

    /// Every form of a signature, at least one for each kind
    /// ([`the_signatures_name_every_kind`]).
    const SIGNATURES: [(&[u8], Kind); 12] = [
        (b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0", Kind::Png),
        (&[0xff, 0xd8, 0xff, 0xe0, 0, 2], Kind::Jpeg),
        (b"GIF89a\x04\0\x04\0\0\0\0;", Kind::Gif),
        (b"GIF87a\x04\0\x04\0\0\0\0;", Kind::Gif),
        (b"RIFF\x10\0\0\0WEBPVP8 \0\0", Kind::WebP),
        (b"\0\0\0\x14ftypavif\0\0\0\0mif1", Kind::Avif),
        (b"\0\0\0\x14ftypavis\0\0\0\0msf1", Kind::Avif),
        (&[0xff, 0x0a, 0, 0], Kind::JpegXl),
        (b"\0\0\0\x0cJXL \r\n\x87\n", Kind::JpegXl),
        (b"BM\x46\0\0\0\0\0\0\0\x36\0\0\0", Kind::Bmp),
        (&[0, 0, 1, 0, 1, 0], Kind::Ico),
        (b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>", Kind::Svg),
    ];

    #[test]
    fn the_signatures_name_every_kind() {
        for kind in Kind::ALL {
            assert!(SIGNATURES.iter().any(|&(_, k)| k == kind), "{kind:?}");
        }
    }

    /// Bytes an SVG reader may read as UTF-16 or UTF-32 must never become a picture, as they
    /// would be written uncleaned. No signature starts as such text does, so `picture_type`
    /// needs no check of its own: every start of wide text is laid over every signature.
    #[test]
    fn no_picture_signature_is_wide_text() {
        use crate::sniff::wide_text;
        let mut signatures: Vec<Vec<u8>> = SIGNATURES.iter().map(|(b, _)| b.to_vec()).collect();
        // A first box of 60 bytes, whose size starts as wide text does.
        signatures.push(b"\0\0\0\x3cftypavif\0\0\0\0mif1".to_vec());
        for b in &signatures {
            assert!(!wide_text(b), "{b:?}");
        }
        let marks: [&[u8]; 6] = [
            &[0xff, 0xfe],
            &[0xfe, 0xff],
            &[0, 0, 0xfe, 0xff],
            b"<\0",
            b"\0<",
            b"\0\0\0<",
        ];
        for mark in marks {
            assert!(wide_text(mark));
            for signature in &signatures {
                let mut b = signature.clone();
                b[..mark.len()].copy_from_slice(mark);
                // The bytes up to the fourth in every combination.
                let free = 4 - mark.len();
                for n in 0..1u32 << (8 * free) {
                    b[mark.len()..4].copy_from_slice(&n.to_le_bytes()[..free]);
                    assert!(!wide_text(&b) || picture_type(&b).is_none(), "{b:?}");
                }
            }
        }
    }

    #[test]
    fn a_bmp_needs_its_whole_file_header() {
        let head = b"BM\x46\0\0\0\0\0\0\0\x36\0\0\0";
        assert_eq!(head.len(), BMP_HEAD);
        assert_eq!(picture_type(head), Some(Kind::Bmp));
        assert_eq!(picture_type(&head[..BMP_HEAD - 1]), None);
    }

    #[test]
    fn a_jpeg_is_no_spacer_and_the_work_of_a_header_counts() {
        // A JPEG of 1 by 1 pixels: its header gives the size, which is not used here.
        let jpeg = b"\xff\xd8\xff\xc0\0\x0b\x08\0\x01\0\x01\x01\x01\x11\0";
        let size = pictureinfo::header(jpeg, Kind::Jpeg).map(|h| (h.width, h.height));
        assert_eq!(size, Some((1, 1)));
        assert!(!is_spacer(jpeg, Kind::Jpeg));
        // A GIF with 1,000 empty comment blocks before its end.
        let mut gif = b"GIF89a\x01\0\x01\0\0\0\0".to_vec();
        gif.extend(b"\x21\xfe\0".repeat(1000));
        let before = crate::work_steps();
        assert!(!is_spacer(&gif, Kind::Gif));
        if let (Some(before), Some(after)) = (before, crate::work_steps()) {
            assert!(after - before >= 2000, "{} steps", after - before);
        }
    }
}
