//! Box drawing, block and braille characters drawn as shapes that fit their cell
//! exactly, as Ghostty does. Font glyphs for these rarely span the whole
//! cell, so tables get gaps between rows and block art gets seams. The
//! octants, sextants and eighth blocks of Symbols for Legacy Computing are
//! drawn too: few fonts have them, so they would show as missing glyphs.

use gpui::{Bounds, Hsla, PathBuilder, Pixels, Window, fill, point, px, size};

/// Per direction (up, right, down, left): 0 none, 1 light, 2 heavy, 3 double.
fn lines(c: char) -> Option<[u8; 4]> {
    const LIGHT_HEAVY: &str = "\
        0101 0202 1010 2020 0101 0202 1010 2020 0101 0202 1010 2020 \
        0110 0210 0120 0220 0011 0012 0021 0022 1100 1200 2100 2200 \
        1001 1002 2001 2002 1110 1210 2110 1120 2120 2210 1220 2220 \
        1011 1012 2011 1021 2021 2012 1022 2022 0111 0112 0211 0212 \
        0121 0122 0221 0222 1101 1102 1201 1202 2101 2102 2201 2202 \
        1111 1112 1211 1212 2111 1121 2121 2112 2211 1122 1221 2212 \
        1222 2122 2221 2222 0101 0202 1010 2020";
    const DOUBLE: &str = "\
        0303 3030 0310 0130 0330 0013 0031 0033 1300 3100 3300 1003 \
        3001 3003 1310 3130 3330 1013 3031 3033 0313 0131 0333 1303 \
        3101 3303 1313 3131 3333 0110 0011 1001 1100";
    const SINGLES: &str = "0001 1000 0100 0010 0002 2000 0200 0020 0201 1020 0102 2010";
    let code = c as u32;
    let (table, base) = match code {
        0x2500..=0x254F => (LIGHT_HEAVY, 0x2500),
        0x2550..=0x2570 => (DOUBLE, 0x2550),
        0x2574..=0x257F => (SINGLES, 0x2574),
        _ => return None,
    };
    let word = table.split_whitespace().nth((code - base) as usize)?;
    let mut out = [0u8; 4];
    for (o, b) in out.iter_mut().zip(word.bytes()) {
        *o = b - b'0';
    }
    Some(out)
}

/// Rounded corners (╭╮╯╰): which way their two arms leave the center,
/// (right or left, down or up). Drawn as arcs, as Ghostty does.
fn arc(c: char) -> Option<(f32, f32)> {
    match c {
        '╭' => Some((1.0, 1.0)),
        '╮' => Some((-1.0, 1.0)),
        '╯' => Some((-1.0, -1.0)),
        '╰' => Some((1.0, -1.0)),
        _ => None,
    }
}

/// Dashed lines: (dashes per cell, heavy, horizontal), as Ghostty draws them.
fn dashes(c: char) -> Option<(u8, bool, bool)> {
    Some(match c {
        '┄' => (3, false, true),
        '┅' => (3, true, true),
        '┆' => (3, false, false),
        '┇' => (3, true, false),
        '┈' => (4, false, true),
        '┉' => (4, true, true),
        '┊' => (4, false, false),
        '┋' => (4, true, false),
        '╌' => (2, false, true),
        '╍' => (2, true, true),
        '╎' => (2, false, false),
        '╏' => (2, true, false),
        _ => return None,
    })
}

/// Rectangles in cell fractions (x0, y0, x1, y1) and an alpha, for block elements.
fn blocks(c: char) -> Option<(Vec<[f32; 4]>, f32)> {
    let e = 1.0 / 8.0;
    let r = |x0: f32, y0: f32, x1: f32, y1: f32| [x0, y0, x1, y1];
    let quads = |ul: bool, ur: bool, ll: bool, lr: bool| {
        let mut v = Vec::new();
        if ul { v.push(r(0.0, 0.0, 0.5, 0.5)) }
        if ur { v.push(r(0.5, 0.0, 1.0, 0.5)) }
        if ll { v.push(r(0.0, 0.5, 0.5, 1.0)) }
        if lr { v.push(r(0.5, 0.5, 1.0, 1.0)) }
        v
    };
    Some(match c {
        '▀' => (vec![r(0.0, 0.0, 1.0, 0.5)], 1.0),
        '▁'..='█' => {
            let n = (c as u32 - '▁' as u32 + 1) as f32;
            (vec![r(0.0, 1.0 - n * e, 1.0, 1.0)], 1.0)
        }
        '▉'..='▏' => {
            let n = (8 - (c as u32 - '▉' as u32 + 1)) as f32;
            (vec![r(0.0, 0.0, n * e, 1.0)], 1.0)
        }
        '▐' => (vec![r(0.5, 0.0, 1.0, 1.0)], 1.0),
        '░' => (vec![r(0.0, 0.0, 1.0, 1.0)], 0.25),
        '▒' => (vec![r(0.0, 0.0, 1.0, 1.0)], 0.5),
        '▓' => (vec![r(0.0, 0.0, 1.0, 1.0)], 0.75),
        '▔' => (vec![r(0.0, 0.0, 1.0, e)], 1.0),
        '▕' => (vec![r(1.0 - e, 0.0, 1.0, 1.0)], 1.0),
        '▖' => (quads(false, false, true, false), 1.0),
        '▗' => (quads(false, false, false, true), 1.0),
        '▘' => (quads(true, false, false, false), 1.0),
        '▙' => (quads(true, false, true, true), 1.0),
        '▚' => (quads(true, false, false, true), 1.0),
        '▛' => (quads(true, true, true, false), 1.0),
        '▜' => (quads(true, true, false, true), 1.0),
        '▝' => (quads(false, true, false, false), 1.0),
        '▞' => (quads(false, true, true, false), 1.0),
        '▟' => (quads(false, true, true, true), 1.0),
        '\u{1CD00}'..='\u{1CDE5}' => {
            let word = OCTANTS.split_whitespace().nth((c as u32 - 0x1CD00) as usize)?;
            (cells(word.bytes().map(|b| (b - b'1') as u32), 2, 4), 1.0)
        }
        // Sextants skip blank, full, ▌ and ▐, which are block elements already.
        '\u{1FB00}'..='\u{1FB3B}' => {
            let i = c as u32 - 0x1FB00;
            let bits = i + i / 20 + 1;
            (cells((0..6).filter(|k| bits & (1 << k) != 0), 2, 3), 1.0)
        }
        '\u{1CE90}'..='\u{1CE9F}' => (cells([c as u32 - 0x1CE90], 4, 4), 1.0),
        '\u{1CEA0}'..='\u{1CEAF}' => {
            // x0 y0 x1 y1 in quarters, in code point order.
            const QUARTERS: &str = "2344 1344 0334 0324 0214 0114 0013 0012 0021 0031 1041 2041 3042 3043 3144 3244";
            let word = QUARTERS.split_whitespace().nth((c as u32 - 0x1CEA0) as usize)?;
            let q: Vec<f32> = word.bytes().map(|b| (b - b'0') as f32 / 4.0).collect();
            (vec![r(q[0], q[1], q[2], q[3])], 1.0)
        }
        '\u{1FB70}'..='\u{1FB75}' => {
            let n = (c as u32 - 0x1FB70 + 1) as f32;
            (vec![r(n * e, 0.0, (n + 1.0) * e, 1.0)], 1.0)
        }
        '\u{1FB76}'..='\u{1FB7B}' => {
            let n = (c as u32 - 0x1FB76 + 1) as f32;
            (vec![r(0.0, n * e, 1.0, (n + 1.0) * e)], 1.0)
        }
        '\u{1FB7C}'..='\u{1FB80}' => {
            let (left, right, upper, lower) = (r(0.0, 0.0, e, 1.0), r(1.0 - e, 0.0, 1.0, 1.0), r(0.0, 0.0, 1.0, e), r(0.0, 1.0 - e, 1.0, 1.0));
            (match c {
                '\u{1FB7C}' => vec![left, lower],
                '\u{1FB7D}' => vec![left, upper],
                '\u{1FB7E}' => vec![right, upper],
                '\u{1FB7F}' => vec![right, lower],
                _ => vec![upper, lower],
            }, 1.0)
        }
        '\u{1FB81}' => ([0.0, 2.0, 4.0, 7.0].map(|n| r(0.0, n * e, 1.0, (n + 1.0) * e)).to_vec(), 1.0),
        '\u{1FB82}'..='\u{1FB8B}' => {
            let i = c as u32 - 0x1FB82;
            let n = [2.0, 3.0, 5.0, 6.0, 7.0][(i % 5) as usize] * e;
            (vec![if i < 5 { r(0.0, 0.0, 1.0, n) } else { r(1.0 - n, 0.0, 1.0, 1.0) }], 1.0)
        }
        _ => return None,
    })
}

/// Octants (U+1CD00..1CDE5) by the cells their names fill, numbered 1 2 / 3 4
/// / 5 6 / 7 8. Unicode leaves out patterns encoded elsewhere, so the names
/// are the only reliable order.
const OCTANTS: &str = "\
    3 23 123 4 14 124 34 134 234 5 15 25 125 135 235 1235 \
    45 145 245 1245 345 1345 2345 12345 6 16 26 126 36 136 236 1236 \
    146 246 1246 346 1346 2346 12346 56 156 256 1256 356 1356 2356 12356 456 \
    1456 2456 12456 3456 13456 23456 17 27 127 37 137 237 1237 47 147 247 \
    1247 347 1347 2347 12347 157 257 1257 357 2357 12357 457 1457 12457 3457 13457 \
    23457 67 167 267 1267 367 1367 2367 12367 467 1467 2467 12467 3467 13467 23467 \
    123467 567 1567 2567 12567 3567 13567 23567 123567 4567 14567 24567 124567 34567 134567 234567 \
    1234567 18 28 128 38 138 238 1238 48 148 248 1248 348 1348 2348 12348 \
    58 158 258 1258 358 1358 2358 12358 458 1458 2458 12458 3458 13458 23458 123458 \
    168 268 1268 368 2368 12368 468 1468 12468 3468 13468 23468 568 1568 2568 12568 \
    3568 13568 23568 123568 4568 14568 24568 124568 34568 134568 234568 1234568 178 278 1278 378 \
    1378 2378 12378 478 1478 2478 12478 3478 13478 23478 123478 578 1578 2578 12578 3578 \
    13578 23578 123578 4578 14578 24578 124578 34578 134578 234578 1234578 678 1678 2678 12678 3678 \
    13678 23678 123678 4678 14678 24678 124678 34678 134678 234678 1234678 15678 25678 125678 35678 235678 \
    1235678 45678 145678 1245678 1345678 2345678";

/// Rectangles for the given cells (from 0, row by row) of a `cols` x `rows` grid.
fn cells(filled: impl IntoIterator<Item = u32>, cols: u32, rows: u32) -> Vec<[f32; 4]> {
    let (w, h) = (cols as f32, rows as f32);
    filled.into_iter().map(|i| {
        let (x, y) = ((i % cols) as f32, (i / cols) as f32);
        [x / w, y / h, (x + 1.0) / w, (y + 1.0) / h]
    }).collect()
}

/// Ghostty's dot sizing, with vertical spacing even across adjacent cells.
/// Bit order is 1,2,3,7 down the left, 4,5,6,8 down the right.
fn braille(c: char, width: i32, height: i32) -> Option<Vec<[i32; 4]>> {
    if !('\u{2800}'..='\u{28FF}').contains(&c) {
        return None;
    }
    let mut dot = (width / 4).min(height / 8);
    let (mut xs, ys) = (width / 4, height / 8);
    let (mut xm, ym) = (xs / 2, ys / 2);
    let mut xr = width - 2 * xm - xs - 2 * dot;
    let mut yr = height - 2 * ym - 3 * ys - 4 * dot;
    if xr >= 2 && yr >= 4 && dot == 0 {
        dot += 1;
        xr -= 2;
        yr -= 4;
    }
    if xr >= 2 && xm == 0 {
        xm = 1;
        xr -= 2;
    }
    if yr >= 2 && ym == 0 {
        yr -= 2;
    }
    if xr >= 1 {
        xs += 1;
        xr -= 1;
    }
    if yr >= 3 {
        yr -= 3;
    }
    if xr >= 2 {
        xm += 1;
        xr -= 2;
    }
    if yr >= 2 {
        yr -= 2;
    }
    if xr >= 2 && yr >= 4 {
        dot += 1;
    }
    let mut rects = Vec::new();
    for (bit, col, row) in [(0, 0, 0), (1, 0, 1), (2, 0, 2), (3, 1, 0), (4, 1, 1), (5, 1, 2), (6, 0, 3), (7, 1, 3)] {
        if (c as u32) & (1 << bit) != 0 {
            let x = xm + col * (dot + xs);
            let y = ((2 * row + 1) * height - 4 * dot + 4) / 8;
            rects.push([x, y, x + dot, y + dot]);
        }
    }
    Some(rects)
}

/// ⏺ (Claude Code marks every step with it): few terminal fonts have it, and
/// the fallback may draw nothing.
const RECORD: char = '\u{23FA}';

const BRANCH: std::ops::RangeInclusive<char> = '\u{F5D0}'..='\u{F60D}';

pub fn is_sprite(text: &str) -> bool {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => lines(c).is_some() || blocks(c).is_some() || ('\u{2800}'..='\u{28FF}').contains(&c) || ('\u{E0B0}'..='\u{E0BF}').contains(&c) || BRANCH.contains(&c) || c == RECORD,
        _ => false,
    }
}

/// Paints `text` (one sprite character) into `cell`, snapped to device pixels.
pub fn paint(text: &str, cell: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(c) = text.chars().next() else { return };
    // Kitty branch drawing, in the order of Ghostty's sprite/draw/branch.zig.
    // A junction overlays ordinary box strokes in the same cell.
    const TURNS: [&str; 24] = [
        "╭", "╮", "╰", "╯", "│╰", "│╭", "╰╭", "│╯", "│╮", "╯╮",
        "╮─", "╭─", "╭╮", "╯─", "╰─", "╰╯", "│╯╰", "│╮╭",
        "─╮╯", "─╰╭", "│╯╭", "│╰╮", "─╯╭", "─╰╮",
    ];
    match c {
        '\u{F5D0}' => paint_part('─', cell, color, window),
        '\u{F5D1}' => paint_part('│', cell, color, window),
        '\u{F5D6}'..='\u{F5ED}' => {
            for part in TURNS[c as usize - 0xF5D6].chars() {
                paint_part(part, cell, color, window);
            }
        }
        _ => paint_part(c, cell, color, window),
    }
}

fn paint_part(c: char, cell: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let scale = window.scale_factor();
    let snap = |v: f32| (v * scale).round() / scale;
    let (x, y, w, h) = (f32::from(cell.origin.x), f32::from(cell.origin.y), f32::from(cell.size.width), f32::from(cell.size.height));
    let mut rect = |x0: f32, y0: f32, x1: f32, y1: f32, color: Hsla| {
        let (x0, y0, x1, y1) = (snap(x0), snap(y0), snap(x1), snap(y1));
        if x1 > x0 && y1 > y0 {
            window.paint_quad(fill(Bounds::new(point(px(x0), px(y0)), size(px(x1 - x0), px(y1 - y0))), color));
        }
    };

    let (dx, dy) = ((x * scale).round(), (y * scale).round());
    let (dw, dh) = (((x + w) * scale).round() - dx, ((y + h) * scale).round() - dy);
    if let Some(dots) = braille(c, dw as i32, dh as i32) {
        for [x0, y0, x1, y1] in dots {
            rect((dx + x0 as f32) / scale, (dy + y0 as f32) / scale,
                (dx + x1 as f32) / scale, (dy + y1 as f32) / scale, color);
        }
        return;
    }
    if c == RECORD {
        let d = snap((w * 0.62).min(h * 0.5));
        let (x0, y0) = (snap(x + (w - d) / 2.0), snap(y + (h - d) / 2.0));
        window.paint_quad(fill(Bounds::new(point(px(x0), px(y0)), size(px(d), px(d))), color).corner_radii(px(d / 2.0)));
        return;
    }
    if ('\u{E0B0}'..='\u{E0BF}').contains(&c) {
        let line = (w / 8.0).round().max(1.0 / scale);
        powerline(c, (x, y, w, h), line, color, window);
        return;
    }
    if let Some((rects, alpha)) = blocks(c) {
        let mut color = color;
        color.a *= alpha;
        for [x0, y0, x1, y1] in rects {
            rect(x + x0 * w, y + y0 * h, x + x1 * w, y + y1 * h, color);
        }
        return;
    }
    let light = (w / 8.0).round().max(1.0 / scale);
    let (cx, cy) = (snap(x + w / 2.0), snap(y + h / 2.0));
    // Center curves and nodes between the pixel-aligned edges of the solid arms.
    let edges = |v| (snap(v - light / 2.0), snap(v + light / 2.0));
    if matches!(c, '\u{F5D2}'..='\u{F5D5}' | '\u{F5EE}'..='\u{F60D}') {
        use gpui::{BorderStyle, linear_color_stop, linear_gradient, outline};

        let ((x0, x1), (y0, y1)) = (edges(cx), edges(cy));
        let (left, right, top, bottom) = (snap(x), snap(x + w), snap(y), snap(y + h));
        if c <= '\u{F5D5}' {
            let angle = [90., 270., 180., 0.][c as usize - 0xF5D2];
            let bounds = if c <= '\u{F5D3}' {
                Bounds::new(point(px(left), px(y0)), size(px(right - left), px(y1 - y0)))
            } else {
                Bounds::new(point(px(x0), px(top)), size(px(x1 - x0), px(bottom - top)))
            };
            let clear = Hsla { a: 0., ..color };
            window.paint_quad(fill(bounds, linear_gradient(angle, linear_color_stop(color, 0.), linear_color_stop(clear, 1.))));
            return;
        }

        // Each set of arms has a filled node followed by a hollow one.
        const ARMS: [&str; 16] = [
            "", "r", "l", "rl", "d", "u", "ud", "rd",
            "dl", "ur", "ul", "urd", "udl", "rdl", "url", "urdl",
        ];
        let index = c as usize - 0xF5EE;
        let arms = ARMS[index / 2];
        let (cx, cy) = ((x0 + x1) / 2., (y0 + y1) / 2.);
        let r = (cx - left).min(right - cx).min(cy - top).min(bottom - cy);
        if r <= 0. { return; }
        let stroke = x1 - x0;
        let join = (r - stroke / 2.).max(0.);
        if arms.contains('u') { rect(x0, top, x1, cy - join, color); }
        if arms.contains('r') { rect(cx + join, y0, right, y1, color); }
        if arms.contains('d') { rect(x0, cy + join, x1, bottom, color); }
        if arms.contains('l') { rect(left, y0, cx - join, y1, color); }
        let bounds = Bounds::new(point(px(cx - r), px(cy - r)), size(px(2. * r), px(2. * r)));
        let node = if index % 2 == 0 {
            fill(bounds, color)
        } else {
            outline(bounds, color, BorderStyle::Solid).border_widths(px(stroke))
        };
        window.paint_quad(node.corner_radii(px(r)));
        return;
    }
    if let Some((sx, sy)) = arc(c) {
        let ((x0, x1), (y0, y1)) = (edges(cx), edges(cy));
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let ex = snap(if sx > 0.0 { x + w } else { x });
        let ey = snap(if sy > 0.0 { y + h } else { y });
        // Keep the turn inside the snapped cell, without doubling back.
        let (r, k) = ((ex - cx).abs().min((ey - cy).abs()), 0.25);
        let mut path = PathBuilder::stroke(px(x1 - x0));
        path.move_to(point(px(cx), px(ey)));
        path.line_to(point(px(cx), px(cy + sy * r)));
        path.cubic_bezier_to(point(px(cx + sx * r), px(cy)), point(px(cx), px(cy + sy * k * r)), point(px(cx + sx * k * r), px(cy)));
        path.line_to(point(px(ex), px(cy)));
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
        return;
    }
    if let Some((n, heavy, horizontal)) = dashes(c) {
        // Gaps are at most half the cell. A horizontal line keeps half a gap
        // at each end and a vertical one its gap below, so neighbors tile evenly.
        let t = if heavy { light * 2.0 } else { light };
        let (len, from) = if horizontal { (w, x) } else { (h, y) };
        let gap = (len / (2.0 * n as f32)).min(light.max(4.0 / scale));
        let dash = (len - gap * n as f32) / n as f32;
        let mut at = from + if horizontal { gap / 2.0 } else { 0.0 };
        for _ in 0..n {
            if horizontal {
                rect(at, cy - t / 2.0, at + dash, cy + t / 2.0, color);
            } else {
                rect(cx - t / 2.0, at, cx + t / 2.0, at + dash, color);
            }
            at += dash + gap;
        }
        return;
    }
    let Some(dirs) = lines(c) else { return };
    let thick = |k: u8| if k == 2 { light * 2.0 } else { light };
    // Where a line along an arm starts, measured from the center toward the
    // arm: `before` and `after` are the crossing arms on this line's side and
    // the other side. Negative reaches past the center so joins close.
    let cover = |k: u8| if k == 3 { light * 1.5 } else { thick(k) / 2.0 };
    let start = |before: u8, after: u8, double: bool| -> f32 {
        match (before, after) {
            // A double line stops at a double crossing on its side (inner corner).
            (3, _) if double => light / 2.0,
            (0, 0) => 0.0,
            (0, k) | (k, _) => -cover(k),
        }
    };
    // Arms: (direction, sign along the axis, horizontal?).
    for (i, sign, horizontal) in [(0usize, -1.0f32, false), (1, 1.0, true), (2, 1.0, false), (3, -1.0, true)] {
        let k = dirs[i];
        if k == 0 {
            continue;
        }
        // The crossing arms on each side of this arm (up/down for a horizontal arm).
        let (side_a, side_b) = if horizontal { (dirs[0], dirs[2]) } else { (dirs[3], dirs[1]) };
        let lines: Vec<(f32, f32, u8, u8)> = if k == 3 {
            vec![(-light, light, side_a, side_b), (light, light, side_b, side_a)]
        } else {
            let (a, b) = if side_a >= side_b { (side_a, side_b) } else { (side_b, side_a) };
            vec![(0.0, thick(k), a, b)]
        };
        for (off, t, before, after) in lines {
            let near = start(before, after, k == 3);
            let (c, edge) = if horizontal { (cx, if sign > 0.0 { x + w } else { x }) } else { (cy, if sign > 0.0 { y + h } else { y }) };
            let from = c + sign * near;
            let (a0, a1) = if sign > 0.0 { (from, edge) } else { (edge, from) };
            if horizontal {
                rect(a0, cy + off - t / 2.0, a1, cy + off + t / 2.0, color);
            } else {
                rect(cx + off - t / 2.0, a0, cx + off + t / 2.0, a1, color);
            }
        }
    }
}

/// Nerd Font powerline separators (U+E0B0..E0BF): arrows, half circles and
/// slants, drawn to fill the cell exactly as Ghostty does. Fonts that have
/// them rarely match the cell, and fonts that don't fall back to whatever
/// font has those codes (on Linux, sometimes digits).
fn powerline(c: char, (x, y, w, h): (f32, f32, f32, f32), line: f32, color: Hsla, window: &mut Window) {
    let solid = (c as u32).is_multiple_of(2);
    // A solid shape reaches a device pixel past its cell's sides, so its flat
    // edge meets the neighbor's color without an anti-aliased seam.
    let ext = if solid { 1.0 / window.scale_factor() } else { 0.0 };
    let p = |px_: f32, py_: f32| point(px(x + px_ * w + (px_ - 0.5) * 2.0 * ext), px(y + py_ * h));
    let mut path = if solid { PathBuilder::fill() } else { PathBuilder::stroke(px(line)) };
    // Half an ellipse filling the cell: four quarter arcs as cubics.
    const K: f32 = 0.552_284_8;
    match c {
        '\u{E0B0}' | '\u{E0B1}' => path.add_polygon(&[p(0.0, 0.0), p(1.0, 0.5), p(0.0, 1.0)], solid),
        '\u{E0B2}' | '\u{E0B3}' => path.add_polygon(&[p(1.0, 0.0), p(0.0, 0.5), p(1.0, 1.0)], solid),
        '\u{E0B4}' | '\u{E0B5}' => {
            path.move_to(p(0.0, 0.0));
            path.cubic_bezier_to(p(1.0, 0.5), p(K, 0.0), p(1.0, 0.5 - K / 2.0));
            path.cubic_bezier_to(p(0.0, 1.0), p(1.0, 0.5 + K / 2.0), p(K, 1.0));
            if solid {
                path.close();
            }
        }
        '\u{E0B6}' | '\u{E0B7}' => {
            path.move_to(p(1.0, 0.0));
            path.cubic_bezier_to(p(0.0, 0.5), p(1.0 - K, 0.0), p(0.0, 0.5 - K / 2.0));
            path.cubic_bezier_to(p(1.0, 1.0), p(0.0, 0.5 + K / 2.0), p(1.0 - K, 1.0));
            if solid {
                path.close();
            }
        }
        '\u{E0B8}' => path.add_polygon(&[p(0.0, 0.0), p(1.0, 1.0), p(0.0, 1.0)], true),
        '\u{E0BA}' => path.add_polygon(&[p(1.0, 0.0), p(1.0, 1.0), p(0.0, 1.0)], true),
        '\u{E0BC}' => path.add_polygon(&[p(0.0, 0.0), p(1.0, 0.0), p(0.0, 1.0)], true),
        '\u{E0BE}' => path.add_polygon(&[p(0.0, 0.0), p(1.0, 0.0), p(1.0, 1.0)], true),
        '\u{E0B9}' | '\u{E0BF}' => path.add_polygon(&[p(0.0, 0.0), p(1.0, 1.0)], false),
        _ => path.add_polygon(&[p(0.0, 1.0), p(1.0, 0.0)], false), // E0BB, E0BD
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn braille_patterns_use_all_eight_bits_and_stay_in_the_cell() {
        assert!(!is_sprite("\u{27FF}") && !is_sprite("\u{2900}"));
        assert!(!is_sprite("⠁⠂") && !is_sprite("⠁\u{FE0F}"));
        assert_eq!(braille('A', 8, 22), None);
        let positions = [(1, 2), (1, 7), (1, 13), (5, 2), (5, 7), (5, 13), (1, 18), (5, 18)];
        for pattern in 0u32..256 {
            let c = char::from_u32(0x2800 + pattern).unwrap();
            assert!(is_sprite(&c.to_string()));
            let expected: Vec<_> = positions.iter().enumerate()
                .filter(|(bit, _)| pattern & (1 << bit) != 0)
                .map(|(_, &(x, y))| [x, y, x + 2, y + 2]).collect();
            assert_eq!(braille(c, 8, 22).unwrap(), expected);
        }
        for w in 0..80 {
            for h in 0..160 {
                for [x0, y0, x1, y1] in braille('⣿', w, h).unwrap() {
                    assert!(0 <= x0 && x0 <= x1 && x1 <= w);
                    assert!(0 <= y0 && y0 <= y1 && y1 <= h);
                    assert_eq!(x1 - x0, y1 - y0);
                }
                let dots = braille('⡇', w, h).unwrap();
                let gaps = [dots[1][1] - dots[0][1], dots[2][1] - dots[1][1], dots[3][1] - dots[2][1], h + dots[0][1] - dots[3][1]];
                assert!(gaps.iter().max().unwrap() - gaps.iter().min().unwrap() <= 1, "{w}x{h}: {gaps:?}");
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rendered_braille_matches_device_pixel_layout() {
        use gpui::{prelude::*, *};

        struct BrailleScene { w: f32, h: f32 }
        impl Render for BrailleScene {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let (w, h) = (self.w, self.h);
                div().size_full().bg(rgb(0)).child(canvas(|_, _, _| {}, move |_, _, window, _| {
                    for (col, c) in ['⠀', '⠁', '⠂', '⠄', '⠈', '⠐', '⠠', '⡀', '⢀', '⣿'].into_iter().enumerate() {
                        paint(&c.to_string(), Bounds::new(
                            point(px(7.3 + col as f32 * w), px(5.7)),
                            size(px(w), px(h)),
                        ), rgb(0xffffff).into(), window);
                    }
                }).size_full())
            }
        }
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            std::sync::Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        for (w, h) in [(4.2, 11.), (5.04, 13.2), (8.4, 22.), (10.08, 26.4)] {
            let handle = cx.open_window(size(px(120.), px(40.)), |_, cx| cx.new(|_| BrailleScene { w, h })).unwrap();
            cx.update_window(handle.into(), |_, window, cx| {
                let scale = window.scale_factor();
                let _ = window.draw(cx);
                let image = window.render_to_image().unwrap();
                let snap = |v: f32| (v * scale).round() as i32;
                for (col, c) in ['⠀', '⠁', '⠂', '⠄', '⠈', '⠐', '⠠', '⡀', '⢀', '⣿'].into_iter().enumerate() {
                    let (x, y) = (snap(7.3 + col as f32 * w), snap(5.7));
                    let (dw, dh) = (snap(7.3 + (col + 1) as f32 * w) - x, snap(5.7 + h) - y);
                    let dots = braille(c, dw, dh).unwrap();
                    for py in 0..dh {
                        for px in 0..dw {
                            let on = dots.iter().any(|&[x0, y0, x1, y1]| x0 <= px && px < x1 && y0 <= py && py < y1);
                            let actual = image.get_pixel((x + px) as u32, (y + py) as u32).0[0];
                            assert_eq!(actual, if on { 255 } else { 0 }, "{c}: {w}x{h} at {px},{py}");
                        }
                    }
                }
            }).unwrap();
        }
    }

    #[test]
    fn branch_sprites_cover_only_single_graph_characters() {
        for c in '\u{F5D0}'..='\u{F60D}' {
            assert!(is_sprite(&c.to_string()), "U+{:04X}", c as u32);
        }
        for text in ["\u{F5CF}", "\u{F60E}", "\u{F5D0}x"] {
            assert!(!is_sprite(text));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rendered_branches_have_ink_and_mirrored_turns() {
        use gpui::{prelude::*, *};

        struct Graph;
        impl Render for Graph {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().bg(rgb(0)).child(canvas(|_, _, _| {}, |_, _, window, _| {
                    for (i, c) in BRANCH.enumerate() {
                        let at = point(px((i % 16 * 8) as f32), px((i / 16 * 16) as f32));
                        paint(&c.to_string(), Bounds::new(at, size(px(8.), px(16.))), rgb(0xffffff).into(), window);
                    }
                }).size_full())
            }
        }

        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            std::sync::Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let handle = cx.open_window(size(px(128.), px(64.)), |_, cx| cx.new(|_| Graph)).unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            let _ = window.draw(cx);
            let image = window.render_to_image().unwrap();
            let (w, h) = (image.width() / 16, image.height() / 4);
            let ink = |code: u32, x, y| {
                let i = code - 0xF5D0;
                image.get_pixel(i % 16 * w + x, i / 16 * h + y).0[0]
            };
            const ARMS: [&str; 16] = [
                "", "r", "l", "rl", "d", "u", "ud", "rd",
                "dl", "ur", "ul", "urd", "udl", "rdl", "url", "urdl",
            ];
            for code in 0xF5D0..=0xF60D {
                assert!((0..h).any(|y| (0..w).any(|x| ink(code, x, y) > 128)), "U+{code:04X}");
                if code >= 0xF5EE {
                    let arms = ARMS[((code - 0xF5EE) / 2) as usize];
                    assert_eq!(ink(code, w / 2, h / 2) > 128, code % 2 == 0, "U+{code:04X}");
                    assert_eq!(ink(code, w / 2, 0) > 128, arms.contains('u'), "U+{code:04X} up");
                    assert_eq!(ink(code, w / 2, h - 1) > 128, arms.contains('d'), "U+{code:04X} down");
                }
            }
            assert!(ink(0xF5D2, 1, h / 2) > ink(0xF5D2, w - 2, h / 2), "F5D2 fades right");
            assert!(ink(0xF5D3, w - 2, h / 2) > ink(0xF5D3, 1, h / 2), "F5D3 fades left");
            assert!(ink(0xF5D4, w / 2, 1) > ink(0xF5D4, w / 2, h - 2), "F5D4 fades down");
            assert!(ink(0xF5D5, w / 2, h - 2) > ink(0xF5D5, w / 2, 1), "F5D5 fades up");
            for (a, b) in [(0xF5D2, 0xF5D3), (0xF5D6, 0xF5D7), (0xF5DA, 0xF5DD), (0xF5EA, 0xF5EB)] {
                for y in 0..h {
                    for x in 0..w {
                        assert!(ink(a, x, y).abs_diff(ink(b, w - 1 - x, y)) <= 24, "U+{a:04X} at {x},{y}");
                    }
                }
            }
        }).unwrap();

        struct NodeChecks;
        impl Render for NodeChecks {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().bg(rgb(0)).child(canvas(|_, _, _| {}, |_, _, window, _| {
                    // Wide cells (12x6) leave space outside the circle for left/right arm checks.
                    for (i, c) in ['\u{F5EE}', '\u{F5F0}', '\u{F5F2}', '\u{F5F4}'].into_iter().enumerate() {
                        paint(&c.to_string(), Bounds::new(point(px((i * 12) as f32), px(0.)), size(px(12.), px(6.))), rgb(0xffffff).into(), window);
                    }
                    // Narrow cells (3.5x8) exercise 1-device-pixel strokes at 2x scale.
                    for (i, c) in ['\u{F60C}', '\u{F60D}'].into_iter().enumerate() {
                        paint(&c.to_string(), Bounds::new(point(px((i * 4) as f32), px(8.)), size(px(3.5), px(8.))), rgb(0xffffff).into(), window);
                    }
                }).size_full())
            }
        }
        let handle = cx.open_window(size(px(48.), px(16.)), |_, cx| cx.new(|_| NodeChecks)).unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            let _ = window.draw(cx);
            let image = window.render_to_image().unwrap();
            let scale = image.width() / 48;
            let px_at = |x, y| image.get_pixel(x, y).0[0] > 128;
            for (i, (left, right)) in [(false, false), (false, true), (true, false), (true, true)].into_iter().enumerate() {
                let x0 = (i as u32) * 12 * scale;
                let mid_y = 3 * scale;
                assert_eq!(px_at(x0, mid_y), left, "wide node {i} left");
                assert_eq!(px_at(x0 + 12 * scale - 1, mid_y), right, "wide node {i} right");
            }
            // 1px-stroke filled vs hollow node at (0, 8) and (4, 8)
            let mid_y = 12 * scale;
            assert!(px_at(2 * scale, mid_y), "1px-stroke filled node center");
            assert!(!px_at(6 * scale, mid_y), "1px-stroke hollow node center");
        }).unwrap();
    }

    #[test]
    fn tables_cover_their_ranges() {
        assert_eq!(lines('─'), Some([0, 1, 0, 1]));
        assert_eq!(lines('┼'), Some([1, 1, 1, 1]));
        assert_eq!(lines('╋'), Some([2, 2, 2, 2]));
        assert_eq!(lines('┌'), Some([0, 1, 1, 0]));
        assert_eq!(lines('┘'), Some([1, 0, 0, 1]));
        assert_eq!(lines('╏'), Some([2, 0, 2, 0]));
        assert_eq!(lines('╔'), Some([0, 3, 3, 0]));
        assert_eq!(lines('╬'), Some([3, 3, 3, 3]));
        assert_eq!(lines('╭'), Some([0, 1, 1, 0]));
        assert_eq!(lines('╰'), Some([1, 1, 0, 0]));
        assert_eq!(lines('╱'), None);
        assert_eq!(lines('╿'), Some([2, 0, 1, 0]));
        for c in ('\u{2500}'..='\u{2570}').chain('\u{2574}'..='\u{257F}') {
            assert!(lines(c).is_some(), "{c} has no entry");
        }
        for c in '\u{2580}'..='\u{259F}' {
            assert!(blocks(c).is_some(), "{c} has no entry");
        }
        let legacy = ('\u{1CD00}'..='\u{1CDE5}').chain('\u{1CE90}'..='\u{1CEAF}')
            .chain('\u{1FB00}'..='\u{1FB3B}').chain('\u{1FB70}'..='\u{1FB8B}');
        for c in legacy {
            let (rects, alpha) = blocks(c).unwrap_or_else(|| panic!("U+{:X} has no entry", c as u32));
            assert!(is_sprite(&c.to_string()) && alpha == 1.0 && !rects.is_empty());
            for [x0, y0, x1, y1] in rects {
                assert!(0.0 <= x0 && x0 < x1 && x1 <= 1.0 && 0.0 <= y0 && y0 < y1 && y1 <= 1.0, "U+{:X}", c as u32);
            }
        }
        for c in ['\u{1CDE6}', '\u{1CE8F}', '\u{1CEB0}', '\u{1FB3C}', '\u{1FB6F}', '\u{1FB8C}'] {
            assert_eq!(blocks(c), None, "U+{:X}", c as u32);
        }
    }

    #[test]
    fn legacy_computing_blocks_fill_the_cells_their_names_say() {
        let rects = |c: char| blocks(c).unwrap().0;
        let (q, t) = (0.25, 1.0 / 3.0);
        // Claude Code's mascot.
        assert_eq!(rects('\u{1CD0C}'), [[0.0, 0.0, 0.5, q], [0.5, 0.0, 1.0, q], [0.0, 2.0 * q, 0.5, 3.0 * q]]); // OCTANT-125
        assert_eq!(rects('\u{1CD1A}'), [[0.5, 0.0, 1.0, q], [0.5, 2.0 * q, 1.0, 3.0 * q]]); // OCTANT-26
        assert_eq!(rects('\u{1CD27}'), [[0.0, 2.0 * q, 0.5, 3.0 * q], [0.5, 2.0 * q, 1.0, 3.0 * q]]); // OCTANT-56
        assert_eq!(rects('\u{1CDE1}'), [[0.5, q, 1.0, 2.0 * q], [0.0, 2.0 * q, 0.5, 3.0 * q], [0.5, 2.0 * q, 1.0, 3.0 * q], [0.0, 3.0 * q, 0.5, 1.0], [0.5, 3.0 * q, 1.0, 1.0]]); // OCTANT-45678
        assert_eq!(rects('\u{1CD17}').len(), 5); // OCTANT-12345
        assert_eq!(rects('\u{1CDDD}').len(), 6); // OCTANT-125678
        assert_eq!(rects('\u{1CDE4}').len(), 7); // OCTANT-1345678
        assert_eq!(rects('\u{1CEAB}'), [[0.5, 0.0, 1.0, q]]); // RIGHT HALF UPPER ONE QUARTER
        assert_eq!(rects('\u{1FB85}'), [[0.0, 0.0, 1.0, 3.0 * q]]); // UPPER THREE QUARTERS
        // Octants and sextants at both ends of their ranges.
        assert_eq!(rects('\u{1CD00}'), [[0.0, q, 0.5, 2.0 * q]]); // OCTANT-3
        assert_eq!(rects('\u{1CDE5}').len(), 7); // OCTANT-2345678
        assert_eq!(rects('\u{1FB00}'), [[0.0, 0.0, 0.5, t]]); // SEXTANT-1
        // On either side of the skipped ▌ (135) and ▐ (246).
        assert_eq!(rects('\u{1FB13}'), [[0.0, t, 0.5, 2.0 * t], [0.0, 2.0 * t, 0.5, 1.0]]); // SEXTANT-35
        assert_eq!(rects('\u{1FB14}'), [[0.5, 0.0, 1.0, t], [0.0, t, 0.5, 2.0 * t], [0.0, 2.0 * t, 0.5, 1.0]]); // SEXTANT-235
        assert_eq!(rects('\u{1FB27}'), [[0.0, 0.0, 0.5, t], [0.5, t, 1.0, 2.0 * t], [0.5, 2.0 * t, 1.0, 1.0]]); // SEXTANT-146
        assert_eq!(rects('\u{1FB28}').len(), 4); // SEXTANT-1246
        assert_eq!(rects('\u{1FB3B}').len(), 5); // SEXTANT-23456
        // Sixteenths, quarters and eighths.
        assert_eq!(rects('\u{1CE9F}'), [[3.0 * q, 3.0 * q, 1.0, 1.0]]); // LOWER RIGHT ONE SIXTEENTH
        assert_eq!(rects('\u{1CEA5}'), [[0.0, q, q, 1.0]]); // LOWER THREE QUARTERS LEFT ONE QUARTER
        assert_eq!(rects('\u{1FB70}'), [[0.125, 0.0, 0.25, 1.0]]); // VERTICAL ONE EIGHTH-2
        assert_eq!(rects('\u{1FB7B}'), [[0.0, 0.75, 1.0, 0.875]]); // HORIZONTAL ONE EIGHTH-7
        assert_eq!(rects('\u{1FB7E}'), [[0.875, 0.0, 1.0, 1.0], [0.0, 0.0, 1.0, 0.125]]); // RIGHT AND UPPER ONE EIGHTH
        assert_eq!(rects('\u{1FB81}'), [[0.0, 0.0, 1.0, 0.125], [0.0, 0.25, 1.0, 0.375], [0.0, 0.5, 1.0, 0.625], [0.0, 0.875, 1.0, 1.0]]); // -1358
        assert_eq!(rects('\u{1FB8B}'), [[0.125, 0.0, 1.0, 1.0]]); // RIGHT SEVEN EIGHTHS
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rendered_rounded_corners_join_straight_lines() {
        use gpui::{prelude::*, *};

        struct BoxScene { w: f32, h: f32 }
        impl Render for BoxScene {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let (w, h) = (self.w, self.h);
                div().size_full().bg(rgb(0)).child(canvas(|_, _, _| {}, move |_, _, window, _| {
                    for (row, text) in ["╭─╮", "│ │", "╰─╯"].iter().enumerate() {
                        for (col, c) in text.chars().enumerate() {
                            paint(&c.to_string(), Bounds::new(
                                point(px(7.3 + col as f32 * w), px(5.7 + row as f32 * h)),
                                size(px(w), px(h)),
                            ), rgb(0xffffff).into(), window);
                        }
                    }
                }).size_full())
            }
        }

        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            std::sync::Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        // The headless platform renders at 2x. Include half-sized cells to
        // exercise the one-device-pixel strokes used at 14 and 18.2px.
        for (w, h) in [(4.2, 11.), (5.46, 14.3), (8.4, 22.), (10.92, 28.6), (16., 32.)] {
            let handle = cx.open_window(size(px(80.), px(120.)), |_, cx| cx.new(|_| BoxScene { w, h })).unwrap();
            cx.update_window(handle.into(), |_, window, cx| {
                let scale = window.scale_factor();
                let _ = window.draw(cx);
                let image = window.render_to_image().unwrap();
                let snap = |v: f32| (v * scale).round() as u32;
                // Compare each arc endpoint with the neighboring solid arm,
                // including the background on either side of the stroke.
                for row in [0, 2] {
                    let cy = snap(5.7 + row as f32 * h + h / 2.);
                    for boundary in [1, 2] {
                        let edge = snap(7.3 + boundary as f32 * w);
                        for y in cy - 3..=cy + 3 {
                            let a = image.get_pixel(edge - 1, y).0[0];
                            let b = image.get_pixel(edge, y).0[0];
                            assert!(a.abs_diff(b) <= 24, "horizontal join: {w}x{h} scale {scale}, row {row}, edge {boundary}, y {y}: {a} != {b}");
                        }
                    }
                }
                for col in [0, 2] {
                    let cx = snap(7.3 + col as f32 * w + w / 2.);
                    for boundary in [1, 2] {
                        let edge = snap(5.7 + boundary as f32 * h);
                        for x in cx - 3..=cx + 3 {
                            let a = image.get_pixel(x, edge - 1).0[0];
                            let b = image.get_pixel(x, edge).0[0];
                            assert!(a.abs_diff(b) <= 24, "vertical join: {w}x{h} scale {scale}, col {col}, edge {boundary}, x {x}: {a} != {b}");
                        }
                    }
                }
            }).unwrap();
        }
    }

    #[test]
    fn rounded_corners_and_dashes_have_their_own_shapes() {
        for c in ['╭', '╮', '╯', '╰'] {
            assert!(arc(c).is_some() && is_sprite(&c.to_string()), "{c}");
        }
        for c in ['┄', '┅', '┆', '┇', '┈', '┉', '┊', '┋', '╌', '╍', '╎', '╏'] {
            assert!(dashes(c).is_some() && is_sprite(&c.to_string()), "{c}");
        }
        assert_eq!(arc('┌'), None);
        assert_eq!(dashes('─'), None);
    }
}
