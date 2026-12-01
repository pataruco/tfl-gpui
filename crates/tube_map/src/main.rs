//! A live map of London Underground trains, built with GPUI.
//!
//! For now this only opens the "Tube" window; later milestones draw the network and the trains.

use gpui::{
    App, Bounds, SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, rgb, size,
};
use gpui_platform::application;

/// Use mimalloc as the global allocator (M-MIMALLOC-APPS): it's faster than the system allocator
/// for the many small, short-lived allocations a UI makes each frame.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Title shown in the window's title bar.
const WINDOW_TITLE: &str = "Tube";

/// Initial window size in logical pixels; roughly a laptop-friendly 3:2 so London's east–west
/// spread fits once the map is drawn.
const WINDOW_SIZE: (f32, f32) = (1200.0, 800.0);

/// Background colour until the map is drawn (a pale grey close to OSM's land colour).
const BACKGROUND: u32 = 0x00F2_EFE9;

/// The root view: grows into the map in later milestones.
#[derive(Debug)]
struct MapView;

impl Render for MapView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(rgb(BACKGROUND))
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(WINDOW_SIZE.0), px(WINDOW_SIZE.1)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(SharedString::new_static(WINDOW_TITLE)),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.open_window(options, |_, cx| cx.new(|_| MapView))
            .expect("opening the main window should succeed on a desktop session");
        cx.activate(true);
    });
}
