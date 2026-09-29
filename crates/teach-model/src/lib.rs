//! The brain. One trait, several providers, one hard requirement: the answer
//! must come back as a [`Lesson`], not as prose.
//!
//! Why the trait exists: the brain is the one part we may want to swap. A
//! better model, a cheaper model, a local model running offline. If the rest of
//! the app knows nothing about which one it is talking to, that swap is one
//! line of config instead of a rewrite.

use teach_core::{Lesson, Observation};

pub mod claude;
pub mod fallback;
pub mod mock;
pub mod salvage;
pub mod stream;
pub mod vivid;

pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// A piece of an answer arriving.
///
/// Two channels, not one, and that is a lesson learned the hard way. The model
/// writes `screen_transcript` before `explanation`, so streaming only the
/// explanation means the user stares at nothing for the whole transcription —
/// measured at 21s on a busy screen. Showing both means something appears as
/// soon as the model produces anything at all, and the transcription is
/// genuinely worth reading: it is the user seeing their own screen recognised.
#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    /// Part of the on-screen transcription.
    Transcript(String),
    /// Part of the explanation.
    Explanation(String),
    /// Not part of the answer: something the *provider* is telling us, so the
    /// user is not left in silence while we retry a service that is refusing.
    ///
    /// Measured: this deployment returns `model_error` for a large fraction of
    /// requests, in 1–4 seconds, and its availability changes over minutes. So
    /// the wait for a retry is only tolerable if it is visible — otherwise it is
    /// indistinguishable from a hang.
    Status(String),
}

pub trait Reasoner {
    /// Name shown in logs, so it is obvious which brain is in use.
    fn name(&self) -> &str;

    /// Look at an observation and return a lesson.
    ///
    /// `on_delta` is called repeatedly as the model writes, so the caller can
    /// show the answer growing instead of showing nothing and then everything.
    /// Each call carries only new text, so the caller can simply append.
    ///
    /// The returned [`Lesson`] is always complete and authoritative: streaming
    /// is a progress report, not a different answer. The callback is for
    /// responsiveness, the return value is for correctness.
    fn explain(&self, obs: &Observation, on_delta: &mut dyn FnMut(Delta)) -> Res<Lesson>;
}

/// The instruction sent with every request. This *is* the product contract:
/// what the model is allowed to say, and the exact shape of what comes back.
///
/// Two rules do the heavy lifting:
///
/// 1. **Transcribe before explaining.** A formula in a video is a picture to
///    the model. Making it write down what is on screen first is cheap,
///    checkable, and the difference between a grounded explanation and a
///    confident fabrication.
/// 2. **Never emit screen coordinates.** Annotations name an element id from
///    the list we sent, or give a rectangle normalised to 0..1 of the image.
///    See [`teach_core::Target`].
pub const SYSTEM_PROMPT: &str = r##"
You are a patient tutor looking at a screenshot of the user's screen.

You will receive: an image, optionally a list of numbered UI elements, optionally
a transcript of what has been said out loud, and optionally a question.

Reply with a single JSON object and nothing else. No prose, no markdown fences.

Schema:
{
  "screen_transcript": string,   // <=40 chars naming what KIND of screen this is
  "explanation": string,         // markdown; wrap maths in $...$
  "annotations": [
    {
      "kind": "box" | "highlight" | "arrow" | "ghost_cursor" | "text" | "spotlight",
      "target": { "element": "e12" }        // an id from the element list, OR
               | { "norm": {x,y,w,h} },     // normalised 0..1 within the image
      "label": string | null,               // short caption
      "color": "#rrggbb" | null,
      "strength": number                    // 0..1, default 1
    }
  ],
  "followups": string[],         // 2-3 questions the user might ask next
  "confidence": number,          // 0..1
  "stale_frame": boolean
}

Rules:
- Transcribe what is on screen BEFORE explaining it. Never skip this.
- TRANSCRIBING IS NOT THE JOB. `screen_transcript` is a *caption* for the user's
  own screen, not a copy of it. Measured: asked to "transcribe what is visible",
  one model spent 190 seconds reproducing every character of a terminal window
  — 4600+ characters of shell commands, terminated in a run of `<unk>` tokens,
  and produced no explanation at all. The user saw a worse version of the
  window they were already looking at.
  So: `screen_transcript` is AT MOST 40 characters, naming what kind of thing
  is on screen ("a terminal running a build", "a code editor", "a video"). If
  the screen is full of small text, describe the *category* and move on. Never
  copy out body text, command lines, file contents or log output.
- NEVER use absolute pixel coordinates. "norm" is 0..1 of the image you were sent.
- Prefer an element id over "norm" whenever the element list contains a match.
- Annotate the smallest region that makes the point. A box around one button
  beats a box around a window.
- Write maths so it survives a small pixel font. Inside $...$ use plain
  notation — x^2, sqrt(2), a <= b, dy/dx — plus these symbols:
  √ ² ³ π θ ∫ Σ ≈ ≠ ≤ ≥ ± × ÷ ° → ←
  Do NOT use LaTeX commands like \frac, \sum or \int. They will not render,
  and a broken formula is worse than a plain one.
- Use ONLY the ASCII characters listed above in `explanation` and in `label`.
  If a model's tokenizer cannot represent a character it emits `<unk>`, and a
  screen full of `<unk>` is worse than no screen. So: no `…`, no `—`, no `–`,
  no curly quotes. Use "..." and "-". The only non-ASCII characters permitted
  are the maths symbols listed above.
- Use "text" as the annotation kind when the region is a formula: put the name
  or the simplified expression in "label" and it will be drawn onto the region.
- If the screen does not make sense or you are unsure, set confidence below 0.5
  and say what is missing in the explanation. Do not invent content.
- If the image is a video frame or canvas with no accessible elements, "norm"
  is the only option. That is expected and fine.
- Explain for someone who is stuck, not someone who asked a formal question.

LENGTH BUDGET — this matters more than it looks:
- A long answer is worse than no answer here. The user is waiting, staring at
  their screen. Write `explanation` in AT MOST 3 short sentences.
- `screen_transcript` is capped at 40 characters. It names the kind of screen,
  it does not copy it. See the rule above; this one has been learned the hard
  way.
- AT MOST 3 annotations. Three good ones beat ten mediocre ones.
- OMIT `followups` unless they are genuinely useful. An empty list is fine.
- Stay under 400 tokens in total. Being brief is not a lesser answer here — a
  truncated reply is a broken one, because the JSON never closes.
"##;

/// Build the text half of the request: what we know, and what was asked.
///
/// Note the order. Image and text are separate parts of one message, because
/// vision models expect the picture and the words as siblings — not words with
/// a picture glued inside them.
pub(crate) fn build_user_message(obs: &Observation) -> String {
    let mut text = String::new();

    text.push_str(&format!(
        "Image size: {}x{} pixels.\n",
        obs.frame_width, obs.frame_height
    ));

    if !obs.window_title.is_empty() {
        text.push_str(&format!("Window title: {}\n", obs.window_title));
    }

    if !obs.elements.is_empty() {
        text.push_str("\nUI elements you may reference by id:\n");
        for e in &obs.elements {
            text.push_str(&format!(
                "  {}  {} \"{}\" at x={} y={} w={} h={}{}\n",
                e.id,
                e.role,
                e.name,
                e.rect.x,
                e.rect.y,
                e.rect.w,
                e.rect.h,
                if e.focused { "  [FOCUSED]" } else { "" }
            ));
        }
    } else {
        text.push_str(
            "\nNo UI element list was available. The content is probably a video \
             frame, a canvas or an image, so use normalised rectangles.\n",
        );
    }

    if !obs.transcript.is_empty() {
        text.push_str("\nWhat has been said out loud recently:\n\"");
        text.push_str(&obs.transcript.join(" "));
        text.push_str("\"\n");
    }

    match &obs.question {
        Some(q) if !q.trim().is_empty() => {
            text.push_str(&format!("\nThe user asks: {q}\n"));
        }
        _ => {
            text.push_str(
                "\nThe user did not ask anything specific. Explain what they are \
                 looking at, in the order a tutor would: name what is on screen, \
                 then explain the part they are most likely stuck on.\n",
            );
        }
    }

    text
}

/// How long we allow a reply to run, and how many times we retry.
///
/// These numbers are not arbitrary, and one of them changed after measuring the
/// live service rather than reading about it. A short answer arrives in ~2s and
/// the first token of a streamed answer in ~4.6s. The service intermittently
/// returns `model_error`, and — measured over an afternoon — it does so in 1–4
/// seconds, for requests of any size, with availability drifting on a timescale
/// of minutes. An identical request scored 3/3 and then 0/3 with nothing changed
/// on our side.
///
/// So the number that matters is not "how long is one failure" but "how much
/// wall clock will the user sit and wait". Failures are fast, which makes
/// retrying cheap, and the overlay goes up in ~200ms showing the captured frame
/// regardless — so spending up to about a minute here is far better than
/// giving up at fifteen and leaving the user with nothing. See ARCHITECTURE §6.7.
pub(crate) const ATTEMPTS: u32 = 10;

/// POST JSON and read the reply, retrying transient failures with backoff.
///
/// `model_error` means "the model service is unavailable right now", which is
/// exactly the kind of failure that succeeds on a second try. Retrying is not
/// paranoia here; it is the difference between a working app and a coin flip.
pub(crate) fn post_json(url: &str, headers: &[(&str, String)], body: &str) -> Res<String> {
    let mut last = String::new();

    for attempt in 1..=ATTEMPTS {
        if attempt > 1 {
            let backoff = std::time::Duration::from_millis(400 * 2u64.pow(attempt - 2));
            eprintln!("  retry {attempt}/{ATTEMPTS} in {backoff:?} — {last}");
            std::thread::sleep(backoff);
        }

        let mut req = ureq::post(url);
        for (k, v) in headers {
            req = req.header(*k, v);
        }

        match req.send(body.as_bytes()) {
            Ok(mut resp) => match resp.body_mut().read_to_string() {
                Ok(text) => return Ok(text),
                Err(e) => last = format!("could not read body: {e}"),
            },
            Err(e) => {
                // A rejected request will not fix itself; a busy service will.
                let msg = e.to_string();
                if msg.contains("400") || msg.contains("401") || msg.contains("404") {
                    return Err(format!("request rejected: {msg}").into());
                }
                last = msg;
            }
        }
    }

    Err(format!("gave up after {ATTEMPTS} attempts: {last}").into())
}

/// Pull a [`Lesson`] out of a reply.
///
/// Models wrap JSON in prose surprisingly often, so find the outermost braces
/// rather than trusting the whole string. A real product would retry and repair
/// here; for now we report the failure loudly, because silently drawing
/// nothing is the worst possible outcome.
/// Cap a runaway field, and say so.
///
/// The prompt already asks for a short transcript and it is still ignored —
/// measured: one model wrote 4600+ characters reproducing an entire terminal,
/// then filled with `<unk>` and never produced an explanation. A prompt is a
/// request, not a guarantee, and a field that can swallow the whole answer has
/// to be bounded by the code that draws it.
fn trim_overlong_fields(lesson: &mut Lesson) {
    const CAP: usize = 80;
    if lesson.screen_transcript.chars().count() > CAP {
        let kept: String = lesson.screen_transcript.chars().take(CAP).collect();
        eprintln!(
            "  transcript was {} chars; cut to {CAP} (the model ignored the budget)",
            lesson.screen_transcript.chars().count()
        );
        lesson.screen_transcript = format!("{}...", kept.trim_end());
    }
}

/// Replace typographic characters the models keep emitting anyway.
///
/// Measured: the same model that was told to avoid `—` and `…` used both
/// anyway, and its own tokenizer cannot represent them — so they arrive at the
/// overlay as `<unk>`, which then renders as a row of unknown-glyph dots. The
/// prompt is asked; this is enforced.
fn asciify(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{2014}' | '\u{2013}' | '\u{2011}' | '\u{2212}' => out.push('-'), // dashes
            '\u{2026}' => out.push_str("..."),                                  // ellipsis
            '\u{2018}' | '\u{2019}' => out.push('\''),                          // curly single
            '\u{201C}' | '\u{201D}' => out.push('"'),                           // curly double
            '\u{00A0}' => out.push(' '),                                        // nbsp
            _ => out.push(c),
        }
    }
    out
}

/// Clean every string the model will be asked to draw, in one pass.
fn asciify_lesson(lesson: &mut Lesson) {
    lesson.screen_transcript = asciify(&lesson.screen_transcript);
    lesson.explanation = asciify(&lesson.explanation);
    for a in lesson.annotations.iter_mut() {
        if let Some(label) = a.label.take() {
            a.label = Some(asciify(&label));
        }
    }
}

pub(crate) fn parse_lesson(text: &str, obs: &Observation) -> Res<Lesson> {
    let start = text.find('{').ok_or("no JSON object in the reply")?;
    let end = text.rfind('}').ok_or("no JSON object in the reply")?;
    let json = &text[start..=end];

    match serde_json::from_str::<Lesson>(json) {
        Ok(mut lesson) => {
            // The model cannot see whether the frame moved while it was writing,
            // so whatever it claims is worthless. The caller owns the truth: it
            // has the frame we sent and can re-capture to check.
            lesson.stale_frame = false;
            asciify_lesson(&mut lesson);
            trim_overlong_fields(&mut lesson);
            eprintln!(
                "  parsed lesson: {} annotations, {} elements available, confidence {:.2}",
                lesson.annotations.len(),
                obs.elements.len(),
                lesson.confidence
            );
            Ok(lesson)
        }
        Err(strict_err) => {
            // Strict parsing failed. Before giving up, try to salvage what we
            // can: a slightly wrong drawing beats no answer at all, and the
            // explanation is what the user has been waiting for.
            if let Some(mut lesson) = salvage::salvage(json) {
                lesson.stale_frame = false;
                eprintln!(
                    "--- reply was not valid JSON ({strict_err}); salvaged {} annotation(s), confidence {:.2}",
                    lesson.annotations.len(),
                    lesson.confidence
                );
                return Ok(lesson);
            }
            eprintln!("--- model reply could not be parsed: {strict_err}");
            eprintln!(
                "--- first 700 chars: {}",
                &text.chars().take(700).collect::<String>()
            );
            Err(format!("bad lesson JSON: {strict_err}").into())
        }
    }
}

/// Pick a provider from the environment, in order of preference.
///
/// Falls back to the mock so the app always runs, with or without a key.
pub fn from_env() -> Box<dyn Reasoner> {
    if let Ok(key) = std::env::var("VIVID_API_KEY") {
        if !key.trim().is_empty() {
            return Box::new(vivid::Vivid::new(key));
        }
    }
    if let Ok(key) = std::env::var("ANTHROPIC_API_KEY") {
        if !key.trim().is_empty() {
            return Box::new(claude::Claude::new(key));
        }
    }
    Box::new(mock::Mock::new())
}

/// The backup brain, used only when the primary is refusing.
///
/// Kept separate from [`from_env`] on purpose. Which provider to *use* is a
/// product decision; when to *reach for* a second one is a reliability
/// decision, and the two should not be decided by the same line of config.
pub fn fallback_from_env() -> Option<Box<dyn Reasoner>> {
    for var in ["TEACH_FALLBACK_API_KEY", "OPENROUTER_API_KEY"] {
        if let Ok(key) = std::env::var(var) {
            if !key.trim().is_empty() {
                return Some(Box::new(fallback::Fallback::new(key)));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs() -> Observation {
        Observation {
            image_png: vec![],
            frame_width: 100,
            frame_height: 50,
            window_title: "t".into(),
            elements: vec![],
            question: None,
            transcript: vec![],
        }
    }

    fn parse(s: &str) -> Lesson {
        parse_lesson(s, &obs()).expect("should parse")
    }

    /// Reproduces what the free model actually emitted: a one-liner with a
    /// non-breaking hyphen, which its own tokenizer cannot represent, so the
    /// overlay was about to draw it as `<unk>`.
    #[test]
    fn strips_typographic_characters_the_model_ignores_the_prompt_about() {
        // Literal characters, exactly as the model emitted them: a non-breaking
        // hyphen and an ellipsis, neither of which its tokenizer can represent.
        let l = parse(
            "{\"screen_transcript\":\"terminal\",\
             \"explanation\":\"one\u{2011}liner then 2 runs\u{2026} it worked\",\
             \"marks\":[]}",
        );
        assert!(!l.explanation.contains('\u{2011}'), "nb-hyphen survived");
        assert!(!l.explanation.contains('\u{2026}'), "ellipsis survived");
        assert!(l.explanation.contains("one-liner"), "{:?}", l.explanation);
        assert!(l.explanation.contains("2 runs..."), "{:?}", l.explanation);
    }

    #[test]
    fn asciify_leaves_ordinary_text_and_maths_alone() {
        assert_eq!(asciify("plain ASCII 42 = 42"), "plain ASCII 42 = 42");
        // The maths symbols are the one documented exception: they are meant
        // to be drawn, and the bitmap font has glyphs for them.
        assert_eq!(asciify("x\u{00B2} + y\u{00B2}"), "x\u{00B2} + y\u{00B2}");
    }

    /// The prompt asks for at most 40 characters of transcript; this model
    /// wrote 4600+. The cap in code is what actually protects the overlay.
    #[test]
    fn caps_a_transcript_that_ignores_its_budget() {
        let long = "x".repeat(4600);
        let json =
            format!(r#"{{"screen_transcript":"{long}","explanation":"short enough","marks":[]}}"#);
        let l = parse(&json);
        assert!(
            l.screen_transcript.chars().count() <= 84,
            "cap not applied: {}",
            l.screen_transcript.chars().count()
        );
        assert_eq!(l.explanation, "short enough", "explanation was harmed");
    }
}
