//! Prove the hotkey actually works, end to end, without needing a human to
//! press anything.
//!
//!   cargo run -p teach-input
//!
//! It does the whole chain: find the space keycode, grab Ctrl+Alt+Space, then
//! use the XTEST extension to *synthesise* the exact keypress, and check the
//! press arrives on the channel the app listens to.
//!
//! XTEST is how `xdotool` works. We use it here only so the test needs no
//! extra tool installed.

use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt;
use x11rb::protocol::xtest;
use x11rb::rust_connection::RustConnection;

use teach_input::{bind, find_keycode, Combo, Hotkey};

/// XTEST takes raw event codes, with no named constants in the protocol crate.
/// These are the values from the X11 headers.
const KEY_PRESS: u8 = 2;
const KEY_RELEASE: u8 = 3;

macro_rules! void {
    ($cookie:expr) => {{
        $cookie.unwrap().check().unwrap()
    }};
}

fn main() {
    // `--send` only synthesises the press and exits. Used to drive the app in a
    // test, because a second process cannot grab the same key.
    let send_only = std::env::args().any(|a| a == "--send");

    let conn = match x11rb::connect(None) {
        Ok((c, _)) => c,
        Err(e) => {
            eprintln!("FAIL: cannot open X connection: {e}");
            std::process::exit(1);
        }
    };

    if send_only {
        let keycode = find_keycode(&conn).expect("no space keycode");
        fake_combo(&conn, keycode).expect("fake_input failed");
        println!("sent a synthetic Ctrl+Alt+Space press");
        return;
    }

    // 1. The extension must exist, or we cannot fake anything.
    if xtest::get_version(&conn, 2, 2).is_err() {
        eprintln!("FAIL: the XTEST extension is missing on this display");
        std::process::exit(1);
    }
    println!("1. XTEST extension present");

    // 2. Find the space bar without assuming a keycode.
    let keycode = match find_keycode(&conn) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("FAIL: {e}");
            std::process::exit(1);
        }
    };
    println!("2. space bar is keycode {keycode}");

    // 3. Grab the combination. This is the step that can legitimately fail if
    //    something else already owns it.
    let combo = Combo {
        ctrl: true,
        alt: true,
        shift: false,
    };
    let hotkey: Hotkey = match bind(keycode, combo) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("FAIL: {e}");
            std::process::exit(1);
        }
    };
    // Give the background listener a moment to issue the grab.
    std::thread::sleep(std::time::Duration::from_millis(400));
    println!("3. grabbed {}", hotkey.description);

    // 4. Synthesise the press.
    if let Err(e) = fake_combo(&conn, keycode) {
        eprintln!("FAIL: could not synthesise the key press: {e}");
        std::process::exit(1);
    }
    println!("4. sent a synthetic {} press", hotkey.description);

    // 5. Did it come back?
    match hotkey.wait(std::time::Duration::from_millis(1500)) {
        true => {
            println!("\nPASS — the press went grab → X11 event → channel");
        }
        false => {
            eprintln!("\nFAIL — the grab is silent: no press arrived");
            eprintln!("the key is grabbed but the event never arrived;");
            eprintln!("if a real keypress works in the app, this is a test artefact.");
            std::process::exit(1);
        }
    }
}

/// Send ctrl+alt+space, modifier order last-in-first-out like a real keyboard.
fn fake_combo(conn: &RustConnection, keycode: u8) -> Result<(), Box<dyn std::error::Error>> {
    // Ask the server to translate, rather than assuming modifier keycodes:
    // they differ per machine exactly like the space bar does.
    let ctrl = find_keycode_for(conn, 0xffe3)?;
    let alt = find_keycode_for(conn, 0xffe9)?;

    void!(xtest::fake_input(
        conn,
        KEY_PRESS,
        ctrl,
        0,
        root(conn),
        0,
        0,
        0
    ));
    void!(xtest::fake_input(
        conn,
        KEY_PRESS,
        alt,
        0,
        root(conn),
        0,
        0,
        0
    ));
    std::thread::sleep(std::time::Duration::from_millis(30));
    void!(xtest::fake_input(
        conn,
        KEY_PRESS,
        keycode,
        0,
        root(conn),
        0,
        0,
        0
    ));
    void!(xtest::fake_input(
        conn,
        KEY_RELEASE,
        keycode,
        0,
        root(conn),
        0,
        0,
        0
    ));
    std::thread::sleep(std::time::Duration::from_millis(30));
    void!(xtest::fake_input(
        conn,
        KEY_RELEASE,
        alt,
        0,
        root(conn),
        0,
        0,
        0
    ));
    void!(xtest::fake_input(
        conn,
        KEY_RELEASE,
        ctrl,
        0,
        root(conn),
        0,
        0,
        0
    ));
    conn.flush()?;
    Ok(())
}

fn root(conn: &RustConnection) -> u32 {
    conn.setup().roots[0].root
}

/// X11 keysyms for the modifier keys we need to fake.
fn find_keycode_for(conn: &RustConnection, keysym: u32) -> Result<u8, Box<dyn std::error::Error>> {
    let min = conn.setup().min_keycode;
    let max = conn.setup().max_keycode;
    let count = (max as u16 - min as u16 + 1) as u8;
    let map = conn.get_keyboard_mapping(min, count)?.reply()?;
    let per = map.keysyms_per_keycode as usize;
    for i in 0..count as usize {
        if map.keysyms[i * per..(i + 1) * per].contains(&keysym) {
            return Ok(min + i as u8);
        }
    }
    Err(format!("no keycode for keysym {keysym:#x}").into())
}
