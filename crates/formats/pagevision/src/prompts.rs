// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The prompts of a page read. Every change changes the prompt hash of the fingerprint, so a
//! changed prompt needs a new evaluation run.

/// Asks whether a drawn region is a diagram or a sketch, in one word.
pub const CLASSIFY: &str = "Look at this hand-drawn picture. Answer with one word. Answer \"diagram\" if it is made of boxes, shapes or words connected by arrows or lines, like a flowchart, a graph or a sequence of steps. Answer \"sketch\" for anything else, like a drawing of an object, a machine part, a person or a scene.";

/// Reads the text of a whole page whose drawings are blanked white. Each part was measured on
/// generated pages:
/// - "handwritten note page" made the model invent text around a page with only a title, and so
///   did "the text" instead of "all text";
/// - without "small print" it left out a printed line under large handwriting;
/// - without "labels and numbers" it left out the labels of a weather map;
/// - without the sentence about few words it still invented a report around some titles, and it
///   left out the months above a plan with bars;
/// - without the sentence about labels it wrote empty table rows without end for some maps and
///   left out the rooms of a plan. The word "table" in the prompt made it invent columns.
pub const PAGE_TEXT: &str = "Transcribe all text in this image into Markdown, also small print, labels and numbers. Copy the words exactly; do not invent or correct text. The image may hold only a few words. Keep headings, lists and line breaks. Write the labels of a map or plan as a list, without image links. Output only the Markdown.";

/// Reads a whole page with its diagrams: the whole-page prompt of the content test. Only its
/// Mermaid blocks are used. The wording of the arrow sentence won the content test; a stricter
/// "never translate" made the model invent arrow labels.
pub const PAGE: &str = "Transcribe this handwritten note page into Markdown. Copy the handwritten words exactly; do not invent or correct text. Keep headings, lists and line breaks. If the page contains a diagram, output each diagram as a ```mermaid code block with every node label and arrow exactly as drawn (arrow direction matters; use <--> for arrows with heads on both ends), followed by a one-sentence description as a > quote. Output only the Markdown.";

/// Describes a sketch from its crop. It never asks for Mermaid.
pub const SKETCH: &str = "This image shows one hand-drawn sketch. Describe in one or two sentences what it shows. Copy any handwritten words in it exactly. Output only the description.";

/// The four prompts in the order the fingerprint hashes them.
pub const ALL: [&str; 4] = [CLASSIFY, PAGE_TEXT, PAGE, SKETCH];

/// The text the prompt hash of the fingerprint covers: the four prompts joined by "\n\0\n".
pub fn joined() -> String {
    ALL.join("\n\0\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sketch_prompt_never_asks_for_mermaid() {
        assert!(!SKETCH.to_lowercase().contains("mermaid"));
        assert!(!CLASSIFY.to_lowercase().contains("mermaid"));
        assert!(!PAGE_TEXT.to_lowercase().contains("mermaid"));
        assert!(!PAGE_TEXT.contains("diagram"));
        assert!(PAGE.contains("```mermaid"));
        assert!(!PAGE.contains("never translate"));
        assert!(!PAGE_TEXT.contains("handwritten"));
        for part in [
            "all text",
            "small print, labels and numbers",
            "only a few words",
        ] {
            assert!(PAGE_TEXT.contains(part), "{part}");
        }
        assert!(PAGE_TEXT.contains("labels of a map or plan as a list, without image links"));
        assert!(!PAGE_TEXT.contains("table"));
    }

    #[test]
    fn joined_prompts_are_separated() {
        let j = joined();
        assert!(j.starts_with(CLASSIFY));
        assert!(j.ends_with(SKETCH));
        assert_eq!(j.matches("\n\0\n").count(), 3);
    }
}
