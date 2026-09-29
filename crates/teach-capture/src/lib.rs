//! Window capture for X11. One window, one frame, as fast as possible.
//!
//! The spike proved this takes ~58ms for a 1366x728 window. This module is that
//! same code turned into something reusable: no printing, no PNG, no hardcoded
//! window choice.

use std::error::Error;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, ConnectionExt};
use x11rb::rust_connection::RustConnection;

pub type Res<T> = Result<T, Box<dyn Error>>;

/// x11rb splits "did the request send" (ConnectionError) from "did it work"
/// (ReplyError), so `.reply()` cannot be chained onto the request.
macro_rules! reply {
    ($cookie:expr) => {{
        let out: Res<_> = $cookie
            .map_err(|e| -> Box<dyn Error> { Box::new(e) })?
            .reply()
            .map_err(|e| -> Box<dyn Error> { Box::new(e) });
        out
    }};
}

/// Where a window is and how big it is, in screen coordinates.
#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub id: u32,
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub height: u16,
    pub depth: u8,
    pub title: String,
}

/// One captured window: raw pixels, row-major, 4 bytes per pixel.
///
/// `Clone` matters: the pristine capture is kept while a dimmed copy is drawn
/// on, so a spotlight can restore full brightness inside its rectangle.
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u16,
    pub height: u16,
    /// RGBA, row-major. Always 4 bytes per pixel regardless of the X depth.
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn at(&self, x: usize, y: usize) -> [u8; 4] {
        let i = (y * self.width as usize + x) * 4;
        [
            self.rgba[i],
            self.rgba[i + 1],
            self.rgba[i + 2],
            self.rgba[i + 3],
        ]
    }

    pub fn set(&mut self, x: usize, y: usize, c: [u8; 4]) {
        let i = (y * self.width as usize + x) * 4;
        self.rgba[i..i + 4].copy_from_slice(&c);
    }

    pub fn inside(&self, x: usize, y: usize) -> bool {
        x < self.width as usize && y < self.height as usize
    }

    /// Blend a colour over a pixel. `alpha` is 0..255.
    pub fn blend(&mut self, x: usize, y: usize, c: [u8; 4], alpha: f32) {
        if !self.inside(x, y) {
            return;
        }
        let dst = self.at(x, y);
        let a = alpha.clamp(0.0, 1.0);
        for ch in 0..3 {
            let out = c[ch] as f32 * a + dst[ch] as f32 * (1.0 - a);
            // index into the mutable slice
            let i = (y * self.width as usize + x) * 4 + ch;
            self.rgba[i] = out.round() as u8;
        }
    }

    /// Do these two captures show the same thing?
    ///
    /// This exists to answer `stale_frame` honestly. We cannot pause a video
    /// without synthesising input, which v1 forbids, so instead of guessing we
    /// look again after the model has been thinking and admit it if anything
    /// moved. Byte equality is the right test — a single changed pixel makes the
    /// answer wrong, and comparing 4MB of pixels costs about a millisecond.
    pub fn same_as(&self, other: &Frame) -> bool {
        self.width == other.width && self.height == other.height && self.rgba == other.rgba
    }
}

pub fn connect() -> Res<RustConnection> {
    Ok(x11rb::connect(None)?.0)
}

pub fn root_of(conn: &RustConnection) -> u32 {
    conn.setup().roots[0].root
}

/// Capture whichever window currently has focus.
pub fn capture_focused(conn: &RustConnection) -> Res<(WindowInfo, Frame)> {
    let root = root_of(conn);
    let active_atom = reply!(conn.intern_atom(false, b"_NET_ACTIVE_WINDOW"))?.atom;
    let focused: u32 = conn
        .get_property(false, root, active_atom, 0u32, 0, 1)?
        .reply()?
        .value32()
        .and_then(|mut it| it.next())
        .ok_or("no focused window reported by the window manager")?;

    capture_window(conn, focused)
}

/// Capture a specific window, descending past the window-manager frame.
pub fn capture_window(conn: &RustConnection, id: u32) -> Res<(WindowInfo, Frame)> {
    let root = root_of(conn);
    let target = descend(conn, id, 0)?;

    let geo = reply!(conn.get_geometry(target))?;
    let pos = reply!(conn.translate_coordinates(target, root, 0, 0))?;
    let (w, h) = (geo.width, geo.height);

    let data = reply!(conn.get_image(xproto::ImageFormat::Z_PIXMAP, target, 0, 0, w, h, !0))?.data;

    // ZPixmap is little-endian. At depth 24 the bytes are B,G,R,X; at depth 32
    // they are B,G,R,A, but Cinnamon reports alpha 0 across the whole surface,
    // so we force it opaque in both cases.
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for px in data.chunks_exact(4) {
        rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
    }

    Ok((
        WindowInfo {
            id: target,
            x: pos.dst_x,
            y: pos.dst_y,
            width: w,
            height: h,
            depth: geo.depth,
            title: title_of(conn, target).unwrap_or_default(),
        },
        Frame {
            width: w,
            height: h,
            rgba,
        },
    ))
}

pub fn geometry_of(conn: &RustConnection, win: u32) -> Res<(u16, u16, u8)> {
    let g = reply!(conn.get_geometry(win))?;
    Ok((g.width, g.height, g.depth))
}

pub fn title_of(conn: &RustConnection, win: u32) -> Res<String> {
    let atom = reply!(conn.intern_atom(false, b"_NET_WM_NAME"))?.atom;
    let r = reply!(conn.get_property(false, win, atom, 0u32, 0, 256))?;
    Ok(String::from_utf8_lossy(&r.value).to_string())
}

fn big_enough(conn: &RustConnection, w: u32) -> Res<bool> {
    let g = reply!(conn.get_geometry(w))?;
    Ok(g.width >= 100 && g.height >= 100)
}

/// The focused window is usually a reparented frame wrapping the real client.
/// Grabbing the frame would give us borders and no content.
fn descend(conn: &RustConnection, w: u32, depth: u32) -> Res<u32> {
    if depth > 6 {
        return Ok(w);
    }
    let attrs = reply!(conn.get_window_attributes(w))?;
    if attrs.map_state != xproto::MapState::VIEWABLE {
        return Ok(w);
    }
    if big_enough(conn, w)? {
        let tree = reply!(conn.query_tree(w))?;
        for child in tree.children {
            if big_enough(conn, child)? {
                return descend(conn, child, depth + 1);
            }
        }
    }
    Ok(w)
}

/// Re-encode a frame for `put_image`: X11 ZPixmap is little-endian BGRA.
pub fn to_bgra(frame: &Frame) -> Vec<u8> {
    let mut out = Vec::with_capacity(frame.rgba.len());
    for px in frame.rgba.chunks_exact(4) {
        out.extend_from_slice(&[px[2], px[1], px[0], 255]);
    }
    out
}

/// `put_image` has a hard request-size limit, so big images go in strips.
pub const STRIP_ROWS: usize = 48;

pub fn strip_count(height: u16) -> usize {
    height as usize / STRIP_ROWS + 1
}
