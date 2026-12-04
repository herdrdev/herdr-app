use super::{GridEdge, Rgb, hsla, padding_background, padding_runs, vt};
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

fn frame(screen: &Screen) -> vt::Frame {
    vt::Frame {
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
    }
}

fn strips(screen: &Screen, base: Color) -> [Vec<Color>; 4] {
    let frame = frame(screen);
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

#[test]
fn a_short_pill_at_either_end_of_a_top_or_bottom_bar_has_one_fill() {
    for width in [2, 3] {
        for (row, strip) in [(0, 0), (9, 1)] {
            for start in [0, 20 - width] {
                let mut screen = vec![vec![BASE; 20]; 10];
                screen[row].fill(RED);
                screen[row][start..start + width].fill(YELLOW);
                let actual = strips(&screen, BASE);
                // A top bar keeps the base padding; a bottom bar fills its padding.
                let fill = if row == 0 { BASE } else { RED };
                assert_eq!(
                    actual[strip],
                    vec![fill; 20],
                    "row {row}, start {start}, width {width}"
                );
                assert_eq!([actual[2][row], actual[3][row]], [fill; 2]);
            }
        }
    }
}

#[test]
fn a_full_height_sidebar_reaches_its_margin() {
    for (col, side) in [(0, 2), (19, 3)] {
        let mut screen = vec![vec![BASE; 20]; 12];
        for row in &mut screen {
            row[col] = GREEN;
        }
        screen[5][col] = YELLOW;
        let actual = strips(&screen, BASE);
        assert_eq!(actual[side], vec![GREEN; 12]);
        assert_eq!(actual[0], vec![BASE; 20]);
        assert_eq!(actual[1], vec![BASE; 20]);
    }
}

#[test]
fn a_full_width_bar_and_a_sidebar_share_the_margin() {
    for (row, strip) in [(0, 0), (11, 1)] {
        for (col, side) in [(0, 2), (19, 3)] {
            let mut screen = vec![vec![BASE; 20]; 12];
            for cells in &mut screen {
                cells[col] = GREEN;
            }
            screen[row].fill(RED);

            let fill = if row == 0 { BASE } else { RED };
            let mut expected_side = vec![GREEN; 12];
            expected_side[row] = fill;
            let actual = strips(&screen, BASE);
            assert_eq!(actual[strip], vec![fill; 20], "the padding past the bar");
            assert_eq!(actual[side], expected_side, "row {row}, column {col}");
        }
    }
}

#[test]
fn gaps_and_adjacent_accents_keep_edge_highlights_inside_the_grid() {
    let mut screen = vec![vec![BASE; 20]; 12];
    let gapped_edges = [BASE, None].map(|gap| {
        screen[0].fill(RED);
        screen[0][5] = gap;
        screen[0][12] = gap;
        let [top, ..] = strips(&screen, BASE);
        top
    });
    assert_eq!(gapped_edges, [vec![BASE; 20], vec![BASE; 20]]);

    screen[0].fill(RED);
    screen[0][8..10].fill(YELLOW);
    screen[0][10..12].fill(GREEN);
    assert_eq!(strips(&screen, BASE)[0], vec![BASE; 20], "adjacent accents");
}

#[test]
fn isolated_highlights_stay_inside_the_grid() {
    for base in [None, BASE] {
        let mut screen = vec![vec![base; 30]; 12];
        screen[0][..8].fill(PURPLE);
        screen[0][9..15].fill(GREEN);
        screen[0][16..22].fill(GREEN);
        screen[0][23..].fill(RED);
        screen[4][..4].fill(RED);
        screen[7][26..].fill(RED);
        screen[11][4..14].fill(YELLOW);
        assert_eq!(
            strips(&screen, base),
            [
                vec![base; 30],
                vec![base; 30],
                vec![base; 12],
                vec![base; 12],
            ]
        );
    }
}

#[test]
fn a_scrolled_up_message_block_is_not_the_background() {
    // Codex scrolled up: a message block fills most rows, its prompt and footer stay below.
    let mut screen = vec![vec![RED; 20]; 30];
    for row in &mut screen[26..] {
        row.fill(PURPLE);
    }
    assert_eq!(padding_background(&frame(&screen), None), None);
    // A program's background reaches the rows just above its bottom bars.
    screen[26].fill(RED);
    screen[27].fill(RED);
    assert_eq!(padding_background(&frame(&screen), None), Some(RED));
}
