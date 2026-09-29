//! The contract between "what we saw" and "what the teacher says".
//!
//! This crate deliberately knows nothing about X11, AI providers or drawing.
//! If a type ends up here it is because both the reasoning step and the
//! rendering step need to agree on it.
//!
//! The single most important idea in the file is the split between `At` and
//! `AtPixels` in [`Annotation`].

/// A rectangle. Units are frame pixels unless stated otherwise.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
}

/// What kind of mark to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    /// Outline the region.
    Box,
    /// Wash colour over the region.
    Highlight,
    /// Point at the region from a given spot.
    Arrow,
    /// A cursor where the user should click.
    GhostCursor,
    /// Text (and maths) drawn at the region.
    Text,
    /// Dim everything outside the region.
    Spotlight,
}

/// One thing to draw on the captured frame.
///
/// The model NEVER emits absolute screen coordinates. It has two options, and
/// only two:
///
/// - [`Target::Element`] — name an element we already numbered from the
///   accessibility tree. We look up the rectangle ourselves, so it is always
///   correct: right monitor, right DPI, right scroll position.
/// - [`Target::NormRect`] — give a rectangle normalised to 0..1 *inside the
///   image we sent*. Only for things with no accessible element: video frames,
///   canvas, charts, a formula drawn as pixels.
///
/// That is why HiDPI and multi-monitor bugs are structurally impossible here:
/// the model is never in a coordinate space it can be confused in.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Annotation {
    pub kind: Mark,
    pub target: Target,
    /// Human-readable caption, if any.
    #[serde(default)]
    pub label: Option<String>,
    /// Colour as `#rrggbb`, if the model wants to pick one.
    #[serde(default)]
    pub color: Option<String>,
    /// 0.0–1.0, how strongly to draw. Defaults to 1.0.
    #[serde(default = "one")]
    pub strength: f32,
}

fn one() -> f32 {
    1.0
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Target {
    /// An element id from the a11y tree, e.g. "e42".
    Element { element: String },
    /// Normalised to the captured image, 0..1 on both axes.
    NormRect { norm: Rect },
}

/// Everything we send to the model.
#[derive(Debug, Clone)]
pub struct Observation {
    /// The captured frame, as PNG bytes. We encode it, not the provider.
    pub image_png: Vec<u8>,
    pub frame_width: u16,
    pub frame_height: u16,
    /// The window we captured, for context.
    pub window_title: String,
    /// Numbered elements from the accessibility tree, empty in v1.
    pub elements: Vec<ElementNode>,
    /// The last minute or so of what was said, empty in v1.
    pub transcript: Vec<String>,
    /// What the user asked. Empty means "explain what I'm looking at".
    pub question: Option<String>,
}

/// One entry in the pruned accessibility tree.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ElementNode {
    pub id: String,
    pub role: String,
    pub name: String,
    pub rect: Rect,
    #[serde(default)]
    pub focused: bool,
}

/// What comes back. This is what the renderer consumes.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Lesson {
    /// What is literally written on screen, transcribed first. Checkable, and
    /// it is what makes the rest of the answer grounded rather than invented.
    pub screen_transcript: String,
    /// The explanation. Markdown, with `$...$` around maths.
    pub explanation: String,
    #[serde(default)]
    pub annotations: Vec<Annotation>,
    /// Things the user could ask next.
    #[serde(default)]
    pub followups: Vec<String>,
    /// How sure the model is, 0.0–1.0. Low means "say so out loud".
    #[serde(default = "one")]
    pub confidence: f32,
    /// True if the frame moved while we were reasoning about it.
    #[serde(default)]
    pub stale_frame: bool,
}
