//! Claude as an alternative brain. Kept because the `Reasoner` trait exists to
//! make exactly this kind of swap cheap — but note it is **untested** on this
//! machine, unlike [`crate::vivid`].

use base64::Engine;
use serde_json::json;
use teach_core::{Lesson, Observation};

use crate::{build_user_message, parse_lesson, post_json, Delta, Reasoner, Res, SYSTEM_PROMPT};

pub struct Claude {
    api_key: String,
    model: String,
}

impl Claude {
    pub fn new(api_key: String) -> Self {
        Self {
            api_key,
            model: std::env::var("TEACH_MODEL").unwrap_or_else(|_| "claude-sonnet-4-5".to_string()),
        }
    }
}

impl Reasoner for Claude {
    fn name(&self) -> &str {
        &self.model
    }

    fn explain(&self, obs: &Observation, on_delta: &mut dyn FnMut(Delta)) -> Res<Lesson> {
        let b64 = base64::engine::general_purpose::STANDARD.encode(&obs.image_png);

        // Anthropic differs from OpenAI in two ways we care about: the system
        // prompt is its own top-level field, and images are their own content
        // block type rather than a data URL.
        let body = json!({
            "model": self.model,
            "max_tokens": 2048,
            "system": SYSTEM_PROMPT,
            "messages": [{
                "role": "user",
                "content": [
                    { "type": "image", "source": {
                        "type": "base64", "media_type": "image/png", "data": b64 } },
                    { "type": "text", "text": build_user_message(obs) }
                ]
            }]
        });

        let raw = post_json(
            "https://api.anthropic.com/v1/messages",
            &[
                ("x-api-key", self.api_key.clone()),
                ("anthropic-version", "2023-06-01".to_string()),
                ("content-type", "application/json".to_string()),
            ],
            &body.to_string(),
        )?;

        let v: serde_json::Value =
            serde_json::from_str(&raw).map_err(|e| format!("bad API response: {e}\n{raw}"))?;

        let text = v["content"][0]["text"]
            .as_str()
            .ok_or_else(|| format!("no text in reply: {raw}"))?;

        // Not yet streamed: Anthropic can stream too, but this provider is
        // untested on this machine, so the callback is simply never called.
        let _ = on_delta;
        parse_lesson(text, obs)
    }
}
