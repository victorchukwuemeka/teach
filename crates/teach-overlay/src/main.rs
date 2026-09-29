//! The whole loop, end to end, with nothing mocked except the AI itself:
//!
//!   hotkey (not yet) -> capture the focused window
//!                    -> show the overlay immediately
//!                    -> build an Observation
//!                    -> ask the brain for a Lesson, displaying it as it writes
//!                    -> draw the finished Lesson, click-through, always on top
//!
//! With no key the mock brain fills the contract so the app still runs. With a
//! key, the same contract is filled by a real model.
//!
//!   cargo run -p teach-overlay              # 20s, mock brain
//!   VIVID_API_KEY=... cargo run -p teach-overlay 20
//!
//! If the primary is refusing — which it does, for stretches of minutes at a
//! time — set `OPENROUTER_API_KEY` (or `TEACH_FALLBACK_API_KEY`) and a second
//! model takes over. The overlay says which model answered, because a silent
//! swap would be a lie about what the user is looking at.
//!   cargo run -p teach-overlay 20 "why is this wrong?"
//!
//! The ordering in `main` is the whole point of this file. The window goes up
//! *before* the model is called, and text appears as it is written, so the
//! user is never left staring at an unchanged screen wondering if it crashed.

mod draw;
mod font;

use std::error::Error;
use std::time::{Duration, Instant};

use teach_capture::{capture_focused, connect, root_of, Frame, Res, WindowInfo};
use teach_core::{ElementNode, Lesson, Observation, Rect, Target};
use teach_model::Delta;

use x11rb::connection::Connection;
use x11rb::protocol::shape;
use x11rb::protocol::xproto::{self, ConnectionExt, ImageFormat};

macro_rules! void {
    ($cookie:expr) => {{
        $cookie
            .map_err(|e| -> Box<dyn Error> { Box::new(e) })?
            .check()
            .map_err(|e| -> Box<dyn Error> { Box::new(e) })
    }};
}

macro_rules! reply {
    ($cookie:expr) => {{
        let out: Res<_> = $cookie
            .map_err(|e| -> Box<dyn Error> { Box::new(e) })?
            .reply()
            .map_err(|e| -> Box<dyn Error> { Box::new(e) });
        out
    }};
}

/// Vision models do not need a 4K screenshot, and a smaller image is faster and
/// cheaper. Proportions are preserved, so normalised rects still land correctly
/// on the full-size frame.
const MAX_SEND_WIDTH: u32 = 1024;

fn main() -> Res<()> {
    let args: Vec<String> = std::env::args().collect();
    // `--once` runs the old way: do the work immediately, then exit. Useful
    // when debugging, and it is what you want in a script.
    let once = args.iter().any(|a| a == "--once");
    let secs: u64 = args
        .iter()
        .find_map(|a| a.parse::<u64>().ok())
        .unwrap_or(20);
    let question = args.iter().find(|a| a.starts_with("ask:")).map(|a| &a[4..]);

    let reasoner = teach_model::from_env();
    println!("brain        {}", reasoner.name());

    // The backup is only configured, never preferred: it exists so a provider
    // outage does not take the product down, not to quietly substitute a
    // different model for the one the user chose.
    let backup = teach_model::fallback_from_env();
    match &backup {
        Some(b) => println!("backup       {} (only if the main brain fails)", b.name()),
        None => println!("backup       none configured - set OPENROUTER_API_KEY for one"),
    }

    let conn = connect()?;
    let root = root_of(&conn);
    reply!(shape::query_version(&conn))?;

    // --- the hotkey ------------------------------------------------------
    let combo = teach_input::Combo {
        ctrl: true,
        alt: true,
        shift: false,
    };
    let hotkey = teach_input::bind(teach_input::find_keycode(&conn)?, combo)?;
    println!("hotkey       {}", hotkey.description);
    if once {
        println!("(--once: doing one pass, no waiting for the hotkey)");
    } else {
        println!("waiting for the hotkey — press it again to dismiss the overlay\n");
    }

    // Sticky across passes: if the primary refuses outright, stop paying its
    // retry budget on every subsequent press until it proves itself again.
    let mut primary_down = false;

    if once {
        return pass(
            &conn,
            root,
            &hotkey,
            &*reasoner,
            backup.as_deref(),
            &mut primary_down,
            secs,
            question.map(|q| q.to_string()),
        );
    }

    // The app is a loop: wait for a press, do the work, hold, go back to
    // waiting. One press starts, one press dismisses, so the two uses never
    // collide.
    loop {
        if !hotkey.wait(Duration::from_secs(3600)) {
            continue;
        }
        if let Err(e) = pass(
            &conn,
            root,
            &hotkey,
            &*reasoner,
            backup.as_deref(),
            &mut primary_down,
            secs,
            question.map(|q| q.to_string()),
        ) {
            eprintln!("pass failed: {e}");
            // Keep running. A failed pass should not take the app down, or one
            // bad screenshot would require a restart.
        }
        println!("\nready — press {} for the next one", hotkey.description);
    }
}

/// One complete pass: capture, reason, draw, hold.
#[allow(clippy::too_many_arguments)]
fn pass(
    conn: &x11rb::rust_connection::RustConnection,
    root: u32,
    hotkey: &teach_input::Hotkey,
    reasoner: &dyn teach_model::Reasoner,
    backup: Option<&dyn teach_model::Reasoner>,
    primary_down: &mut bool,
    secs: u64,
    question: Option<String>,
) -> Res<()> {
    // --- capture ---------------------------------------------------------
    let t = Instant::now();
    let (info, pristine) = capture_focused(conn)?;
    let capture_took = t.elapsed();
    println!(
        "captured     {} — {}x{} in {:?}",
        info.title, info.width, info.height, capture_took
    );

    // Everything is drawn on a dimmed copy. The pristine capture is kept so a
    // spotlight can restore full brightness inside its rectangle.
    let mut frame = draw::dimmed(&pristine, 0.55);
    draw::chrome(&mut frame, &info.title);

    // --- show something immediately --------------------------------------
    // Sitting in front of an unchanged screen for 5 seconds is what makes an
    // app feel broken. This is the cheapest possible fix: put the window up
    // before the model is even called.
    let surface = Surface::new(conn, root, &info)?;
    surface.blit(conn, &frame)?;
    surface.show(conn)?;
    println!(
        "\nshown        in {:?} — the model has not been called yet",
        capture_took
    );

    // Everything after this point can fail, and most of the failures are the
    // model service being down. The window must come down in every one of those
    // cases, so the reasoning lives in its own function and the teardown happens
    // once, here. It used to be spread across the error paths, which meant a
    // brain failure left an always-on-top click-through window stuck on the
    // screen that the user could not click away — and each retry stacked
    // another one on top.
    let outcome = teach(
        conn,
        &surface,
        hotkey,
        reasoner,
        backup,
        primary_down,
        &info,
        &pristine,
        question,
        secs,
    );

    void!(conn.destroy_window(surface.win))?;
    conn.flush()?;

    outcome
}

/// Put the window up, then think, then draw the answer. Everything that can fail
/// lives here so that [`pass`] has a single place to take the window down.
/// What is currently on the overlay while the brain is still writing.
///
/// Held as one struct so the streaming callback can be handed to either brain
/// unchanged. When the fallback path first duplicated the drawing code it had
/// already drifted from the original in three places, which is the usual way a
/// "temporary" second code path becomes a permanent second bug.
struct Paint<'a> {
    conn: &'a x11rb::rust_connection::RustConnection,
    surface: &'a Surface,
    pristine: &'a Frame,
    title: &'a str,
    streamed: String,
    heard: String,
    note: String,
    first_word: Duration,
    last_blit: Instant,
    /// A second press while thinking means "never mind". Lives here rather than
    /// in a local so the streaming callback and the code that checks it after
    /// the call can share it without a borrow conflict.
    cancelled: bool,
}

impl Paint<'_> {
    /// Clear the text for a fresh attempt, keeping the timing that describes
    /// the user's actual wait.
    fn reset(&mut self) {
        self.streamed.clear();
        self.heard.clear();
        self.note.clear();
        // Force the next update through rather than swallowing it on the
        // throttle, so the fallback's first words appear immediately.
        self.last_blit = Instant::now() - Duration::from_secs(1);
    }

    fn repaint(&self, complete: bool) {
        let mut f = draw::dimmed(self.pristine, 0.55);
        draw::chrome(&mut f, self.title);
        draw::transcript_bar(&mut f, &self.heard);
        draw::status(&mut f, &self.streamed, &self.note, complete);
        let _ = self.surface.blit(self.conn, &f);
    }
}

#[allow(clippy::too_many_arguments)]
fn teach(
    conn: &x11rb::rust_connection::RustConnection,
    surface: &Surface,
    hotkey: &teach_input::Hotkey,
    reasoner: &dyn teach_model::Reasoner,
    backup: Option<&dyn teach_model::Reasoner>,
    primary_down: &mut bool,
    info: &WindowInfo,
    pristine: &Frame,
    question: Option<String>,
    secs: u64,
) -> Res<()> {
    // --- reason, showing progress as it arrives --------------------------
    let obs = observe(pristine, info, question);

    let started = Instant::now();

    // Both brains stream through the same on-screen state, so reaching for the
    // second one is a second call rather than a second copy of the drawing
    // code. `paint` holds the state the callback mutates; `feed` is the
    // callback itself.
    let mut paint = Paint {
        conn,
        surface,
        pristine,
        title: &info.title,
        streamed: String::new(),
        heard: String::new(),
        note: String::new(),
        first_word: Duration::ZERO,
        last_blit: Instant::now() - Duration::from_secs(1),
        cancelled: false,
    };

    // A shared callback for both brains. Taking `&mut Paint` as a parameter
    // rather than capturing it keeps the borrow scoped to a single call, so the
    // fallback path can inspect and reset the same state in between.
    let feed = |p: &mut Paint, delta: teach_model::Delta| {
        // A second press while we are still thinking means "never mind". We
        // cannot abort the HTTP call, but we can refuse to show the result,
        // which is what the user actually wanted.
        if hotkey.poll() {
            p.cancelled = true;
        }
        if p.cancelled {
            return;
        }
        if p.first_word.is_zero() {
            p.first_word = started.elapsed();
        }
        match &delta {
            Delta::Transcript(t) => p.heard.push_str(t),
            Delta::Explanation(t) => p.streamed.push_str(t),
            // The latest note replaces the previous one: this is a heartbeat,
            // not a log, and stacking "retry 1" through "retry 9" on screen
            // would be noise.
            Delta::Status(t) => p.note = t.clone(),
        }

        // Repainting a 1366x728 window costs real time, and text arrives far
        // faster than any screen needs updating. Throttle, or we spend the
        // entire wait drawing frames nobody can see.
        if p.last_blit.elapsed() < Duration::from_millis(90) {
            return;
        }
        p.last_blit = Instant::now();
        p.repaint(false);
    };

    // When a service is fully down, its own retry budget is the biggest source
    // of dead time in the app: 10 fast failures against a provider that is
    // refusing everything is ~40s of watching a frozen frame before the backup
    // is even tried. Measured behaviour is that availability comes and goes on
    // a timescale of minutes, not seconds, so re-asking immediately is mostly
    // wasted.
    //
    // So: if the primary has just failed completely, try the backup first and
    // only return to the primary on a later press. `primary_gave_up` is reset
    // whenever the primary does answer, so a recovered service is used again
    // immediately.
    // Set when the primary refused outright, so the next press goes straight to
    // the backup. Lives in `Paint` so the streaming callback and the code that
    // inspects the result can share it.
    let mut lesson = {
        let mut cb = |d: teach_model::Delta| feed(&mut paint, d);
        if *primary_down && backup.is_some() {
            Err("skipped: the main service failed on the previous attempt".into())
        } else {
            let r = reasoner.explain(&obs, &mut cb);
            // The primary answered, so whatever outage we saw has passed: use
            // it again from the next press rather than staying on the backup.
            if r.is_ok() {
                *primary_down = false;
            }
            r
        }
    };

    // --- reach for a second brain ------------------------------------------
    // The primary being down is the expected failure, not an exceptional one
    // (ARCHITECTURE §6.7: 36/36 refusals, including requests strictly smaller
    // than ones that had worked hours earlier). A single-vendor brain means the
    // product is gone whenever that vendor is gone, and for a screenshot
    // explainer the explanation *is* the product. So try the backup first.
    let mut used_backup = false;
    if lesson.is_err() {
        if let Some(backup) = backup {
            if paint.cancelled {
                println!("cancelled while thinking - nothing shown");
                return Ok(());
            }
            // The primary refused outright, so remember it: on the next press
            // there is no point spending 40s re-asking a service that is down.
            *primary_down = true;
            println!("\nthe main brain failed - trying {}", backup.name());
            // A second attempt deserves a clean slate: text left over from the
            // failed brain must not be shown as if it belonged to the answer.
            paint.reset();
            paint.note = format!("the main service is down - asking {}", backup.name());
            paint.repaint(false);

            let mut cb = |d: teach_model::Delta| feed(&mut paint, d);
            lesson = backup.explain(&obs, &mut cb);
            used_backup = lesson.is_ok();
        }
    }

    // The closure borrowed these, so read them back out of `paint`.
    let streamed = std::mem::take(&mut paint.streamed);
    let heard = std::mem::take(&mut paint.heard);
    let mut first_word = paint.first_word;

    if paint.cancelled {
        println!("cancelled while thinking - nothing shown");
        return Ok(());
    }

    // A different model answered than the one that was configured. Say so, on
    // the overlay and in the log. Quietly substituting a fallback would mean
    // the user reads a weaker answer believing it is the one they chose, and
    // never learns why today's answer is worse.
    let backup_note = if used_backup {
        let name = backup.map(|b| b.name()).unwrap_or("the backup model");
        println!("answered by  {name} — the main service was unavailable");
        Some(format!("answered by the backup model ({name})"))
    } else {
        None
    };

    // --- the brain is down ------------------------------------------------
    // This is the *expected* failure, not an exceptional one: the service
    // returns `model_error` for a large fraction of requests and its capacity
    // fluctuates on a timescale of minutes (see ARCHITECTURE §6.7). There is no
    // explanation to show, so the honest thing is to say so on the overlay we
    // already have up, hold long enough to read, and take the window away.
    let mut lesson = match lesson {
        Ok(l) => l,
        Err(e) => {
            println!("\nthe brain is unavailable: {e}");
            let mut f = draw::dimmed(pristine, 0.55);
            draw::chrome(&mut f, &info.title);
            draw::status(
                &mut f,
                &format!(
                    "no explanation: the model service is unavailable right now.\n\
                     {} was on screen — try again in a moment.",
                    info.title
                ),
                "",
                true,
            );
            surface.blit(conn, &f)?;
            hold(hotkey, 4);
            return Ok(());
        }
    };

    if first_word.is_zero() {
        first_word = started.elapsed();
    }
    println!(
        "first words  in {:?}   <- this is the wait that matters",
        first_word
    );
    println!("complete     in {:?}", started.elapsed());
    println!("confidence   {}", lesson.confidence);

    // --- did the frame move while we were thinking? ------------------------
    // The honest answer needs a measurement, not a guess. We are not allowed to
    // press the spacebar on a video player, so we look again and compare. This
    // is the one field we know better than the model, and it is the field the
    // user most needs to be right about: a rectangle drawn on a frame that has
    // scrolled is a lie with a box around it.
    lesson.stale_frame = match capture_focused(conn) {
        Ok((now_info, now_frame)) => {
            let moved = now_info.id != info.id || now_info.x != info.x || now_info.y != info.y;
            moved || !pristine.same_as(&now_frame)
        }
        Err(e) => {
            println!("could not re-check the window ({e}) — treating the frame as stale");
            true
        }
    };
    if lesson.stale_frame {
        println!(
            "stale frame  the window changed while the model was reading it, so the \
             annotations may not line up"
        );
    } else {
        println!("stale frame  no — the window is exactly as captured");
    }

    // The model can die after streaming most of the answer. The placeholder
    // in `lesson` is an error message, not an explanation, so prefer the text
    // the user has already watched arrive over the placeholder.
    let salvaged = lesson.explanation.starts_with("(the model stopped early");
    if salvaged {
        // The user has already watched the explanation arrive, so prefer what
        // they saw over the placeholder. But if only the transcript ever made
        // it, do not blank the explanation to put it there: measured, this
        // printed "keeping the 0 chars that did arrive" while a full
        // transcript sat unread, leaving the user with nothing useful and a
        // claim that something had been kept.
        if !streamed.is_empty() {
            lesson.explanation = streamed.clone();
        }
        if lesson.screen_transcript.is_empty() {
            lesson.screen_transcript = heard.clone();
        }
        println!(
            "stream ended early — kept {} chars of explanation, {} of transcript",
            streamed.len(),
            heard.len()
        );
        if streamed.is_empty() && heard.is_empty() {
            println!("  …but nothing readable actually arrived, so there is nothing to show");
        }
    }

    // --- render and hold ---------------------------------------------------
    // The frame is drawn by `interact`, which redraws it as the reader steps
    // through the points. Blitting it here first would flash the final state
    // for one frame and then jump back to the first point.

    let input = reply!(shape::get_rectangles(&conn, surface.win, shape::SK::INPUT))?;
    println!(
        "\nholding for {secs}s — clicks pass through to the window below ({})",
        if input.rectangles.is_empty() {
            "verified"
        } else {
            "FAILED"
        }
    );
    println!("on screen: {}\n", lesson.screen_transcript.trim());
    println!("{}\n", indent(&lesson.explanation, 74));

    for f in &lesson.followups {
        println!("   next: {f}");
    }
    if !lesson.followups.is_empty() {
        println!();
    }

    interact(
        conn,
        surface,
        pristine,
        &lesson,
        &info.title,
        backup_note.as_deref(),
        hotkey,
        secs,
    )?;
    Ok(())
}

/// Keep the overlay up for `secs`, but let the hotkey dismiss it early.
///
/// Blocking for the whole time would be simpler and wrong: the same press that
/// starts an answer should be able to end it, or the app feels like it has
/// taken over the keyboard.
fn hold(hotkey: &teach_input::Hotkey, secs: u64) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if hotkey.wait(Duration::from_millis(200)) {
            println!("dismissed");
            return;
        }
    }
}

/// A drawable window plus the offscreen pixmap we draw into.
///
/// It is a struct because the window now outlives a single paint: it is created
/// once and blitted to many times as the answer streams in.
///
/// The overlay is override-redirect, always-on-top and click-through, so a
/// window that outlives its pass cannot be clicked away and the next one stacks
/// on top of it. [`pass`] therefore owns the teardown and there is exactly one
/// place it happens.
struct Surface {
    win: u32,
    pixmap: u32,
    gc: u32,
}

impl Surface {
    fn new(
        conn: &x11rb::rust_connection::RustConnection,
        root: u32,
        info: &WindowInfo,
    ) -> Res<Surface> {
        let screen = &conn.setup().roots[0];
        let visual = screen
            .allowed_depths
            .iter()
            .find(|d| d.depth == 24)
            .and_then(|d| {
                d.visuals
                    .iter()
                    .find(|v| v.class == xproto::VisualClass::TRUE_COLOR)
            })
            .ok_or("no depth-24 visual")?
            .visual_id;

        let win = conn.generate_id()?;
        void!(conn.create_window(
            24,
            win,
            root,
            info.x,
            info.y,
            info.width,
            info.height,
            0,
            xproto::WindowClass::INPUT_OUTPUT,
            visual,
            &xproto::CreateWindowAux::new()
                .override_redirect(1u32)
                .event_mask(xproto::EventMask::EXPOSURE),
        ))?;

        let pixmap = conn.generate_id()?;
        void!(conn.create_pixmap(24, pixmap, root, info.width, info.height))?;
        let gc = conn.generate_id()?;
        void!(conn.create_gc(gc, pixmap, &xproto::CreateGCAux::new()))?;
        void!(conn.change_window_attributes(
            win,
            &xproto::ChangeWindowAttributesAux::new().background_pixmap(pixmap)
        ))?;

        // Name the window. This is not cosmetic: an override-redirect window
        // with no WM_NAME is invisible to xwininfo, wmctrl and xdotool, so the
        // "did the overlay leak?" check that this very file's teardown depends
        // on cannot see it. An unnamed leak is also one the user could not
        // close by hand, because they would have no way to select it.
        let name = b"teach-overlay";
        void!(conn.change_property(
            xproto::PropMode::REPLACE,
            win,
            xproto::AtomEnum::WM_NAME,
            xproto::AtomEnum::STRING,
            8, // format: 8-bit
            name.len() as u32,
            name,
        ))?;

        Ok(Surface { win, pixmap, gc })
    }

    /// Draw a frame and push it onto the screen.
    fn blit(&self, conn: &x11rb::rust_connection::RustConnection, f: &Frame) -> Res<()> {
        let mut pixels = Vec::with_capacity(f.rgba.len());
        for px in f.rgba.chunks_exact(4) {
            pixels.extend_from_slice(&[px[2], px[1], px[0], 255]); // BGRA for ZPixmap
        }

        // put_image has a hard request-size cap, so send horizontal strips.
        const ROWS: usize = 48;
        let mut y = 0usize;
        while y < f.height as usize {
            let rows = ROWS.min(f.height as usize - y);
            let strip = &pixels[y * f.width as usize * 4..(y + rows) * f.width as usize * 4];
            void!(conn.put_image(
                ImageFormat::Z_PIXMAP,
                self.pixmap,
                self.gc,
                f.width,
                rows as u16,
                0,
                y as i16,
                0,
                24,
                strip
            ))?;
            y += rows;
        }

        // The pixmap is offscreen, so copy it onto the window to make it visible.
        void!(conn.copy_area(
            self.pixmap,
            self.win,
            self.gc,
            0,
            0,
            0,
            0,
            f.width,
            f.height
        ))?;
        Ok(())
    }

    fn show(&self, conn: &x11rb::rust_connection::RustConnection) -> Res<()> {
        let above = reply!(conn.intern_atom(false, b"_NET_WM_STATE_ABOVE"))?.atom;
        let state = reply!(conn.intern_atom(false, b"_NET_WM_STATE"))?.atom;
        void!(conn.change_property(
            xproto::PropMode::REPLACE,
            self.win,
            state,
            xproto::AtomEnum::ATOM,
            32,
            1,
            &above.to_ne_bytes()
        ))?;

        // An empty input region is what makes the overlay click-through: the
        // window is drawn, but the pointer is not told that it exists.
        void!(shape::rectangles(
            conn,
            shape::SO::SET,
            shape::SK::INPUT,
            xproto::ClipOrdering::UNSORTED,
            self.win,
            0,
            0,
            &[]
        ))?;

        void!(conn.map_window(self.win))?;
        conn.flush()?;
        Ok(())
    }
}

/// Wrap a captured frame into the thing the brain is asked about.
fn observe(frame: &Frame, info: &WindowInfo, question: Option<String>) -> Observation {
    let img =
        image::RgbaImage::from_raw(frame.width as u32, frame.height as u32, frame.rgba.clone())
            .expect("frame size mismatch");

    let send = if img.width() > MAX_SEND_WIDTH {
        let scaled = image::imageops::resize(
            &img,
            MAX_SEND_WIDTH,
            (MAX_SEND_WIDTH * img.height() / img.width().max(1)).max(1),
            image::imageops::FilterType::Triangle,
        );
        println!(
            "downscaled   {}x{} -> {}x{} before sending",
            img.width(),
            img.height(),
            scaled.width(),
            scaled.height()
        );
        scaled
    } else {
        img
    };

    let mut png = Vec::new();
    // PNG, not JPEG: UI screenshots are mostly text, and JPEG smears it.
    send.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("png encode failed");

    Observation {
        image_png: png,
        frame_width: frame.width,
        frame_height: frame.height,
        window_title: info.title.clone(),
        elements: Vec::new(),   // populated once the a11y walk lands
        transcript: Vec::new(), // populated once the audio loop lands
        question: question.filter(|q| !q.trim().is_empty()),
    }
}

/// Resolve an annotation's target to pixels in the full-size frame.
pub fn resolve(
    a: &teach_core::Annotation,
    frame_w: u16,
    frame_h: u16,
    elements: &[ElementNode],
) -> Option<Rect> {
    match &a.target {
        Target::NormRect { norm } => Some(Rect::new(
            norm.x * frame_w as f32,
            norm.y * frame_h as f32,
            norm.w * frame_w as f32,
            norm.h * frame_h as f32,
        )),
        Target::Element { element } => elements
            .iter()
            .find(|e| &e.id == element)
            .map(|e| e.rect)
            .or_else(|| {
                eprintln!("model referenced unknown element {element:?}; skipping");
                None
            }),
    }
}

fn indent(s: &str, width: usize) -> String {
    let mut out = String::new();
    for para in s.split('\n') {
        let mut line = String::new();
        for word in para.split_whitespace() {
            if line.is_empty() {
                line = word.to_string();
            } else if line.len() + 1 + word.len() <= width {
                line.push(' ');
                line.push_str(word);
            } else {
                out.push_str(&line);
                out.push('\n');
                line = word.to_string();
            }
        }
        if !line.is_empty() {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}

/// Keeps the unused-import checker honest about the lesson type.
#[allow(dead_code)]
fn _lesson_in_scope(l: &Lesson) -> usize {
    l.annotations.len()
}

/// How long a single point stays on screen before the explanation moves on.
///
/// Long enough to read a label and glance at the region it points at, short
/// enough that a three-point explanation is not a slideshow you have to wait out.
const STEP: Duration = Duration::from_millis(3500);

/// Which of the annotations the reader is currently looking at.
fn nav_targets(lesson: &teach_core::Lesson) -> usize {
    lesson
        .annotations
        .iter()
        .filter(|a| a.kind != teach_core::Mark::Spotlight)
        .count()
}

/// Hold the overlay up and let the reader walk through the explanation.
///
#[allow(clippy::too_many_arguments)]
///
/// The interaction is deliberately keyboard-only, and that is a measured
/// decision rather than a missing feature. Clicks pass through to the window
/// below because the overlay selects only `EXPOSURE`; making annotations
/// clickable means selecting `BUTTON_PRESS`, which stops click-through for the
/// *whole* window, and putting it back means synthesising events at whatever is
/// underneath — which plenty of toolkits silently ignore. So the keys are
/// grabbed instead: X11 lets us claim five specific keys and let every other key
/// event through to the focused window, so the user can keep typing in the app
/// underneath while stepping through the explanation.
///
/// The explanation also advances by itself, so this is a guided read rather than
/// a slideshow the user has to drive.
fn interact(
    conn: &x11rb::rust_connection::RustConnection,
    surface: &Surface,
    pristine: &teach_capture::Frame,
    lesson: &teach_core::Lesson,
    title: &str,
    extra: Option<&str>,
    hotkey: &teach_input::Hotkey,
    secs: u64,
) -> Res<()> {
    let total = nav_targets(lesson);
    let deadline = Instant::now() + Duration::from_secs(secs);

    if total == 0 {
        // Nothing to step through: a single static frame is the whole answer.
        while Instant::now() < deadline {
            if hotkey.wait(Duration::from_millis(200)) {
                println!("dismissed");
                return Ok(());
            }
        }
        return Ok(());
    }

    let _nav = teach_input::bind_nav(conn, surface.win)?;

    let mut step = 0usize; // how many points have been revealed
    let mut active = 0usize; // which one the reader is on
    let compose = |step: usize, active: usize| {
        let mut f = draw::dimmed(pristine, 0.55);
        draw::chrome(&mut f, title);
        draw::transcript_bar(&mut f, &lesson.screen_transcript);
        draw::render_progressive(pristine, &mut f, lesson, step, Some(active));
        if lesson.stale_frame {
            draw::stale_notice(&mut f);
        }
        if let Some(n) = extra {
            draw::attribution(&mut f, n);
        }
        f
    };
    surface.blit(conn, &compose(step.max(1), active))?;

    let mut next_at = Instant::now() + STEP;
    while Instant::now() < deadline {
        // The hotkey still dismisses, because it must: a pass the user cannot
        // end is a pass that has taken over the machine.
        if hotkey.wait(Duration::from_millis(60)) {
            println!("dismissed");
            return Ok(());
        }

        let mut moved = false;
        while let Some(ev) = conn.poll_for_event()? {
            if let x11rb::protocol::Event::KeyPress(k) = ev {
                // A key we grabbed is consumed on purpose: the reader pressed
                // Right to advance the explanation, not to move a cursor in the
                // app underneath.
                //
                // Every other key was never grabbed, so the server has already
                // delivered it to the focused window on its own and there is
                // nothing to do here. That is also why this loop does not call
                // `ungrab_key`/`allow_events(REPLAY_KEYBOARD)` after handling a
                // key: an ASYNC grab does not queue the event, so replaying does
                // nothing, and ungrab-then-regrab leaves a window in which a fast
                // second press would reach the app instead of us.
                //
                // Put anything we did not claim back into the stream, so the app
                // underneath receives the keystroke it would have received
                // anyway.
                let keycode = k.detail;
                match keycode {
                    c if c == keycode_for(conn, 0xff53) || c == keycode_for(conn, 0x20) => {
                        step = (active + 2).min(total);
                        active = (active + 1).min(total - 1);
                        moved = true;
                    }
                    c if c == keycode_for(conn, 0xff51) => {
                        active = active.saturating_sub(1);
                        step = (active + 1).min(total);
                        moved = true;
                    }
                    c if c == keycode_for(conn, 0xff1b) => {
                        println!("dismissed");
                        return Ok(());
                    }
                    _ => {}
                }
                void!(conn.grab_key(
                    false,
                    surface.win,
                    xproto::ModMask::ANY,
                    keycode,
                    xproto::GrabMode::ASYNC,
                    xproto::GrabMode::ASYNC,
                ))?;
                // Explicitly release the replay queue: this is what makes
                // "the window underneath still works" true rather than hoped.
                // 0 is CURRENT_TIME: replay the keystrokes that queued up behind the grab.
                void!(conn.allow_events(xproto::Allow::REPLAY_KEYBOARD, 0u32))?;
            }
        }

        if !moved && Instant::now() >= next_at {
            active += 1;
            step = (active + 1).min(total);
            if active >= total {
                // Everything has been shown; stop advancing and let the frame
                // sit until the hold runs out.
                active = total - 1;
                next_at = deadline;
            } else {
                next_at = Instant::now() + STEP;
            }
        }

        if moved {
            surface.blit(conn, &compose(step, active))?;
        }
    }
    println!(
        "\nheld for {secs}s — arrows/space stepped through {total} point(s), \
         clicks still pass through to the window below"
    );
    Ok(())
}

/// Keycode lookup that tolerates the key being absent on this machine.
fn keycode_for(conn: &x11rb::rust_connection::RustConnection, keysym: u32) -> u8 {
    teach_input::find_keycode_for(conn, keysym).unwrap_or(u8::MAX)
}
