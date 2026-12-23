//! A small web browser with its own engines. The `browser` program runs it
//! headless or in a plain window; the desktop application is in `demos/linux/`.
#![allow(clippy::missing_safety_doc)]
pub mod audio;
pub mod bind;
pub mod canvas;
pub mod cli;
pub mod css;
pub mod dom;
pub mod elem;
pub mod gl;
pub mod html;
pub mod image;
pub mod layout;
pub mod media;
pub mod net;
pub mod node;
pub mod page;
pub mod paint;
pub mod player;
pub mod props;
pub mod raster;
pub mod style;
pub mod svg;
pub mod sys;
pub mod text;
#[cfg_attr(not(feature = "v8"), path = "v8off.rs")]
pub mod v8run;
pub mod webaudio;
#[cfg(feature = "window")]
pub mod window;
pub mod woff;
pub mod zone;

/// Runs `f` on a thread with a large stack, since scripts may recurse deeply.
/// Only the part that is used takes memory. macOS wants its windows on the main
/// thread, so there the linker sets the stack size instead (see build.rs).
pub fn start(f: fn() -> i32) -> ! {
    js::alloc::setup();
    if cfg!(target_os = "macos") {
        std::process::exit(f());
    }
    let run = move || std::process::exit(f());
    let _ = std::thread::Builder::new().stack_size(64 << 20).spawn(run).unwrap().join();
    std::process::exit(101)
}
