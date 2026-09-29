# teach

Press `Ctrl+Alt+Space` over any window. teach photographs it, sends it to a
vision model, and draws an explanation over the original — with the screen still
clickable underneath.

It is a **screen explainer**, not a tutor. One capture, one answer, dismissed.
It does not remember you, quiz you, or act on your behalf.

```
./run.sh                      hold Ctrl+Alt+Space, overlay up for 20s
./run.sh --once 5             one pass, held 5s
./run.sh --once 10 "ask:what does this error mean?"
```

`run.sh` finds its credentials in the sibling projects' `.env` files, so there is
nothing to export and nothing to paste. It refuses to start with no credentials
rather than falling back to a mock that ignores the image.

## What you see

- the captured window, dimmed, with its title
- the model's reading of the screen in one line
- numbered callouts, revealed one at a time, each with a leader line to the
  region it describes
- follow-up questions it thinks you should ask

`→ ← space` step through the points, `1`–`5` jump, `esc` dismisses. Only those
keys are grabbed — everything else still goes to the window underneath, which is
why you can keep working while it explains.

## Honest limits

- **It sees pixels, not structure.** No DOM, no URL, no accessibility tree, no
  off-screen content. For a browser it is looking at a photograph of a page.
- **It can be confidently wrong.** The free model used for the backup reads
  terminal screenshots and code imperfectly, and gets small text wrong.
- **78–134s** on the free tier, and the first attempt usually fails. This is the
  provider, not the code: a successful generation is 15–40s.
- **It will not act for you.** Reading and annotating only; no synthetic input.
- **Firefox exposes no accessibility tree** on this machine, and neither do the
  terminal emulators, so both are vision-only.

When the frame moves while the model is thinking, teach says so rather than
drawing boxes onto a screenshot that no longer exists. When the backup model
answers instead of the configured one, it names the model on screen.

## Providers

`VIVID_API_KEY` is the primary; `OPENROUTER_API_KEY` enables a free backup that
only takes over when the primary refuses, and says so on the overlay. Rotation
across models was tried and removed — it measured identical reliability at three
times the latency.

## Development

```
cargo test --workspace
cargo clippy --workspace --all-targets
```

`ARCHITECTURE.md` is the real design document: what was measured, what was
wrong, and why each decision went the way it did. Section 8.5 walks the whole
pipeline end to end.

## Layout

| crate | role |
|---|---|
| `teach-core` | the types shared by everything: `Frame`, `Lesson`, `Annotation` |
| `teach-capture` | X11 capture, stale-frame comparison |
| `teach-input` | hotkey and navigation-key grabs |
| `teach-model` | the contract, the prompt, and each provider |
| `teach-overlay` | the app: capture, reason, draw, step, tear down |

No Electron, no browser engine, no OCR library. Dependencies are `x11rb`,
`image`, `ureq`, `serde`, `base64`.
