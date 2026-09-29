//! Vivid as the brain. This is the provider that actually runs on this machine.
//!
//! Vivid speaks the OpenAI chat format, so the shape is familiar: a `messages`
//! array, and a picture expressed as a `data:` URL inside a user message.
//! Nothing here is Vivid-specific except the URL and the auth header.
//!
//! The interesting part is [`Reasoner::explain`]: it asks the server to
//! `stream`, then reads the reply line by line, handing each fragment of the
//! explanation to the caller as it lands.

use std::io::{BufRead, BufReader};

use base64::Engine;
use serde_json::json;
use teach_core::{Lesson, Observation};

use crate::stream::FieldReader;
use crate::{build_user_message, parse_lesson, Delta, Reasoner, Res, SYSTEM_PROMPT};

pub struct Vivid {
    api_key: String,
    model: String,
    base_url: String,
}

impl Vivid {
    pub fn new(api_key: String) -> Self {
        Self {
            api_key,
            model: std::env::var("VIVID_MODEL").unwrap_or_else(|_| "vivid-chat".into()),
            base_url: std::env::var("VIVID_BASE_URL")
                .unwrap_or_else(|_| "https://vivid.tsionark.io/v1".into()),
        }
    }

    fn request_body(&self, obs: &Observation) -> serde_json::Value {
        let b64 = base64::engine::general_purpose::STANDARD.encode(&obs.image_png);
        json!({
            "model": self.model,
            // Measured: the service fails far more often on requests that want
            // a long generation, and a truncated reply is useless because the
            // JSON never closes. So the cap is not a style choice.
            "max_tokens": 700,
            "stream": true,
            // Ask for JSON and it gives JSON, rather than hoping prose happens
            // to contain something parseable.
            "response_format": { "type": "json_object" },
            "messages": [
                { "role": "system", "content": SYSTEM_PROMPT },
                { "role": "user", "content": [
                    {
                        "type": "image_url",
                        "image_url": { "url": format!("data:image/png;base64,{b64}") }
                    },
                    { "type": "text", "text": build_user_message(obs) }
                ]}
            ]
        })
    }
}

impl Reasoner for Vivid {
    fn name(&self) -> &str {
        &self.model
    }

    fn explain(&self, obs: &Observation, on_delta: &mut dyn FnMut(Delta)) -> Res<Lesson> {
        let body = self.request_body(obs).to_string();
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));

        let mut last_err = String::new();
        let mut said_anything = false;

        for attempt in 1..=crate::ATTEMPTS {
            if attempt > 1 {
                // Once text has been shown we must not start over: the user has
                // already read it, and silently replacing it is worse than
                // stopping short.
                if said_anything {
                    break;
                }
                let backoff = std::time::Duration::from_millis(400 * 2u64.pow(attempt - 2).min(3));
                // Say what is happening. The measured failure mode is a refusal
                // that arrives in 1-4 seconds and repeats for minutes, so a
                // silent retry loop is indistinguishable from a hung app.
                on_delta(Delta::Status(format!(
                    "the model service refused that ({attempt}/{}) - trying again in {:?}",
                    crate::ATTEMPTS,
                    backoff
                )));
                eprintln!(
                    "  retry {attempt}/{} in {backoff:?} — {last_err}",
                    crate::ATTEMPTS
                );
                std::thread::sleep(backoff);
            }

            match stream_once(
                &url,
                &body,
                &self.api_key,
                on_delta,
                obs,
                &mut said_anything,
            ) {
                Ok(lesson) => return Ok(lesson),
                Err(e) => {
                    last_err = e.to_string();
                    if said_anything {
                        // Fall through to the partial-text recovery below.
                        break;
                    }
                }
            }
        }

        // The service failed after we had already shown the user some text.
        // Throwing that away would be the worst outcome, so salvage it: the
        // explanation is on screen even though the annotations never arrived.
        if said_anything {
            return Ok(partial_lesson(&last_err));
        }

        Err(format!("gave up after {} attempts: {last_err}", crate::ATTEMPTS).into())
    }
}

/// One streaming attempt. Calls `on_text` as the explanation arrives.
///
/// `emitted` is set once the first text reaches the user, which is what tells
/// the caller a retry would be visible — and therefore not allowed.
#[allow(clippy::too_many_arguments)]
fn stream_once(
    url: &str,
    body: &str,
    api_key: &str,
    on_delta: &mut dyn FnMut(Delta),
    obs: &Observation,
    emitted: &mut bool,
) -> Res<Lesson> {
    let resp = ureq::post(url)
        .header("authorization", format!("Bearer {api_key}"))
        .header("content-type", "application/json")
        .send(body.as_bytes())?;

    // The reply is a sequence of lines, each starting "data: ", each holding a
    // small JSON object. The last one is "data: [DONE]".
    // Bind the body first: it owns the reader, so it must outlive it.
    let mut body_stream = resp.into_body();
    let reader = BufReader::new(body_stream.as_reader());

    let mut raw = String::new(); // everything, for the final parse
                                 // One reader per visible field. The model writes the transcript first, so
                                 // this is what produces the first visible words.
    let mut transcript = FieldReader::new("screen_transcript");
    let mut explanation = FieldReader::new("explanation");

    for line in reader.lines() {
        let line = line?;
        let Some(payload) = line.trim().strip_prefix("data:") else {
            continue;
        };
        let payload = payload.trim();
        if payload == "[DONE]" {
            break;
        }

        // A server-side failure arrives as a normal line, not a status code.
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(payload) {
            if let Some(msg) = v.get("error").and_then(|e| e.get("message")) {
                return Err(format!("service error: {msg}").into());
            }
        }

        // Only the first choice's text content is part of the answer.
        let Some(delta) = serde_json::from_str::<serde_json::Value>(payload).ok() else {
            continue;
        };
        let piece = delta["choices"][0]["delta"]["content"].as_str();
        let Some(piece) = piece else { continue };

        raw.push_str(piece);
        for (reader, wrap) in [
            (&mut transcript, Delta::Transcript as fn(String) -> Delta),
            (&mut explanation, Delta::Explanation as fn(String) -> Delta),
        ] {
            let readable = reader.feed(piece);
            if !readable.is_empty() {
                *emitted = true;
                on_delta(wrap(readable));
            }
        }
    }

    if raw.is_empty() {
        return Err("stream produced no content".into());
    }
    parse_lesson(&raw, obs)
}

/// Build an honest lesson after a failure that happened mid-sentence.
///
/// The explanation text has already been shown, and the caller keeps its own
/// copy, so this deliberately carries no annotations and no confidence. The
/// point is to end the overlay cleanly rather than pretend nothing happened.
fn partial_lesson(why: &str) -> Lesson {
    Lesson {
        screen_transcript: String::new(),
        explanation: format!("(the model stopped early: {why})"),
        annotations: Vec::new(),
        followups: Vec::new(),
        confidence: 0.0,
        stale_frame: false,
    }
}
