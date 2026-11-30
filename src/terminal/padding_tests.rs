use super::{GridEdge, Rgb, hsla, padding_runs, vt};
use GridEdge::*;
use std::rc::Rc;

type Color = Option<Rgb>;
type Screen = Vec<Vec<Color>>;

const BASE: Color = Some(Rgb(24, 87, 149));
const RED: Color = Some(Rgb(173, 55, 79));
const PURPLE: Color = Some(Rgb(105, 34, 135));
const GREEN: Color = Some(Rgb(23, 137, 92));
const YELLOW: Color = Some(Rgb(232, 174, 59));

const EDGES: [GridEdge; 4] = [Top, Bottom, Left, Right];

fn strips(screen: &Screen, base: Color) -> [Vec<Color>; 4] {
    let frame = vt::Frame {
        rows: screen
            .iter()
            .map(|row| {
                Rc::new(
                    row.iter()
                        .map(|&bg| vt::Cell {
                            bg,
                            ..Default::default()
                        })
                        .collect(),
                )
            })
            .collect(),
        all: true,
        cursor: None,
        cursor_cell: None,
        bg: vt::theme().bg,
        alt_screen: true,
        search_spans: Vec::new(),
    };
    let (w, h) = (screen[0].len(), screen.len());
    let mut colors = [vec![None; w], vec![None; w], vec![None; h], vec![None; h]];
    padding_runs(&frame, base, |edge, cells, painted| {
        let index = EDGES.iter().position(|&e| e == edge).unwrap();
        let rgb = [BASE, RED, PURPLE, GREEN, YELLOW]
            .into_iter()
            .flatten()
            .find(|&rgb| hsla(rgb) == painted)
            .unwrap();
        colors[index][cells].fill(Some(rgb));
    });
    colors
}

fn edge_cells(screen: &Screen, edge: GridEdge, i: usize) -> (Vec<Color>, Vec<Color>) {
    let (w, h) = (screen[0].len(), screen.len());
    match edge {
        Top => (screen[0].clone(), (0..h).map(|y| screen[y][i]).collect()),
        Bottom => (
            screen[h - 1].clone(),
            (0..h).rev().map(|y| screen[y][i]).collect(),
        ),
        Left => ((0..h).map(|y| screen[y][0]).collect(), screen[i].clone()),
        Right => (
            (0..h).map(|y| screen[y][w - 1]).collect(),
            screen[i].iter().rev().copied().collect(),
        ),
    }
}

fn edge_evidence(screen: &Screen, edge: GridEdge, i: usize, color: Color) -> bool {
    let (line, inward) = edge_cells(screen, edge, i);
    let wraps_cell = line.windows(4).enumerate().any(|(start, run)| {
        (start..start + 4).contains(&i) && run.iter().all(|&cell| cell == color)
    });
    if inward.starts_with(&[color; 4]) || wraps_cell {
        return true;
    }

    // Check every short piece that could include this cell. Each flank
    // needs its own four cells. At an end there is only one flank.
    for first in i.saturating_sub(2)..=i {
        for end in i + 1..=line.len().min(first + 3) {
            let piece = &line[first..end];
            if piece[0].is_none() || !piece.iter().all(|&bg| bg == piece[0]) {
                continue;
            }
            let left = first == 0 || line[..first].ends_with(&[color; 4]);
            let right = end == line.len() || line[end..].starts_with(&[color; 4]);
            if left && right && (first != 0 || end != line.len()) {
                return true;
            }
        }
    }
    false
}

fn allowed(screen: &Screen, base: Color, edge: GridEdge, i: usize, color: Color) -> bool {
    if color == base || edge_evidence(screen, edge, i, color) {
        return true;
    }
    let (w, h) = (screen[0].len(), screen.len());
    let x = match edge {
        Left => 0,
        Right => w - 1,
        _ => return false,
    };
    // A top/bottom end piece can supply the color to the side stub.
    i == 0 && edge_evidence(screen, Top, x, color)
        || i == h - 1 && edge_evidence(screen, Bottom, x, color)
}

fn screens() -> Vec<(&'static str, Color, Screen)> {
    let plain = vec![vec![BASE; 20]; 10];
    let mut cases = vec![("base", BASE, plain.clone())];
    for (name, y) in [("top bar", 0), ("middle bar", 4), ("bottom bar", 9)] {
        let mut screen = plain.clone();
        screen[y].fill(RED);
        cases.push((name, BASE, screen));
    }
    for (name, left) in [("left sidebar", 0), ("right sidebar", 15)] {
        let mut screen = plain.clone();
        for row in &mut screen {
            row[left..left + 5].fill(PURPLE);
        }
        cases.push((name, BASE, screen.clone()));
        if left == 0 {
            screen[0].fill(RED);
            cases.push(("top bar over sidebar", BASE, screen));
        }
    }
    let mut mixed = vec![vec![GREEN; 20]; 10];
    mixed[5..9].iter_mut().for_each(|row| row.fill(PURPLE));
    mixed[9].fill(RED);
    cases.push(("bottom bar over mixed areas", None, mixed));
    for (i, name) in [
        "highlight at 1",
        "highlight at 2",
        "highlight at 3",
        "highlight at 4",
    ]
    .into_iter()
    .enumerate()
    {
        let mut screen = plain.clone();
        screen[4][i..i + 5].fill(RED);
        cases.push((name, BASE, screen));
    }
    cases
}

fn check_screen(name: &str, screen: &Screen, base: Color, accent: Option<(usize, usize, Color)>) {
    let actual = strips(screen, base);
    for (edge, strip) in EDGES.into_iter().zip(&actual) {
        for (i, &color) in strip.iter().enumerate() {
            assert!(
                allowed(screen, base, edge, i, color),
                "{name} {accent:?} {edge:?} {i}: {color:?}"
            );
        }
    }
    let (w, h) = (screen[0].len(), screen.len());
    let corners = [
        actual[0][0],
        actual[0][w - 1],
        actual[1][0],
        actual[1][w - 1],
    ];
    let stubs = [
        actual[2][0],
        actual[3][0],
        actual[2][h - 1],
        actual[3][h - 1],
    ];
    let independent_corner = match (name, accent) {
        ("top bar over sidebar", Some((1..=3, 0, _))) => Some(0),
        ("bottom bar over mixed areas", Some((1..=3, 9, _))) => Some(2),
        ("bottom bar over mixed areas", Some((16..=18, 9, _))) => Some(3),
        _ => None,
    };
    for (index, (corner, stub)) in corners.into_iter().zip(stubs).enumerate() {
        if Some(index) != independent_corner {
            assert_eq!(corner, stub, "{name} {accent:?} corner {index}");
        }
    }
}

#[test]
fn padding_uses_local_band_evidence_for_every_near_edge_accent() {
    for (name, base, mut screen) in screens() {
        check_screen(name, &screen, base, None);
        let (w, h) = (screen[0].len(), screen.len());
        for x in 0..w {
            for y in 0..h {
                if x.min(w - 1 - x).min(y.min(h - 1 - y)) >= 5 {
                    continue;
                }
                let original = screen[y][x];
                for color in [YELLOW, base] {
                    screen[y][x] = color;
                    check_screen(name, &screen, base, Some((x, y, color)));
                }
                screen[y][x] = original;
            }
        }
    }
}

#[test]
fn a_short_pill_at_either_end_of_a_top_or_bottom_bar_has_one_fill() {
    for width in [2, 3] {
        for (row, strip) in [(0, 0), (9, 1)] {
            for start in [0, 20 - width] {
                let mut screen = vec![vec![BASE; 20]; 10];
                screen[row].fill(RED);
                screen[row][start..start + width].fill(YELLOW);
                let actual = strips(&screen, BASE);
                assert_eq!(
                    actual[strip],
                    vec![RED; 20],
                    "row {row}, start {start}, width {width}"
                );
                assert_eq!([actual[2][row], actual[3][row]], [RED; 2]);
            }
        }
    }
}

#[test]
fn four_bar_cells_at_the_edge_extend_past_the_grid_with_a_cursor_farther_in() {
    for (x, side) in [(4, 2), (15, 3)] {
        let mut screen = vec![vec![BASE; 20]; 10];
        screen[4].fill(RED);
        screen[4][x] = YELLOW;
        assert_eq!(strips(&screen, BASE)[side][4], RED, "column {x}");
    }
}

#[test]
fn a_four_cell_edge_highlight_reaches_the_margin() {
    for (start, side) in [(0, 2), (16, 3)] {
        let mut screen = vec![vec![BASE; 20]; 10];
        screen[4][start..start + 4].fill(RED);
        assert_eq!(strips(&screen, BASE)[side][4], RED);
    }
}
