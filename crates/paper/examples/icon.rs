//! Draws an SVG as a PNG of 1024 pixels, for the app's icon.

use std::error::Error;

use resvg::{tiny_skia, usvg};

fn main() -> Result<(), Box<dyn Error>> {
    let [from, to] = std::env::args().skip(1).collect::<Vec<_>>().try_into().map_err(|_| "icon FROM.svg TO.png")?;
    let tree = usvg::Tree::from_str(&std::fs::read_to_string(from)?, &usvg::Options::default())?;
    let mut pixels = tiny_skia::Pixmap::new(1024, 1024).ok_or("no pixels")?;
    let scale = 1024.0 / tree.size().width();
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixels.as_mut());
    pixels.save_png(to)?;
    Ok(())
}
