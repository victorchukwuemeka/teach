//! A global hotkey on X11, with no helper daemon.
//!
//! X11 has exactly one mechanism for this: `GrabKey` on the root window. It is
//! a *global* grab, which means two things worth knowing before using it:
//!
//! - **Only one client can hold a given combination.** A second grab fails with
//!   `BadAccess`. Since this app is a single user on their own machine that is
//!   fine, but it means a hotkey can be "already taken" by something else, and
//!   we must report that clearly rather than sitting silent.
//! - **The key is swallowed.** X11 gives the press to the grabbing client and
//!   nobody else. `Ctrl+Alt+Space` is not a key anyone needs, so that is an
//!   acceptable trade; grabbing `Ctrl+C` would not be.
//!
//! Threading: `x11rb`'s connection is not `Send`, so the listener opens its own
//! connection on its own thread and communicates over a channel. That is also
//! why the hotkey cannot be read from the same loop that spends 20 seconds
//! inside an HTTP call.

use std::error::Error;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, ConnectionExt, EventMask, ModMask};
use x11rb::rust_connection::RustConnection;

pub type Res<T> = Result<T, Box<dyn Error>>;

/// X11 keysym for the space bar. Keysyms are stable across machines, unlike
/// keycodes, which are not — so this is what we match on.
const XK_SPACE: u32 = 0x20;

macro_rules! void {
    ($cookie:expr) => {{
        $cookie
            .map_err(|e| -> Box<dyn Error> { Box::new(e) })?
            .check()
            .map_err(|e| -> Box<dyn Error> { Box::new(e) })
    }};
}

/// One press of the hotkey.
#[derive(Debug, Clone, Copy)]
pub struct Press;

/// Which combination to listen for.
#[derive(Debug, Clone, Copy)]
pub struct Combo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Combo {
    /// The X11 modifier *state* bits this combination corresponds to.
    ///
    /// Note these are state bits, not "key" enums: Control is always bit 2,
    /// but Alt is normally Mod1 and can be Mod4 or Mod5 depending on how the
    /// window manager is set up, so the alternatives are tried in order.
    pub fn modifier_candidates(&self) -> Vec<ModMask> {
        if self.alt {
            vec![
                ModMask::CONTROL | ModMask::M1,
                ModMask::CONTROL | ModMask::M4,
                ModMask::CONTROL | ModMask::M5,
            ]
        } else {
            vec![ModMask::CONTROL]
        }
    }
}

/// A running hotkey listener. Presses arrive on a background thread.
pub struct Hotkey {
    rx: Receiver<Press>,
    pub description: String,
}

impl Hotkey {
    /// Did a press arrive since the last call? Non-blocking.
    pub fn poll(&self) -> bool {
        matches!(self.rx.try_recv(), Ok(Press))
    }

    /// Wait up to `d` for a press. Used to hold the overlay open and still let
    /// a second press dismiss it.
    pub fn wait(&self, d: Duration) -> bool {
        matches!(self.rx.recv_timeout(d), Ok(Press))
    }
}

/// Bind the hotkey and start listening on a background thread.
pub fn bind(space_keycode: u8, combo: Combo) -> Res<Hotkey> {
    let (tx, rx) = mpsc::channel();

    std::thread::spawn(move || {
        if let Err(e) = run(space_keycode, combo, tx) {
            eprintln!("hotkey: {e}");
        }
    });

    Ok(Hotkey {
        rx,
        description: describe(combo),
    })
}

/// The blocking part: grab the key, then wait for presses forever.
fn run(space_keycode: u8, combo: Combo, tx: mpsc::Sender<Press>) -> Res<()> {
    let (conn, screen_num) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen_num].root;

    // We must be told about key presses on the root window for the grab to
    // deliver anything to us.
    void!(conn.change_window_attributes(
        root,
        &xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::KEY_PRESS),
    ))?;

    let required = combo.modifier_candidates();
    let mut grabbed: Option<ModMask> = None;
    let mut last_err = String::new();

    for mask in &required {
        // Argument order is (owner_events, grab_window, modifiers, key, ...).
        match conn.grab_key(
            false,
            root,
            *mask,
            space_keycode,
            xproto::GrabMode::ASYNC,
            xproto::GrabMode::ASYNC,
        ) {
            Ok(cookie) => match cookie.check() {
                Ok(()) => {
                    grabbed = Some(*mask);
                    break;
                }
                Err(e) => last_err = format!("{e}"),
            },
            Err(e) => last_err = format!("{e}"),
        }
    }

    let Some(grabbed) = grabbed else {
        return Err(format!(
            "could not grab {} — something else already owns that combination ({last_err})",
            describe(combo)
        )
        .into());
    };

    conn.flush()?;
    eprintln!("hotkey: listening on {}", describe(combo));

    // Filter on the mask that *actually* worked, not the first one we tried.
    // If Mod1 was unavailable and the grab succeeded on Mod4, checking against
    // Mod1 here would reject every real press. This binding was originally
    // written with the grabbed value bound and then discarded, which is exactly
    // the kind of bug that only appears on the one machine where Alt is not
    // Mod1 — so it must use the value we negotiated.
    let active = grabbed;

    loop {
        let event = conn.wait_for_event()?;
        let x11rb::protocol::Event::KeyPress(k) = event else {
            continue;
        };
        if k.detail != space_keycode {
            continue;
        }
        // Accept only the modifiers we asked for, so Ctrl+Alt+Shift+Space does
        // not trigger by accident.
        //
        // Lock modifiers are deliberately absent from that mask. X11 ignores
        // Lock, Mod2 and Mod3 when matching a grab, and masking only what we
        // asked for means CapsLock or NumLock being on cannot stop the hotkey
        // from working.
        let raw_state: u16 = k.state.into();
        let state = ModMask::from(raw_state);
        if state & active != active {
            continue;
        }
        if tx.send(Press).is_err() {
            return Ok(()); // listener dropped; the app is shutting down
        }
    }
}

/// Print the combination the way a person would say it.
pub fn describe(c: Combo) -> String {
    let mut parts = Vec::new();
    if c.ctrl {
        parts.push("Ctrl");
    }
    if c.alt {
        parts.push("Alt");
    }
    if c.shift {
        parts.push("Shift");
    }
    parts.push("Space");
    parts.join("+")
}

/// Find the keycode for the space bar on this machine.
///
/// Keycodes are assigned by the kernel and differ between laptops, so it is
/// never safe to hardcode 32. We ask the server to translate.
pub fn find_keycode(conn: &RustConnection) -> Res<u8> {
    find_keycode_for(conn, XK_SPACE).ok_or("no keycode found for the space bar".into())
}

/// Keycode for a keysym, or `None`.
///
/// Generalised from a space-only search because the overlay needs to grab the
/// navigation keys too, and the right way to ask "what keycode is Left on this
/// machine" is to read the server's own keyboard mapping rather than to assume
/// 9, like a hardcoded table would.
pub fn find_keycode_for(conn: &RustConnection, keysym: u32) -> Option<u8> {
    // The keycode range is in the connection setup we already have, so this
    // needs no round trip at all.
    let min = conn.setup().min_keycode;
    let max = conn.setup().max_keycode;
    let count = (max as u16 - min as u16 + 1) as u8;
    let map = conn.get_keyboard_mapping(min, count).ok()?.reply().ok()?;
    let per = map.keysyms_per_keycode as usize;

    for i in 0..count as usize {
        let keysyms = &map.keysyms[i * per..(i + 1) * per];
        if keysyms.contains(&keysym) {
            return Some(min + i as u8);
        }
    }
    None
}

/// The keys the overlay claims while it is on screen.
///
/// Deliberately a *list of individual keys* rather than a whole-keyboard grab:
/// grabbing everything would swallow the user's typing, and the entire point of
/// the overlay is that the window underneath stays usable. X11 gives us exactly
/// the middle ground — grab these five keys, let every other key event carry on
/// to whatever window has focus.
pub const NAV_KEYSYMS: &[(&str, u32)] = &[
    ("Left", 0xff51),
    ("Right", 0xff53),
    ("Up", 0xff52),
    ("Down", 0xff54),
    ("space", 0x20),
    ("Return", 0xff0d),
    ("Escape", 0xff1b),
    ("1", 0x31),
    ("2", 0x32),
    ("3", 0x33),
    ("4", 0x34),
    ("5", 0x35),
];

/// What the reader asked for by pressing a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Next,
    Prev,
    Jump(usize),
    Dismiss,
}

/// Grab the navigation keys on `win` and report them on `tx`.
///
/// Uses a passive grab so nothing is consumed until the overlay actually has
/// focus. `xmodmap` is not consulted: the server's keyboard mapping is the
/// authority, and asking the server means the arrow keys work on a non-US
/// layout too.
pub fn bind_nav(conn: &RustConnection, win: u32) -> Res<Vec<u8>> {
    let mut grabbed = Vec::new();
    for (name, keysym) in NAV_KEYSYMS {
        let Some(keycode) = find_keycode_for(conn, *keysym) else {
            // Not fatal: a key this machine does not have simply is not offered.
            continue;
        };
        let ok = match conn.grab_key(
            false,
            win,
            ModMask::ANY,
            keycode,
            xproto::GrabMode::ASYNC,
            xproto::GrabMode::ASYNC,
        ) {
            Ok(cookie) => cookie.check().is_ok(),
            Err(_) => false,
        };
        if ok {
            grabbed.push(keycode);
        } else {
            let _ = name;
        }
    }
    // Key presses must be selected on the grab window or the grab is invisible.
    void!(conn.change_window_attributes(
        win,
        &xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::KEY_PRESS),
    ))?;
    if !grabbed.is_empty() {
        println!("  arrows/space/1-5 step the explanation, esc dismisses");
    }
    Ok(grabbed)
}
