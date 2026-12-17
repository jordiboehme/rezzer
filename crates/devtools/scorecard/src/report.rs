// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The score of a set: its assertion files checked against the model JSON of its reads, per
//! file, per half and per class, and the regions of its reads per kind with the facts that
//! stand on them.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use rezzer_model::{Document, RegionKind};

use crate::check::{Place, RegionKindName, Verdict, check, kind_name};
use crate::doc::View;
use crate::facts::{Class, Written, parse};
use crate::split::{Half, half, key};

/// How many facts passed, of how many; and of those that did not, how many the read
/// contradicts (`wrong`) and how many it does not say (`missing`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub passed: u32,
    pub total: u32,
    pub wrong: u32,
    pub missing: u32,
}

/// The facts a class needs in a half before its share counts for a bar: below it one fact
/// moves the share by more than two points, so the summary writes "too few facts" instead.
pub const FLOOR: u32 = 50;

impl Counts {
    fn add(&mut self, verdict: Verdict) {
        self.total += 1;
        match verdict {
            Verdict::Held => self.passed += 1,
            Verdict::Wrong => self.wrong += 1,
            Verdict::Missing => self.missing += 1,
        }
    }

    fn sum(&mut self, other: Counts) {
        self.total += other.total;
        self.passed += other.passed;
        self.wrong += other.wrong;
        self.missing += other.missing;
    }
}

/// The score of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileScore {
    /// The path of its assertion file below the set.
    pub name: String,
    /// The place of its read among the reads of the set in the order of their paths, from 1:
    /// the `#n` a file is called by without names, in the report and in an error alike.
    pub number: usize,
    pub half: Half,
    pub classes: BTreeMap<Class, Counts>,
    /// The facts by where their text stands in the read.
    pub places: BTreeMap<Place, Counts>,
    /// The failing facts: the verdict, the line number in the assertion file and the line.
    pub failing: Vec<(Verdict, usize, String)>,
}

/// The read that is checked now, as its `#n`; 0 when none is. For the message of an internal
/// error, which must name no file and quote no text (see the binary's panic hook).
pub static CURRENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A self-test of the panic hook: with this variable set to `n`, the check panics at read
/// `#n` with a message that holds the read's path and text, as a slip in the code could.
const PANIC_AT: &str = "SCORECARD_PANIC_AT";

/// Checks `facts` against `doc`. A fact that stands more than once in the assertion file
/// counts once.
pub fn score_file(
    name: &str,
    number: usize,
    half: Half,
    facts: &[Written],
    doc: &Document,
) -> FileScore {
    let view = View::of(doc);
    let mut score = FileScore {
        name: name.to_string(),
        number,
        half,
        classes: BTreeMap::new(),
        places: BTreeMap::new(),
        failing: Vec::new(),
    };
    let mut seen: Vec<&crate::facts::Fact> = Vec::new();
    for written in facts {
        if seen.contains(&&written.fact) {
            continue;
        }
        seen.push(&written.fact);
        let outcome = check(&view, &written.fact);
        score
            .classes
            .entry(written.fact.class)
            .or_default()
            .add(outcome.verdict);
        score
            .places
            .entry(outcome.place)
            .or_default()
            .add(outcome.verdict);
        if !outcome.pass() {
            score
                .failing
                .push((outcome.verdict, written.number, written.line.clone()));
        }
    }
    score
}

/// Every region kind, in the order of the model.
const KINDS: [RegionKind; 14] = [
    RegionKind::HeaderBand,
    RegionKind::FooterBand,
    RegionKind::TitleBlock,
    RegionKind::Heading,
    RegionKind::Paragraph,
    RegionKind::List,
    RegionKind::Table,
    RegionKind::LabelValue,
    RegionKind::Totals,
    RegionKind::Figure,
    RegionKind::Code,
    RegionKind::Preformatted,
    RegionKind::FootnoteLegend,
    RegionKind::Spatial,
];

/// The score of a set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetScore {
    /// The files with an assertion file and a read, in the order of their paths.
    pub files: Vec<FileScore>,
    /// Assertion files whose read is missing, by half. Their facts are in no count, so a set
    /// with one of them is not whole: the tables carry the number and `scorecard.sh` fails.
    pub unread: BTreeMap<Half, usize>,
    /// Reads of the set, with or without an assertion file.
    pub reads: usize,
    /// The regions of every read of the set, by half and kind.
    pub regions: BTreeMap<(Half, &'static str), u32>,
}

/// The files under `dir` whose name ends with `ending`, as paths below `dir`, sorted.
fn files_under(dir: &Path, ending: &str) -> Result<BTreeSet<PathBuf>, String> {
    fn walk(
        root: &Path,
        dir: &Path,
        ending: &str,
        out: &mut BTreeSet<PathBuf>,
    ) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                walk(root, &path, ending, out)?;
            } else if kind.is_file() && path.to_string_lossy().ends_with(ending) {
                out.insert(path.strip_prefix(root).unwrap_or(&path).to_path_buf());
            }
        }
        Ok(())
    }
    let mut out = BTreeSet::new();
    // The folder is named: it is an argument of the caller, not a file of the set.
    walk(dir, dir, ending, &mut out).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(out)
}

/// `path` with `from` at its end replaced by `to`.
fn with_ending(path: &Path, from: &str, to: &str) -> PathBuf {
    let text = path.to_string_lossy();
    PathBuf::from(format!("{}{to}", text.strip_suffix(from).unwrap_or(&text)))
}

/// Scores the assertion files (`*.facts`) under `facts_dir` against the reads (`*.json`, the
/// model JSON) under `json_dir`: the facts of `a/b.pdf.facts` are checked on `a/b.pdf.json`.
/// With `names` an error names the file; without, only its place in the order of the paths.
pub fn score_set(facts_dir: &Path, json_dir: &Path, names: bool) -> Result<SetScore, String> {
    let facts = files_under(facts_dir, ".facts")?;
    let reads = files_under(json_dir, ".json")?;
    let mut score = SetScore {
        reads: reads.len(),
        ..SetScore::default()
    };
    for kind in KINDS {
        for h in Half::ALL {
            score.regions.insert((h, kind_name(kind)), 0);
        }
    }
    let label = |n: usize, path: &Path| {
        if names {
            path.display().to_string()
        } else {
            format!("#{}", n + 1)
        }
    };
    for h in Half::ALL {
        score.unread.insert(h, 0);
    }
    for (n, read) in reads.iter().enumerate() {
        CURRENT.store(n + 1, std::sync::atomic::Ordering::Relaxed);
        let failed = |what: &str, why: String| format!("{} {}: {why}", what, label(n, read));
        let text = std::fs::read_to_string(json_dir.join(read))
            .map_err(|e| failed("read", e.to_string()))?;
        // The reason of serde may quote the file's text: it is given only with names.
        let doc: Document = serde_json::from_str(&text).map_err(|e| {
            let why = if names {
                e.to_string()
            } else {
                format!("it is no model JSON (line {})", e.line())
            };
            failed("read", why)
        })?;
        if std::env::var(PANIC_AT).is_ok_and(|at| at == (n + 1).to_string()) {
            panic!("asked for at read {}: {text}", read.display());
        }
        let h = half(&key(read));
        for region in &doc.regions {
            *score
                .regions
                .entry((h, kind_name(region.kind)))
                .or_insert(0) += 1;
        }
        let own = with_ending(read, ".json", ".facts");
        if !facts.contains(&own) {
            continue;
        }
        let text = std::fs::read_to_string(facts_dir.join(&own))
            .map_err(|e| failed("assertion file", e.to_string()))?;
        let written = parse(&text).map_err(|why| failed("assertion file", why))?;
        score
            .files
            .push(score_file(&own.to_string_lossy(), n + 1, h, &written, &doc));
    }
    CURRENT.store(0, std::sync::atomic::Ordering::Relaxed);
    for unread in facts
        .iter()
        .filter(|f| !reads.contains(&with_ending(f, ".facts", ".json")))
    {
        *score.unread.entry(half(&key(unread))).or_insert(0) += 1;
    }
    Ok(score)
}

impl SetScore {
    /// The facts of the set by half and class; every class of every half has a line.
    pub fn totals(&self) -> BTreeMap<(Half, Class), Counts> {
        let mut totals = BTreeMap::new();
        for h in Half::ALL {
            for class in Class::ALL {
                totals.insert((h, class), Counts::default());
            }
        }
        for file in &self.files {
            for (class, counts) in &file.classes {
                totals
                    .entry((file.half, *class))
                    .or_insert_with(Counts::default)
                    .sum(*counts);
            }
        }
        totals
    }

    /// The facts of the set by half and by where their text stands.
    fn places(&self) -> BTreeMap<(Half, Place), Counts> {
        let mut places: BTreeMap<(Half, Place), Counts> = BTreeMap::new();
        for file in &self.files {
            for (place, counts) in &file.places {
                places.entry((file.half, *place)).or_default().sum(*counts);
            }
        }
        places
    }

    /// The report: per file and class `passed / total`, then the totals per half and class,
    /// the regions per half, and the assertion files with no read. With `names` each file is
    /// named and its failing facts are listed. Without, a file is `#n` by the order of the
    /// paths of all reads and no text of a fact or of a file is printed.
    pub fn report(&self, names: bool) -> String {
        let mut out = String::from("file\thalf\tclass\tpassed / total\n");
        for file in &self.files {
            let label = if names {
                file.name.clone()
            } else {
                format!("#{}", file.number)
            };
            for (class, c) in &file.classes {
                let _ = writeln!(
                    out,
                    "{label}\t{}\t{}\t{} / {}\twrong {}\tmissing {}",
                    file.half.name(),
                    class.name(),
                    c.passed,
                    c.total,
                    c.wrong,
                    c.missing
                );
            }
            if names {
                for (verdict, number, line) in &file.failing {
                    let word = match verdict {
                        Verdict::Wrong => "WRONG",
                        _ => "MISSING",
                    };
                    let _ = writeln!(out, "  {word} line {number}: {line}");
                }
            }
        }
        for ((h, class), c) in self.totals() {
            let _ = writeln!(
                out,
                "total\t{}\t{}\t{} / {}\twrong {}\tmissing {}",
                h.name(),
                class.name(),
                c.passed,
                c.total,
                c.wrong,
                c.missing
            );
        }
        for h in Half::ALL {
            let count = |want: bool| -> u32 {
                self.regions
                    .iter()
                    .filter(|((half, kind), _)| *half == h && (*kind == "spatial") == want)
                    .map(|(_, n)| *n)
                    .sum()
            };
            let (typed, spatial) = (count(false), count(true));
            let _ = writeln!(
                out,
                "regions\t{}\ttyped {typed} / {}, spatial {spatial}",
                h.name(),
                typed + spatial
            );
        }
        let _ = writeln!(out, "reads\t{}", self.reads);
        for h in Half::ALL {
            let _ = writeln!(
                out,
                "assertion files with no read\t{}\t{}",
                h.name(),
                self.unread.get(&h).copied().unwrap_or(0)
            );
        }
        out
    }

    /// The lines of the scorecard TSV: `set  half  class  passed  total  unread_files  wrong
    /// missing`. `unread_files` is the same on every line of a half: its assertion files with
    /// no read. It stays the sixth field, where `scorecard.sh` reads it.
    pub fn score_rows(&self, set: &str) -> String {
        let mut out = String::new();
        for ((h, class), c) in self.totals() {
            let _ = writeln!(
                out,
                "{set}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                h.name(),
                class.name(),
                c.passed,
                c.total,
                self.unread.get(&h).copied().unwrap_or(0),
                c.wrong,
                c.missing
            );
        }
        out
    }

    /// The lines of the regions TSV: `set  half  kind  regions  facts_passed  facts_total`.
    /// The facts of a kind are those whose text stands in a region of that kind; `(no
    /// region)` and `(not found)` hold the facts that stand in none.
    pub fn region_rows(&self, set: &str) -> String {
        let places = self.places();
        let mut out = String::new();
        for h in Half::ALL {
            let mut line = |name: &str, regions: u32, place: Place| {
                let c = places.get(&(h, place)).copied().unwrap_or_default();
                let _ = writeln!(
                    out,
                    "{set}\t{}\t{name}\t{regions}\t{}\t{}",
                    h.name(),
                    c.passed,
                    c.total
                );
            };
            for kind in KINDS {
                let name = kind_name(kind);
                let regions = self.regions.get(&(h, name)).copied().unwrap_or(0);
                line(name, regions, Place::Region(RegionKindName(name)));
            }
            line(Place::NoRegion.name(), 0, Place::NoRegion);
            line(Place::NotFound.name(), 0, Place::NotFound);
        }
        out
    }
}

/// The first line of the scorecard TSV.
pub const SCORE_HEAD: &str = "set\thalf\tclass\tpassed\ttotal\tunread_files\twrong\tmissing";

/// The first line of the regions TSV.
pub const REGION_HEAD: &str = "set\thalf\tkind\tregions\tfacts_passed\tfacts_total";

/// `passed / total` with the share in percent, or a dash for no facts.
fn share(passed: u64, total: u64) -> String {
    if total == 0 {
        "-".to_string()
    } else {
        format!(
            "{passed} / {total} ({:.1} %)",
            passed as f64 * 100.0 / total as f64
        )
    }
}

/// The share of a class in a half, or "too few facts" when it has fewer than [`FLOOR`]: such
/// a share counts for no bar.
fn class_share(passed: u64, total: u64) -> String {
    if total > 0 && total < u64::from(FLOOR) {
        format!("too few facts ({passed} / {total})")
    } else {
        share(passed, total)
    }
}

/// The fields of the lines of a TSV after its first line; a line with a number of fields
/// not in `fields` or a count that is no number is an error.
fn rows<'t>(tsv: &'t str, fields: &[usize]) -> Result<Vec<Vec<&'t str>>, String> {
    tsv.lines()
        .skip(1)
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let row: Vec<&str> = l.split('\t').collect();
            if fields.contains(&row.len()) && row[3..].iter().all(|n| n.parse::<u64>().is_ok()) {
                Ok(row)
            } else {
                Err(format!("not a line of {fields:?} fields with counts: {l}"))
            }
        })
        .collect()
}

/// What the facts of a set are worth, by its name and the other sets of the table: a set
/// `X-untagged` is read without the tags its truth comes from; its sister `X` is read with
/// them.
fn worth(set: &str, sets: &[&str]) -> &'static str {
    if set.ends_with("-untagged") {
        "lower bound"
    } else if sets.contains(&format!("{set}-untagged").as_str()) {
        "drift check (truth from Rezzer's own tagged read)"
    } else {
        ""
    }
}

/// The notes at the head of the summary, for a floor of `floor` facts per class and half.
pub fn notes(floor: u32) -> String {
    format!(
        "Facts that hold, of the facts checked, per set, half and class. `dev` files may be \
         named in a task; `held` files are held out.\n\n\
         How to read the sets:\n\n\
         - **drift check (truth from Rezzer's own tagged read)**: the truth of these sets was \
         made from Rezzer's read of the files with their tags. They hold by construction on \
         the day the truth is made. A lower number later shows that the tagged read moved. \
         They are no evidence that a read is right.\n\
         - **lower bound**: the same files read with their tags taken out, against that truth. \
         Text extraction is shared with the truth, and tag conventions that the layout does \
         not show count as failures. The numbers are a lower bound on structure, not a proof \
         of right values.\n\
         - Facts from invoice XML check that the data is present and that an item line is one \
         row. They do not check which label an amount stands with.\n\
         - `all` leaves out the `link` class: links come from annotations, not from layout.\n\
         - A class with fewer than {floor} facts in a half shows \"too few facts\": its share \
         counts for no bar. `all but link` still counts its facts.\n\
         - A set with assertion files that have no read is not whole: their facts are in no \
         count.\n\n"
    )
}

/// The Markdown summary of a scorecard TSV and its regions TSV, for the commit `title` names.
pub fn summary(title: &str, score_tsv: &str, regions_tsv: &str) -> Result<String, String> {
    let n = |s: &str| s.parse::<u64>().unwrap_or(0);
    let mut out = format!("# Scorecard of {title}\n\n");
    out.push_str(&notes(FLOOR));
    // set -> class -> half -> (passed, total)
    let mut sets: Vec<&str> = Vec::new();
    let mut score: BTreeMap<(&str, &str, &str), (u64, u64)> = BTreeMap::new();
    let mut unread: BTreeMap<(&str, &str), u64> = BTreeMap::new();
    // A table of before the verdicts has six fields; `wrong` and `missing` follow them.
    for row in rows(score_tsv, &[6, 8])? {
        if !sets.contains(&row[0]) {
            sets.push(row[0]);
        }
        score.insert((row[0], row[2], row[1]), (n(row[3]), n(row[4])));
        unread.insert((row[0], row[1]), n(row[5]));
    }
    out.push_str("| set | what it is | class | dev | held |\n|---|---|---|---:|---:|\n");
    for set in &sets {
        let what = worth(set, &sets);
        let (mut dev, mut held) = ((0, 0), (0, 0));
        for class in Class::ALL {
            let d = score
                .get(&(set, class.name(), "dev"))
                .copied()
                .unwrap_or((0, 0));
            let h = score
                .get(&(set, class.name(), "held"))
                .copied()
                .unwrap_or((0, 0));
            if class != Class::Link {
                dev = (dev.0 + d.0, dev.1 + d.1);
                held = (held.0 + h.0, held.1 + h.1);
            }
            if d.1 + h.1 > 0 {
                let _ = writeln!(
                    out,
                    "| {set} | {what} | {} | {} | {} |",
                    class.name(),
                    class_share(d.0, d.1),
                    class_share(h.0, h.1)
                );
            }
        }
        let _ = writeln!(
            out,
            "| {set} | {what} | **all but link** | {} | {} |",
            share(dev.0, dev.1),
            share(held.0, held.1)
        );
    }
    out.push_str("\n### Assertion files with no read\n\n| set | dev | held |\n|---|---:|---:|\n");
    for set in &sets {
        let of = |h: &str| unread.get(&(*set, h)).copied().unwrap_or(0);
        let _ = writeln!(out, "| {set} | {} | {} |", of("dev"), of("held"));
    }
    out.push_str(
        "\n## Regions\n\nRegions with a type, of all regions, and the regions kept as laid out \
         (`spatial`). Facts on typed regions: the facts whose text stands in a region with a \
         type, and how many of them hold.\n\n",
    );
    out.push_str(
        "| set | half | typed regions | spatial | facts on typed regions | facts on spatial \
         regions | facts with no region | facts whose text is not found |\n\
         |---|---|---:|---:|---:|---:|---:|---:|\n",
    );
    let region_rows = rows(regions_tsv, &[6])?;
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for row in &region_rows {
        if !seen.contains(&(row[0], row[1])) {
            seen.push((row[0], row[1]));
        }
    }
    for (set, h) in seen {
        let of = |want: &dyn Fn(&str) -> bool| {
            region_rows
                .iter()
                .filter(|r| r[0] == set && r[1] == h && want(r[2]))
                .fold((0, 0, 0), |sum, r| {
                    (sum.0 + n(r[3]), sum.1 + n(r[4]), sum.2 + n(r[5]))
                })
        };
        let typed = of(&|k| k != "spatial" && !k.starts_with('('));
        let spatial = of(&|k| k == "spatial");
        let none = of(&|k| k == Place::NoRegion.name());
        let lost = of(&|k| k == Place::NotFound.name());
        let all = typed.0 + spatial.0;
        let _ = writeln!(
            out,
            "| {set} | {h} | {} | {} | {} | {} | {} | {} |",
            share(typed.0, all),
            share(spatial.0, all),
            share(typed.1, typed.2),
            share(spatial.1, spatial.2),
            share(none.1, none.2),
            share(lost.1, lost.2)
        );
    }
    out.push_str("\n### Per kind\n\n| set | half | kind | regions | facts that hold |\n|---|---|---|---:|---:|\n");
    for row in &region_rows {
        if n(row[3]) + n(row[5]) > 0 {
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} |",
                row[0],
                row[1],
                row[2],
                row[3],
                share(n(row[4]), n(row[5]))
            );
        }
    }
    Ok(out)
}
/// One fact whose verdict differs between two scored folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactChange {
    pub set: String,
    pub file: String,
    /// The fact as its assertion file writes it.
    pub fact: String,
    pub before: Verdict,
    pub after: Verdict,
    /// Whether the allow file names it (a held fact that is missing now).
    pub allowed: bool,
}

/// Two scored folders compared fact by fact: every fact whose verdict changed, every fact of
/// one truth only, the lines of the allow and truth-change files that named nothing, and every
/// break of the bar. The bar holds when nothing broke.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bar {
    pub changed: Vec<FactChange>,
    /// Facts of one truth only that the truth-change file names, and lines of the allow and
    /// truth-change files that matched nothing: printed, no break.
    pub notes: Vec<String>,
    pub broken: Vec<String>,
    /// The named facts of one truth only, and how many of them are wrong (an added fact that
    /// is wrong after, a removed fact that was wrong before).
    pub truth_changes: usize,
    pub truth_wrong: usize,
    /// One line per watched fact (see [`bar`]): its baseline, its verdict before and after,
    /// and whether the read of its file changed.
    pub watched: Vec<String>,
}

/// set, half, class.
type Line = (String, String, String);
/// set, file, fact.
type Named = (String, String, String);
/// Per set and file: each fact line of its truth with its class.
type Truth = BTreeMap<(String, String), BTreeMap<String, String>>;

/// What one scored folder says: the counts per set, half and class; per set and file its half
/// and the verdict of every failing fact; and per set and file the facts of its truth with
/// their class.
#[derive(Default)]
struct Scored {
    counts: BTreeMap<Line, Counts>,
    files: BTreeMap<(String, String), (String, BTreeMap<String, Verdict>)>,
    truth: Truth,
}

/// The one file in `dir` whose name starts with `start` and ends with `end`.
fn the_file(dir: &Path, start: &str, end: &str) -> Result<PathBuf, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut found = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with(start) && name.ends_with(end) && path.is_file() {
            found.push(path);
        }
    }
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(format!("{}: no {start}*{end}", dir.display())),
        _ => Err(format!("{}: more than one {start}*{end}", dir.display())),
    }
}

/// The facts of the truth of `set` in a scored folder (`truth/<set>/`), per assertion file:
/// each distinct fact once, by the line that writes it first (as the check counts and names
/// it), with its class.
fn read_truth(dir: &Path, set: &str) -> Result<Truth, String> {
    let root = dir.join("truth").join(set);
    if !root.is_dir() {
        return Err(format!(
            "{}: no truth of the set {set}; the folder must hold its truth",
            dir.display()
        ));
    }
    let mut out = BTreeMap::new();
    for file in files_under(&root, ".facts")? {
        let path = root.join(&file);
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let written = parse(&text).map_err(|why| format!("{}: {why}", path.display()))?;
        let mut seen: Vec<&crate::facts::Fact> = Vec::new();
        let mut facts = BTreeMap::new();
        for w in &written {
            if seen.contains(&&w.fact) {
                continue;
            }
            seen.push(&w.fact);
            facts.insert(w.line.clone(), w.fact.class.name().to_string());
        }
        out.insert(
            (set.to_string(), file.to_string_lossy().into_owned()),
            facts,
        );
    }
    Ok(out)
}

/// Reads the scorecard table, the `check-<set>.txt` files and the truth of a scored folder.
/// What it cannot read for sure (a table of six fields, a failing fact with no verdict or not
/// in the truth, one fact line twice for one file, a file without its name, no truth) is an
/// error, never a held fact.
fn read_scored(dir: &Path) -> Result<Scored, String> {
    let mut scored = Scored::default();
    let tsv = the_file(dir, "scorecard-", ".tsv")?;
    let text = std::fs::read_to_string(&tsv).map_err(|e| format!("{}: {e}", tsv.display()))?;
    for row in rows(&text, &[8]).map_err(|why| format!("{}: {why}", tsv.display()))? {
        let n = |k: usize| row[k].parse::<u32>().unwrap_or(0);
        let counts = Counts {
            passed: n(3),
            total: n(4),
            wrong: n(6),
            missing: n(7),
        };
        let key = (row[0].to_string(), row[1].to_string(), row[2].to_string());
        scored.counts.entry(key).or_default().sum(counts);
    }
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut checks: Vec<PathBuf> = Vec::new();
    for entry in entries {
        checks.push(entry.map_err(|e| format!("{}: {e}", dir.display()))?.path());
    }
    checks.sort();
    for path in checks {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let Some(set) = name
            .strip_prefix("check-")
            .and_then(|n| n.strip_suffix(".txt"))
        else {
            continue;
        };
        let truth = read_truth(dir, set)?;
        let at = |line: usize| format!("{} line {}", path.display(), line + 1);
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut current: Option<(String, String)> = None;
        // set, file, class -> the facts the check scored.
        let mut scored_facts: BTreeMap<(String, String, String), usize> = BTreeMap::new();
        for (k, line) in text.lines().enumerate() {
            if let Some(rest) = line.strip_prefix("  ") {
                let (verdict, rest) = if let Some(rest) = rest.strip_prefix("WRONG line ") {
                    (Verdict::Wrong, rest)
                } else if let Some(rest) = rest.strip_prefix("MISSING line ") {
                    (Verdict::Missing, rest)
                } else {
                    return Err(format!("{}: a failing fact with no verdict", at(k)));
                };
                let fact = rest
                    .split_once(": ")
                    .map(|(_, fact)| fact.to_string())
                    .ok_or_else(|| format!("{}: no fact", at(k)))?;
                let key = current
                    .clone()
                    .ok_or_else(|| format!("{}: a fact before its file", at(k)))?;
                if !truth.get(&key).is_some_and(|t| t.contains_key(&fact)) {
                    return Err(format!(
                        "{}: a failing fact that is not in the truth",
                        at(k)
                    ));
                }
                let file = scored.files.get_mut(&key).expect("the file was added");
                if file.1.insert(fact, verdict).is_some() {
                    return Err(format!("{}: the same fact twice for one file", at(k)));
                }
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            match fields[0] {
                "file" | "total" | "regions" | "reads" | "assertion files with no read" => {
                    current = None;
                }
                file if file.ends_with(".facts") && fields.len() >= 3 => {
                    let key = (set.to_string(), file.to_string());
                    scored
                        .files
                        .entry(key.clone())
                        .or_insert_with(|| (fields[1].to_string(), BTreeMap::new()));
                    let total = fields
                        .get(3)
                        .and_then(|f| f.split_once(" / "))
                        .and_then(|(_, t)| t.parse::<usize>().ok())
                        .ok_or_else(|| format!("{}: no passed / total", at(k)))?;
                    *scored_facts
                        .entry((key.0.clone(), key.1.clone(), fields[2].to_string()))
                        .or_default() += total;
                    current = Some(key);
                }
                _ => return Err(format!("{}: not a line of a check with names", at(k))),
            }
        }
        // Every file with a read: the check scored, per class, as many facts as the truth
        // holds. Else a fact of the truth that was never scored would count as held.
        let read: Vec<(String, String)> = scored
            .files
            .keys()
            .filter(|(s, _)| s == set)
            .cloned()
            .collect();
        for key in read {
            let file = &key.1;
            let mut want: BTreeMap<&str, usize> = BTreeMap::new();
            for class in truth.get(&key).into_iter().flat_map(|t| t.values()) {
                *want.entry(class).or_default() += 1;
            }
            let classes: BTreeSet<&str> = want
                .keys()
                .copied()
                .chain(
                    scored_facts
                        .keys()
                        .filter(|(s, f, _)| s == set && f == file)
                        .map(|(_, _, c)| c.as_str()),
                )
                .collect();
            for class in classes {
                let got = scored_facts
                    .get(&(set.to_string(), file.clone(), class.to_string()))
                    .copied()
                    .unwrap_or(0);
                let has = want.get(class).copied().unwrap_or(0);
                if got != has {
                    return Err(format!(
                        "{}: {file} {class}: the check scored {got} facts, the truth has {has}",
                        dir.display()
                    ));
                }
            }
        }
        scored.truth.extend(truth);
    }
    Ok(scored)
}

/// The facts a list file names: lines `set  file  fact  reason`, tab-separated; a line that
/// starts with `#` and an empty line are skipped. A line without a reason is an error.
fn read_named(path: &str) -> Result<BTreeSet<Named>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let mut named = BTreeSet::new();
    for (k, line) in text.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split('\t').collect::<Vec<_>>().as_slice() {
            [set, file, fact, reason] if !reason.trim().is_empty() => {
                named.insert((set.to_string(), file.to_string(), fact.to_string()));
            }
            _ => {
                return Err(format!(
                    "{path} line {}: not set, file, fact and reason, tab-separated",
                    k + 1
                ));
            }
        }
    }
    Ok(named)
}

/// Compares the scored folder `after` with `before`, both scored with the same tool, fact by
/// fact. Each folder holds its truth (`truth/<set>/`); a fact of the truth that the
/// `check-<set>.txt` of a file with a read does not list is held, and a fact that is not in a
/// folder's truth is never held there.
///
/// The bar breaks when a set, half and class has more wrong facts, fewer passed facts or
/// another total, when a fact is wrong now and was not, when a held fact is not held now, when
/// a file has a read on one side only, and when the truths differ in a fact that the
/// truth-change file (`truth_change`) does not name. A named fact of one truth only is left
/// out of the counts it stands in and listed. An allowed fact (`allow`) may go from held to
/// missing, and the drop of passed facts it makes is no break; to wrong it still breaks. Both
/// files have lines `set  file  fact  reason` (see [`read_named`]); their lines that match
/// nothing are listed. A set of one folder only is an error.
pub fn bar(
    before: &Path,
    after: &Path,
    allow: Option<&str>,
    truth_change: Option<&str>,
    watch: Option<&str>,
) -> Result<Bar, String> {
    let allowed = allow.map(read_named).transpose()?.unwrap_or_default();
    let changes = truth_change
        .map(read_named)
        .transpose()?
        .unwrap_or_default();
    let (old, new) = (read_scored(before)?, read_scored(after)?);
    let mut out = Bar::default();
    if let Some(watch) = watch {
        watch_facts(&mut out, watch, (before, &old), (after, &new))?;
    }
    let sets = |s: &Scored| -> BTreeSet<String> {
        s.counts
            .keys()
            .map(|k| k.0.clone())
            .chain(s.files.keys().map(|k| k.0.clone()))
            .chain(s.truth.keys().map(|k| k.0.clone()))
            .collect()
    };
    let (old_sets, new_sets) = (sets(&old), sets(&new));
    if let Some(set) = old_sets.symmetric_difference(&new_sets).next() {
        return Err(format!("the set {set} is scored on one side only"));
    }
    let (mut used_allow, mut used_change) = (BTreeSet::new(), BTreeSet::new());
    // set, half, class -> the passed facts an allowed change took.
    let mut excused: BTreeMap<Line, u32> = BTreeMap::new();
    // The counts of the facts of one truth only, per side: they are taken out of the counts.
    let (mut gone, mut come): (BTreeMap<Line, Counts>, BTreeMap<Line, Counts>) = Default::default();
    let empty = BTreeMap::new();
    let files: BTreeSet<&(String, String)> = old
        .files
        .keys()
        .chain(new.files.keys())
        .chain(old.truth.keys())
        .chain(new.truth.keys())
        .collect();
    for key in files {
        let (set, file) = key;
        let (was_truth, now_truth) = (
            old.truth.get(key).unwrap_or(&empty),
            new.truth.get(key).unwrap_or(&empty),
        );
        let (was_read, now_read) = (old.files.get(key), new.files.get(key));
        if was_read.is_some() != now_read.is_some() {
            out.broken
                .push(format!("{set}\t{file}\thas a read on one side only"));
        }
        let verdict = |read: Option<&(String, BTreeMap<String, Verdict>)>, fact: &String| {
            read.map(|(_, failing)| failing.get(fact).copied().unwrap_or(Verdict::Held))
        };
        let facts: BTreeSet<&String> = was_truth.keys().chain(now_truth.keys()).collect();
        for fact in facts {
            let id = (set.clone(), file.clone(), fact.clone());
            let (b, a) = (verdict(was_read, fact), verdict(now_read, fact));
            let (in_old, in_new) = (was_truth.get(fact), now_truth.get(fact));
            match (in_old, in_new) {
                (Some(class), None) | (None, Some(class)) => {
                    let removed = in_new.is_none();
                    let (word, read, v) = if removed {
                        ("removed", was_read, b)
                    } else {
                        ("added", now_read, a)
                    };
                    if !changes.contains(&id) {
                        let side = if removed { "removed from" } else { "added to" };
                        out.broken.push(format!(
                            "{set}\t{file}\t{side} the truth, not named\t{fact}"
                        ));
                        continue;
                    }
                    used_change.insert(id);
                    out.truth_changes += 1;
                    out.truth_wrong += usize::from(v == Some(Verdict::Wrong));
                    let state = match v {
                        Some(v) => format!(
                            "{}, {} {}",
                            word,
                            if removed { "was" } else { "is" },
                            v.name()
                        ),
                        None => format!("{word}, no read"),
                    };
                    out.notes.push(format!("{set}\t{file}\t{state}\t{fact}"));
                    if let (Some((half, _)), Some(v)) = (read, v) {
                        let line = (set.clone(), half.clone(), class.clone());
                        let side = if removed { &mut gone } else { &mut come };
                        side.entry(line).or_default().add(v);
                    }
                }
                (Some(_), Some(class)) => {
                    let (Some(b), Some(a)) = (b, a) else {
                        continue;
                    };
                    if a == b {
                        continue;
                    }
                    if a == Verdict::Wrong {
                        out.broken.push(format!("{set}\t{file}\tnew WRONG\t{fact}"));
                    }
                    let mut ok = false;
                    if b == Verdict::Held {
                        if a == Verdict::Missing && allowed.contains(&id) {
                            ok = true;
                            used_allow.insert(id.clone());
                            let half = was_read.map(|r| r.0.clone()).unwrap_or_default();
                            *excused
                                .entry((set.clone(), half, class.clone()))
                                .or_default() += 1;
                        } else {
                            out.broken
                                .push(format!("{set}\t{file}\theld fact now {}\t{fact}", a.name()));
                        }
                    }
                    out.changed.push(FactChange {
                        set: set.clone(),
                        file: file.clone(),
                        fact: fact.clone(),
                        before: b,
                        after: a,
                        allowed: ok,
                    });
                }
                (None, None) => {}
            }
        }
    }
    for (what, list, used) in [
        ("unused allow", &allowed, &used_allow),
        ("unused truth change", &changes, &used_change),
    ] {
        for (set, file, fact) in list.difference(used) {
            out.notes.push(format!("{what}\t{set}\t{file}\t{fact}"));
        }
    }
    let lines: BTreeSet<&Line> = old.counts.keys().chain(new.counts.keys()).collect();
    for key in lines {
        let (set, half, class) = key;
        let less = |c: Counts, by: Option<&Counts>| {
            let by = by.copied().unwrap_or_default();
            Counts {
                passed: c.passed.saturating_sub(by.passed),
                total: c.total.saturating_sub(by.total),
                wrong: c.wrong.saturating_sub(by.wrong),
                missing: c.missing.saturating_sub(by.missing),
            }
        };
        let b = less(
            old.counts.get(key).copied().unwrap_or_default(),
            gone.get(key),
        );
        let a = less(
            new.counts.get(key).copied().unwrap_or_default(),
            come.get(key),
        );
        if a.total != b.total {
            out.broken.push(format!(
                "{set}\t{half}\t{class}\ttotal changed from {} to {}",
                b.total, a.total
            ));
        }
        if a.wrong > b.wrong {
            out.broken.push(format!(
                "{set}\t{half}\t{class}\twrong count rose from {} to {}",
                b.wrong, a.wrong
            ));
        }
        let excuse = excused.get(key).copied().unwrap_or(0);
        if a.passed + excuse < b.passed {
            out.broken.push(format!(
                "{set}\t{half}\t{class}\tpassed count dropped from {} to {}",
                b.passed, a.passed
            ));
        }
    }
    Ok(out)
}

/// The folder of the reads a scored folder was checked on: its `dump/`, or for a rescored
/// folder the reads its `rescore.txt` names (`reads <path>` at the end of its line).
fn reads_of(dir: &Path) -> Result<PathBuf, String> {
    let dump = dir.join("dump");
    if dump.is_dir() {
        return Ok(dump);
    }
    let note = dir.join("rescore.txt");
    let text = std::fs::read_to_string(&note).map_err(|_| {
        format!(
            "{}: no dump/ and no rescore.txt; a watch needs the reads",
            dir.display()
        )
    })?;
    text.lines()
        .find_map(|l| {
            l.rsplit_once(", reads ")
                .map(|(_, r)| PathBuf::from(r.trim()))
        })
        .filter(|r| r.is_dir())
        .ok_or_else(|| format!("{}: rescore.txt names no folder of reads", note.display()))
}

/// The watched facts of a watch file: lines `set  file  fact  baseline  reason`,
/// tab-separated, the baseline a verdict name and the reason why the fact is watched at it;
/// `#` lines and empty lines are skipped.
fn read_watch(path: &str) -> Result<Vec<(Named, Verdict)>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let mut out = Vec::new();
    for (k, line) in text.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let verdict = |name: &str| {
            [Verdict::Held, Verdict::Missing, Verdict::Wrong]
                .into_iter()
                .find(|v| v.name() == name)
        };
        match line.split('\t').collect::<Vec<_>>().as_slice() {
            [set, file, fact, base, reason]
                if verdict(base).is_some() && !reason.trim().is_empty() =>
            {
                out.push((
                    (set.to_string(), file.to_string(), fact.to_string()),
                    verdict(base).expect("checked"),
                ))
            }
            _ => {
                return Err(format!(
                    "{path} line {}: not set, file, fact, a baseline verdict and a reason, \
                     tab-separated",
                    k + 1
                ));
            }
        }
    }
    Ok(out)
}

/// The one fact a line writes, when it writes one.
fn fact_of(line: &str) -> Option<crate::facts::Fact> {
    match parse(line).ok()?.as_mut_slice() {
        [one] => Some(one.fact.clone()),
        _ => None,
    }
}

/// The verdict of a fact in a scored folder: none when its truth does not hold it or its file
/// has no read; else what the check file lists, held when it lists nothing. The fact is found
/// by what it says, not by how its line is written: a truth that writes the same fact in
/// another line (other white space, a soft hyphen as a hyphen) still holds it.
fn verdict_in(scored: &Scored, (set, file, fact): &Named) -> Option<Verdict> {
    let key = (set.clone(), file.clone());
    let lines = scored.truth.get(&key)?;
    let line = if lines.contains_key(fact) {
        fact.clone()
    } else {
        // A word broken by a soft hyphen is the same fact as the word with a hyphen.
        let wanted = fact_of(fact)?.soft_as("-");
        lines
            .keys()
            .find(|l| fact_of(l).map(|f| f.soft_as("-")).as_ref() == Some(&wanted))?
            .clone()
    };
    let (_, failing) = scored.files.get(&key)?;
    Some(failing.get(&line).copied().unwrap_or(Verdict::Held))
}

/// The watch of [`bar`]: each watched fact with its baseline, its verdict in both folders and
/// whether the read of its file is the same in both. A watched fact whose verdict after is not
/// its baseline breaks the bar, whatever moved it (the read, the check or the truth), and so
/// does one that the truth after does not hold: a watched fact leaves its baseline only when
/// the watch file is changed on purpose. A fact that keeps its baseline never breaks, also
/// when the read of its file changed.
fn watch_facts(
    out: &mut Bar,
    path: &str,
    (before, old): (&Path, &Scored),
    (after, new): (&Path, &Scored),
) -> Result<(), String> {
    let watched = read_watch(path)?;
    let (was_reads, now_reads) = (reads_of(before)?, reads_of(after)?);
    for (named, base) in watched {
        let (set, file, fact) = &named;
        let read = Path::new(set).join(with_ending(Path::new(file), ".facts", ".json"));
        let bytes = |dir: &Path| {
            std::fs::read(dir.join(&read))
                .map_err(|e| format!("{}: {e}", dir.join(&read).display()))
        };
        let same = bytes(&was_reads)? == bytes(&now_reads)?;
        let name = |v: Option<Verdict>| v.map_or("none", Verdict::name);
        let (b, a) = (verdict_in(old, &named), verdict_in(new, &named));
        out.watched.push(format!(
            "watch\t{set}\t{file}\t{}\t{} -> {}\t{}\t{fact}",
            base.name(),
            name(b),
            name(a),
            if same { "same read" } else { "reader change" }
        ));
        match a {
            None => out.broken.push(format!(
                "{set}\t{file}\twatched fact is not in the truth after\t{fact}"
            )),
            Some(v) if v != base => out.broken.push(format!(
                "{set}\t{file}\twatched fact left {} with {}\t{fact}",
                base.name(),
                if same {
                    "the same read"
                } else {
                    "a changed read"
                }
            )),
            Some(_) => {}
        }
    }
    Ok(())
}
