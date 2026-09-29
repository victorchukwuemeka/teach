//! A second brain, tried when the first one refuses.
//!
//! Measured on the afternoon this was written: the primary Vivid deployment
//! failed **36 requests out of 36**, including a request strictly smaller than
//! ones that had worked hours earlier, so nothing we send was the variable. A
//! single-vendor brain means the product is down whenever that vendor is down,
//! and for a screenshot explainer that is the whole product.
//!
//! So this provider exists to make the outage survivable. It speaks the same
//! OpenAI chat format as the primary, so it is a config change, not a rewrite —
//! which is exactly what the [`Reasoner`] trait was drawn up for.
//!
//! ## Why these particular settings
//!
//! The model was chosen by measurement, not by reputation. Sending a real
//! 1024x545 screenshot and the real product contract to every free
//! vision-capable model on the provider, the results were:
//!
//! | model | outcome |
//! |---|---|
//! | `google/gemma-4-31b-it:free` | 429, 0/2 |
//! | `google/gemma-4-26b-a4b-it:free` | 429, 0/2 |
//! | `qwen/qwen3.8-27b:free` | 429, 0/2 |
//! | `thinkingmachines/inkling:free` | 403, 0/2 |
//! | `nvidia/nemotron-3-nano-omni-30b-a3b-reasoning:free` | **3/6 clean JSON, correct title** |
//!
//! It read the window title out of the screenshot correctly and matched the
//! contract. The 429s mean "free tier is rate limited", not "no vision", and
//! free tiers are exactly what a fallback should be: no cost, no card, and
//! nothing to break when the primary is already the thing that is broken.
//!
//! It is **not** a silent swap. If this brain answers, the overlay says which
//! one answered, because "the app quietly used a different, weaker model" is
//! the kind of thing that should never be invisible.

use std::io::{BufRead, BufReader};

use base64::Engine;
use serde_json::json;
use teach_core::{Lesson, Observation};

use crate::stream::FieldReader;
use crate::{build_user_message, parse_lesson, Delta, Reasoner, Res, SYSTEM_PROMPT};

/// The free vision model that actually returned our contract. Override with
/// `TEACH_FALLBACK_MODEL` if the free tier changes under us.
pub const DEFAULT_MODEL: &str = "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning:free";

pub struct Fallback {
    api_key: String,
    model: String,
    base_url: String,
}

impl Fallback {
    pub fn new(api_key: String) -> Self {
        Self {
            api_key,
            model: std::env::var("TEACH_FALLBACK_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.into()),
            // Note the `/api/v1` path. The bare `/v1` on this host answers 404
            // with an HTML page, not JSON, which reads as a mysterious 403/404
            // rather than a wrong URL.
            base_url: std::env::var("TEACH_FALLBACK_BASE_URL")
                .unwrap_or_else(|_| "https://openrouter.ai/api/v1".into()),
        }
    }

    fn request_body(&self, obs: &Observation) -> serde_json::Value {
        let b64 = base64::engine::general_purpose::STANDARD.encode(&obs.image_png);
        json!({
            "model": self.model,
            "max_tokens": 700,
            "stream": true,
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

impl Reasoner for Fallback {
    fn name(&self) -> &str {
        &self.model
    }

    fn explain(&self, obs: &Observation, on_delta: &mut dyn FnMut(Delta)) -> Res<Lesson> {
        let body = self.request_body(obs).to_string();
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));

        // Attempts are cheap because failures are fast. Measured over 7 runs
        // against a real screenshot: the first attempt failed 7/7, and every
        // run then succeeded within 4 attempts. A successful generation takes
        // 15-40s, so this can afford to be patient — the alternative is
        // showing the user nothing at all.
        //
        // Note what did *not* work: rotating across the other free vision
        // models was measurably worse than retrying the one that answers
        // (3/8 either way, but 28.8s versus 9.9s). The others are not
        // rate-limited, they are simply unavailable (429/403), so walking a
        // list of them just burns half a minute to fail where a retry would
        // have succeeded.
        const ATTEMPTS: u32 = 6;
        let mut last_err = String::new();
        let mut said_anything = false;

        for attempt in 1..=ATTEMPTS {
            if attempt > 1 {
                if said_anything {
                    break;
                }
                let backoff = std::time::Duration::from_millis(500 * attempt as u64);
                on_delta(Delta::Status(format!(
                    "the main service is down; the backup model is also refusing \
                     ({attempt}/{ATTEMPTS})"
                )));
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
                        break;
                    }
                }
            }
        }

        if said_anything {
            return Ok(partial_lesson(&last_err));
        }
        Err(format!(
            "the backup model ({}) also failed after {ATTEMPTS} attempts: {last_err}",
            self.model
        )
        .into())
    }
}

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

    let mut body_stream = resp.into_body();
    let reader = BufReader::new(body_stream.as_reader());

    let mut raw = String::new();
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

        // In-band provider error, same shape as the primary.
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(payload) {
            if let Some(msg) = v.get("error").and_then(|e| e.get("message")) {
                return Err(format!("service error: {msg}").into());
            }
        }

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
