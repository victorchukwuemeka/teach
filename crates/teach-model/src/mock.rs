//! A brain that invents a plausible lesson without a network. It exists so the
//! app is always runnable, and so the renderer can be developed and tested
//! before any key exists.
//!
//! The mock is deliberately dumb: a fixed rectangle in the middle of the frame.
//! If the renderer looks right here, it is right, because it is the same
//! [`Lesson`] either way.

use crate::{Delta, Reasoner, Res};
use teach_core::{Annotation, Lesson, Mark, Observation, Rect, Target};

pub struct Mock;

impl Mock {
    pub fn new() -> Self {
        Mock
    }
}

impl Default for Mock {
    fn default() -> Self {
        Mock
    }
}

impl Reasoner for Mock {
    fn name(&self) -> &str {
        "mock (no AI — set VIVID_API_KEY or ANTHROPIC_API_KEY for a real one)"
    }

    fn explain(&self, obs: &Observation, on_delta: &mut dyn FnMut(Delta)) -> Res<Lesson> {
        // Normalised so it lands in the same place whatever the window size.
        let box_ = Annotation {
            kind: Mark::Box,
            target: Target::NormRect {
                norm: Rect::new(0.05, 0.08, 0.45, 0.28),
            },
            label: Some("MOCK".to_string()),
            color: Some("#ffb030".to_string()),
            strength: 1.0,
        };
        let spotlight = Annotation {
            kind: Mark::Spotlight,
            target: Target::NormRect {
                norm: Rect::new(0.03, 0.05, 0.50, 0.34),
            },
            label: None,
            color: None,
            strength: 0.6,
        };
        let cursor = Annotation {
            kind: Mark::GhostCursor,
            target: Target::NormRect {
                norm: Rect::new(0.30, 0.55, 0.0, 0.0),
            },
            label: None,
            color: None,
            strength: 1.0,
        };

        let transcript = format!(
            "MOCK: no model called. {}x{} window titled {:?}.",
            obs.frame_width, obs.frame_height, obs.window_title
        );
        on_delta(Delta::Transcript(transcript.clone()));

        // The mock streams too, in pieces, so the caller's live-update path is
        // exercised even when no real model is involved.
        let explanation = "**This is the mock brain.** No AI was called, so the \
                           annotations below are hardcoded to prove the pipeline \
                           works end to end. Set `ANTHROPIC_API_KEY` and this text \
                           is replaced by a real explanation of whatever is on screen."
            .to_string();
        for word in explanation.split_inclusive(' ') {
            on_delta(Delta::Explanation(word.to_string()));
        }

        Ok(Lesson {
            screen_transcript: transcript,
            explanation,
            annotations: vec![spotlight, box_, cursor],
            followups: vec!["What is this?".into(), "Show me a simpler example.".into()],
            confidence: 0.0,
            stale_frame: false,
        })
    }
}
