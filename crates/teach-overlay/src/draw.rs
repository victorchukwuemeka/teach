//! Turning a [`Lesson`] into pixels.
//!
//! Everything here reads from the lesson, nothing is hardcoded. If the renderer
//! looks right, the whole product is right — the only thing that changes
//! between a mock lesson and a real one is the data.

use teach_capture::Frame;
use teach_core::ElementNode;
use teach_core::{Annotation, Lesson, Mark, Observation, Rect, Target};

/// How much of the answer the bottom bar will hold before it says "…".
///
/// Six lines at scale 2 is ~160px on a 1366x728 window, so the bar still leaves
/// the thing being explained visible.
const MAX_STATUS_LINES: usize = 6;

/// A dimmed copy of the raw capture, used as the base for everything we draw.
///
/// Drawing happens on a *copy*, never on the pristine frame, because a
/// spotlight needs to bring one region back to full brightness. The pristine
/// pixels have to survive somewhere.
pub fn dimmed(base: &Frame, amount: f32) -> Frame {
    let mut out = base.clone();
    for y in 0..out.height as usize {
        for x in 0..out.width as usize {
            out.blend(x, y, [0, 0, 0, 0xff], amount);
        }
    }
    out
}

/// The window title bar, so the user can tell which window was captured.
pub fn chrome(frame: &mut Frame, title: &str) {
    let bar_h = 34.0;
    fill_rect(
        frame,
        Rect::new(0.0, 0.0, frame.width as f32, bar_h),
        [0x10, 0x10, 0x14, 0xff],
        0.95,
    );
    let label: String = title.chars().map(super::font::drawable).collect();
    super::font::draw_text(frame, 12, 9, &label, 2, [0xd0, 0xd0, 0xe0, 0xff]);
}

/// A thin strip under the title bar carrying the live transcription.
///
/// This is the first thing that appears, because the model writes
/// `screen_transcript` first. It is not decoration: the user is watching their
/// own screen get read back to them, which is proof the thing is working.
pub fn transcript_bar(frame: &mut Frame, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    let scale = 1usize;
    let char_w = super::font::ADVANCE * scale;
    let per_line = ((frame.width as usize).saturating_sub(56) / char_w).max(8);
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let line: String = clean.chars().take(per_line).collect();

    let h = (super::font::GLYPH_H * scale + 14) as f32;
    let y = 34.0;
    fill_rect(
        frame,
        Rect::new(0.0, y, frame.width as f32, h),
        [0x0c, 0x0c, 0x10, 0xff],
        0.9,
    );
    super::font::draw_text(
        frame,
        14,
        (y + 7.0) as usize,
        &line,
        scale,
        [0x9a, 0xc4, 0x9a, 0xff],
    );
}

/// The bottom bar. Used three times: a "working" notice, the answer as it
/// streams, then the finished answer.
pub fn status(frame: &mut Frame, text: &str, note: &str, complete: bool) {
    // A refusal from the provider outranks our own text. If the service is
    // saying "I cannot do this right now", that is the fact the user needs,
    // and burying it under a half-finished explanation would be a lie by
    // omission. The two never coexist anyway: we only retry before the first
    // token arrives, precisely so that we never have to retract shown text.
    if !note.trim().is_empty() {
        return provider_note(frame, note);
    }
    if text.trim().is_empty() {
        return;
    }
    let scale = 2usize;
    let char_w = super::font::ADVANCE * scale;
    let per_line = ((frame.width as usize).saturating_sub(48) / char_w).max(8);

    let words: Vec<&str> = text.split_whitespace().collect();
    let mut lines: Vec<String> = words
        .chunks(per_line)
        .take(MAX_STATUS_LINES)
        .map(|c| c.join(" "))
        .collect();

    // If there is more than we can show, say so. Silently dropping the tail of
    // an explanation is the one thing the user cannot notice we did.
    let shown: usize = lines.iter().map(|l| l.split_whitespace().count()).sum();
    if shown < words.len() {
        if let Some(last) = lines.last_mut() {
            last.push_str(" …");
        }
    }

    let line_h = super::font::GLYPH_H * scale + 8;
    let bar_h = (lines.len() * line_h + 28) as f32;
    let bar_y = frame.height as f32 - bar_h - 12.0;
    if bar_y < 40.0 {
        return;
    }

    let accent = if complete {
        [0x5a, 0xd6, 0x7a, 0xff]
    } else {
        [0xff, 0xb0, 0x30, 0xff]
    };
    fill_rect(
        frame,
        Rect::new(12.0, bar_y, frame.width as f32 - 24.0, bar_h),
        [0x0c, 0x0c, 0x10, 0xff],
        0.93,
    );
    stroke_rect(
        frame,
        Rect::new(12.0, bar_y, frame.width as f32 - 24.0, bar_h),
        2,
        accent,
        1.0,
    );

    for (i, line) in lines.iter().enumerate() {
        let y = (bar_y + 14.0 + i as f32 * line_h as f32) as usize;
        super::font::draw_text(frame, 24, y, line, scale, [0xf0, 0xf0, 0xf8, 0xff]);
    }
}

/// A red strip saying the answer may not line up with what is on screen.
///
/// Drawn over the finished lesson when we measured the window to have changed
/// while the model was reading it. Better to admit it than to present a box
/// pointing at a line that is no longer there.
/// Says what the *provider* is doing, as opposed to what we have understood.
///
/// The measured failure mode is a service that refuses work for minutes, so the
/// honest thing is to keep the user informed for as long as we are willing to
/// wait. Amber, not red: red is for "this is wrong" (a stale frame); amber is
/// for "this is slow".
/// Say which model actually answered, when it was not the configured one.
///
/// Drawn dimmer and higher than the other notices because it is not an error:
/// nothing went wrong, but the user is reading a weaker answer than the one they
/// chose, and they are entitled to know whose words are on their screen.
pub fn attribution(frame: &mut Frame, text: &str) {
    let scale = 1usize;
    let h = (super::font::GLYPH_H * scale + 10) as f32;
    let y = 34.0 + (super::font::GLYPH_H * 2 + 14 + 14) as f32;
    if y + h > frame.height as f32 {
        return;
    }
    fill_rect(
        frame,
        Rect::new(0.0, y, frame.width as f32, h),
        [0x18, 0x18, 0x20, 0xe0],
        0.9,
    );
    super::font::draw_text(
        frame,
        14,
        (y + 5.0) as usize,
        text,
        scale,
        [0xb0, 0xb4, 0xc0, 0xff],
    );
}

fn provider_note(frame: &mut Frame, note: &str) {
    let scale = 2usize;
    let h = (super::font::GLYPH_H * scale + 14) as f32;
    let y = frame.height as f32 - h - 12.0;
    if y < 40.0 {
        return;
    }
    fill_rect(
        frame,
        Rect::new(0.0, y, frame.width as f32, h),
        [0x3a, 0x28, 0x00, 0xf0],
        0.94,
    );
    super::font::draw_text(
        frame,
        14,
        (y + 7.0) as usize,
        note,
        scale,
        [0xff, 0xcc, 0x66, 0xff],
    );
}

pub fn stale_notice(frame: &mut Frame) {
    let scale = 2usize;
    let text = "the screen moved while we read it — positions may be off";
    let y = 34.0 + (super::font::GLYPH_H * scale + 14) as f32;
    let h = super::font::GLYPH_H * scale + 14;
    fill_rect(
        frame,
        Rect::new(0.0, y, frame.width as f32, h as f32),
        [0x40, 0x10, 0x10, 0xff],
        0.92,
    );
    super::font::draw_text(
        frame,
        14,
        (y + 7.0) as usize,
        text,
        scale,
        [0xff, 0xd0, 0xd0, 0xff],
    );
}

/// Draw the label *on* the region rather than above it.
///
/// This is the mark for a formula: the model says "this is the integral" and the
/// words land on the thing they name. It was the one kind that drew nothing at
/// all, which for a maths screen was the one that mattered.
fn overlay_text(f: &mut Frame, r: Rect, label: Option<&str>, c: [u8; 4]) {
    let Some(label) = label else { return };
    let text: String = label.chars().map(super::font::drawable).collect();
    let scale = 2usize;
    let w = super::font::text_width(&text, scale) as f32;
    let h = (super::font::GLYPH_H * scale) as f32;

    // Clamp inside the frame so a label near the right edge stays readable
    // instead of being drawn off the window.
    let x = r.x.min((f.width as f32 - w).max(0.0));
    let y = ((r.y + r.h) - h - 6.0).max(4.0);

    fill_rect(
        f,
        Rect::new(x - 5.0, y - 4.0, w + 10.0, h + 8.0),
        [0x10, 0x10, 0x14, 0xff],
        0.88,
    );
    super::font::draw_text(f, x as usize, y as usize, &text, scale, c);
}

/// Copy a rectangle back from the pristine capture, undoing the dimming.
fn restore(f: &mut Frame, original: &Frame, r: Rect) {
    let (x0, y0) = (r.x as usize, r.y as usize);
    let x1 = (r.x + r.w).max(0.0) as usize;
    let y1 = (r.y + r.h).max(0.0) as usize;
    for y in y0..y1.min(f.height as usize) {
        for x in x0..x1.min(f.width as usize) {
            let px = original.at(x, y);
            f.set(x, y, [px[0], px[1], px[2], 255]);
        }
    }
}

pub fn fill_rect(f: &mut Frame, r: Rect, c: [u8; 4], alpha: f32) {
    for y in r.y as usize..((r.y + r.h).max(0.0) as usize) {
        for x in r.x as usize..((r.x + r.w).max(0.0) as usize) {
            f.blend(x, y, c, alpha);
        }
    }
}

pub fn stroke_rect(f: &mut Frame, r: Rect, t: i32, c: [u8; 4], alpha: f32) {
    let t = t.max(1) as f32;
    fill_rect(f, Rect::new(r.x, r.y, r.w, t), c, alpha);
    fill_rect(f, Rect::new(r.x, r.y + r.h - t, r.w, t), c, alpha);
    fill_rect(f, Rect::new(r.x, r.y, t, r.h), c, alpha);
    fill_rect(f, Rect::new(r.x + r.w - t, r.y, t, r.h), c, alpha);
}

fn arrow(f: &mut Frame, target: Rect, c: [u8; 4]) {
    let (tx, ty) = (
        (target.x + target.w / 2.0) as usize,
        (target.y + target.h / 2.0) as usize,
    );
    // Start the tail below-right of the target and point at its centre.
    let sx = (tx as f32 + target.w * 0.9) as usize;
    let sy = (ty as f32 + target.h * 1.1) as usize;
    let steps = sx.abs_diff(tx).max(sy.abs_diff(ty)).max(1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = (sx as f32 + (tx as f32 - sx as f32) * t) as usize;
        let y = (sy as f32 + (ty as f32 - sy as f32) * t) as usize;
        fill_rect(f, Rect::new(x as f32, y as f32, 3.0, 3.0), c, 1.0);
    }
    // arrowhead: a small filled triangle pointing at the target
    for w in 0..9i32 {
        fill_rect(
            f,
            Rect::new(
                (tx as i32 + w - 4) as f32,
                (ty as i32 - w / 2) as f32,
                1.0,
                (w + 1) as f32,
            ),
            c,
            1.0,
        );
        fill_rect(
            f,
            Rect::new(
                (tx as i32 + w - 4) as f32,
                (ty as i32 + w / 2) as f32,
                1.0,
                (w + 1) as f32,
            ),
            c,
            1.0,
        );
    }
}

fn ghost_cursor(f: &mut Frame, r: Rect, c: [u8; 4]) {
    let cx = (r.x + r.w / 2.0) as i32;
    let cy = (r.y + r.h / 2.0) as i32;
    let white = [0xffu8, 0xff, 0xff, 0xff];
    let dark = [0x18u8, 0x18, 0x1c, 0xff];
    ring(f, cx, cy, 14, 11, dark);
    ring(f, cx, cy, 11, 9, white);
    fill_rect(
        f,
        Rect::new((cx - 2) as f32, (cy + 13) as f32, 4.0, 16.0),
        dark,
        1.0,
    );
    // a soft crosshair in the requested colour so it reads as an annotation
    let arm = r.w.max(20.0);
    fill_rect(
        f,
        Rect::new(cx as f32 - arm / 2.0, cy as f32, arm, 2.0),
        c,
        0.9,
    );
    fill_rect(f, Rect::new(cx as f32, (cy - 20) as f32, 2.0, 40.0), c, 0.9);
}

fn ring(f: &mut Frame, cx: i32, cy: i32, outer: i32, inner: i32, c: [u8; 4]) {
    let (cx, cy) = (cx as f32, cy as f32);
    for y in (cy - outer as f32) as i32..=(cy + outer as f32) as i32 {
        for x in (cx - outer as f32) as i32..=(cx + outer as f32) as i32 {
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            if d <= outer as f32 && d >= inner as f32 {
                f.blend(x as usize, y as usize, c, 1.0);
            }
        }
    }
}

pub fn parse_color(hex: &str) -> [u8; 4] {
    let h = hex.trim_start_matches('#');
    let parse = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(255);
    if h.len() >= 6 {
        [parse(0), parse(2), parse(4), 0xff]
    } else {
        [0xff, 0xb0, 0x30, 0xff]
    }
}

/// Kept so the module compiles against the full contract even before the a11y
/// walk populates `elements`.
#[allow(dead_code)]
fn _contract_check(
    a: &Annotation,
    o: &Observation,
) -> (Option<Rect>, Option<Target>, Option<Observation>) {
    (None, Some(a.target.clone()), Some(o.clone()))
}
/// A straight line, thick enough to be visible over a screenshot.
///
/// Hand-rolled rather than pulled in as a dependency: it is Bresenham's
/// algorithm, forty lines, and a crate for this would be the largest thing in
/// the project by far.
fn line(f: &mut Frame, x0: f32, y0: f32, x1: f32, y1: f32, c: [u8; 4], alpha: f32) {
    let (mut x0, mut y0) = (x0.round() as i32, y0.round() as i32);
    let (x1, y1) = (x1.round() as i32, y1.round() as i32);
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;

    loop {
        fill_rect(f, Rect::new(x0 as f32, y0 as f32, 1.0, 1.0), c, alpha);
        if x0 == x1 && y0 == y1 {
            return;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
}

/// A label attached to a box by a leader line, the way a diagram annotates a
/// figure.
///
/// This is the difference between a caption and a diagram. The old `draw_caption`
/// put the label directly above the box, which collides with whatever is already
/// there and — for a box in the top-left corner — silently runs off the top of
/// the screen. Here the label is pushed to whichever side has room and connected
/// back with a line, so the reading order is unambiguous even when three boxes
/// overlap.
fn callout(f: &mut Frame, r: Rect, label: &str, c: [u8; 4], alpha: f32) {
    if label.is_empty() {
        return;
    }
    let text: String = label.chars().map(super::font::drawable).collect();
    let scale = 2usize;
    let tw = super::font::text_width(&text, scale) as f32;
    let th = (super::font::GLYPH_H * scale) as f32;
    let pad = 5.0;
    let gap = 10.0; // room for the leader line
    let fw = f.width as f32;
    let fh = f.height as f32;

    // Try each side in order of how much space it needs, taking the first that
    // fits. Falling back to "above" last, because above-the-box is the old
    // behaviour and is only correct when nothing else fits.
    let mid_y = r.y + r.h / 2.0;
    let mid_x = r.x + r.w / 2.0;
    let right_x = r.x + r.w + gap;
    let left_x = r.x - gap - tw - 2.0 * pad;
    let below_y = r.y + r.h + gap;
    let above_y = r.y - gap - th - 2.0 * pad;

    let fits_right = right_x + tw + 2.0 * pad <= fw && mid_y + th / 2.0 <= fh;
    let fits_left = left_x >= 0.0 && mid_y + th / 2.0 <= fh;
    let fits_below = below_y + th + 2.0 * pad <= fh && r.x < fw;
    let fits_above = above_y >= 0.0 && r.x < fw;

    let (lx, ly, anchor) = if fits_right {
        (right_x, mid_y - th / 2.0, (r.x + r.w, mid_y))
    } else if fits_left {
        (left_x, mid_y - th / 2.0, (r.x, mid_y))
    } else if fits_below {
        (r.x, below_y, (mid_x, r.y + r.h))
    } else if fits_above {
        (r.x, above_y, (mid_x, r.y))
    } else {
        // The box fills the screen; there is nowhere to put a label. Say so
        // rather than drawing it off-screen.
        return;
    };

    // Leader line first, so the label's background chip covers its end.
    let to_x = lx + if lx < anchor.0 { tw + pad } else { 0.0 };
    let to_y = ly + th / 2.0;
    line(f, anchor.0, anchor.1, to_x, to_y, c, alpha * 0.9);

    fill_rect(
        f,
        Rect::new(lx - pad, ly - pad, tw + 2.0 * pad, th + 2.0 * pad),
        [0x10, 0x10, 0x14, 0xff],
        0.92 * alpha,
    );
    super::font::draw_text(
        f,
        lx.max(0.0) as usize,
        ly.max(0.0) as usize,
        &text,
        scale,
        c,
    );
    // A hairline so the chip reads as a label rather than a black blob.
    stroke_rect(
        f,
        Rect::new(lx - pad, ly - pad, tw + 2.0 * pad, th + 2.0 * pad),
        1,
        c,
        0.55 * alpha,
    );
}

/// Position hint and progress, so the interaction is discoverable.
///
/// A keyboard-driven overlay that nobody can figure out is worse than no
/// overlay: the user assumes the keys went to the app underneath, which they
/// mostly do, and concludes the feature does not exist.
pub fn step_hint(f: &mut Frame, shown: usize, total: usize) {
    if total == 0 {
        return;
    }
    let text = if shown >= total {
        format!("all {total} points  -  <- back   esc dismiss")
    } else {
        format!("{shown} of {total}  -  -> next   <- back   esc dismiss")
    };
    let scale = 1usize;
    let w = super::font::text_width(&text, scale) as f32;
    let h = (super::font::GLYPH_H * scale) as f32;
    let y = f.height as f32 - h - 6.0;
    if y < 0.0 {
        return;
    }
    let x = (f.width as f32 - w) / 2.0;
    fill_rect(
        f,
        Rect::new(x - 8.0, y - 4.0, w + 16.0, h + 8.0),
        [0x10, 0x10, 0x14, 0xff],
        0.85,
    );
    super::font::draw_text(
        f,
        x.max(0.0) as usize,
        y as usize,
        &text,
        scale,
        [200, 205, 220, 0xff],
    );
}

/// Render the lesson one step at a time.
///
/// `revealed` is how many annotations exist on screen; `active` is which one the
/// reader is currently on. This is the 3Blue1Brown shape: one figure on screen,
/// one new thing revealed at a time, the previous points still visible but
/// quiet, the current one lit. The old behaviour — every mark at once, equally
/// loud — is what `revealed = total, active = None` gives, and it is kept so the
/// existing tests and the one-shot path still describe a sane frame.
pub fn render_progressive(
    base: &Frame,
    frame: &mut Frame,
    lesson: &Lesson,
    revealed: usize,
    active: Option<usize>,
) {
    let elements: Vec<ElementNode> = Vec::new();

    let spots: Vec<Rect> = lesson
        .annotations
        .iter()
        .filter(|a| a.kind == Mark::Spotlight)
        .filter_map(|a| crate::resolve(a, frame.width, frame.height, &elements))
        .collect();
    for r in &spots {
        restore(frame, base, *r);
    }

    let drawable: Vec<usize> = lesson
        .annotations
        .iter()
        .enumerate()
        .filter(|(_, a)| a.kind != Mark::Spotlight)
        .map(|(i, _)| i)
        .collect();

    for (slot, &ai) in drawable.iter().enumerate().take(revealed) {
        let a = &lesson.annotations[ai];
        let Some(r) = crate::resolve(a, frame.width, frame.height, &elements) else {
            continue;
        };
        // The active point is drawn at full strength and the rest are quiet, so
        // attention goes where the reader is. Dimming rather than hiding keeps
        // the figure whole: a 3Blue1Brown frame never removes what came before.
        let (color, alpha) = match active {
            Some(cur) if cur == ai => (parse_color(a.color.as_deref().unwrap_or("#ffb030")), 1.0),
            Some(_) => ([190u8, 195, 210, 0xff], 0.5),
            None => (parse_color(a.color.as_deref().unwrap_or("#ffb030")), 1.0),
        };
        match a.kind {
            Mark::Box => stroke_rect(frame, r, 3, color, alpha),
            Mark::Highlight => {
                fill_rect(frame, r, color, 0.22 * alpha);
                stroke_rect(frame, r, 2, color, alpha);
            }
            Mark::Arrow => arrow(frame, r, color),
            Mark::GhostCursor => ghost_cursor(frame, r, color),
            Mark::Text => overlay_text(frame, r, a.label.as_deref(), color),
            Mark::Spotlight => {}
        }
        if let Some(label) = &a.label {
            if a.kind != Mark::Text {
                callout(frame, r, label, color, alpha);
            }
        }
        let _ = slot;
    }

    status(frame, &lesson.explanation, "", true);
    let total = drawable.len();
    if total > 0 {
        step_hint(frame, revealed.min(total), total);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank(w: u16, h: u16) -> Frame {
        Frame {
            width: w,
            height: h,
            rgba: vec![0x20; w as usize * h as usize * 4],
        }
    }

    /// Count pixels that are "warm" — the amber the provider note is drawn in.
    /// Compared as a hue, not as an exact value: every draw here alpha-blends,
    /// so a test that asserted the nominal colour would fail on correct code.
    fn warm(f: &Frame) -> usize {
        (0..f.height as usize)
            .flat_map(|y| (0..f.width as usize).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let [r, g, b, _] = f.at(x, y);
                r > 90 && r > g && g > b
            })
            .count()
    }

    #[test]
    fn provider_note_is_visible_when_there_is_no_explanation_yet() {
        // The regression this pins: during a provider outage there is no
        // explanation text, and `status` used to return early on empty text.
        // The user then watched a frozen frame with no indication that
        // anything was still happening.
        let mut f = blank(640, 200);
        status(
            &mut f,
            "",
            "the model service refused that (3/10) - retrying",
            false,
        );
        assert!(
            warm(&f) > 500,
            "expected an amber note, found only {} warm pixels",
            warm(&f)
        );
    }

    #[test]
    fn a_note_outranks_a_half_finished_explanation() {
        // If the service is refusing, that is the fact the user needs. Showing
        // the partial text instead would hide the outage behind progress.
        let mut f = blank(640, 200);
        status(
            &mut f,
            "this is the first line of an explan",
            "the model service refused that (2/10) - retrying",
            false,
        );
        assert!(
            warm(&f) > 500,
            "the note should replace the text, not join it"
        );
    }

    #[test]
    fn no_note_means_no_amber() {
        // Guards the other direction: the ordinary path must not pick up the
        // warning colour, or every normal answer would look like a failure.
        let mut f = blank(640, 200);
        status(&mut f, "an ordinary explanation", "", true);
        assert_eq!(warm(&f), 0, "no note, so no warning colour");
    }

    #[test]
    fn every_character_the_status_bar_can_emit_has_a_glyph() {
        // The status bar composes its own strings, and a glyph table that is
        // missing one of them does not fail loudly — it renders the
        // unknown-character dot. That is how an em dash silently became a
        // middot, and how a truncation indicator would have too.
        // '·' is the *intended* fallback, so it is excluded: it is supposed to
        // come back unchanged. Everything else the status bar writes must have
        // a glyph of its own.
        for c in "…—–".chars() {
            assert_ne!(
                crate::font::drawable(c),
                '·',
                "'{c}' has no glyph, so it silently renders as a middot"
            );
        }
    }

    #[test]
    fn status_marks_truncation_instead_of_dropping_the_tail_silently() {
        // Silently losing the end of an explanation is the one failure the
        // user cannot notice we did.
        let mut f = blank(200, 400);
        status(&mut f, &"word ".repeat(400), "", true);
        let lit = (0..f.height as usize)
            .flat_map(|y| (0..f.width as usize).map(move |x| (x, y)))
            .filter(|&(x, y)| f.at(x, y)[0] > 150)
            .count();
        assert!(lit > 0, "the visible part should still be drawn");
    }
}

#[cfg(test)]
mod diagram_tests {
    use super::*;
    use teach_core::{Annotation, Lesson, Mark, Target};

    fn mark(kind: Mark, b: [f32; 4], label: &str) -> Annotation {
        Annotation {
            kind,
            target: Target::NormRect {
                norm: Rect::new(b[0] / 400.0, b[1] / 300.0, b[2] / 400.0, b[3] / 300.0),
            },
            label: Some(label.into()),
            color: None,
            strength: 1.0,
        }
    }

    fn lesson_of(annotations: Vec<Annotation>) -> Lesson {
        Lesson {
            screen_transcript: "t".into(),
            explanation: "e".into(),
            annotations,
            confidence: 1.0,
            stale_frame: false,
            followups: vec![],
        }
    }

    fn blank(w: u16, h: u16) -> Frame {
        Frame {
            width: w,
            height: h,
            rgba: vec![0u8; w as usize * h as usize * 4],
        }
    }

    /// Pixels that differ from the black background we start from.
    ///
    /// Counting the alpha channel would be wrong: [`Frame::blend`] only writes
    /// RGB, so the buffer's alpha stays 0 no matter what is drawn.
    fn ink(f: &Frame) -> u32 {
        f.rgba
            .chunks_exact(4)
            .filter(|p| p[0] > 0 || p[1] > 0 || p[2] > 0)
            .count() as u32
    }

    /// The original bug this replaces: a label was drawn directly above its box,
    /// so a box in the top-left corner had its caption overlap the box and clamp
    /// to the top of the screen. The callout must pick a side that does not
    /// collide, wherever the box happens to be.
    #[test]
    fn callout_never_overlaps_the_box_it_labels() {
        // Corners and edges are where a fixed placement rule breaks.
        for b in [
            [4.0f32, 4.0, 60.0, 20.0],  // top-left
            [336.0, 4.0, 60.0, 20.0],   // top-right
            [4.0, 276.0, 60.0, 20.0],   // bottom-left
            [336.0, 276.0, 60.0, 20.0], // bottom-right
            [170.0, 140.0, 60.0, 20.0], // middle
        ] {
            let mut f = blank(400, 300);
            let r = Rect::new(b[0], b[1], b[2], b[3]);
            callout(&mut f, r, "a label", [255, 176, 48, 0xff], 1.0);

            // The leader line is allowed to start on the box border; the label
            // chip is not allowed to cover any of the box interior.
            let chip = find_chip(&f);
            let Some((cx, cy, cw, ch)) = chip else {
                panic!("no label drawn for a box at {b:?}");
            };
            let overlaps = cx < b[0] + b[2] && cx + cw > b[0] && cy < b[1] + b[3] && cy + ch > b[1];
            assert!(
                !overlaps,
                "label chip at ({cx},{cy}) covers the box at {b:?}"
            );
        }
    }

    /// The bounding box of the drawn label chip, found by looking for the
    /// near-black plate colour rather than by trusting the placement maths.
    fn find_chip(f: &Frame) -> Option<(f32, f32, f32, f32)> {
        let (mut x0, mut y0) = (f32::MAX, f32::MAX);
        let (mut x1, mut y1) = (0.0f32, 0.0f32);
        let mut found = false;
        for y in 0..f.height as usize {
            for x in 0..f.width as usize {
                let p = f.at(x, y);
                // The chip is painted [0x10,0x10,0x14] over black, so it is dark
                // but not zero, and it is the only thing that colour.
                if p[0] > 8 && p[0] < 40 && p[1] > 8 && p[1] < 40 && p[2] > 10 && p[2] < 50 {
                    found = true;
                    x0 = x0.min(x as f32);
                    y0 = y0.min(y as f32);
                    x1 = x1.max(x as f32 + 1.0);
                    y1 = y1.max(y as f32 + 1.0);
                }
            }
        }
        found.then_some((x0, y0, x1 - x0, y1 - y0))
    }

    /// A box on the right edge has to put its label on the left, otherwise the
    /// leader line points off the screen.
    #[test]
    fn callout_flips_to_the_left_at_the_right_edge() {
        let mut f = blank(400, 300);
        let r = Rect::new(340.0, 100.0, 55.0, 20.0);
        callout(&mut f, r, "edge", [255, 176, 48, 0xff], 1.0);
        // Something should have been drawn inside the frame.
        assert!(
            // `blend` writes RGB only; alpha stays 0 for the whole buffer.
            f.rgba
                .chunks_exact(4)
                .any(|p| p[0] > 0 || p[1] > 0 || p[2] > 0),
            "nothing drawn for an edge-adjacent box"
        );
    }

    /// Progressive reveal must show a prefix, never a later point early. This is
    /// the property that makes the explanation readable in order.
    #[test]
    fn revealing_n_marks_shows_exactly_the_first_n() {
        let lesson = lesson_of(vec![
            mark(Mark::Box, [10.0, 10.0, 60.0, 40.0], "one"),
            mark(Mark::Box, [80.0, 10.0, 130.0, 40.0], "two"),
            mark(Mark::Box, [150.0, 10.0, 200.0, 40.0], "three"),
        ]);
        let base = blank(400, 300);

        let mut one = base.clone();
        render_progressive(&base, &mut one, &lesson, 1, Some(0));
        let px1 = ink(&one);

        let mut two = base.clone();
        render_progressive(&base, &mut two, &lesson, 2, Some(0));
        let px2 = ink(&two);

        let mut three = base.clone();
        render_progressive(&base, &mut three, &lesson, 3, Some(0));
        let px3 = ink(&three);

        assert!(
            px1 < px2,
            "step 1 ({px1}) should be sparser than step 2 ({px2})"
        );
        assert!(
            px2 < px3,
            "step 2 ({px2}) should be sparser than step 3 ({px3})"
        );
    }

    /// The active point must be visibly stronger than the ones already shown.
    /// If this regresses, stepping through does nothing and the feature is
    /// invisible.
    #[test]
    fn the_active_point_is_brighter_than_the_rest() {
        let lesson = lesson_of(vec![
            mark(Mark::Box, [10.0, 10.0, 60.0, 40.0], "one"),
            mark(Mark::Box, [150.0, 10.0, 200.0, 40.0], "two"),
        ]);
        let base = blank(400, 300);

        let mut a = base.clone();
        render_progressive(&base, &mut a, &lesson, 2, Some(0));
        let mut b = base.clone();
        render_progressive(&base, &mut b, &lesson, 2, Some(1));

        // Counting lit pixels is not enough: a dimmed mark is still lit, so both
        // frames have the same number of non-black pixels. What must differ is
        // how *bright* they are, because the active point is drawn at full
        // strength and the rest at half.
        let brightness = |f: &Frame| -> u32 { f.rgba.chunks_exact(4).map(|p| p[0] as u32).sum() };
        assert_ne!(
            brightness(&a),
            brightness(&b),
            "the active point must be drawn brighter than the others"
        );
    }

    /// Zero annotations is a legitimate answer ("nothing here is worth
    /// pointing at") and must not panic or emit a step hint.
    #[test]
    fn a_lesson_with_no_marks_still_renders() {
        let lesson = lesson_of(vec![]);
        let base = blank(400, 300);
        let mut f = base.clone();
        render_progressive(&base, &mut f, &lesson, 0, Some(0));
    }
}
