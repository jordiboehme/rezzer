// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `scorecard` binary: the check of a set with and without `--names`, the tables it
//! writes, the trace and the summary. All text is invented.

mod common;

use std::path::Path;
use std::process::{Command, Output};

use common::*;

/// Runs the binary with `args`.
fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_scorecard"))
        .args(args)
        .output()
        .expect("the binary runs")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Everything the run printed.
fn printed(out: &Output) -> String {
    format!("{}{}", text(&out.stdout), text(&out.stderr))
}

/// A set of two files: the assertion files under `facts`, the reads under `json`.
fn write_set(root: &Path) {
    let first = document(
        vec![
            table("p1:t1", 0, &[&["Geheimnummer", "4711"]]),
            paragraph("p1:b1", "Vertraulicher Absatz"),
        ],
        vec![
            region("p1:t1", "label_value", "rule", "pdf.strips"),
            region("p1:b1", "spatial", "unsure", "pdf.spatial"),
        ],
        Vec::new(),
    );
    let second = doc(vec![paragraph("p1:b1", "Anderer Text")]);
    let files = [
        (
            "json/Privatbrief.pdf.json",
            serde_json::to_string(&first).unwrap(),
        ),
        (
            "json/ordner/Zweitbrief.pdf.json",
            serde_json::to_string(&second).unwrap(),
        ),
        // A read with no assertion file: its regions still count.
        (
            "json/Drittbrief.pdf.json",
            serde_json::to_string(&first).unwrap(),
        ),
        (
            "facts/Privatbrief.pdf.facts",
            "# Kommentar\npair: Geheimnummer == 4711 [pair]\npair: Geheimnummer == 0815 [pair]\n\
             text: Vertraulicher Absatz [text]\n"
                .to_string(),
        ),
        (
            "facts/ordner/Zweitbrief.pdf.facts",
            "text: Fehlender Wortlaut [text]\n".to_string(),
        ),
        // An assertion file with no read.
        (
            "facts/Viertbrief.pdf.facts",
            "text: Nie gelesen [text]\n".to_string(),
        ),
    ];
    for (path, content) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
}

/// Texts of the facts and names of the files of [`write_set`].
const PRIVATE: [&str; 11] = [
    "Geheimnummer",
    "4711",
    "0815",
    "Vertraulicher",
    "Fehlender",
    "Wortlaut",
    "Kommentar",
    "Privatbrief",
    "Zweitbrief",
    "Viertbrief",
    "ordner",
];

#[test]
fn without_names_the_check_prints_counts_only() {
    let dir = tempfile::tempdir().unwrap();
    write_set(dir.path());
    let facts = dir.path().join("facts");
    let json = dir.path().join("json");
    let out = run(&["check", facts.to_str().unwrap(), json.to_str().unwrap()]);
    assert!(out.status.success(), "{}", printed(&out));
    let all = printed(&out);
    for word in PRIVATE {
        assert!(!all.contains(word), "{word} in:\n{all}");
    }
    // The counts are there, per file by its number and in all.
    let stdout = text(&out.stdout);
    let half_of = |name: &str| text(&run(&["half", name]).stdout).trim().to_string();
    // The reads in the order of their paths: Drittbrief, Privatbrief, ordner/Zweitbrief; the
    // first has no assertion file. A file keeps the number of its read: #2 and #3.
    let first = half_of("Privatbrief.pdf.json");
    let second = half_of("ordner");
    assert!(
        stdout.contains(&format!("#2\t{first}\tpair\t1 / 2\twrong 1\tmissing 0\n")),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("#2\t{first}\ttext\t1 / 1\twrong 0\tmissing 0\n")),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("#3\t{second}\ttext\t0 / 1\twrong 1\tmissing 0\n")),
        "{stdout}"
    );
    assert!(stdout.contains("reads\t3\n"), "{stdout}");
    assert!(
        stdout.contains(&format!(
            "assertion files with no read\t{}\t1\n",
            half_of("Viertbrief.pdf.facts")
        )),
        "{stdout}"
    );
    assert!(
        !stdout.contains("WRONG") && !stdout.contains("MISSING"),
        "{stdout}"
    );
}

#[test]
fn with_names_the_check_names_files_and_failing_facts() {
    let dir = tempfile::tempdir().unwrap();
    write_set(dir.path());
    let facts = dir.path().join("facts");
    let json = dir.path().join("json");
    let out = run(&[
        "check",
        "--names",
        facts.to_str().unwrap(),
        json.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", printed(&out));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("Privatbrief.pdf.facts\t"), "{stdout}");
    assert!(
        stdout.contains("  WRONG line 3: pair: Geheimnummer == 0815 [pair]\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("  WRONG line 1: text: Fehlender Wortlaut [text]\n"),
        "{stdout}"
    );
    // A fact that holds is not listed.
    assert!(!stdout.contains("= 4711"), "{stdout}");
}

#[test]
fn an_error_without_names_names_no_file_and_no_text() {
    let dir = tempfile::tempdir().unwrap();
    write_set(dir.path());
    let facts = dir.path().join("facts");
    let json = dir.path().join("json");
    std::fs::write(
        facts.join("Privatbrief.pdf.facts"),
        "pair: Geheimnummer 4711 [pair]\n",
    )
    .unwrap();
    let out = run(&["check", facts.to_str().unwrap(), json.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    let all = printed(&out);
    assert!(all.contains("assertion file #2: line 1: "), "{all}");
    for word in PRIVATE {
        assert!(!all.contains(word), "{word} in:\n{all}");
    }
    // A read that is no model JSON.
    std::fs::write(json.join("Drittbrief.pdf.json"), "{\"Geheimnummer\": 4711}").unwrap();
    let out = run(&["check", facts.to_str().unwrap(), json.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    let all = printed(&out);
    assert!(all.contains("read #1: it is no model JSON"), "{all}");
    for word in PRIVATE {
        assert!(!all.contains(word), "{word} in:\n{all}");
    }
}

#[test]
fn the_tables_hold_every_half_class_and_kind() {
    let dir = tempfile::tempdir().unwrap();
    write_set(dir.path());
    let at = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
    for set in ["erste", "zweite"] {
        let out = run(&[
            "check",
            "--set",
            set,
            "--tsv",
            &at("score.tsv"),
            "--regions-tsv",
            &at("regions.tsv"),
            &at("facts"),
            &at("json"),
        ]);
        assert!(out.status.success(), "{}", printed(&out));
    }
    let score = std::fs::read_to_string(at("score.tsv")).unwrap();
    let lines: Vec<&str> = score.lines().collect();
    // One head, then two sets of two halves of six classes.
    assert_eq!(
        lines[0],
        "set\thalf\tclass\tpassed\ttotal\tunread_files\twrong\tmissing"
    );
    // The assertion file with no read is counted in its half, on each of its six lines.
    let unread: u32 = lines[1..13]
        .iter()
        .map(|l| l.split('\t').nth(5).unwrap().parse::<u32>().unwrap())
        .sum();
    assert_eq!(unread, 6);
    assert_eq!(lines.len(), 1 + 2 * 2 * 6);
    let sum = |set: &str, class: &str, field: usize| -> u32 {
        lines
            .iter()
            .map(|l| l.split('\t').collect::<Vec<_>>())
            .filter(|r| r[0] == set && r[2] == class)
            .map(|r| r[field].parse::<u32>().unwrap())
            .sum()
    };
    assert_eq!((sum("erste", "pair", 3), sum("erste", "pair", 4)), (1, 2));
    assert_eq!((sum("zweite", "text", 3), sum("zweite", "text", 4)), (1, 2));
    assert_eq!(sum("erste", "table", 4), 0);

    let regions = std::fs::read_to_string(at("regions.tsv")).unwrap();
    let rows: Vec<Vec<&str>> = regions.lines().map(|l| l.split('\t').collect()).collect();
    assert_eq!(
        rows[0].join("\t"),
        "set\thalf\tkind\tregions\tfacts_passed\tfacts_total"
    );
    // Fourteen kinds and the two places with no region, per half and set.
    assert_eq!(rows.len(), 1 + 2 * 2 * 16);
    let of = |kind: &str, field: usize| -> u32 {
        rows.iter()
            .filter(|r| r[0] == "erste" && r[2] == kind)
            .map(|r| r[field].parse::<u32>().unwrap())
            .sum()
    };
    // The regions of all three reads; the facts of the two with an assertion file.
    assert_eq!(of("label_value", 3), 2);
    assert_eq!(of("spatial", 3), 2);
    assert_eq!((of("label_value", 4), of("label_value", 5)), (1, 2));
    assert_eq!((of("spatial", 4), of("spatial", 5)), (1, 1));
    assert_eq!((of("(not found)", 4), of("(not found)", 5)), (0, 1));

    let out = run(&["summary", "abc1234", &at("score.tsv"), &at("regions.tsv")]);
    assert!(out.status.success(), "{}", printed(&out));
    let summary = text(&out.stdout);
    assert!(summary.starts_with("# Scorecard of abc1234\n"), "{summary}");
    assert!(summary.contains("| erste |  | pair |"), "{summary}");
    assert!(
        summary.contains("| erste |  | **all but link** |"),
        "{summary}"
    );
    assert!(
        summary.contains("### Assertion files with no read"),
        "{summary}"
    );
    assert!(!summary.contains('\u{2014}') && !summary.contains('\u{2013}'));

    // Tables need the name of their set.
    let out = run(&["check", "--tsv", &at("x.tsv"), &at("facts"), &at("json")]);
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn the_summary_says_what_each_set_is_worth_and_leaves_links_out_of_all() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
    let mut score = String::from("set\thalf\tclass\tpassed\ttotal\tunread_files\n");
    for (set, text, link, unread) in [
        ("briefe", 3, 5, 0),
        ("briefe-untagged", 1, 5, 2),
        ("muster", 2, 0, 0),
    ] {
        score += &format!("{set}\tdev\ttext\t{text}\t4\t{unread}\n");
        score += &format!("{set}\tdev\tlink\t{link}\t{link}\t{unread}\n");
    }
    std::fs::write(at("score.tsv"), score).unwrap();
    std::fs::write(
        at("regions.tsv"),
        "set\thalf\tkind\tregions\tfacts_passed\tfacts_total\nbriefe\tdev\ttable\t1\t1\t1\n",
    )
    .unwrap();
    let out = run(&["summary", "abc1234", &at("score.tsv"), &at("regions.tsv")]);
    assert!(out.status.success(), "{}", printed(&out));
    let summary = text(&out.stdout);
    // Fewer facts than the floor in a class and half: their share is not given.
    for line in [
        "| briefe | drift check (truth from Rezzer's own tagged read) | text | too few facts (3 / 4) |",
        "| briefe-untagged | lower bound | text | too few facts (1 / 4) |",
        "| muster |  | text | too few facts (2 / 4) |",
        // Five of five links hold and are in no `all`.
        "| briefe-untagged | lower bound | link | too few facts (5 / 5) |",
        "| briefe-untagged | lower bound | **all but link** | 1 / 4 (25.0 %) |",
        "| briefe-untagged | 2 | 0 |",
        "shows \"too few facts\"",
        "check that the data is present",
    ] {
        assert!(summary.contains(line), "{line} not in:\n{summary}");
    }
}

#[test]
fn an_internal_error_without_names_prints_its_file_number_and_no_text() {
    let dir = tempfile::tempdir().unwrap();
    write_set(dir.path());
    let facts = dir.path().join("facts");
    let json = dir.path().join("json");
    let panic_at = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_scorecard"))
            .args(args)
            .env("SCORECARD_PANIC_AT", "2")
            .output()
            .expect("the binary runs")
    };
    let out = panic_at(&["check", facts.to_str().unwrap(), json.to_str().unwrap()]);
    assert!(!out.status.success());
    assert_eq!(text(&out.stderr), "scorecard: internal error in file #2\n");
    let all = printed(&out);
    for word in PRIVATE {
        assert!(!all.contains(word), "{word} in:\n{all}");
    }
    // Every other command is as quiet: a file that is no model JSON gives an error with its
    // reason, and no command prints a panic message of Rust.
    for args in [&["gen", "tagged"][..], &["trace"], &["gen", "fields"]] {
        let mut args = args.to_vec();
        let read = json.join("Privatbrief.pdf.json");
        args.push(read.to_str().unwrap());
        if args[0] == "trace" {
            args.push("Geheimnummer");
        }
        let out = panic_at(&args);
        assert!(!text(&out.stderr).contains("panicked"), "{}", printed(&out));
    }
    // With names the message of the panic is printed, as for any public file.
    let out = panic_at(&[
        "check",
        "--names",
        facts.to_str().unwrap(),
        json.to_str().unwrap(),
    ]);
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("Privatbrief"),
        "{}",
        printed(&out)
    );
}

#[test]
fn the_trace_prints_the_path_and_no_text() {
    let dir = tempfile::tempdir().unwrap();
    let doc = document(
        vec![
            table("p1:t1", 0, &[&["Geheimnummer", "4711"]]),
            paragraph("p1:b1", "Vertraulicher Absatz"),
            paragraph("p1:b2", "Absatz ohne Region"),
        ],
        vec![
            region("p1:t1", "label_value", "rule", "pdf.strips"),
            region("p1:b1", "paragraph", "exact", "given.file_states"),
        ],
        Vec::new(),
    );
    let json = dir.path().join("a.json");
    std::fs::write(&json, serde_json::to_string(&doc).unwrap()).unwrap();
    let json = json.to_str().unwrap();

    let by_text = run(&["trace", json, "Geheimnummer"]);
    assert_eq!(
        text(&by_text.stdout),
        "p1:t1\tpage 1\tlabel_value\trule\tscore 1000\tevidence pdf.strips\tbounds 10 20 110.5 \
         220.25\talso -\n"
    );
    let by_anchor = run(&["trace", json, "p1:b1"]);
    assert_eq!(
        text(&by_anchor.stdout),
        "p1:b1\tpage 1\tparagraph\texact\tscore 1000\tevidence given.file_states\tbounds 10 20 \
         110.5 220.25\talso -\n"
    );
    // A text in two blocks gives both; a block with no region says so.
    let both = run(&["trace", json, "Absatz"]);
    let lines = text(&both.stdout);
    assert_eq!(lines.lines().count(), 2, "{lines}");
    assert!(lines.ends_with("no region\n"), "{lines}");
    for out in [&by_text, &by_anchor, &both] {
        let all = printed(out);
        for word in ["Geheimnummer", "4711", "Vertraulicher", "Wortlaut", "ohne"] {
            assert!(!all.contains(word), "{word} in:\n{all}");
        }
    }
    let none = run(&["trace", json, "Fehlt"]);
    assert_eq!(none.status.code(), Some(1));
    assert_eq!(text(&none.stderr), "scorecard: not found\n");
}

#[test]
fn a_wrong_call_prints_the_usage() {
    for args in [
        &[][..],
        &["check"],
        &["check", "--nmes", "a", "b"],
        &["gen", "tagged"],
    ] {
        let out = run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(text(&out.stderr).starts_with("usage: scorecard check"));
    }
}

/// The scorecard TSV of `facts` and `json` under `root` as the set `name`, as lines of fields.
fn score_tsv(root: &Path, name: &str) -> Vec<Vec<String>> {
    let tsv = root.join(format!("{name}.tsv"));
    let out = run(&[
        "check",
        "--set",
        name,
        "--tsv",
        tsv.to_str().unwrap(),
        root.join("facts").to_str().unwrap(),
        root.join("json").to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", printed(&out));
    std::fs::read_to_string(tsv)
        .unwrap()
        .lines()
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect()
}

#[test]
fn pdf_sets_score_the_same() {
    let dir = tempfile::tempdir().unwrap();
    write_set(dir.path());
    let rows = score_tsv(dir.path(), "erste");
    let half_of = |name: &str| text(&run(&["half", name]).stdout).trim().to_string();
    let (first, second, unread) = (
        half_of("Privatbrief.pdf.json"),
        half_of("ordner"),
        half_of("Viertbrief.pdf.facts"),
    );
    // The six old fields as the tool wrote them before, and the two new ones after them:
    // every class in every half.
    let mut want = Vec::new();
    for h in ["dev", "held"] {
        for class in ["table", "pair", "order", "heading", "text", "link"] {
            let (mut passed, mut total, mut wrong) = (0, 0, 0);
            if class == "pair" && h == first {
                (passed, total, wrong) = (1, 2, 1);
            }
            if class == "text" {
                if h == first {
                    (passed, total) = (passed + 1, total + 1);
                }
                if h == second {
                    (total, wrong) = (total + 1, wrong + 1);
                }
            }
            let unread = u32::from(h == unread);
            want.push(format!(
                "erste\t{h}\t{class}\t{passed}\t{total}\t{unread}\t{wrong}\t0"
            ));
        }
    }
    let got: Vec<String> = rows[1..].iter().map(|r| r.join("\t")).collect();
    assert_eq!(got, want);
}

#[test]
fn old_tsv_still_summarises() {
    let results = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/scorecard/results");
    let score = results.join("scorecard-9efb92fb.tsv");
    let regions = results.join("regions-9efb92fb.tsv");
    let out = run(&[
        "summary",
        "9efb92fb",
        score.to_str().unwrap(),
        regions.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", printed(&out));
    let summary = text(&out.stdout);
    assert!(summary.contains("| corpus | drift check"), "{summary}");
    assert!(summary.contains("**all but link**"), "{summary}");
}

#[test]
fn floor_says_too_few_facts() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
    let score = "set\thalf\tclass\tpassed\ttotal\tunread_files\twrong\tmissing\n\
                 muster\tdev\tpair\t40\t49\t0\t9\t0\n\
                 muster\theld\tpair\t45\t50\t0\t0\t5\n";
    std::fs::write(at("score.tsv"), score).unwrap();
    std::fs::write(
        at("regions.tsv"),
        "set\thalf\tkind\tregions\tfacts_passed\tfacts_total\n",
    )
    .unwrap();
    let out = run(&["summary", "abc1234", &at("score.tsv"), &at("regions.tsv")]);
    assert!(out.status.success(), "{}", printed(&out));
    let summary = text(&out.stdout);
    assert!(
        summary.contains("| muster |  | pair | too few facts (40 / 49) | 45 / 50 (90.0 %) |"),
        "{summary}"
    );
}

#[test]
fn the_floor_note_takes_its_number_from_the_floor() {
    use scorecard::report::{FLOOR, notes};
    assert!(notes(7).contains("fewer than 7 facts in a half"));
    assert!(!notes(7).contains(&format!("fewer than {FLOOR} facts")));
    assert!(notes(FLOOR).contains(&format!("fewer than {FLOOR} facts in a half")));
}

// The bar: two scored folders, compared fact by fact. All words are invented.

/// The facts of the one file of the set `plinth` in the scored folders of the bar tests.
const BAR_FACTS: &str = "row: Varrow | 7 [table]\nrow: Quell | 9 [table]\n\
                         row: Dorn | 5 [table]\ntext: Zimble [text]\n";

/// A read of the file with the given rows in one table and the given loose paragraphs.
fn bar_read(rows: &[&[&str]], loose: &[&str]) -> rezzer_model::Document {
    let mut body = vec![table("p1:t1", 0, rows)];
    for (n, text) in loose.iter().enumerate() {
        body.push(paragraph(&format!("p1:b{n}"), text));
    }
    doc(body)
}

/// A scored folder at `root/name` as `scorecard.sh` writes it: the read of the one file of
/// the set `plinth` checked against [`BAR_FACTS`] with the tool itself.
fn scored(root: &Path, name: &str, read: &rezzer_model::Document) -> String {
    scored_on(root, name, read, BAR_FACTS)
}

/// [`scored`] with the facts `truth` in place of [`BAR_FACTS`].
fn scored_on(root: &Path, name: &str, read: &rezzer_model::Document, truth: &str) -> String {
    let at = root.join(name);
    let (facts, json) = (at.join("truth/plinth"), at.join("dump/plinth"));
    std::fs::create_dir_all(&facts).unwrap();
    std::fs::create_dir_all(&json).unwrap();
    std::fs::write(facts.join("wobble.pdf.facts"), truth).unwrap();
    std::fs::write(
        json.join("wobble.pdf.json"),
        serde_json::to_string(read).unwrap(),
    )
    .unwrap();
    let out = run(&[
        "check",
        "--names",
        "--set",
        "plinth",
        "--tsv",
        at.join(format!("scorecard-{name}.tsv")).to_str().unwrap(),
        "--regions-tsv",
        at.join(format!("regions-{name}.tsv")).to_str().unwrap(),
        facts.to_str().unwrap(),
        json.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", printed(&out));
    std::fs::write(at.join("check-plinth.txt"), &out.stdout).unwrap();
    at.to_str().unwrap().to_string()
}

/// Varrow and 7 in a row, Quell and 9 in other rows, Dorn and 5 in a row, Zimble loose.
fn bar_before() -> rezzer_model::Document {
    bar_read(
        &[
            &["Varrow", "7"],
            &["Quell", "8"],
            &["Brask", "9"],
            &["Dorn", "5"],
        ],
        &["Zimble"],
    )
}

#[test]
fn bar_lists_every_fact_whose_verdict_changed() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    // Varrow and 7 leave the table (held, then missing); Quell and 9 share a row (wrong,
    // then held).
    let after = bar_read(
        &[&["Quell", "9"], &["Brask", "8"], &["Dorn", "5"]],
        &["Zimble", "Varrow", "7"],
    );
    let after = scored(dir.path(), "after", &after);
    let out = run(&["bar", &before, &after]);
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("plinth\twobble.pdf.facts\theld -> missing\trow: Varrow | 7 [table]\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("plinth\twobble.pdf.facts\twrong -> held\trow: Quell | 9 [table]\n"),
        "{stdout}"
    );
    // The facts that kept their verdict are not listed.
    assert!(
        !stdout.contains("Dorn") && !stdout.contains("Zimble"),
        "{stdout}"
    );
    // A held fact that is not held now breaks the bar.
    assert_eq!(out.status.code(), Some(1), "{}", printed(&out));
}

#[test]
fn bar_breaks_on_a_new_wrong_fact_even_when_the_counts_hold() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    // Quell and 9 share a row now (wrong, then held), while Dorn and 5 part (held, then
    // wrong): the counts of the class are the same.
    let after = bar_read(
        &[
            &["Varrow", "7"],
            &["Quell", "9"],
            &["Dorn", "8"],
            &["Brask", "5"],
        ],
        &["Zimble"],
    );
    let after = scored(dir.path(), "after", &after);
    let out = run(&["bar", &before, &after]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{}", printed(&out));
    assert!(
        stdout.contains("held -> wrong\trow: Dorn | 5 [table]"),
        "{stdout}"
    );
    assert!(stdout.contains("new WRONG"), "{stdout}");
    assert!(!stdout.contains("count"), "{stdout}");
}

#[test]
fn bar_breaks_on_a_rise_of_wrong_and_a_drop_of_passed() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    // Zimble is lost: its text fact turns wrong.
    let after = bar_read(
        &[
            &["Varrow", "7"],
            &["Quell", "8"],
            &["Brask", "9"],
            &["Dorn", "5"],
        ],
        &[],
    );
    let after = scored(dir.path(), "after", &after);
    let out = run(&["bar", &before, &after]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{}", printed(&out));
    let half = text(&run(&["half", "wobble.pdf.facts"]).stdout)
        .trim()
        .to_string();
    for line in [
        format!("broken\tplinth\t{half}\ttext\twrong count rose from 0 to 1"),
        format!("broken\tplinth\t{half}\ttext\tpassed count dropped from 1 to 0"),
    ] {
        assert!(stdout.contains(&line), "{line} not in:\n{stdout}");
    }
    // The same folder against itself: nothing changed, nothing broke.
    let same = run(&["bar", &before, &before]);
    assert_eq!(same.status.code(), Some(0), "{}", printed(&same));
}

#[test]
fn bar_takes_an_allowed_fact_from_held_to_missing_only() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    let allow = dir.path().join("allow.tsv");
    std::fs::write(
        &allow,
        "# set, file, fact, reason\n\
         plinth\twobble.pdf.facts\trow: Varrow | 7 [table]\tan honest fallback\n",
    )
    .unwrap();
    let allow = allow.to_str().unwrap();
    // Varrow and 7 leave the table: held, then missing, which the list allows.
    let missing = bar_read(
        &[&["Quell", "8"], &["Brask", "9"], &["Dorn", "5"]],
        &["Zimble", "Varrow", "7"],
    );
    let missing = scored(dir.path(), "missing", &missing);
    let out = run(&["bar", "--allow", allow, &before, &missing]);
    assert_eq!(out.status.code(), Some(0), "{}", printed(&out));
    // The allowed change is marked as allowed.
    assert!(
        text(&out.stdout).contains("held -> missing (allowed)\trow: Varrow | 7 [table]"),
        "{}",
        printed(&out)
    );
    // An allow line that matches no change is reported, and breaks nothing.
    std::fs::write(
        dir.path().join("allow2.tsv"),
        "plinth\twobble.pdf.facts\trow: Varrow | 7 [table]\tan honest fallback\n\
         plinth\twobble.pdf.facts\ttext: Zimble [text]\tnot used\n",
    )
    .unwrap();
    let allow2 = dir.path().join("allow2.tsv");
    let out = run(&[
        "bar",
        "--allow",
        allow2.to_str().unwrap(),
        &before,
        &missing,
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", printed(&out));
    assert!(
        text(&out.stdout).contains("unused allow\tplinth\twobble.pdf.facts\ttext: Zimble [text]\n"),
        "{}",
        printed(&out)
    );
    // Without the list the same change breaks.
    let out = run(&["bar", &before, &missing]);
    assert_eq!(out.status.code(), Some(1), "{}", printed(&out));
    // The same fact turned wrong breaks, list or not.
    let wrong = bar_read(
        &[
            &["Varrow", "8"],
            &["Quell", "7"],
            &["Brask", "9"],
            &["Dorn", "5"],
        ],
        &["Zimble"],
    );
    let wrong = scored(dir.path(), "wrong", &wrong);
    let out = run(&["bar", "--allow", allow, &before, &wrong]);
    assert_eq!(out.status.code(), Some(1), "{}", printed(&out));
    assert!(
        text(&out.stdout).contains("held -> wrong\trow: Varrow | 7 [table]"),
        "{}",
        printed(&out)
    );
}

#[test]
fn bar_refuses_a_folder_it_cannot_read() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    // No scorecard table.
    let empty = dir.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let out = run(&["bar", &before, empty.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", printed(&out));
    // A check file of the time before the verdicts: its failing facts have no verdict.
    let old = dir.path().join("old");
    std::fs::create_dir_all(&old).unwrap();
    for entry in std::fs::read_dir(&before).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            std::fs::copy(&path, old.join(path.file_name().unwrap())).unwrap();
        }
    }
    let check = std::fs::read_to_string(old.join("check-plinth.txt")).unwrap();
    std::fs::write(
        old.join("check-plinth.txt"),
        check.replace("  WRONG line", "  FAIL line"),
    )
    .unwrap();
    let out = run(&["bar", &before, old.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", printed(&out));
    // One fact line twice for one file: the two cannot be told apart.
    let twice = dir.path().join("twice");
    std::fs::create_dir_all(&twice).unwrap();
    for entry in std::fs::read_dir(&before).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            std::fs::copy(&path, twice.join(path.file_name().unwrap())).unwrap();
        }
    }
    let line = check
        .lines()
        .find(|l| l.starts_with("  WRONG"))
        .unwrap()
        .to_string();
    std::fs::write(
        twice.join("check-plinth.txt"),
        check.replace(&line, &format!("{line}\n{line}")),
    )
    .unwrap();
    let out = run(&["bar", &before, twice.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", printed(&out));
    // A folder that does not hold its truth.
    let bare = dir.path().join("bare");
    std::fs::create_dir_all(&bare).unwrap();
    for entry in std::fs::read_dir(&before).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            std::fs::copy(&path, bare.join(path.file_name().unwrap())).unwrap();
        }
    }
    let out = run(&["bar", &before, bare.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", printed(&out));
}

#[test]
fn bar_breaks_when_a_wrong_fact_is_gone_from_the_after_truth() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    // The same read, but the after truth lost the fact that was wrong.
    let fewer = BAR_FACTS.replace("row: Quell | 9 [table]\n", "");
    let after = scored_on(dir.path(), "after", &bar_before(), &fewer);
    let out = run(&["bar", &before, &after]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{}", printed(&out));
    // Gone from the truth is never held.
    assert!(!stdout.contains("-> held"), "{stdout}");
    assert!(
        stdout.contains(
            "broken\tplinth\twobble.pdf.facts\tremoved from the truth, not named\trow: Quell | 9 [table]\n"
        ),
        "{stdout}"
    );
}

#[test]
fn bar_takes_a_truth_change_that_names_every_fact() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    // One fact out of the truth (held before), one new in it (wrong after).
    let changed = BAR_FACTS.replace("row: Dorn | 5 [table]\n", "row: Brask | 7 [table]\n");
    let after = scored_on(dir.path(), "after", &bar_before(), &changed);
    let change = dir.path().join("truth-change.tsv");
    std::fs::write(
        &change,
        "# set, file, fact, reason\n\
         plinth\twobble.pdf.facts\trow: Dorn | 5 [table]\ta rule of the truth\n\
         plinth\twobble.pdf.facts\trow: Brask | 7 [table]\ta rule of the truth\n",
    )
    .unwrap();
    let out = run(&[
        "bar",
        "--truth-change",
        change.to_str().unwrap(),
        &before,
        &after,
    ]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{}", printed(&out));
    assert!(
        stdout.contains("plinth\twobble.pdf.facts\tremoved, was held\trow: Dorn | 5 [table]\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("plinth\twobble.pdf.facts\tadded, is wrong\trow: Brask | 7 [table]\n"),
        "{stdout}"
    );
    // The closing line counts the truth changes and the wrong facts among them.
    assert!(
        stdout.ends_with("0 facts changed, 2 truth changes (1 wrong), 0 breaks\n"),
        "{stdout}"
    );
    // Without the file both differences break.
    let out = run(&["bar", &before, &after]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{}", printed(&out));
    assert!(
        stdout.contains("removed from the truth, not named\trow: Dorn"),
        "{stdout}"
    );
    assert!(
        stdout.contains("added to the truth, not named\trow: Brask"),
        "{stdout}"
    );
    // A file that names only one of them breaks on the other.
    std::fs::write(
        &change,
        "plinth\twobble.pdf.facts\trow: Dorn | 5 [table]\ta rule of the truth\n",
    )
    .unwrap();
    let out = run(&[
        "bar",
        "--truth-change",
        change.to_str().unwrap(),
        &before,
        &after,
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", printed(&out));
    assert!(
        text(&out.stdout).contains("added to the truth, not named\trow: Brask"),
        "{}",
        printed(&out)
    );
}

#[test]
fn bar_refuses_a_truth_its_check_did_not_score() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    let after = scored(dir.path(), "after", &bar_before());
    // The truth copy of the after folder gains two facts of one class that its check never
    // scored, and the truth-change file names both. Such a fact would count as held: the
    // folder is refused, as a folder whose check and truth are out of step.
    let copy = Path::new(&after).join("truth/plinth/wobble.pdf.facts");
    std::fs::write(
        &copy,
        BAR_FACTS.replace(
            "row: Dorn | 5 [table]\n",
            "row: Brask | 9 [table]\nrow: Dorn | 5 [table]\nrow: Varrow | 5 [table]\n",
        ),
    )
    .unwrap();
    let change = dir.path().join("truth-change.tsv");
    std::fs::write(
        &change,
        "plinth\twobble.pdf.facts\trow: Brask | 9 [table]\tnot scored\n\
         plinth\twobble.pdf.facts\trow: Varrow | 5 [table]\tnot scored\n",
    )
    .unwrap();
    let out = run(&[
        "bar",
        "--truth-change",
        change.to_str().unwrap(),
        &before,
        &after,
    ]);
    assert_eq!(out.status.code(), Some(2), "{}", printed(&out));
    assert!(
        text(&out.stderr)
            .contains("wobble.pdf.facts table: the check scored 3 facts, the truth has 5"),
        "{}",
        printed(&out)
    );
}

// The watch: facts whose verdict only a change of the read may move.

/// A watch file that names the wrong fact of [`bar_before`] as wrong at its baseline.
fn watch_file(root: &Path) -> String {
    let at = root.join("watch.tsv");
    std::fs::write(
        &at,
        "# set, file, fact, baseline, reason\n\
         plinth\twobble.pdf.facts\trow: Quell | 9 [table]\twrong\ta row of two records cut\n",
    )
    .unwrap();
    at.to_str().unwrap().to_string()
}

#[test]
fn bar_watch_prints_a_watched_fact_that_stays_wrong() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    let after = scored(dir.path(), "after", &bar_before());
    let watch = watch_file(dir.path());
    let out = run(&["bar", "--watch", &watch, &before, &after]);
    assert_eq!(out.status.code(), Some(0), "{}", printed(&out));
    assert!(
        text(&out.stdout).contains(
            "watch\tplinth\twobble.pdf.facts\twrong\twrong -> wrong\tsame read\trow: Quell | 9 [table]\n"
        ),
        "{}",
        printed(&out)
    );
}

#[test]
fn bar_watch_breaks_when_a_check_or_truth_change_moves_a_watched_fact() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    // The same read; the after truth leaves the watched fact out, and the truth-change file
    // names it, so only the watch breaks.
    let fewer = BAR_FACTS.replace("row: Quell | 9 [table]\n", "");
    let after = scored_on(dir.path(), "after", &bar_before(), &fewer);
    let change = dir.path().join("truth-change.tsv");
    std::fs::write(
        &change,
        "plinth\twobble.pdf.facts\trow: Quell | 9 [table]\ta rule of the truth\n",
    )
    .unwrap();
    let change = change.to_str().unwrap();
    let out = run(&["bar", "--truth-change", change, &before, &after]);
    assert_eq!(out.status.code(), Some(0), "{}", printed(&out));
    let watch = watch_file(dir.path());
    let out = run(&[
        "bar",
        "--truth-change",
        change,
        "--watch",
        &watch,
        &before,
        &after,
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", printed(&out));
    assert!(
        text(&out.stdout).contains(
            "broken\tplinth\twobble.pdf.facts\twatched fact is not in the truth after\trow: Quell | 9 [table]\n"
        ),
        "{}",
        printed(&out)
    );
}

#[test]
fn bar_watch_finds_a_watched_fact_written_in_another_line() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    // The same read; the after truth writes the watched fact with more white space: another
    // line, the same fact. The truth-change file names both lines.
    let respaced = BAR_FACTS.replace("row: Quell | 9 [table]\n", "row: Quell  |  9 [table]\n");
    assert_ne!(respaced, BAR_FACTS);
    let after = scored_on(dir.path(), "after", &bar_before(), &respaced);
    let change = dir.path().join("truth-change.tsv");
    std::fs::write(
        &change,
        "plinth\twobble.pdf.facts\trow: Quell | 9 [table]\twritten again\n\
         plinth\twobble.pdf.facts\trow: Quell  |  9 [table]\twritten again\n",
    )
    .unwrap();
    let watch = watch_file(dir.path());
    let out = run(&[
        "bar",
        "--truth-change",
        change.to_str().unwrap(),
        "--watch",
        &watch,
        &before,
        &after,
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", printed(&out));
    assert!(
        text(&out.stdout).contains(
            "watch\tplinth\twobble.pdf.facts\twrong\twrong -> wrong\tsame read\trow: Quell | 9 [table]\n"
        ),
        "{}",
        printed(&out)
    );
}

#[test]
fn bar_watch_breaks_when_a_changed_read_moves_a_watched_fact() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    // Quell and 9 share a row now: the read moved the fact. The watch shows it and breaks,
    // whatever moved it: a watched fact leaves its baseline only when the watch file is
    // changed on purpose.
    let read = bar_read(
        &[
            &["Varrow", "7"],
            &["Quell", "9"],
            &["Brask", "8"],
            &["Dorn", "5"],
        ],
        &["Zimble"],
    );
    let after = scored(dir.path(), "after", &read);
    let watch = watch_file(dir.path());
    let out = run(&["bar", "--watch", &watch, &before, &after]);
    assert_eq!(out.status.code(), Some(1), "{}", printed(&out));
    assert!(
        text(&out.stdout).contains(
            "watch\tplinth\twobble.pdf.facts\twrong\twrong -> held\treader change\trow: Quell | 9 [table]\n"
        ),
        "{}",
        printed(&out)
    );
    assert!(
        text(&out.stdout).contains(
            "broken\tplinth\twobble.pdf.facts\twatched fact left wrong with a changed read\trow: Quell | 9 [table]\n"
        ),
        "{}",
        printed(&out)
    );
}

#[test]
fn bar_watch_breaks_when_a_watched_fact_leaves_the_truth_with_a_changed_read() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    // The read changed somewhere else (a loose text more), and the after truth leaves the
    // watched fact out; the truth-change file names it, so only the watch breaks.
    let read = bar_read(
        &[
            &["Varrow", "7"],
            &["Quell", "8"],
            &["Brask", "9"],
            &["Dorn", "5"],
        ],
        &["Zimble", "Florp"],
    );
    let fewer = BAR_FACTS.replace("row: Quell | 9 [table]\n", "");
    let after = scored_on(dir.path(), "after", &read, &fewer);
    let change = dir.path().join("truth-change.tsv");
    std::fs::write(
        &change,
        "plinth\twobble.pdf.facts\trow: Quell | 9 [table]\ta rule of the truth\n",
    )
    .unwrap();
    let watch = watch_file(dir.path());
    let out = run(&[
        "bar",
        "--truth-change",
        change.to_str().unwrap(),
        "--watch",
        &watch,
        &before,
        &after,
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", printed(&out));
    assert!(
        text(&out.stdout).contains(
            "broken\tplinth\twobble.pdf.facts\twatched fact is not in the truth after\trow: Quell | 9 [table]\n"
        ),
        "{}",
        printed(&out)
    );
}

#[test]
fn bar_watch_stays_quiet_when_a_changed_read_keeps_a_watched_fact() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    // The read changed somewhere else (a loose text more); the watched fact stays wrong.
    let read = bar_read(
        &[
            &["Varrow", "7"],
            &["Quell", "8"],
            &["Brask", "9"],
            &["Dorn", "5"],
        ],
        &["Zimble", "Florp"],
    );
    let after = scored(dir.path(), "after", &read);
    let watch = watch_file(dir.path());
    let out = run(&["bar", "--watch", &watch, &before, &after]);
    assert_eq!(out.status.code(), Some(0), "{}", printed(&out));
    assert!(
        text(&out.stdout).contains(
            "watch\tplinth\twobble.pdf.facts\twrong\twrong -> wrong\treader change\trow: Quell | 9 [table]\n"
        ),
        "{}",
        printed(&out)
    );
}

#[test]
fn bar_watch_refuses_a_line_without_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    let watch = dir.path().join("watch.tsv");
    std::fs::write(
        &watch,
        "plinth\twobble.pdf.facts\trow: Quell | 9 [table]\twrong\n",
    )
    .unwrap();
    let out = run(&["bar", "--watch", watch.to_str().unwrap(), &before, &before]);
    assert_eq!(out.status.code(), Some(2), "{}", printed(&out));
}

#[test]
fn bar_watch_refuses_a_folder_without_its_reads() {
    let dir = tempfile::tempdir().unwrap();
    let before = scored(dir.path(), "before", &bar_before());
    let after = scored(dir.path(), "after", &bar_before());
    std::fs::remove_dir_all(Path::new(&after).join("dump")).unwrap();
    let watch = watch_file(dir.path());
    let out = run(&["bar", "--watch", &watch, &before, &after]);
    assert_eq!(out.status.code(), Some(2), "{}", printed(&out));
    // A rescored folder names the reads it checked.
    std::fs::write(
        Path::new(&after).join("rescore.txt"),
        format!("rescore: tool abc, truth x, reads {before}/dump\n"),
    )
    .unwrap();
    let out = run(&["bar", "--watch", &watch, &before, &after]);
    assert_eq!(out.status.code(), Some(0), "{}", printed(&out));
}
