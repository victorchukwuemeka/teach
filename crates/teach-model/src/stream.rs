//! Pulling one readable field out of a JSON reply that is still arriving.
//!
//! Without this, streaming would show the user raw JSON appearing character by
//! character. With it, they see the sentence and the syntax never appears.
//!
//! It is a small state machine, and that is all it is:
//!
//! ```text
//!   Seek  -- scanning the raw bytes for "explanation"
//!   |        (a chunk boundary may split the word in half, so a short
//!   |         overlap is always retained)
//!   AwaitColon   -- name matched, waiting for the `:` to arrive
//!   AwaitQuote   -- colon matched, waiting for the opening `"` to arrive
//!   Value -- inside the string, decoding it and passing text out
//!   |        (handling \" \\ \n so they neither end the string early
//!   |         nor print as garbage)
//!   Done  -- closing quote arrived, field complete
//! ```
//!
//! We rely on the field order in `SYSTEM_PROMPT`, which puts `explanation`
//! before `annotations`. That is deliberate: the explanation is what a person
//! wants to read, so it has to arrive first.

use serde_json::Value;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum State {
    /// Looking for the field name.
    Seek,
    /// Name matched; waiting for the colon. Kept separate so a chunk boundary
    /// landing here cannot lose the match.
    AwaitColon,
    /// Colon seen; waiting for the opening quote. Never re-expects the colon.
    AwaitQuote,
    /// Inside the string value.
    Value,
    /// Field complete.
    Done,
}

pub struct FieldReader {
    needle: Vec<char>,
    /// Unread characters, plus a small already-examined overlap so a needle
    /// straddling a chunk boundary is still matched.
    scan: Vec<char>,
    /// Index of the first character in `scan` that has not been consumed.
    pos: usize,
    state: State,
    out: String,
}

impl FieldReader {
    pub fn new(field: &str) -> Self {
        Self {
            needle: format!("\"{field}\"").chars().collect(),
            scan: Vec::new(),
            pos: 0,
            state: State::Seek,
            out: String::new(),
        }
    }

    /// The next unconsumed character, if any.
    fn peek(&self) -> Option<char> {
        self.scan.get(self.pos).copied()
    }

    fn take(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    /// Drop consumed characters, and the overlap we keep in case a needle
    /// straddles the boundary.
    fn compact(&mut self) {
        let keep = self.needle.len().saturating_sub(1);
        let consumed = self.pos;
        if consumed > self.scan.len().saturating_sub(keep) {
            self.scan.drain(..consumed);
            self.pos = 0;
        }
    }

    /// Feed a chunk of raw reply. Returns newly readable text — usually empty,
    /// because most arriving characters are JSON punctuation we do not want.
    pub fn feed(&mut self, chunk: &str) -> String {
        if self.state == State::Done {
            return String::new();
        }
        self.scan.extend(chunk.chars());
        let mut newly = String::new();

        loop {
            match self.state {
                State::Seek => {
                    // Is the needle present in the unread part?
                    let needle: String = self.needle.iter().collect();
                    let hay: String = self.scan[self.pos..].iter().collect();
                    match hay.find(&needle) {
                        Some(byte_idx) => {
                            let consumed = hay[..byte_idx].chars().count();
                            self.pos += consumed + self.needle.len();
                            self.state = State::AwaitColon;
                        }
                        None => {
                            // Not here. Retain a short tail so a needle split
                            // across this boundary is still caught next time.
                            let available = self.scan.len() - self.pos;
                            let keep = self.needle.len().saturating_sub(1);
                            self.pos += available.saturating_sub(keep);
                            self.compact();
                            break;
                        }
                    }
                }

                State::AwaitColon => {
                    // The field name is behind us. Consume the colon exactly
                    // once, here.
                    while matches!(self.peek(), Some(c) if c.is_whitespace()) {
                        self.take();
                    }
                    match self.peek() {
                        // The colon has not arrived yet. Wait — but stay in
                        // this state. Falling back to Seek here would forget
                        // that the name already matched, and the field would be
                        // lost at every chunk boundary.
                        None => break,
                        Some(':') => {
                            self.take();
                            self.state = State::AwaitQuote;
                        }
                        Some(_) => {
                            // Not a field after all: the text appeared inside
                            // another string. The needle is already consumed,
                            // so this cannot loop forever.
                            self.take();
                            self.state = State::Seek;
                        }
                    }
                }

                State::AwaitQuote => {
                    // The colon is already gone. All that is left is optional
                    // whitespace and the opening quote.
                    while matches!(self.peek(), Some(c) if c.is_whitespace()) {
                        self.take();
                    }
                    match self.peek() {
                        // Not arrived yet: wait. Note that `None` must never be
                        // confused with "wrong character" — that mistake
                        // silently ends the stream at every chunk boundary.
                        None => break,
                        Some('"') => {
                            self.take();
                            self.state = State::Value;
                        }
                        Some(_) => {
                            // The field exists but is not a string, so there is
                            // nothing to stream.
                            self.take();
                            self.state = State::Done;
                        }
                    }
                }

                State::Value => {
                    // Remember where this character began. An escape may need
                    // to be rewound to exactly here if the characters after the
                    // backslash have not arrived yet.
                    let start = self.pos;
                    let Some(c) = self.take() else {
                        break; // chunk ended mid-value; wait for more
                    };
                    match c {
                        '"' => {
                            self.state = State::Done;
                            break;
                        }
                        '\\' => {
                            let Some(esc) = self.take() else {
                                self.pos = start;
                                break;
                            };
                            match self.decode_escape(esc) {
                                Some(ch) => newly.push(ch),
                                None => {
                                    // Incomplete escape: rewind past the
                                    // backslash and wait for the rest.
                                    self.pos = start;
                                    break;
                                }
                            }
                        }
                        other => newly.push(other),
                    }
                }

                State::Done => break,
            }
        }

        self.out.push_str(&newly);
        newly
    }

    /// Turn a JSON escape into the character it stands for.
    ///
    /// Returns `None` when the escape is incomplete because the rest of it has
    /// not arrived yet. In that case the buffer position is left untouched, so
    /// the caller can rewind and retry when more data arrives. Emitting a
    /// replacement character here instead would corrupt the text at every
    /// chunk boundary.
    fn decode_escape(&mut self, esc: char) -> Option<char> {
        let c = match esc {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'b' => '\u{8}',
            'f' => '\u{c}',
            '/' => '/',
            '"' => '"',
            '\\' => '\\',
            'u' => {
                let save = self.pos;
                let Some(cp) = self.take_hex4() else {
                    self.pos = save;
                    return None;
                };
                if (0xD800..0xDC00).contains(&cp) {
                    // A high surrogate: a low one follows as another \uXXXX.
                    let pair_save = self.pos;
                    if self.peek() == Some('\\') {
                        self.take();
                        if self.take() == Some('u') {
                            if let Some(low) = self.take_hex4() {
                                if (0xDC00..0xE000).contains(&low) {
                                    let combined =
                                        0x10000 + ((cp - 0xD800) * 0x400) + (low - 0xDC00);
                                    return char::from_u32(combined);
                                }
                            }
                        }
                    }
                    // No valid pair. Either the rest has not arrived, or this
                    // really is a lone surrogate. If the buffer ends right here
                    // (or holds the start of the next escape) we must wait,
                    // because the answer would differ once more data lands.
                    let rest: String = self.scan[self.pos..].iter().collect();
                    if rest.is_empty() || rest == "\\" || rest == "\\u" {
                        self.pos = pair_save;
                        return None;
                    }
                    self.pos = pair_save;
                    return Some('\u{fffd}');
                }
                char::from_u32(cp).unwrap_or('\u{fffd}')
            }
            other => other,
        };
        Some(c)
    }

    /// Consume exactly four hex digits, or rewind and report failure.
    fn take_hex4(&mut self) -> Option<u32> {
        let save = self.pos;
        let mut hex = String::new();
        for _ in 0..4 {
            match self.take() {
                Some(c) => hex.push(c),
                None => {
                    self.pos = save;
                    return None;
                }
            }
        }
        match u32::from_str_radix(&hex, 16) {
            Ok(v) => Some(v),
            Err(_) => {
                self.pos = save;
                None
            }
        }
    }

    pub fn text(&self) -> &str {
        &self.out
    }

    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }
}

/// Read the same field out of a *complete* reply using the real JSON parser,
/// so a streamed value can be checked against the authoritative one.
pub fn field_from_complete(json_text: &str, field: &str) -> Option<String> {
    let start = json_text.find('{')?;
    let end = json_text.rfind('}')?;
    let v: Value = serde_json::from_str(&json_text[start..=end]).ok()?;
    v.get(field)?.as_str().map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed a string in fixed-size chunks, to prove chunk boundaries are safe.
    fn feed_all(r: &mut FieldReader, s: &str, chunk: usize) -> String {
        let mut out = String::new();
        for piece in s.chars().collect::<Vec<_>>().chunks(chunk) {
            let piece: String = piece.iter().collect();
            out.push_str(&r.feed(&piece));
        }
        out
    }

    #[test]
    fn extracts_field_and_ignores_surrounding_json() {
        let raw =
            r#"{"screen_transcript":"hi","explanation":"Two plus two is four.","confidence":0.9}"#;
        for chunk in [1usize, 3, 7, 1000] {
            let mut r = FieldReader::new("explanation");
            assert_eq!(
                feed_all(&mut r, raw, chunk),
                "Two plus two is four.",
                "chunk {chunk}"
            );
            assert!(r.is_done(), "chunk {chunk}");
        }
    }

    #[test]
    fn survives_a_needle_split_across_chunks() {
        let raw = r#"{"explanation":"Hello there."}"#;
        for chunk in 1..=6 {
            let mut r = FieldReader::new("explanation");
            assert_eq!(
                feed_all(&mut r, raw, chunk),
                "Hello there.",
                "chunk {chunk}"
            );
        }
    }

    #[test]
    fn handles_escapes_without_ending_the_string_early() {
        let raw = r#"{"explanation":"He said \"hi\" and left."}"#;
        for chunk in [1usize, 2, 5, 999] {
            let mut r = FieldReader::new("explanation");
            assert_eq!(
                feed_all(&mut r, raw, chunk),
                r#"He said "hi" and left."#,
                "chunk {chunk}"
            );
        }
    }

    #[test]
    fn newlines_and_tabs_survive() {
        let raw = r#"{"explanation":"line one\nline\ttwo"}"#;
        let mut r = FieldReader::new("explanation");
        assert_eq!(feed_all(&mut r, raw, 3), "line one\nline\ttwo");
    }

    #[test]
    fn agrees_with_the_real_parser() {
        let raw = r#"{"screen_transcript":"t","explanation":"A = B^2 + C\nnext","confidence":0.5}"#;
        let mut r = FieldReader::new("explanation");
        let streamed = feed_all(&mut r, raw, 5);
        assert_eq!(streamed, field_from_complete(raw, "explanation").unwrap());
    }

    #[test]
    fn whitespace_around_the_colon_is_fine() {
        for raw in [
            r#"{"explanation" : "spaced"}"#,
            r#"{"explanation":   "spaced"}"#,
            "{\"explanation\"\n:\n\"spaced\"}",
        ] {
            let mut r = FieldReader::new("explanation");
            assert_eq!(feed_all(&mut r, raw, 1), "spaced", "{raw}");
        }
    }

    #[test]
    fn the_word_inside_another_string_is_not_mistaken_for_the_field() {
        let raw =
            r#"{"screen_transcript":"the explanation is unclear","explanation":"Clear now."}"#;
        let mut r = FieldReader::new("explanation");
        assert_eq!(feed_all(&mut r, raw, 4), "Clear now.");
    }

    #[test]
    fn unicode_escapes_decode() {
        let raw = r#"{"explanation":"caf\u00e9 \u2713"}"#;
        let mut r = FieldReader::new("explanation");
        assert_eq!(feed_all(&mut r, raw, 1), "café ✓");
    }
}
