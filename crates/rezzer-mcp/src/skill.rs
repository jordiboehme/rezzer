// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `rezzer` skill: how an agent reads Rezzer's output and when the vision option is worth
//! it. Served over MCP (`skills/list`, `skills/get`, `resources/read`) and printed by
//! `rezzer skill`.
//!
//! The text is embedded in the binary, so the manifest digest is fixed at build time and no
//! file is read while serving.

use rmcp::model::{Resource, Skill, SkillFrontmatter, SkillResource, SkillResources};

/// The skill text, with its frontmatter.
pub const SKILL_MD: &str = include_str!("../skill/SKILL.md");

/// Where the skill is served.
pub const SKILL_URI: &str = "skill://rezzer/SKILL.md";

/// The skill's name: the URI segment before `SKILL.md`.
pub const SKILL_NAME: &str = "rezzer";

/// The `description` of the skill's frontmatter, exactly as in [`SKILL_MD`].
pub const DESCRIPTION: &str = "How to read what Rezzer returns and when its vision option is \
worth it. Read it before you look at a picture from a Rezzer result or ask Rezzer for vision.";

/// The media type the skill is served with.
pub const MIME_TYPE: &str = "text/markdown";

/// The skill as `skills/list` and `skills/get` return it: one file, the text itself.
pub fn skill() -> Skill {
    Skill::new(
        SKILL_URI,
        SkillFrontmatter::new(SKILL_NAME, DESCRIPTION),
        SkillResources::Files(vec![SkillResource::from_bytes(
            SKILL_URI,
            SKILL_MD.as_bytes(),
        )]),
    )
}

/// The skill as `resources/list` lists it.
pub fn resource() -> Resource {
    Resource::new(SKILL_URI, SKILL_NAME)
        .with_description(DESCRIPTION)
        .with_mime_type(MIME_TYPE)
        .with_size(SKILL_MD.len() as u64)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use rezzer_model::{
        Asset, Block, Completeness, Confidence, Detection, Document, FormatId, LossReason,
        SectionKind, SourceInfo, VisionFacts,
    };
    use rezzer_render::{OutputSection, RenderOptions, render};
    use rmcp::handler::server::common::schema_for_output;
    use rmcp::model::Tool;
    use serde_json::Value;

    use super::*;

    /// Every span between backticks.
    fn backticked(text: &str) -> Vec<&str> {
        text.split('`').skip(1).step_by(2).collect()
    }

    /// Every `:status[text]{color}` marker in `text`.
    fn markers(text: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut rest = text;
        while let Some(start) = rest.find(":status[") {
            let tail = &rest[start..];
            let end = tail.find('}').map_or(tail.len(), |e| e + 1);
            found.insert(tail[..end].to_string());
            rest = &tail[end..];
        }
        found
    }

    /// Every loss reason by its serde name. The match fails to build when a reason is added.
    fn loss_reasons() -> BTreeSet<String> {
        use LossReason::*;
        [
            Unsupported,
            Damaged,
            Limit,
            Encrypted,
            NotImplemented,
            Uncertain,
            Internal,
        ]
        .into_iter()
        .map(|r| {
            match r {
                Unsupported | Damaged | Limit | Encrypted | NotImplemented | Uncertain
                | Internal => {}
            }
            serde_json::to_value(r)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
    }

    fn asset(id: &str, needs_vision: bool, note: Option<&str>) -> Asset {
        Asset {
            id: id.into(),
            path: Some(format!("a/{id}.png")),
            sha256: String::new(),
            mime: "image/png".into(),
            caption: None,
            alt: None,
            needs_vision,
            codes: Vec::new(),
            code_unread: false,
            shows: None,
            vision_note: note.map(str::to_string),
            ..Asset::default()
        }
    }

    /// A document after a vision run with a picture in each of the three states, rendered.
    fn rendered() -> String {
        let mut doc = Document::new(SourceInfo {
            path: None,
            name: "scan.pdf".into(),
            sha256: "abc".into(),
            size: 1,
            format: FormatId::Pdf,
            detection: Detection {
                confidence: Confidence::Certain,
                evidence: String::new(),
            },
            modified: None,
            created: None,
            downloaded_from: None,
            file_tags: Vec::new(),
            encoding: None,
            reader: None,
        });
        doc.assets = vec![
            asset("page-1-pic-1", true, None),
            asset("page-1-pic-2", false, None),
            asset("page-1-pic-3", false, Some("logo")),
        ];
        let media = |id: &str| Block::Media {
            asset: id.into(),
            alt: None,
            anchor: None,
            place: None,
        };
        doc.body = vec![Block::Section {
            kind: SectionKind::Page,
            title: None,
            anchor: None,
            blocks: vec![
                media("page-1-pic-1"),
                media("page-1-pic-2"),
                media("page-1-pic-3"),
            ],
        }];
        doc.vision = Some(VisionFacts {
            model: "test-model".into(),
            read: vec!["page-1-pic-2".into()],
            failed: Vec::new(),
            marks: Vec::new(),
            skipped: Vec::new(),
        });
        let opts = RenderOptions {
            generated_at: "2026-12-04T12:00:00Z".into(),
            rezzer_version: "0.1.0".into(),
            ..RenderOptions::default()
        };
        render(&doc, Completeness::Complete, &opts)
    }

    /// The keys of the frontmatter of `markdown`.
    fn frontmatter_keys(markdown: &str) -> BTreeSet<String> {
        markdown
            .lines()
            .skip(1)
            .take_while(|l| *l != "---")
            .filter(|l| !l.starts_with(' '))
            .filter_map(|l| l.split_once(':').map(|(k, _)| k.to_string()))
            .collect()
    }

    /// Every property name and every string enum value in `schema`, at any depth.
    fn schema_names(schema: &Value, names: &mut BTreeSet<String>) {
        match schema {
            Value::Object(map) => {
                if let Some(Value::Object(properties)) = map.get("properties") {
                    names.extend(properties.keys().cloned());
                }
                if let Some(Value::Array(values)) = map.get("enum") {
                    names.extend(values.iter().filter_map(|v| v.as_str().map(str::to_string)));
                }
                for value in map.values() {
                    schema_names(value, names);
                }
            }
            Value::Array(list) => list.iter().for_each(|v| schema_names(v, names)),
            _ => {}
        }
    }

    /// `page-3`, `page-7-pic-2` or `page-2-region-1`.
    fn is_id(span: &str) -> bool {
        let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        // A part of a mail's attachment has the attachment's prefix: `att1-page-3`.
        let mut span = span;
        while let Some((att, rest)) = span.split_once('-')
            && att.strip_prefix("att").is_some_and(number)
        {
            span = rest;
        }
        match span.split('-').collect::<Vec<_>>()[..] {
            ["page", n] => number(n),
            ["page", n, "pic" | "region", k] => number(n) && number(k),
            _ => false,
        }
    }

    /// The YAML frontmatter of the skill as key and value.
    fn skill_frontmatter() -> Vec<(String, String)> {
        let mut lines = SKILL_MD.lines();
        assert_eq!(
            lines.next(),
            Some("---"),
            "SKILL.md starts with frontmatter"
        );
        lines
            .take_while(|l| *l != "---")
            .map(|l| {
                let (k, v) = l.split_once(": ").expect("key: value");
                (k.to_string(), v.to_string())
            })
            .collect()
    }

    /// The text after the frontmatter.
    fn body() -> &'static str {
        let rest = SKILL_MD.strip_prefix("---\n").unwrap();
        &rest[rest.find("\n---\n").unwrap() + 5..]
    }

    #[test]
    fn the_skill_entry_matches_its_file() {
        let skill = skill();
        skill.validate().expect("a valid skill entry");
        assert_eq!(skill.uri, SKILL_URI);
        assert_eq!(skill.name(), "rezzer");
        assert_eq!(
            skill_frontmatter(),
            [
                ("name".to_string(), "rezzer".to_string()),
                (
                    "description".to_string(),
                    skill.frontmatter.description.clone()
                ),
            ]
        );
        let rmcp::model::SkillResources::Files(files) = &skill.resources else {
            panic!("a list of files");
        };
        assert_eq!(files.len(), 1);
        files[0].verify(SKILL_MD.as_bytes()).unwrap();
        let resource = resource();
        assert_eq!(resource.uri, SKILL_URI);
        assert_eq!(resource.size, Some(SKILL_MD.len() as u64));
    }

    #[test]
    fn skill_names_only_things_that_exist() {
        // The `rez` options as listed while the model is installed, and their values.
        let mut options = BTreeSet::new();
        let mut rez = Tool::default();
        rez.input_schema = Arc::new(crate::rez_input_schema(1));
        let rez = crate::vision::with_vision(&rez);
        schema_names(
            &Value::Object(rez.input_schema.as_ref().clone()),
            &mut options,
        );
        assert!(options.contains("vision") && options.contains("needs"));
        // The fields of the result.
        let mut fields = BTreeSet::new();
        let output = schema_for_output::<crate::tools::RezOutput>();
        schema_names(&Value::Object(output.as_ref().clone()), &mut fields);
        let tools: BTreeSet<String> = crate::RezzerServer::tool_router()
            .list_all()
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        let sections: BTreeSet<String> = OutputSection::ALL
            .iter()
            .map(|s| s.name().to_string())
            .collect();
        let markdown = rendered();
        let keys = frontmatter_keys(&markdown);
        for key in [
            "vision_model",
            "vision_read",
            "needs_vision",
            "completeness",
        ] {
            assert!(keys.contains(key), "{key} in {keys:?}");
        }
        let limits: BTreeSet<String> = serde_json::to_value(rezzer_limits::Limits::default())
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let reasons = loss_reasons();
        let written = markers(&markdown);
        assert_eq!(written.len(), 3, "{written:?}");

        for span in backticked(body()) {
            let known = options.contains(span)
                || fields.contains(span)
                || tools.contains(span)
                || sections.contains(span)
                || keys.contains(span)
                || limits.contains(span)
                || reasons.contains(span)
                || written.contains(span)
                || is_id(span)
                || span == SKILL_URI
                // Commands and flags: the CLI test checks them against the help.
                || span.starts_with("rezzer ")
                || span.starts_with('-');
            assert!(known, "SKILL.md names `{span}`, which Rezzer does not have");
        }
        // Each marker it shows, in code or in plain text, is one the renderer writes.
        let named = markers(SKILL_MD);
        assert!(!named.is_empty());
        for marker in named {
            assert!(written.contains(&marker), "{marker} is not written");
        }
        // The list of loss reasons covers every reason.
        let listed: BTreeSet<String> = body()
            .lines()
            .filter_map(|l| l.strip_prefix("- `"))
            .filter_map(|l| l.split_once('`').map(|(name, _)| name.to_string()))
            .filter(|name| reasons.contains(name))
            .collect();
        assert_eq!(listed, reasons, "every loss reason has its line");
    }

    #[test]
    fn skill_covers_the_six_parts() {
        let headings: Vec<&str> = body()
            .lines()
            .filter_map(|l| l.strip_prefix("## "))
            .collect();
        assert_eq!(
            headings,
            [
                "Read first, without vision",
                "When a second step is worth it",
                "Vision from the start",
                "How to read the output",
                "Folders, mail and archives",
                "Limits",
            ]
        );
        let text = body().split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.split(". ")
                .any(|s| s.contains("`all`") && s.contains("full transcription")),
            "says not to ask for all unless the task is a full transcription"
        );
        assert!(text.contains("`rezzer model pull`"));
        // An agent must not look at what needs no vision, nor read what is already in the text.
        assert!(text.contains("Never look at a picture marked `:status[No vision needed]{grey}`"));
        assert!(text.contains("Do not look at a linked picture with your own vision"));
    }

    #[test]
    fn skill_has_no_dashes_and_no_oxford_comma() {
        for dash in ['\u{2014}', '\u{2013}'] {
            assert!(!SKILL_MD.contains(dash), "a dash {dash:?}");
        }
        // `, word, and ` or `, word, or `: a comma before the last item of a list.
        let text = SKILL_MD.split_whitespace().collect::<Vec<_>>().join(" ");
        for joint in [", and ", ", or "] {
            for (at, _) in text.match_indices(joint) {
                let before = &text[..at];
                if let Some(comma) = before.rfind(", ") {
                    let word = &before[comma + 2..];
                    let one_word =
                        !word.is_empty() && word.chars().all(|c| c.is_alphanumeric() || c == '_');
                    assert!(!one_word, "an Oxford comma before {joint:?} after {word:?}");
                }
            }
        }
    }
}
