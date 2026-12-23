//! Characters drawn as shapes: box drawing, blocks, and Powerline's separators.

use gpui_kit::*;

pub fn is_shape(character: char) -> bool {
    matches!(character, '\u{2500}'..='\u{259f}' | '\u{e0b0}'..='\u{e0b3}') && lines(character).is_some()
        || matches!(character, '\u{2580}'..='\u{259f}' | '\u{e0b0}' | '\u{e0b2}')
        || matches!(character, '╭' | '╮' | '╯' | '╰')
}

/// How strong a box character's arms are, as left, right, up and down: 0 none, 1 light, 2 heavy, 3 double.
fn lines(character: char) -> Option<[u8; 4]> {
    Some(match character {
        '─' | '┄' | '┈' | '╌' => [1, 1, 0, 0],
        '━' | '┅' | '┉' | '╍' => [2, 2, 0, 0],
        '│' | '┆' | '┊' | '╎' => [0, 0, 1, 1],
        '┃' | '┇' | '┋' | '╏' => [0, 0, 2, 2],
        '┌' => [0, 1, 0, 1],
        '┐' => [1, 0, 0, 1],
        '└' => [0, 1, 1, 0],
        '┘' => [1, 0, 1, 0],
        '├' => [0, 1, 1, 1],
        '┤' => [1, 0, 1, 1],
        '┬' => [1, 1, 0, 1],
        '┴' => [1, 1, 1, 0],
        '┼' => [1, 1, 1, 1],
        '┏' => [0, 2, 0, 2],
        '┓' => [2, 0, 0, 2],
        '┗' => [0, 2, 2, 0],
        '┛' => [2, 0, 2, 0],
        '┣' => [0, 2, 2, 2],
        '┫' => [2, 0, 2, 2],
        '┳' => [2, 2, 0, 2],
        '┻' => [2, 2, 2, 0],
        '╋' => [2, 2, 2, 2],
        '┠' => [0, 1, 2, 2],
        '┨' => [1, 0, 2, 2],
        '┝' => [0, 2, 1, 1],
        '┥' => [2, 0, 1, 1],
        '┯' => [2, 2, 0, 1],
        '┷' => [2, 2, 1, 0],
        '┿' => [2, 2, 1, 1],
        '╂' => [1, 1, 2, 2],
        '═' => [3, 3, 0, 0],
        '║' => [0, 0, 3, 3],
        '╔' => [0, 3, 0, 3],
        '╗' => [3, 0, 0, 3],
        '╚' => [0, 3, 3, 0],
        '╝' => [3, 0, 3, 0],
        '╠' => [0, 3, 3, 3],
        '╣' => [3, 0, 3, 3],
        '╦' => [3, 3, 0, 3],
        '╩' => [3, 3, 3, 0],
        '╬' => [3, 3, 3, 3],
        '╴' => [1, 0, 0, 0],
        '╵' => [0, 0, 1, 0],
        '╶' => [0, 1, 0, 0],
        '╷' => [0, 0, 0, 1],
        '╸' => [2, 0, 0, 0],
        '╹' => [0, 0, 2, 0],
        '╺' => [0, 2, 0, 0],
        '╻' => [0, 0, 0, 2],
        _ => return None,
    })
}

pub fn paint(character: char, cell: Bounds<Pixels>, ink: Hsla, window: &mut Window) {
    match character {
        '╭' | '╮' | '╯' | '╰' => return corner(character, cell, ink, window),
        '\u{e0b0}' | '\u{e0b2}' => return triangle(character == '\u{e0b0}', cell, ink, window),
        _ => {}
    }
    if let Some(arms) = lines(character) {
        return arms_from_middle(arms, cell, ink, window);
    }
    block(character, cell, ink, window);
}

fn arms_from_middle(arms: [u8; 4], cell: Bounds<Pixels>, ink: Hsla, window: &mut Window) {
    let scale = window.scale_factor();
    let snap = |length: f32| px((length * scale).round() / scale);
    let light = snap((f32::from(cell.size.width) / 9.0).max(1.0 / scale));
    let thick = |strength: u8| if strength == 2 { light * 2.0 } else { light };
    let (cx, cy) = (snap(f32::from(cell.center().x)), snap(f32::from(cell.center().y)));
    let gap = light * 1.5;
    let mut bar = |x0: Pixels, y0: Pixels, x1: Pixels, y1: Pixels| {
        window.paint_quad(fill(Bounds::from_corners(point(x0, y0), point(x1, y1)), ink));
    };
    // Arms reach past the middle by half the crossing line, so corners close.
    let across = arms.iter().map(|arm| thick(*arm)).fold(light, |a, b| if a > b { a } else { b }) / 2.0;
    for (index, strength) in arms.into_iter().enumerate().filter(|(_, strength)| *strength > 0) {
        let half = thick(strength) / 2.0;
        let offsets: &[Pixels] = if strength == 3 { &[-gap, gap] } else { &[px(0.0)] };
        let reach = if strength == 3 { gap + half } else { across };
        for offset in offsets {
            match index {
                0 => bar(cell.left(), cy + *offset - half, cx + reach, cy + *offset + half),
                1 => bar(cx - reach, cy + *offset - half, cell.right(), cy + *offset + half),
                2 => bar(cx + *offset - half, cell.top(), cx + *offset + half, cy + reach),
                _ => bar(cx + *offset - half, cy - reach, cx + *offset + half, cell.bottom()),
            }
        }
    }
}

fn corner(character: char, cell: Bounds<Pixels>, ink: Hsla, window: &mut Window) {
    let scale = window.scale_factor();
    let snap = |length: Pixels| px((f32::from(length) * scale).round() / scale);
    let width = snap((cell.size.width / 9.0).max(px(1.0 / scale)));
    let (cx, cy) = (snap(cell.center().x), snap(cell.center().y));
    let radius = cell.size.width / 2.0;
    let (horizontal, vertical) = match character {
        '╭' => (cell.right(), cell.bottom()),
        '╮' => (cell.left(), cell.bottom()),
        '╯' => (cell.left(), cell.top()),
        _ => (cell.right(), cell.top()),
    };
    let toward = |from: Pixels, to: Pixels| if to > from { from + radius } else { from - radius };
    let mut path = PathBuilder::stroke(width);
    path.move_to(point(horizontal, cy));
    path.line_to(point(toward(cx, horizontal), cy));
    path.curve_to(point(cx, toward(cy, vertical)), point(cx, cy));
    path.line_to(point(cx, vertical));
    if let Ok(path) = path.build() {
        window.paint_path(path, ink);
    }
}

fn triangle(points_right: bool, cell: Bounds<Pixels>, ink: Hsla, window: &mut Window) {
    let (base, tip) = if points_right { (cell.left(), cell.right()) } else { (cell.right(), cell.left()) };
    let mut path = PathBuilder::fill();
    path.move_to(point(base, cell.top()));
    path.line_to(point(tip, cell.center().y));
    path.line_to(point(base, cell.bottom()));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, ink);
    }
}

fn block(character: char, cell: Bounds<Pixels>, ink: Hsla, window: &mut Window) {
    let Size { width, height } = cell.size;
    // Parts of the cell as shares of it: left, top, right, bottom.
    let mut part = |left: f32, top: f32, right: f32, bottom: f32, ink: Hsla| {
        let at = |x: f32, y: f32| cell.origin + point(width * x, height * y);
        window.paint_quad(fill(Bounds::from_corners(at(left, top), at(right, bottom)), ink));
    };
    let eighths = |from: char| (character as u32 - from as u32 + 1) as f32 / 8.0;
    match character {
        '▀' => part(0.0, 0.0, 1.0, 0.5, ink),
        '▁'..='█' => part(0.0, 1.0 - eighths('▁'), 1.0, 1.0, ink),
        '▉'..='▏' => part(0.0, 0.0, 1.0 - eighths('▉'), 1.0, ink),
        '▐' => part(0.5, 0.0, 1.0, 1.0, ink),
        '░' => part(0.0, 0.0, 1.0, 1.0, ink.opacity(0.25)),
        '▒' => part(0.0, 0.0, 1.0, 1.0, ink.opacity(0.5)),
        '▓' => part(0.0, 0.0, 1.0, 1.0, ink.opacity(0.75)),
        '▔' => part(0.0, 0.0, 1.0, 0.125, ink),
        '▕' => part(0.875, 0.0, 1.0, 1.0, ink),
        _ => {
            // Quadrants: upper left, upper right, lower left, lower right.
            let quadrants = match character {
                '▖' => [false, false, true, false],
                '▗' => [false, false, false, true],
                '▘' => [true, false, false, false],
                '▙' => [true, false, true, true],
                '▚' => [true, false, false, true],
                '▛' => [true, true, true, false],
                '▜' => [true, true, false, true],
                '▝' => [false, true, false, false],
                '▞' => [false, true, true, false],
                '▟' => [false, true, true, true],
                _ => return,
            };
            for (index, _) in quadrants.into_iter().enumerate().filter(|(_, on)| *on) {
                let (x, y) = ((index % 2) as f32 / 2.0, (index / 2) as f32 / 2.0);
                part(x, y, x + 0.5, y + 0.5, ink);
            }
        }
    }
}
