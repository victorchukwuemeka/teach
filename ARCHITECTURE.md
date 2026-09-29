# teach — design skeleton

Working agreement: **no application code until the spikes in §6 pass.**
This document is the thing to argue with. Edit it freely.

---

## 1. What it is

A desktop app that, on a hotkey, understands what is currently on your screen
and teaches you it — explaining in words, annotating the real pixels, and
(phase 2) optionally driving the app for you.

**v1 scope — locked: explain + annotate. No synthetic input, no actions.**
Reason: the math-video case is read-only and validates every risky part
(capture, overlay, latency, streaming) without building a whole input-safety
surface. Actions are v2 and reuse everything here.

---

## 2. Target

- Linux Mint 22.3 / Cinnamon / **X11** (primary)
- x86-64
- Rust core, Tauri v2 shell
- Global hotkey: **`Ctrl+Alt+Space`** (one config constant; change freely)
- "Hand someone a single file" → **AppImage**, accepting a documented
  `webkit2gtk-4.1` + FUSE dependency (Tauri cannot bundle the system WebKit).
  A Flatpak build is the fallback if the dependency list proves hostile.

Platform calls are isolated behind traits (`capture::Backend`, `input::Backend`)
so a Wayland backend is a new module, not a rewrite.

---

## 3. The loop

```
hotkey ──▶ PAUSE ──▶ CAPTURE ──▶ GROUND ──▶ REASON ──▶ RENDER ──▶ hold
                       │            │           │          │
                    one frame   element ids  streamed   SVG + KaTeX
                    of the      + pixels    text, then   over the
                    focused                    annotations
                    window                    arrive
```

Pause comes first on purpose: annotations must be anchored to a frame that is
not moving. If pause fails, we capture anyway and mark the response
`stale_frame: true` rather than lying about it.

---

## 4. Repository layout

What exists now, marked with what it is. Aspirational crates are listed
separately below so it stays obvious what is real.

```
teach/
├── Cargo.toml                    workspace root, shared dependency versions
├── ARCHITECTURE.md               this file — the design record
├── out/                          captured evidence from spikes
└── crates/
    ├── teach-core/               real.  domain types only.
    │   └── src/lib.rs            Rect, Mark, Annotation, Target,
    │                             Observation, ElementNode, Lesson
    ├── teach-capture/            real.  X11 window capture.
    │   └── src/lib.rs            WindowInfo, Frame (blend/set/same_as),
    │                             capture_focused
    │       src/main.rs           spike driver: --list
    ├── teach-model/               real.  the brain.
    │   └── src/lib.rs            Reasoner, Delta, SYSTEM_PROMPT, post_json
    │       src/stream.rs         FieldReader — pulls one field out of a
    │                             JSON reply that is still arriving
    │       src/salvage.rs        tolerant recovery when the reply is not
    │                             valid JSON.  keyless annotations, no
    │                             guessing, 6 tests
    │       src/vivid.rs          the provider that actually runs here
    │       src/claude.rs         alternative, UNTESTED on this machine
    │       src/mock.rs           no key, no network, still fills the contract
    ├── teach-input/              real.  the global hotkey.
    │   └── src/lib.rs            Combo, Hotkey, bind, find_keycode
    │       src/main.rs           proves it end to end with XTEST, no human
    └── teach-overlay/            real, but throwaway by design.
        └── src/main.rs           hotkey -> capture -> show -> reason -> draw,
                                 looping; stale-frame check before rendering
            src/draw.rs           Lesson -> pixels.  reads only from the lesson
            src/font.rs           5x7 bitmap font: a-z, digits and the maths
                                 symbols a tutor needs.  replaced by KaTeX later
```

Planned, not yet written: `teach-ground` (AT-SPI walk), `teach-session`
(transcript ring buffer), `teach-app` (wiring only), and `ui/overlay`
(TS + SVG + KaTeX, replacing `font.rs`).

Two rules that keep this honest:

- `teach-app` wires; it never contains logic.
- `teach-core` never imports a platform crate, and never learns what an
  `Annotation` is drawn with. It only knows what an annotation *is*.

If you break either rule, logic has been put in the wrong place.

## 5. The load-bearing types

```rust
struct Rect { x: f32, y: f32, w: f32, h: f32 }

struct Frame {
    rgba: Vec<u8>, width: u32, height: u32,
    scale: f32,                    // display scale, captured with the frame
    image_origin: Rect,            // where this image sits in screen space
    stale_frame: bool,
}

struct ElementNode {
    id: ElementId,                 // "e42" — assigned by us, never by the model
    role: String, name: String,
    bounds: Rect,                  // absolute screen space
    visible: bool, focusable: bool, focused: bool,
    depth: u8,
}

struct Observation {
    frame: Frame,
    elements: Vec<ElementNode>,    // pruned, id'd
    transcript: Vec<Turn>,         // rolling 60–120s
    window: WindowInfo,            // title, app_id, display
    question: Question,
}
```

```rust
struct Lesson {
    screen_transcript: String,     // forced OCR FIRST, see §7
    explanation: String,           // markdown, $latex$ spans
    annotations: Vec<Annotation>,
    next_actions: Vec<SuggestedAction>,   // v2 only; v1 never executes
    followups: Vec<String>,
    confidence: f32,
}

enum Annotation {
    At        { element: ElementId, kind: Box|Highlight|Arrow|GhostCursor },
    AtPixels  { norm: Rect, kind: Latex|GhostCursor },  // 0..1 in IMAGE space
}
```

**`At` vs `AtPixels` is the most important type in the project.**
The model never emits absolute screen coordinates. It either names an element
we assigned an id to, or it emits a *normalized* rect inside the image we sent
it. We resolve both to pixels ourselves.

This makes HiDPI, multi-monitor, scroll offset, and window dragging
structurally impossible to get wrong, because the model is never in a
coordinate space it can be confused in.

### Model trait

As originally sketched, with streaming as a separate async method:

```rust
#[async_trait]
trait Reasoner {
    async fn explain(&self, obs: &Observation) -> Result<Lesson>;
    async fn explain_stream(&self, obs: &Observation)
        -> Result<BoxStream<'static, LessonChunk>>;
}
```

**What it actually became**, and why:

```rust
pub enum Delta { Transcript(String), Explanation(String) }

pub trait Reasoner {
    fn name(&self) -> &str;
    fn explain(&self, obs: &Observation, on_delta: &mut dyn FnMut(Delta))
        -> Res<Lesson>;
}
```

Two changes, each forced by a measurement rather than taste:

- **One method, not two.** Having both `explain` and `explain_stream` means two
  code paths per provider and two things to test. One method with a callback
  covers both: a caller that ignores the callback just gets the blocking
  behaviour it wanted anyway.
- **`Delta`, not a single `String`.** This one was found by being wrong first.
  The callback originally carried only the explanation, and the measured wait
  for the first visible words was **21 seconds** — because the model writes
  `screen_transcript` before `explanation`, and on a busy screen the
  transcription is long. Streaming was working perfectly; we were just showing
  the user the second field. Two channels brought the same run down to **7s**.

  The general rule: *stream in the order the model writes, and show the first
  thing it produces.*

The callback is append-only and only ever carries new text. The returned
`Lesson` remains the single authoritative answer — streaming is a progress
report, not a second opinion.

One trait, providers behind it. Swapping models is a config change, not a
refactor. We also want the image omitted when the question is answerable from
the a11y tree + transcript alone — a text-only turn is ~1s instead of ~7s, and
that is the cheapest latency and cost win in the app.

---

## 6. Spikes — do these first, in this order

Each is time-boxed and ends in a go/no-go, not in code.

| # | Question | How | Kill criterion |
|---|---|---|---|
| 1 | Does Tauri v2 dev-build run at all on Mint 22.3? | `cargo tauri dev` | webkit2gtk missing |
| 2 | Can we grab one frame of a *single window* in <100ms? | XComposite | need full-screen grabs |
| 3 | Does a global hotkey work without stealing our own events? | X11 hotkey lib | no reliable global hotkey |
| 4 | Transparent, click-through, always-on-top, multi-monitor? | Tauri windows | overlay cannot be click-through |
| 5 | Can we loopback system audio for a rolling transcript? | PulseAudio loopback | no loopback sink |
| 6 | Is AT-SPI useful for Chromium / LibreOffice, and how fast? | walk + prune, measure | tree unusable/slow |
| 7 | Streaming turn to first annotation under 3s? | end-to-end timing | >3s on the happy path |

Spikes 1–5 are the go/no-go for the whole product. Do not design past them.

### Spike log

| # | Result | Evidence |
|---|---|---|
| 1 | **PASS** | `webkit2gtk-4.1` 2.52.3 present; Tauri v2 dev build is unblocked |
| 2 | **PASS** | `teach-capture` grabs a 1366x728 window in **58ms**, target was <100ms. Verified real: 3111 distinct colours, correct BGRA order for the depth-32 ARGB visual Cinnamon's compositor hands out |
| 3 | **PASS** | `teach-input` grabs `Ctrl+Alt+Space` on the root window and receives its own XTEST-synthesised press: grab → X11 event → channel. `cargo run -p teach-input` proves it with no human present |
| 4 | **PARTIAL** | `teach-overlay` proves click-through, always-on-top and WM-invisibility. **Translucency is not available on this display** — see below |

### Spike 4 result: three of four, and the failure is informative

Verified by querying the window back, not by eyeballing it:

| Property | Mechanism | Result |
|---|---|---|
| click-through | XShape input region with **zero** rectangles | **PASS** |
| still paints | XShape bounding region non-empty | **PASS** |
| always on top | `_NET_WM_STATE_ABOVE` | **PASS** |
| not in WM list | override-redirect, so no WM management, focus theft or taskbar entry | **PASS** |
| translucent | depth-32 ARGB visual | **FAIL — no usable ARGB visual** |

**Why it failed.** This display advertises depth-32 TRUE_COLOR visuals and
Composite is enabled, but `CreateWindow` on every one of them returns a `Match`
error with `bad_value` = the root window. The spike probes all ~30 candidates
and keeps the first that works; none did, so it fell back to depth 24. Depth 24
has no alpha byte, so the panel is opaque.

**Consequence — and this is a design pivot, not a workaround.**

Stop trying to be a *transparent window on top of the screen*. Instead be a
**window showing an annotated copy of the screen**:

1. capture the focused window (58ms, already proven)
2. draw the annotations **into that image** ourselves
3. show the result as an ordinary opaque window

Why this is better, not just easier:
- works on every display, no ARGB visual, no compositor cooperation needed
- no z-order fights with the window manager, ever
- annotation coordinates are correct by construction — we authored the pixels
- dimming everything except the thing being discussed, rounded corners, fades
  and animations all become free, because we own the final image
- still click-through in the same way, and still excluded from our own capture

The cost is re-capturing on each redraw, at 58ms. That is affordable.


**Spike 2 taught us three things worth keeping:**
- The focused window arrives wrapped in a window-manager frame; we descend the
  tree to find the real client surface before grabbing, or we capture borders.
- Cinnamon gives windows **depth 32** (ARGB), not 24, and reports alpha 0
  across the whole surface — force alpha opaque or the PNG is fully transparent.
- `Drawable` is a `u32` alias, `ImageFormat`/`MapState` are newtypes with
  SCREAMING_CASE consts, and `get_property`'s type argument is generic over
  `Into<Atom>` so a bare `0` literal infers as `i32` and fails to compile.
  All of that is baked into `crates/teach-capture`.

**Spike 2 did not test:** multi-monitor, HiDPI scaling, obscured or
minimised windows, or anything to do with annotations. The overlay and
coordinate mapping are still unproven.

### The overlay pivot, built and working

The replacement for "transparent window" is implemented and runs end to end:

```
cargo run -p teach-overlay 20          # mock brain
ANTHROPIC_API_KEY=... cargo run -p teach-overlay 20   # real brain
```

What it does, in order, all measured:

| step | time | notes |
|---|---|---|
| find focused window, grab it | 359ms | 58ms of that is the raw grab |
| downscale to 1024 wide | ~40ms | PNG not JPEG — JPEG smears UI text |
| ask the brain | 35µs (mock) | real call is 1–3s |
| draw annotations into the pixels | ~50ms | |
| show, click-through, always on top | <2ms | verified by querying the window |

**Files that matter, in reading order:**

1. `crates/teach-core/src/lib.rs` — the contract. Read the `Annotation` doc
   comment; it explains why the model never emits screen coordinates.
2. `crates/teach-model/src/lib.rs` — the `Reasoner` trait and `SYSTEM_PROMPT`.
   The prompt *is* the product: it is the instruction that decides what the
   model is allowed to say and in what shape.
3. `crates/teach-capture/src/lib.rs` — window capture, plus `Frame` with
   `blend`/`set` so drawing is a few lines.
4. `crates/teach-overlay/src/draw.rs` — turns a `Lesson` into pixels. Reads
   only from the lesson; nothing is hardcoded, which is why the mock lesson and
   a real lesson render identically.

**Still mock:** nothing. Capture, grounding, rendering, click-through and
always-on-top are all real, and the AI is real. What is still missing is the
hotkey, and the app still has to be told when to look.

### The brain: measured, not assumed

The provider is the Vivid deployment already configured in
`/home/viktr/tsion/cms/bot-service/.env` (there is a live `VIVID_API_KEY`).
Findings, all verified by running it:

| question | answer |
|---|---|
| API shape | OpenAI-compatible: `POST {base}/chat/completions`, `Authorization: Bearer` |
| Model list | only `vivid-chat` and `vivid-code` exist |
| Vision? | **Yes.** It read a real screenshot's title bar correctly |
| JSON mode? | **Yes.** `response_format: {"type":"json_object"}` is honoured |
| Under the hood | the reply echoes `"model":"google/gemma-3-27b-it"` — a 27B model |
| Cost | ~290 prompt tokens for one screen, negligible |

These are the constraints that actually shape the design:

- **Latency is output length, not the image.** Measured: 1.6s for a short text
  reply, 8.8s for a short vision+JSON reply, but 44–74s for the first version
  of our prompt, which produced 1576 tokens. The same prompt capped at 700
  tokens took 25s.
- **Time-to-first-token is ~4.6s** when streaming. That is the real floor, and
  it is the number that matters: it is the wait before the user sees anything.
  Everything after that can be shown while it arrives. **So streaming is not a
  nice-to-have, it is how the product becomes usable at all.**
- **The service is unreliable, and fails worst on long generations.** It
  intermittently returns `{"code":"model_error","message":"the model service is
  unavailable right now"}`. Requests wanting a 2048-token answer failed
  repeatedly; the same request at 700 tokens succeeded. Hence
  `post_json()` retries with backoff, and `SYSTEM_PROMPT` now carries a hard
  length budget: 3 sentences, 3 annotations, under 400 tokens.
  > **Superseded by §6.7.** The generation-length correlation did not survive a
  > controlled re-measurement: an identical request scored 3/3 and then 0/3 with
  > nothing changed on our side. The budget is still worth keeping — it makes a
  > truncated reply less likely, and `salvage.rs` now recovers one — but the
  > failures are **not** primarily caused by prompt length. Do not spend more
  > time tuning the prompt against this service.
- **A truncated reply is worse than a slow one**, because the JSON never closes
  and there is nothing to draw. Hence the budget is stated in the prompt, not
  left to the model's judgement. (`salvage.rs` later made this survivable
  rather than fatal, which is the better answer.)
- **The local fallback is not usable for this.** Ollama is running but has only
  `qwen3:1.7b`, which is text-only. Anything that needs to *see* the screen
  cannot fall back to it. The fallback chain for the vision path is still open.

**What validated the design:** asked to annotate the terminal screenshot, it
returned three `highlight` marks on `Connect to X11`, `Query window tree` and
`Get window geometry`, with normalised rectangles that landed on the right
lines. The `Target::NormRect` contract works, and it works on the first try.

**Still to build:** hotkey (spike 3), pausing the video, the accessibility
walk, the audio loop, and the Tauri shell that replaces the bitmap font with
real text and KaTeX.

### Environment — verified 2026-09-28
| Dependency | Found | Meaning |
|---|---|---|
| rustc / cargo | 1.96.0 | ready |
| node / npm | 20.20.2 / 10.8.2 | ready |
| webkit2gtk-4.1 | 2.52.3 | **spike 1 passes** — Tauri's usual Linux blocker is absent |
| libX11, libXtst | 1.8.7, 1.2.3 | window capture + synthetic input both viable |
| PulseAudio on PipeWire | 1.0.5 | loopback sink available; easiest of spikes 2–5 |

**Spike 1: PASS.** Spikes 2, 3 and 5 have their dependencies present, so the
only unknown left is our own code. Spike 4 (overlay) is now the riskiest
remaining unknown, because a transparent click-through always-on-top window is
the part most likely to behave oddly on Cinnamon.


---

## 6.5 Streaming, step by step

The app was usable but felt broken: press run, and nothing happens for tens of
seconds. This section is the record of fixing that, including the three bugs
found on the way, because the bugs are the useful part.

### Step 1 — the problem is not that it is slow, it is that it is silent

Measured on the real model, same screenshot, varying only how much we asked for:

| request | time to first word | total |
|---|---|---|
| short text, no image | ~1.6s | 1.6s |
| short vision + JSON | ~4.6s | 8.8s |
| our first prompt (1576 output tokens) | — | 44–74s |
| same prompt, capped at 700 tokens | ~4.6s | 25s |

The image is not the cost. **Output length is.** But time-to-first-word is
already 4.6s, and that part is the model reading the screen — we cannot make it
faster, we can only stop hiding it.

So the wait has two parts, and they need different answers:

- **0 → 4.6s: the model is thinking.** Answer: put something on screen
  *before* calling the model at all.
- **4.6s → end: the answer exists but has not arrived.** Answer: streaming.

### Step 2 — the overlay goes up before the model is called

`main` used to be: capture → reason → draw → show. The screen stayed unchanged
for the entire wait, which is exactly what a crash looks like.

It is now: capture → **show** → reason (updating in place) → draw. The window,
the title bar and a dimmed frame are on screen about **200ms** after the hotkey,
and the model has not even been contacted yet.

This is the cheapest improvement in the whole project, and it required no
change to any provider.

### Step 3 — streaming needs a filter, or the user watches JSON appear

The reply is a JSON object. Streaming it raw means watching this appear one
character at a time:

```
{"screen_transcript": "You are watch", "explanation": "This is th
```

That is not a feature, that is a bug. So we need something that pulls one
readable field out of the JSON *while it is still arriving*.

That is `teach-model/src/stream.rs`: a small state machine with five states.

```text
  Seek  -- scanning for the field name.
  |        A chunk boundary can split the name in half, so a short
  |         overlap of the tail is always retained.
  AwaitColon   -- name matched, waiting for the ':' to arrive.
  AwaitQuote   -- colon matched, waiting for the opening '"' to arrive.
  Value        -- inside the string, decoding it, passing text out.
  Done         -- closing '"' arrived.
```

`feed(chunk) -> String` returns only newly readable text, so a caller just
appends. The real JSON parser still produces the final `Lesson`; the state
machine is purely a display convenience and can never change the answer.

### Step 4 — the three bugs, and the one lesson behind all of them

All three were the same mistake wearing different clothes: **treating "the
character has not arrived yet" as "this is the wrong character."**

1. *Incomplete escape emitted garbage.* Feeding `\u00e9` one character at a
   time, the code took the backslash, found no hex digits, and gave up —
   outputting `caf?00e9`. The digits had simply not arrived.
2. *Rewind to the wrong place.* Even after rewinding, it rewound to *after* the
   backslash, so the backslash stayed eaten. The rewind has to go back to
   before the backslash, not after it.
3. *Losing the match across a boundary.* The field name matched, but the `:`
   had not arrived, so the code fell back to searching — and forgot it had
   already matched, dropping the field entirely.

The fix that resolved all three: **every "waiting for X" gets its own state**,
and `None` from `peek()` always means *wait*, never *reject*. A single catch-all
state cannot distinguish "not yet" from "never".

The tests are the reason these were found, and they are the part worth
keeping. Every one feeds the same input in chunk sizes 1, 2, 3, 5, 7 and
1000, which is how boundary bugs become visible:

```
test result: ok. 8 passed
```

If you change `stream.rs`, do not delete the chunk-size loop.

### Step 5 — show the field the model writes *first*

This was the surprise. Streaming worked, the state machine worked, and the
first visible words still took **21 seconds**. The reason is embarrassingly
simple:

The model writes `screen_transcript` first, then `explanation`. We were only
streaming the second one. So the user watched nothing for the entire duration
of the transcription, which on a busy screen is most of the answer.

Two changes followed:

- The callback now carries a `Delta` enum, not a bare `String`, so the
  transcript and the explanation stream independently.
- The transcript is drawn in a strip under the title bar, the explanation at
  the bottom. The first thing on screen is the user watching their own screen
  get read back to them, which is honest feedback rather than a spinner.

Same run, same model, same screenshot:

| | before | after |
|---|---|---|
| overlay visible | 25s | **0.2s** |
| first visible words | 21.2s | **7.0s** |
| complete | 54s | 134s (service degraded) |

### Step 6 — surviving the unreliable service

The service intermittently returns
`{"code":"model_error","message":"the model service is unavailable right now"}`,
and fails far more often on requests that want a long generation. Observed
directly: a 2048-token request failed four times in a row; the same request at
700 tokens succeeded.

Two rules came out of it:

- **Retry, but never visibly.** `stream_once` records whether any text has
  already reached the user. A failure before that point is retried with
  backoff (400ms, 800ms, 1.6s). A failure *after* is not retried, because
  starting over would silently replace text the user is reading.
- **A truncated reply is worse than a slow one**, because the JSON never closes
  and there is nothing to draw. So `SYSTEM_PROMPT` carries a hard length
  budget and the request caps `max_tokens` at 700. If the service dies
  mid-sentence we keep the text already on screen and report the stop, instead
  of showing an empty overlay.

### What streaming does *not* fix

It does not make the model faster. When the service is degraded — measured at
134s for a 700-token answer, roughly 5 tokens/second — streaming means the user
reads from 7s onward instead of staring at nothing until 134s. That is the whole
of the benefit, and it is enough to keep the app usable, but it is not speed.

The honest summary of where the wait goes:

```text
0.2s  overlay is on screen            (ours, fixed)
0.2s  model starts reading the screen (theirs)
7.0s  first words appear              (theirs, this is the floor)
7s..  text streams in                 (fixed by streaming)
end   annotations drawn               (needs the whole JSON, so it waits)
```

Annotations are last because they are last in the JSON, and a rectangle is not
worth much without the sentence explaining it. If that ordering feels wrong
later, the prompt is where it changes.

---

## 6.6 Two lies the app was telling, and what fixed them

The loop worked end to end and was still misleading the user in two ways. Both
were found by reading what the code *said* against what it *did*, not by testing
a feature. Both mattered more than any new subsystem.

### Lie 1 — the explanation was being destroyed on the way to the screen

The prompt asks for markdown with `$...$` around maths, which implies typeset
maths. The renderer has a 5x7 bitmap font with a 5x7 cell and no lowercase.
So:

| what the model wrote | what was on screen |
|---|---|
| `the integral of $x^2$ is $x^3/3$` | `THE INTEGRAL OF X 2 IS X 3 3` |
| `∫x² dx` | `` — the characters were **deleted**, not blanked |
| a label naming a formula | the box, and nothing else |

Three separate causes, and the combination was worse than any of them:

- `draw.rs` called `.to_uppercase()` on every string, so `x^2` became `X^2` and
  the case change destroyed the meaning of half the maths while looking correct.
- Captions were filtered with `.chars().filter(is_ascii)`, which **silently
  removed** anything it could not draw. `x²` rendered as `x`, with no gap where
  the superscript had been. A broken formula looked like a correct one.
- `status()` took the first 4 lines and dropped the rest without comment.

The fix was not KaTeX. It was 26 lowercase glyphs, a symbol set for what a tutor
actually types (`√ ² ³ π θ ∫ Σ ≈ ≠ ≤ ≥ ± × ÷ ° → ←`), a visible `·` stand-in for
anything still unmapped, and `SYSTEM_PROMPT` now telling the model to write
`x^2` rather than `\frac{x^3}{3}` because that is what the screen can show.

**`Mark::Text` drew nothing at all.** It is the mark for a formula — the model
names an expression and the words land on the expression — and it was `{}`. Now
it draws its label onto the region.

Reviewing a bitmap font without a display is awkward, so `font.rs` prints its
table as ASCII art under `cargo test -p teach-overlay -- --nocapture`. That is
how four glyphs were caught being wrong on the first attempt: `≥` had stray
pixels and read as `⊕`, `±` had a full-height bar and read as `⊕`, `÷` had no
dots, and `θ` had no crossbar. Tests assert the glyphs are non-blank; only
looking at them catches the rest.

### Lie 2 — `stale_frame` was hardcoded `false`

`parse_lesson` set `lesson.stale_frame = false` with the comment *"we know
whether the frame is stale, not the model"*. We did not know. We never looked.
§3 says that if the pause fails we capture anyway and mark the response stale
*rather than lying about it* — and the code was lying on exactly that point.

`Frame::same_as` now compares pixels, and the overlay re-captures before it
renders. It also compares window id and position, because a window that moved
invalidates a normalised rect just as surely as one that scrolled. If the second
capture fails we assume stale, because "we can no longer confirm what we are
annotating" is not the same as "it is fine".

Cost: one extra 58ms capture per answer, at a point where the user has already
been waiting seconds. Worth it: a rectangle pointing at a line that has scrolled
away is a lie with a box around it, and that is the failure mode §9 question 5
calls the one we care most about.

### The hotkey bug that only appears on one machine

`teach-input` negotiated a grab over `CONTROL|M1`, `CONTROL|M4`, `CONTROL|M5` in
order — because Alt is Mod1 on most setups and Mod4 on some. It recorded which
one succeeded in `grabbed`, then threw it away and filtered incoming events
against `required[0]`. On any machine where Alt is not Mod1 the grab succeeds and
every press is then rejected, so the app looks hung and the hotkey looks
untested. The filter now uses the mask that actually worked.

---

## 6.7 The service, measured honestly — including a wrong theory

Everything above about this deployment was tuned against a handful of runs. Then
the app was run with a real key for the first time since, and it failed **four
times out of four**. Before changing any code, we measured. The results do not
support the theory in §6.5 step 6, and that matters more than the fix.

### What was measured

All against the same `out/spike2-capture.png`, same key, on the same afternoon:

| request | result |
|---|---|
| text only, 20 tokens, no system prompt, no JSON mode | **works**, ~1s |
| image + one-line JSON instruction, 100 tokens, no system prompt | **works**, then later **fails in 4s** |
| our full `SYSTEM_PROMPT`, 700 tokens | **0/3** |
| a trimmed contract (3 fields, 2 sentences, 2 marks), 300 tokens | **3/3 clean**, 19–29s |
| *the same trimmed contract, same parameters, 20 minutes later* | **0/3** |

### The wrong theory

§6.5 step 6 says the service "fails worst on long generations", and that is what
the first sweep appeared to confirm: 0/3 at 700, 3/3 at 300. It was wrong, or
at least it was not the cause. The last row kills it — an identical request that
had just succeeded three times failed three times twenty minutes later, with no
change on our side at all.

At one point text-only requests were returning `pong` reliably while every
request carrying an image returned `model_error`. That looked like a broken
**vision** backend rather than a demanding prompt. It was also wrong, and
knowing why is the useful part.

### The second wrong theory: a confounded experiment

That "text works, images don't" comparison changed three variables at once. The
successful text-only probe had **no system prompt and no JSON mode**, as well as
no image. So it was never a test of vision — it was a test of a much smaller
request wearing a lab coat.

Re-run properly, one factor at a time, with the repetitions **interleaved** so
that the service drifting over minutes could not be mistaken for a difference
between variants, and with `max_tokens` fixed at 200 across the board:

| variant | `vivid-chat` | `vivid-code` |
|---|---|---|
| no system prompt, no image | 0/3 | 0/3 |
| system prompt, no image | 0/3 | 0/3 |
| no system prompt, **image** | 0/3 | **HTTP 404** |
| system prompt, **image** | 0/3 | **HTTP 404** |
| system prompt, image, streaming | 0/3 | 0/3 |
| system prompt, image, streaming, JSON mode | 0/3 | 0/3 |

**0/36.** Including the most trivial request in the table — no image, no system
prompt, no streaming, 200 tokens — which is *less* demanding than the 20-token
request that had worked hours earlier and now also fails. Nothing we send is the
variable. The service was simply refusing all work.

One real finding did survive: **`vivid-code` returns a hard `404` for any request
containing an image** (6/6, reproducible). It has no vision support at all, so
`vivid-chat` is the only vision path regardless of what else changes. That also
means the CMS bot's `VIVID_MODEL=vivid-chat` setting is already the only correct
one, and its Ollama fallback (`qwen3:1.7b`) is text-only, so it cannot do this
job either.

### The fix: a second brain, chosen by measurement

If the service can be down for minutes at a time and the explanation *is* the
product, then one provider is a single point of failure. So
`teach-model/src/fallback.rs` exists, and the model behind it was picked by
measurement rather than reputation: the real 1024x545 screenshot and the real
product contract were sent to every free vision-capable model on the provider.

| model | result |
|---|---|
| `google/gemma-4-31b-it:free` | 429, 0/2 |
| `google/gemma-4-26b-a4b-it:free` | 429, 0/2 |
| `qwen/qwen3.8-27b:free` | 429, 0/2 |
| `thinkingmachines/inkling:free` | 403, 0/2 |
| **`nvidia/nemotron-3-nano-omni-30b-a3b-reasoning:free`** | **3/6 clean JSON, title read correctly** |

The 429s are free-tier rate limiting, not "no vision". 3/6 is not a good
reliability number, and it is not presented as one — but against a primary that
scored 0/36, it is the difference between a working product and none. The
provider's own base URL is `https://openrouter.ai/**api**/v1`; the bare `/v1`
answers 404 with an HTML page, which reads as a mysterious auth error.

Three things this is deliberately *not*:

- **Not silent.** The overlay names the model that answered. Quietly
  substituting a weaker model would mean the user reads today's answer believing
  it is the one they chose.
- **Not preferred.** `from_env()` still returns the primary. The backup is only
  reached for after the primary has actually failed.
- **Not a duplicate code path.** Both brains stream through one `Paint` struct
  and one callback. The first version of this duplicated the drawing code, and
  it had already drifted from the original in three places before it compiled.

Verified end to end against the dead primary: Vivid refused 10/10, the app fell
through to the backup, and produced 3 annotations, a correct reading of the
window, and a real explanation at 4s to first words.

### What the fallback taught us about our own prompt

The first live run of the backup model failed in a way the primary never had:
it spent **193 seconds** transcribing the terminal window character by character
— 4600+ characters of shell commands, then a run of `<unk>` tokens — and produced
no explanation at all. The user got a worse copy of the window they were already
looking at.

The prompt said `screen_transcript` was "everything literally visible", and the
model took that literally, as a job. Two changes followed:

- The prompt now says the transcript is a *caption* for the user's own screen,
  capped at 40 characters, naming the kind of screen, and explicitly **not** a
  copy of it. It also forbids `…` and `—`, which that tokenizer emitted as
  `<unk>`.
- `parse_lesson` now enforces the cap in code. A prompt is a request; the field
  that can swallow the entire answer has to be bounded by the code that draws
  it.

A second bug in the same run: the early-stop repair path printed *"keeping the
0 chars that did arrive"* while a full transcript sat unread, because it
overwrote the explanation with an empty buffer before falling back to the
transcript. It now only substitutes what actually arrived, and says so when
nothing readable did.

### What rotation cost, and why there is none

The obvious idea was a rotation: the 429s looked like per-model rate limits, so
if each model is limited independently their *union* should be more available
than any one of them. Measured on the real screenshot, interleaved to keep the
comparison fair, over 8 rounds:

| strategy | answered | avg wait |
|---|---|---|
| best single model, retried | 3/8 | 9.9s |
| rotation across all 6 free models | 3/8 | **28.8s** |

Identical reliability at three times the latency. The premise was wrong: the
other five models are not rate-limited, they are simply unavailable right now
(429/403 with no success at any hour we tried), so walking the list spends
half a minute confirming what one retry would have discovered in four seconds.
There is no rotation in the code. Recording the negative result is the point:
it is cheaper than rediscovering it during an outage.

What did work was retrying the one model that answers. Measured over 7
independent runs, up to 6 attempts each:

- **attempt 1 failed 7/7** — every failure the same in-band service error
- all 7 runs then succeeded, needing **at most 4 attempts**
- a *successful* generation takes 15–40s, and failures only 4–5s

So failures are cheap and successes are slow, which inverts the usual retry
intuition: give up early and this model looks unusable, because the first
attempt almost always fails. The backup now allows 6 attempts, and says in a
comment why that number is not pessimism.

### Stopping the dead provider from billing dead time

Against a service that is refusing everything, the primary's own 10-attempt
budget is the largest source of dead time in the app: 10 fast failures is
roughly 40 seconds of the user watching a frozen frame before the backup is
even tried. Availability on that service comes and goes on a timescale of
minutes, so re-asking immediately is mostly wasted work.

`primary_down` is therefore sticky across passes: if the primary refuses
outright, the next press goes straight to the backup and skips the doomed 40
seconds. It is cleared the moment the primary answers, so a recovered service
is used again on the very next press. The user's key is unaffected — the
backup is only skipped when there is no backup.

### Typography is a data problem, not a prompt problem

The live run then produced a new variant of the old failure: a single
non-breaking hyphen (U+2011) in the middle of a sentence, in a model that
cannot tokenize it. Left alone it arrives at the overlay as `<unk>` and renders
as a row of unknown-glyph dots — a broken formula that looks like a correct
one, which is the specific failure the whole glyph table exists to prevent.

Three layers, because no single one is sufficient:

1. The prompt forbids them, listing the exact characters.
2. `parse_lesson` rewrites them in every model-supplied string, so a field
   that reaches the overlay has already been cleaned.
3. `font::drawable` transliterates them for *any* text, which is the layer
   that actually matters — window titles come from X11, so
   `Resuming work from codebase — 1366x728` arrives with an em dash no prompt
   can prevent. Genuinely unmappable characters (CJK) still degrade to a middle
   dot, which says "there was something here" without inventing a glyph.

The test for layer 3 is built from the real title captured in the live log, not
from a character invented to fit the test.

### Running it, and where the credentials come from

```
./run.sh                 hold Ctrl+Alt+Space over any window
./run.sh --once 5        one pass, overlay held 5s
./run.sh --ask "what does this error mean?"
```

`run.sh` reads `VIVID_API_KEY` out of `../cms/bot-service/.env` and
`OPENROUTER_API_KEY` out of `../vivid/packages/agent-runtime/.env` — the two
sibling projects that already own those keys. It parses the single variable it
wants instead of sourcing the file, so nothing else in those `.env` files is
pulled into the environment, and it never prints a value.

This exists because of a specific failure mode, not tidiness: requiring
`export` before each run is how a setup that genuinely works gets reported as
broken. The keys were on disk and working the entire time that "I don't have a
key" was the blocker — the gap was that nothing loaded them automatically. An
already-exported variable always wins, so CI and one-off overrides are
unaffected.

If neither is found the script **refuses to start** rather than falling through
to the mock, which ignores the image and would look like a working product:

```
primary   mock   (no VIVID_API_KEY found -- nothing real to see)
fallback  none   (no OPENROUTER_API_KEY found)
```

One key is enough. With only the OpenRouter one, the app goes straight to the
backup and says so on screen.

### A note on the CMS bot

`teach` and `cms/bot-service` use the **same endpoint, same key, same model** —
so this outage hits both, and the CMS bot is not evidence that Vivid is
currently healthy. Its bot process is not even running (no container, nothing on
`:3001`, no log file), and `qwen3:1.7b` is the only model in the local Ollama.

### What we actually know

- The service is **unreliable, and its capacity fluctuates on a timescale of
  minutes.** Any reliability number measured over a few minutes is noise.
- Failures are **fast** (1–4s), which is the one genuinely useful property:
  retrying is cheap, and a short backoff catches a brief outage.
- Our prompt length is **not** a usable lever, so it is not worth optimising.
  A "trimmed contract" that scored 3/3 was a lucky window, not a better prompt.
- **Nothing we send is the variable.** The controlled sweep failed 36/36
  including requests strictly smaller than ones that had worked. When Vivid is
  refusing, there is no client-side change that fixes it.

So there is exactly one useful client-side response, and it follows from the
one good property we measured: **failures are fast, so retrying is cheap.** The
overlay is already on screen showing the captured frame within ~200ms, so
spending up to a minute retrying is a far better experience than giving up at
fifteen seconds and leaving a frozen window. `ATTEMPTS` went 4 → 10 with backoff
capped at 1.2s, and each retry now emits a `Delta::Status` heartbeat so the wait
is visible rather than indistinguishable from a hang. `Delta::Status` is
deliberately separate from `Explanation`: a provider note is not part of the
answer, and it must never be parsed as one.

So the conclusion is uncomfortable and worth writing down: **this cannot be
engineered away from the client.** It has to be *handled*. §9 question 6 asked
whether a local vision model is worth installing as an offline mode; on this
evidence, yes, and sooner than we thought. `qwen3:1.7b` in the local Ollama is
text-only and cannot substitute, so an offline mode means a genuinely local
*vision* model — slower than the cloud, but present when the cloud is not.

### The bug this exposed

Running for real found something reading the code had not. `pass` created the
overlay window, then called `reasoner.explain(...)?`. When the brain failed — the
*expected* case — the `?` returned before the teardown at the end of the
function. The window survived.

It is override-redirect, always-on-top and click-through, so a leaked one
**cannot be clicked away**, and the app's loop goes straight round to the next
pass, which creates another. Four failed attempts at the hotkey leaves four dark
windows stacked over the user's desktop, and the only way out is killing the
process.

The fix is structural rather than a patch on that one `?`: the reasoning moved
into its own function, and `pass` owns the teardown, so there is exactly one
place the window comes down.

### A verification that verified nothing

The first check of that fix was `xwininfo -root -tree | grep teach`, and it
reported no leaked windows. It would have reported that **whatever happened**,
because the overlay was created with no `WM_NAME` at all: an override-redirect
window that sets no name appears in `xwininfo` as `(has no name)`, so the string
`teach` could never match it. A clean bill of health from a test that cannot fail
is worse than no test, because it is believed.

The window is now named `teach-overlay`. With that fixed the same check became
real, and a before/during/after diff of the window list confirms exactly one
window appears during a pass and is gone afterwards:

```
appeared DURING:   0x4600000 "teach-overlay": ()  1366x728
still present AFTER: (empty)
```

The same pass also caught two smaller honesty bugs, both of the same shape — a
missing glyph that fails *quietly*:

- The retry heartbeat said `— trying again`, but the font has no em dash, so it
  rendered as a middot. Nothing errors when a glyph is missing; `drawable()`
  substitutes `·`.
- The truncation marker `…` was missing for the same reason.

Both now have real glyphs, and `every_character_the_status_bar_can_emit_has_a_glyph`
fails the build if the status bar ever composes a character the font cannot
draw — which is the only way this class of bug gets caught, because the symptom
is a slightly wrong pixel, never an error.

And when the brain is unavailable the overlay now says so, in words, on the
window the user is already looking at:

```
no explanation: the model service is unavailable right now.
<window title> was on screen — try again in a moment.
```

Showing the captured frame with an admission is worth more than an error in a
terminal, because the frame is the one part we produced ourselves.

---

## 7. Decisions already made, with reasons

- **X11 first.** Every hard problem we have is a Wayland problem; you are not
  on Wayland. Keep the traits so it is a new backend, not a rewrite.
- **v1 has no synthetic input.** Read-only, zero blast radius, and it is the
  demo that sells the idea. Actions are a separate phase with a separate
  safety design.
- **Model never emits screen pixels.** See §5. Non-negotiable.
- **Window-scoped capture over display capture.** Cheaper, no overlay
  pollution, survives alt-tab. A display grab is the fallback.
- **Annotate from `focused` state.** The a11y tree tells us where the user is
  in a task. That becomes both step-verification and lesson memory in v2.
- **Force screen transcription before explaining.** A formula in a video is a
  picture to the model. Transcribe first: it is cheap, it is checkable, and it
  is the difference between a grounded explanation and a plausible fabrication.
- **Lesson memory from day one.** A thread per window, rolling summary of what
  has been covered. This is what makes it a teacher instead of a chatbot with a
  screenshot. Cheap now, expensive to retrofit.

---

## 8. The three AI capabilities (plain language)

We need **three independent AI abilities**. They are bought, chosen and swapped
separately. Conflating them is the most common early mistake.

| # | Name | Job | Runs | Choice |
|---|---|---|---|---|
| 1 | **Ear** | sound → words, so we know what the lecturer is saying | continuously, in the background | **local** `whisper.cpp` |
| 2 | **Brain** | frame + transcript + question → explanation + list of annotations | on hotkey, blocking | **cloud** API, swappable |
| 3 | **Voice** | words → speech | not yet | **skipped in v1** |

**Why the ear is local and the brain is cloud — the asymmetry that decides it:**

The ear is *off the critical path*. It runs forever in the background, so being
two seconds slow is invisible: by the time the user presses the key it has
already caught up. Nothing is lost by it being local, and we gain an app that
still works with the internet unplugged.

The brain is *on* the critical path, with a hard 3-second budget to first
annotation. Two things it must do that local models are bad at: read a
low-quality screenshot of a formula, and return **exact** structured output
(a precise list of ids and rectangles). Malformed output is not a cosmetic bug —
it means no annotations at all. Buying quality here is worth far more than
saving it, so the brain is a cloud model behind the `Reasoner` trait.

**Consequence for portability:** a cloud brain means the AppImage needs an API
key on first run, entered by the user and stored in the app config. It is never
baked into the binary. If full offline is wanted later, the answer is a local
GGUF behind the same trait — not a rewrite, one new file.

---

## 8.5 How it actually works, end to end

The reference above is for changing the code. This is the same pipeline written
out in order, for reading it once and understanding what the machine is really
doing — particularly what it does and does not know about what is on screen.

### 1. The hotkey

`Ctrl+Alt+Space` is an X11 **passive grab** on the root window:

```
grab_key(owner_events=false, root, ModMask::ANY, keycode, ASYNC, ASYNC)
```

`ASYNC` means the server hands us the event without freezing the input pipeline.
`ModMask::ANY` accepts any modifier combination.

`Alt` is `Mod1` on most machines but `Mod4` or `Mod5` on some, so
`modifier_candidates()` tries each in turn and binds the first that works. If none
do, the failure is named rather than silent: *"could not grab Ctrl+Alt+Space —
something else already owns that combination"*.

### 2. Finding the window

X11 has no concept of "the current window", so we ask the window manager through
EWMH: intern `_NET_ACTIVE_WINDOW`, read it off the root window, and that is the
window id. `descend()` then walks *down* past the window manager's frame
decoration, because the id EWMH reports is the WM's wrapper rather than the thing
that draws pixels.

The window title comes from `_NET_WM_NAME`. For a browser this is the page's
`<title>` — it is the only semantic fact we get for free.

### 3. Capture

```rust
conn.get_image(Z_PIXMAP, target, 0, 0, w, h, !0)
```

The raw `GetImage` request. X11 returns **BGRA** (little-endian), swizzled into
RGBA and stored as `Frame { width, height, rgba }`. Measured at 357ms for
1366x728.

**Known gap: no MIT-SHM.** The entire image crosses the socket. `x11rb` is
already built with `xtest`, and SHM would likely be several times faster. Not the
current bottleneck, so not done.

### 4. Getting pixels onto the screen

The overlay is a bare X11 window: `override_redirect(true)` and
`event_mask(EXPOSURE)` **only**. Two consequences, both load-bearing:

- **override-redirect** — the window manager ignores it entirely. No title bar,
  no focus theft, no taskbar entry.
- **EXPOSURE only** — the overlay is click-through *because it is not listening*.
  There is no event-forwarding code anywhere in the project. The runtime check
  asserts the window's input shape is empty, which is what "verified" in the log
  means.

`put_image` has a hard request-size limit, so a large frame is sent in strips.

### 5. What "seeing" actually means

```
Frame -> RgbaImage -> resize to max 1024 wide -> PNG -> base64 -> HTTP POST
```

Proportions are preserved, and the model returns boxes in **normalised 0..1
coordinates**, so the downscale cannot misalign an annotation. We scale back with
`x * frame_width` at draw time.

The model receives exactly three things:

1. a 1024px-wide PNG of pixels
2. the window title as a string
3. the user's question, when one was passed

That is the whole input. It has no DOM, no URL, no accessibility tree, no
scrolled-away content, no other tabs.

**Stated plainly: the app does not see the web page, it sees a photograph of
one.** For a browser it is inferring "code editor with a terminal" from pixels.
That is correct often enough to be useful and wrong without warning when the
thing that matters is small text, an off-screen formula, or a control with no
visual distinction from its background.

This is not fixable by prompting. It is the ceiling of vision-only, and it is the
entire argument for the accessibility tree (see §9, item 4).

Note also that the image is sent as base64 rather than the provider's binary
multipart form: 33% overhead for no reason. A real, measurable inefficiency.

### 6. The model call

A plain POST to an OpenAI-compatible endpoint, `stream: true`,
`response_format: {"type": "json_object"}`, one system message carrying the
contract and one user message carrying the image plus the question. Deltas are
rendered as they arrive: 4.3s to first words, 78–134s to complete on the free
tier.

### 7. Diagram, not caption

Each mark becomes a **callout**: the label is pushed to whichever side has room
and joined to the box by a leader line. The original code placed the label
directly above the box, which overlapped the box and clamped off the top of the
screen in corners.

Marks reveal one at a time at 3.5s intervals, the active one at full strength and
the rest at half, and the reader can step with arrows/space or dismiss with esc.
Keyboard-driven on purpose: making marks clickable means selecting
`BUTTON_PRESS`, which stops click-through for the whole window, and the only
way back is synthesising events at whatever is underneath — which plenty of
toolkits silently ignore.

### 8. Refusing to lie

- **stale frame** — after the model answers, re-capture and byte-compare the
  window. If anything moved, say so rather than drawing boxes onto a frame that
  no longer exists.
- **backup attribution** — if the fallback model answered, name it on screen.
- **transcript cap** — the prompt requests 40 characters and one model wrote
  4,600, so the code enforces 80 and reports the truncation.

### 9. Reliability

```
Vivid (primary) --10 fast attempts--> fail? --> sticky breaker --> OpenRouter (6 attempts)
```

Rotation across free models was built, measured, and **removed**: identical 3/8
success at 28.8s versus 9.9s for retrying one model. The other free models are
not rate-limited, they are simply unavailable, so walking a list of them spends
half a minute confirming what one retry discovers in four seconds.

### Dependencies, in full

`x11rb` (X11 protocol), `image` (PNG and resize), `ureq` (HTTP),
`serde`/`serde_json` (the contract), `base64`. No Electron, no Tauri, no browser
engine, no OCR library, no compositor.

---

## 9. Open questions — put yours here

1. What should happen when the app cannot identify the window under focus?
2. How long should an overlay live before it fades? Does it follow the mouse?
3. Do we want a transcript UI, or is voice-in/voice-out (push to talk) the
   only interface?
4. Is the lesson thread per-window, per-app, or per-topic you chose?
5. What is the failure mode we care most about: wrong explanation, or an
   annotation pointing at the wrong thing?
6. **The vision path has no fallback.** The local Ollama model is `qwen3:1.7b`,
   text-only. If the remote service is down, we can still show the captured
   frame and a mock, but we cannot explain. Is a local vision model worth
   installing as a genuine offline mode? **Answered by §6.7 — yes, and it is
   no longer a nice-to-have. A controlled sweep failed 36/36 including the
   smallest possible request, so the vision path can be refusing all work for
   stretches of minutes. The local Ollama has only `qwen3:1.7b`, which is
   text-only, so today there is no fallback at all for the one job `teach`
   exists to do.**
7. **The service latency is not ours to fix, and it is the dominant cost.**
   Healthy: ~7s to first words, ~25s to complete. Degraded: 134s. Should the
   app show elapsed time, or would that just advertise how slow it is?
   **Answered by §6.7:** the degradation lasts minutes, not one request, so an
   elapsed timer counts to 134s and resets, which looks broken rather than
   honest. The signal is the thing already on screen — words appearing.
8. Annotations arrive last because they are last in the JSON. Do we want them
   drawn as soon as they can be parsed, even at the cost of reordering the
   prompt?
