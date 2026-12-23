//! What iced cannot ask of an X11 window, asked of the X server directly.
use iced::{Point, Rectangle};
use std::sync::OnceLock;
use x11rb::{
    connection::Connection,
    cookie::VoidCookie,
    errors::{ConnectionError, ReplyError},
    protocol::{
        shape::{ConnectionExt as _, SK, SO},
        xproto::{self, ChangeWindowAttributesAux, ClipOrdering, ConnectionExt as _},
    },
    rust_connection::RustConnection,
};

struct Server {
    x: RustConnection,
    root: u32,
    /// A compositor blends windows with what is behind them, as on nearly every desktop.
    blends: bool,
}

/// The pet's own connection, opened once.
fn server() -> Option<&'static Server> {
    static SERVER: OnceLock<Option<Server>> = OnceLock::new();
    SERVER
        .get_or_init(|| {
            let (x, screen) = x11rb::connect(None).ok()?;
            let root = x.setup().roots.get(screen)?.root;
            let compositor = format!("_NET_WM_CM_S{screen}");
            let compositor = x.intern_atom(false, compositor.as_bytes()).ok()?;
            let compositor = x.get_selection_owner(compositor.reply().ok()?.atom).ok()?;
            let blends = compositor.reply().ok()?.owner != x11rb::NONE;
            Some(Server { x, root, blends })
        })
        .as_ref()
}

/// Where the pointer is on the screen, in physical pixels. Pointer events are relative to the
/// window, and while the window itself is being moved X11 does not say from which of its places
/// they were measured.
pub fn pointer() -> Option<Point> {
    let server = server()?;
    let at = server.x.query_pointer(server.root).ok()?.reply().ok()?;
    Some(Point::new(at.root_x.into(), at.root_y.into()))
}

/// Makes what is not painted yet see-through; without a background X11 shows it black.
pub fn clear(window: u32) {
    let see_through = ChangeWindowAttributesAux::new().background_pixel(0);
    ask(|server| server.x.change_window_attributes(window, &see_through));
}

/// Leaves the pointer to `parts` of the window, given in its physical pixels, and lets it through
/// the rest to what is behind.
pub fn cut(window: u32, parts: &[Rectangle]) {
    let parts: Vec<_> = parts
        .iter()
        .map(|part| xproto::Rectangle {
            x: part.x.floor() as i16,
            y: part.y.floor() as i16,
            width: part.width.ceil() as u16,
            height: part.height.ceil() as u16,
        })
        .collect();
    ask(|server| {
        // Without a compositor the see-through rest is black, so there it must not show either.
        // With one it must: a part that was cut off comes back black before it is painted.
        let shape = if server.blends {
            SK::INPUT
        } else {
            SK::BOUNDING
        };
        server
            .x
            .shape_rectangles(SO::SET, shape, ClipOrdering::UNSORTED, window, 0, 0, &parts)
    });
}

/// Sends a request and waits until it is carried out.
fn ask<'a>(
    request: impl FnOnce(&'a Server) -> Result<VoidCookie<'a, RustConnection>, ConnectionError>,
) {
    let Some(server) = server() else {
        eprintln!("Wise pet could not reach the X server");
        return;
    };
    if let Err(e) = request(server)
        .map_err(ReplyError::from)
        .and_then(VoidCookie::check)
    {
        eprintln!("Wise pet could not shape its window: {e}");
    }
}
