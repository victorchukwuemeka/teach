//! SPIKE 2 driver — kept only so the capture library has a way to be run and
//! timed by hand. The real app will never call this.
//!
//!   cargo run -p teach-capture           # capture the focused window to a PNG
//!   cargo run -p teach-capture -- --list # list windows we can see

use teach_capture::{capture_focused, connect, root_of, Res};

fn main() -> Res<()> {
    if std::env::args().any(|a| a == "--list") {
        return list_windows();
    }

    let t0 = std::time::Instant::now();
    let conn = connect()?;
    let (info, frame) = capture_focused(&conn)?;
    let elapsed = t0.elapsed();

    println!(
        "{} — {}x{} at ({},{})",
        info.title, info.width, info.height, info.x, info.y
    );

    let out = "out/spike2-capture.png";
    image::RgbaImage::from_raw(frame.width as u32, frame.height as u32, frame.rgba)
        .ok_or("buffer size mismatch")?
        .save(out)?;
    println!("captured + saved {out} in {elapsed:?}");
    Ok(())
}

fn list_windows() -> Res<()> {
    use x11rb::protocol::xproto::ConnectionExt;

    let conn = connect()?;
    let tree = conn.query_tree(root_of(&conn))?.reply()?;
    println!("{:<11} {:>10}  TITLE", "WINDOW", "SIZE");
    for w in tree.children {
        let Ok((width, height, _)) = teach_capture::geometry_of(&conn, w) else {
            continue;
        };
        if width < 50 || height < 50 {
            continue;
        }
        println!(
            "{w:<11} {:>4}x{:<5}  {}",
            width,
            height,
            teach_capture::title_of(&conn, w).unwrap_or_default()
        );
    }
    Ok(())
}
