//! Tolerant recovery of a lesson from a reply that is *almost* JSON.
//!
//! Strict `serde` is the right first try: it is exact, and it validates the
//! whole shape in one pass. But a 27B model behind a JSON-mode hint will
//! sometimes be one brace short, and then strict parsing throws away the
//! whole answer — including the explanation the user was waiting 7 seconds
//! for.
//!
//! The rule here is deliberately blunt: **a slightly wrong drawing is much
//! better than no answer at all.** So we never require braces to delimit an
//! annotation. We use the `"kind"` key as the boundary instead, and pull each
//! field out with a small scanner that tolerates a missing opening brace,
//! trailing junk, and a truncated tail.
//!
//! What this deliberately does NOT do: guess. If the rectangles are missing
//! we draw no rectangles. A missing explanation means there is nothing to say.

use teach_core::{Annotation, Lesson, Mark, Rect, Target};

/// A field we managed to read, as a raw JSON-ish value string.
struct Blob<'a> {
    text: &'a str,
}

impl<'a> Blob<'a> {
    /// The string value of `"key"`, honouring backslash escapes.
    ///
    /// Finds the key as a *quoted* token so that a bare mention of the word in
    /// the explanation prose cannot be mistaken for the field.
    fn string(&self, key: &str) -> Option<String> {
        let needle = format!("\"{key}\"");
        let mut from = 0;
        while let Some(at) = self.text[from..].find(&needle) {
            let after = from + at + needle.len();
            // Skip whitespace and the colon.
            let rest = self.text[after..].trim_start();
            let Some(rest) = rest.strip_prefix(':') else {
                from = after;
                continue;
            };
            let rest = rest.trim_start();
            if let Some(v) = unquote(rest) {
                return Some(v);
            }
            from = after;
        }
        None
    }

    /// The numeric value of `"key"`.
    fn number(&self, key: &str) -> Option<f32> {
        let needle = format!("\"{key}\"");
        let mut from = 0;
        while let Some(at) = self.text[from..].find(&needle) {
            let after = from + at + needle.len();
            let rest = self.text[after..].trim_start();
            let Some(rest) = rest.strip_prefix(':') else {
                from = after;
                continue;
            };
            let rest = rest.trim_start();
            let num: String = rest
                .chars()
                .take_while(|c| {
                    c.is_ascii_digit()
                        || *c == '-'
                        || *c == '+'
                        || *c == '.'
                        || *c == 'e'
                        || *c == 'E'
                })
                .collect();
            if let Ok(v) = num.parse::<f32>() {
                return Some(v);
            }
            from = after;
        }
        None
    }
}

/// Read a JSON string literal starting at `s` (which should begin with `"`).
fn unquote(s: &str) -> Option<String> {
    let mut chars = s.chars();
    if chars.next()? != '"' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for c in chars {
        if escaped {
            // Handle the two that matter for text: quote and backslash and the
            // common line breaks. Everything else keeps the backslash's
            // neighbour, which is a fine approximation for a caption.
            match c {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                other => out.push(other),
            }
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            return Some(out);
        } else {
            out.push(c);
        }
    }
    // No closing quote: the model was cut off mid-string. Return what we have.
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// A rectangle as four numbers, tolerating any separators.
///
/// Pull `"key": [n, n, n, n]` or `"key": {..}` out as four numbers, in order.
fn four_numbers(blob: &Blob, keys: &[&str]) -> Option<Rect> {
    for key in keys {
        let needle = format!("\"{key}\"");
        let Some(at) = blob.text.find(&needle) else {
            continue;
        };
        let rest = blob.text[at + needle.len()..].trim_start();
        let Some(rest) = rest.strip_prefix(':') else {
            continue;
        };

        // Collect the next four numbers, wherever they are, skipping over any
        // punctuation or names in between. This handles both
        // `norm_rect: [0.1,0.2,0.3,0.4]` and the noisier
        // `norm_rect: {"x":0.1,"y":0.2,"w":0.3,"h":0.4}`.
        let mut nums: Vec<f32> = Vec::new();
        let bytes: Vec<char> = rest.chars().collect();
        let mut i = 0;
        while i < bytes.len() && nums.len() < 4 {
            let c = bytes[i];
            if c.is_ascii_digit()
                || (c == '-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit())
            {
                let start = i;
                // The sign must be in the accepted set too, or a number that
                // starts with '-' makes this loop spin forever on one char.
                while i < bytes.len()
                    && (bytes[i].is_ascii_digit()
                        || bytes[i] == '.'
                        || bytes[i] == 'e'
                        || bytes[i] == 'E'
                        || bytes[i] == '-'
                        || bytes[i] == '+')
                {
                    i += 1;
                }
                // Belt and braces: whatever happened above, we must have moved,
                // or the outer loop would never terminate.
                debug_assert!(i > start, "number scan made no progress");
                if i == start {
                    i += 1;
                    continue;
                }
                let s: String = bytes[start..i].iter().collect();
                if let Ok(v) = s.parse::<f32>() {
                    nums.push(v);
                }
            } else {
                i += 1;
            }
        }
        if nums.len() == 4 {
            return Some(Rect {
                x: nums[0],
                y: nums[1],
                w: nums[2],
                h: nums[3],
            });
        }
    }
    None
}

fn parse_target(blob: &Blob) -> Option<Target> {
    if let Some(e) = blob.string("element") {
        if !e.trim().is_empty() {
            return Some(Target::Element { element: e });
        }
    }
    if let Some(id) = blob.string("element_id") {
        if !id.trim().is_empty() {
            return Some(Target::Element { element: id });
        }
    }
    // Any of the names the model might use for the rectangle. Try each.
    let rect = four_numbers(blob, &["norm_rect", "norm", "rect", "box", "bbox"])?;
    Some(Target::NormRect { norm: clamp(rect) })
}

fn parse_mark(blob: &Blob) -> Mark {
    match blob
        .string("kind")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "box" | "rect" | "rectangle" => Mark::Box,
        "highlight" => Mark::Highlight,
        "arrow" => Mark::Arrow,
        "ghostcursor" | "ghost_cursor" | "cursor" => Mark::GhostCursor,
        "text" => Mark::Text,
        "spotlight" | "spot_light" => Mark::Spotlight,
        _ => Mark::Box,
    }
}

fn clamp(r: Rect) -> Rect {
    Rect {
        x: r.x.clamp(0.0, 1.0),
        y: r.y.clamp(0.0, 1.0),
        w: r.w.clamp(0.0, 1.0),
        h: r.h.clamp(0.0, 1.0),
    }
}

/// Recover a `Lesson` from text that strict parsing rejected.
///
/// Returns `None` only when we could not find even an explanation — at that
/// point there is genuinely nothing to show.
pub fn salvage(text: &str) -> Option<Lesson> {
    let whole = Blob { text };

    let explanation = whole.string("explanation")?;
    let transcript = whole.string("screen_transcript").unwrap_or_default();

    // Split the reply into annotation-sized chunks keyed on `"kind"`, which
    // every annotation is required to have. If the model omitted it entirely we
    // still salvage the prose; we just draw nothing.
    let mut annotations: Vec<Annotation> = Vec::new();
    let starts: Vec<usize> = text.match_indices("\"kind\"").map(|(i, _)| i).collect();
    for (n, &start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(text.len());
        let chunk = Blob {
            text: &text[start..end],
        };
        let Some(target) = parse_target(&chunk) else {
            continue;
        };
        annotations.push(Annotation {
            kind: parse_mark(&chunk),
            target,
            label: chunk.string("label"),
            color: chunk.string("color"),
            strength: chunk.number("strength").unwrap_or(1.0).clamp(0.0, 1.0),
        });
    }

    // Follow-up suggestions are optional everywhere, so a partial read is
    // fine: take them only if they are all intact strings.
    let marks = followup_starts(text);
    let mut followups: Vec<String> = Vec::new();
    for (n, &start) in marks.iter().enumerate() {
        let end = marks.get(n + 1).copied().unwrap_or(text.len());
        if let Some(q) = (Blob {
            text: &text[start..end],
        })
        .string("followups")
        {
            followups.push(q);
        }
    }

    let confidence = whole.number("confidence").unwrap_or(0.0).clamp(0.0, 1.0);
    let stale_frame = whole.string("stale_frame").is_some();

    Some(Lesson {
        screen_transcript: transcript,
        explanation,
        confidence,
        stale_frame,
        annotations,
        followups,
    })
}

fn followup_starts(text: &str) -> Vec<usize> {
    text.match_indices("\"followups\"")
        .map(|(i, _)| i)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The real failure from the live run: the model emitted a bare object body
    // with no braces around each annotation, so serde saw the key "label" where
    // a whole Annotation object was expected.
    const MISSING_BRACES: &str = r#"{
      "screen_transcript": "vim src/main.rs",
      "explanation": "The error is on line 12.",
      "confidence": 0.8,
      "stale_frame": false,
      "annotations": [
        "kind": "box",
        "target": { "norm_rect": [0.1, 0.2, 0.5, 0.06] },
        "label": "the red line"
      ]
    }"#;

    #[test]
    fn recovers_a_lesson_with_missing_braces() {
        let l = salvage(MISSING_BRACES).expect("should salvage");
        assert_eq!(l.explanation, "The error is on line 12.");
        assert_eq!(l.screen_transcript, "vim src/main.rs");
        assert!((l.confidence - 0.8).abs() < 0.001);
        assert_eq!(l.annotations.len(), 1);
        assert_eq!(l.annotations[0].label.as_deref(), Some("the red line"));
        match &l.annotations[0].target {
            Target::NormRect { norm } => {
                assert!((norm.x - 0.1).abs() < 0.001);
                assert!((norm.h - 0.06).abs() < 0.001);
            }
            other => panic!("expected a norm rect, got {other:?}"),
        }
    }

    #[test]
    fn reads_an_object_shaped_rect() {
        let text = r#"{"explanation":"x","annotations":[
            {"kind":"underline","target":{"element_id":"e42"},"label":"link"}]}"#;
        let l = salvage(text).expect("should salvage");
        assert_eq!(l.annotations.len(), 1);
        match &l.annotations[0].target {
            Target::Element { element } => assert_eq!(element, "e42"),
            other => panic!("expected element, got {other:?}"),
        }
    }

    #[test]
    fn salvages_prose_even_with_no_annotations() {
        let text = r#"{"explanation":"all good","confidence":0.5,"annotations":[]}"#;
        let l = salvage(text).expect("should salvage");
        assert_eq!(l.explanation, "all good");
        assert!(l.annotations.is_empty());
    }

    #[test]
    fn salvages_a_truncated_tail() {
        // Model ran out of tokens mid-annotation. The explanation came first
        // and is intact; that is what the user needs to see.
        let text = r#"{"screen_transcript":"t","explanation":"the summary","confidence":0.7,
            "annotations":[{"kind":"box","target":{"norm_rect":[0.2,0.3,0.4,0.5]},"lab"#;
        let l = salvage(text).expect("should salvage the intact part");
        assert_eq!(l.explanation, "the summary");
        assert_eq!(
            l.annotations.len(),
            1,
            "rect is complete even though label is cut"
        );
    }

    #[test]
    fn returns_none_when_there_is_no_explanation() {
        assert!(salvage(r#"{"annotations":[]}"#).is_none());
        assert!(salvage("total garbage, not json at all").is_none());
    }

    #[test]
    fn ignores_a_quote_in_the_explanation() {
        // The word "label" inside the explanation prose must not be mistaken
        // for the annotation field.
        let text = r#"{"explanation":"set the \"label\" to foo","annotations":[]}"#;
        let l = salvage(text).expect("should salvage");
        assert_eq!(l.explanation, r#"set the "label" to foo"#);
    }

    #[test]
    fn clamps_out_of_range_rects() {
        let text = r#"{"explanation":"x","annotations":[
            {"kind":"box","target":{"norm_rect":[1.4,-0.2,0.5,2.0]}}]}"#;
        let l = salvage(text).expect("should salvage");
        match &l.annotations[0].target {
            Target::NormRect { norm } => {
                assert!((norm.x - 1.0).abs() < 0.001, "x clamped");
                assert!((norm.y - 0.0).abs() < 0.001, "y clamped");
                assert!((norm.h - 1.0).abs() < 0.001, "h clamped");
            }
            other => panic!("expected norm rect, got {other:?}"),
        }
    }
}
