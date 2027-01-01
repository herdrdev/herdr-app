use super::*;

// The find bar's buttons sit inside its top and right margins and its border.
const MAX_RADIUS: f32 = 13.;

#[derive(Clone, Copy)]
pub(super) enum Scope<'a> {
    Disabled,
    Available(Option<Cut>),
    Active(&'a Rc<Cover>),
}

impl<'a> Scope<'a> {
    pub(super) fn root(blur: bool, background: Hsla) -> Self {
        if !blur && background.a == 1. {
            Self::Available(None)
        } else {
            Self::Disabled
        }
    }

    pub(super) fn below(self, node: &Node) -> Self {
        if matches!(self, Self::Available(_)) && node.radius.is_some_and(|radius| radius != 0.) {
            Self::Disabled
        } else {
            self
        }
    }

    pub(super) fn for_tab(self, node: &Node, tab: &Node, style: &PaneFrame) -> Self {
        let Self::Available(None) = self else {
            return self;
        };
        let Some(cut) = style.corners.as_ref().and_then(Cut::new) else {
            return self;
        };
        if solid_color(node.background.as_ref()) != Some(cut.outside)
            || !matching_focus_background(node, cut.outside)
            || style.radius.unwrap_or(0.) != 0.
            || has_shadow(style.shadow.as_deref())
            || frame_outline(style, opaque_frame_background(style.background.as_ref())) == Outline::Conflict
        {
            return self;
        }
        // Check the full tree so zoom cannot hide a conflicting backdrop.
        if tab.walk().into_iter().any(|node| {
            node.corners.is_some()
                || conflicting_look(node)
                || node.background.as_ref().is_some_and(|bg| solid_color(Some(bg)) != Some(cut.outside))
                || !matching_focus_background(node, cut.outside)
        }) {
            return self;
        }
        Self::Available(Some(cut))
    }

    pub(super) fn pane_cover(self) -> Option<Rc<Cover>> {
        match self {
            Self::Available(Some(cut)) => Some(Cover::from_cut(cut)),
            _ => None,
        }
    }

    pub(super) fn active(self) -> Option<&'a Rc<Cover>> {
        match self {
            Self::Active(cover) => Some(cover),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Cut {
    pub(super) radii: [f32; 4],
    pub(super) outside: Hsla,
}

impl Cut {
    pub(super) fn new(corners: &crate::layout::Corners) -> Option<Self> {
        let outside = settings::try_color(&corners.outside)?;
        (outside.a == 1. && corners.radii.iter().any(|radius| *radius != 0.)).then_some(Self {
            radii: clamp_radii(corners.radii),
            outside,
        })
    }
}

pub(super) fn clamp_radii(radii: [f32; 4]) -> [f32; 4] {
    radii.map(|r| r.clamp(0., MAX_RADIUS))
}

pub(super) fn has_radii(radii: [f32; 4]) -> bool {
    radii.iter().any(|r| *r > 0.)
}

pub(super) fn zoomed_corners(radii: [f32; 4], inset: f32) -> gpui::Corners<Pixels> {
    let r = |v: f32| {
        if v <= 0. {
            px(0.)
        } else {
            px((f32::from(settings::z(v.min(MAX_RADIUS))) - inset).max(0.))
        }
    };
    gpui::Corners {
        top_left: r(radii[0]),
        top_right: r(radii[1]),
        bottom_right: r(radii[2]),
        bottom_left: r(radii[3]),
    }
}

/// Evaluates `node.corners` for acrylic mode (where `Scope` is disabled because the window is blurred).
pub(super) fn acrylic_node_cut(node: &Node) -> Option<Cut> {
    let corners = node.corners.as_ref()?;
    if conflicting_look(node) {
        return None;
    }
    Cut::new(corners)
}

/// Evaluates `style.corners` for panes inside a tab block in acrylic mode.
pub(super) fn acrylic_pane_cut(node: &Node, tab: &Node, style: &PaneFrame) -> Option<Cut> {
    let cut = style.corners.as_ref().and_then(Cut::new)?;
    if solid_color(node.background.as_ref()) != Some(cut.outside)
        || !matching_focus_background(node, cut.outside)
        || style.radius.unwrap_or(0.) != 0.
        || has_shadow(style.shadow.as_deref())
    {
        return None;
    }
    if tab.walk().into_iter().any(|node| {
        node.corners.is_some()
            || conflicting_look(node)
            || node
                .background
                .as_ref()
                .is_some_and(|bg| solid_color(Some(bg)) != Some(cut.outside))
            || !matching_focus_background(node, cut.outside)
    }) {
        return None;
    }
    Some(cut)
}

/// Paints translucent outer corner spandrels behind a rounded container/pane in acrylic mode.
/// `stroke` (in device pixels) shifts the inner edge radially inward while keeping the same corner
/// circle center (e.g. `0.5` behind an opaque >=1px border for seamless anti-aliasing).
pub(super) fn spandrel_canvas(radii: [f32; 4], outside: Hsla, stroke: f32) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let scale = window.scale_factor();
            let bounds = snap_bounds(bounds, scale);
            let max_radius = bounds.size.width.0.min(bounds.size.height.0) * 0.5;
            let radii = radii.map(|r| {
                if r <= 0. {
                    0.
                } else {
                    (f32::from(settings::z(r.min(MAX_RADIUS))) * scale).min(max_radius)
                }
            });
            for ((right, bottom), radius) in
                [(false, false), (true, false), (true, true), (false, true)]
                    .into_iter()
                    .zip(radii)
            {
                if let Some(corner) = Corner::new(bounds, radius, right, bottom) {
                    corner.paint(
                        window,
                        corner.tile,
                        corner.radius.ceil() + 2.,
                        stroke,
                        outside,
                    );
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

pub(super) struct Cover {
    cut: Cut,
    paint: RefCell<Contents>,
}

#[derive(Default)]
struct Contents {
    frames: Vec<Frame>,
    conflicting: Vec<Bounds<Pixels>>,
    outlines: Vec<(Bounds<Pixels>, bool)>,
}

struct Frame {
    bounds: Bounds<Pixels>,
    clip: Bounds<Pixels>,
    width: Pixels,
    color: Hsla,
}

pub(super) fn conflicting_look(node: &Node) -> bool {
    node.radius.is_some_and(|radius| radius != 0.)
        || has_shadow(node.shadow.as_deref())
        || node
            .focus
            .as_ref()
            .and_then(|focus| focus.border.as_ref())
            .is_some_and(|line| line.width != node.border.as_ref().map_or(0., |line| line.width))
        || node
            .border
            .iter()
            .chain(node.focus.iter().flat_map(|focus| &focus.border))
            .any(|line| visible_color(line).is_some())
}

fn has_shadow(shadow: Option<&str>) -> bool {
    matches!(shadow, Some("sm" | "md" | "lg"))
}

fn matching_focus_background(node: &Node, outside: Hsla) -> bool {
    node.focus
        .as_ref()
        .and_then(|focus| focus.background.as_ref())
        .is_none_or(|color| settings::try_color(color) == Some(outside))
}

impl Cover {
    pub(super) fn new(node: &Node, scope: Scope<'_>) -> Option<Rc<Self>> {
        let corners = node.corners.as_ref()?;
        if !matches!(scope, Scope::Available(_)) || conflicting_look(node) {
            return None;
        }
        Cut::new(corners).map(Self::from_cut)
    }

    fn from_cut(cut: Cut) -> Rc<Self> {
        Rc::new(Self {
            cut,
            paint: RefCell::default(),
        })
    }

    pub(super) fn with_conflict(self: &Rc<Self>, el: Div) -> Div {
        let cover = self.clone();
        el.on_paint(move |bounds, _, _| cover.paint.borrow_mut().conflicting.push(bounds))
    }

    pub(super) fn with_frame(
        self: &Rc<Self>,
        el: Div,
        style: &PaneFrame,
        line: Option<&Line>,
    ) -> Div {
        if style.radius.unwrap_or(0.) != 0. {
            return self.with_conflict(el);
        }
        let base = opaque_frame_background(style.background.as_ref());
        let outline = frame_outline(style, base);
        if outline == Outline::None {
            return el;
        }
        let arc_supported = outline == Outline::Supported;
        let line = line.filter(|_| arc_supported).and_then(|line| {
            visible_color(line).map(|color| (settings::z(line.width), arc_color(color, base)))
        });
        let cover = self.clone();
        el.on_paint(move |bounds, window, _| {
            let mut paint = cover.paint.borrow_mut();
            paint.outlines.push((bounds, arc_supported));
            if let Some((width, color)) = line {
                paint.frames.push(Frame {
                    bounds,
                    clip: window.content_mask().bounds,
                    width,
                    color,
                });
            }
        })
    }

    pub(super) fn wrap(self: Rc<Self>, el: impl IntoElement) -> AnyElement {
        div()
            .relative()
            .size_full()
            .child(el)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| self.paint(bounds, window),
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let scale = window.scale_factor();
        let bounds = snap_bounds(bounds, scale);
        let max_radius = bounds.size.width.0.min(bounds.size.height.0) * 0.5;
        let radii = self
            .cut
            .radii
            .map(|r| (f32::from(settings::z(r.min(MAX_RADIUS))) * scale).min(max_radius));
        let tiles = [(false, false), (true, false), (true, true), (false, true)]
            .into_iter()
            .zip(radii)
            .filter_map(|((right, bottom), radius)| Corner::new(bounds, radius, right, bottom))
            .collect::<smallvec::SmallVec<[_; 4]>>();
        let paint = self.paint.take();
        if tiles.iter().any(|corner| {
            paint
                .conflicting
                .iter()
                .any(|b| !corner.tile.intersect(&snap_bounds(*b, scale)).is_empty())
                || paint.outlines.iter().any(|(pane, arc_supported)| {
                    corner.conflicts_with_outline(snap_bounds(*pane, scale), bounds, *arc_supported)
                })
        }) {
            return;
        }
        for corner in tiles {
            window.paint_layer(|window| {
                for frame in &paint.frames {
                    let clip = corner.frame_clip(frame, bounds, scale);
                    if !clip.is_empty() {
                        corner.paint(
                            window,
                            clip,
                            2.,
                            stroke_pixels(frame.width, scale),
                            frame.color,
                        );
                    }
                }
            });
            window.paint_layer(|window| {
                corner.paint(
                    window,
                    corner.tile,
                    corner.radius.ceil() + 2.,
                    0.,
                    self.cut.outside,
                );
            });
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Outline {
    None,
    Supported,
    Conflict,
}

fn visible_color(line: &Line) -> Option<Hsla> {
    let color = c(&line.color);
    (line.width != 0. && color.a > 0.).then_some(color)
}

fn solid_color(background: Option<&Paint>) -> Option<Hsla> {
    let Some(Paint::Color(name)) = background else {
        return None;
    };
    settings::try_color(name)
}

fn opaque_frame_background(background: Option<&Paint>) -> Option<Hsla> {
    solid_color(background).filter(|color| color.a == 1.)
}

fn frame_outline(style: &PaneFrame, base: Option<Hsla>) -> Outline {
    let mut colors = style
        .border
        .iter()
        .chain(&style.focus)
        .filter_map(visible_color)
        .peekable();
    if colors.peek().is_none() {
        Outline::None
    } else if base.is_none() && colors.any(|color| color.a < 1.) {
        Outline::Conflict
    } else {
        Outline::Supported
    }
}

fn arc_color(color: Hsla, base: Option<Hsla>) -> Hsla {
    let Some(base) = base.filter(|_| color.a < 1.) else {
        return color;
    };
    let mut composite = Rgba::from(base).blend(color.into());
    let unorm = |channel: f32| (channel * 255.).round() / 255.;
    composite.r = unorm(composite.r);
    composite.g = unorm(composite.g);
    composite.b = unorm(composite.b);
    composite.into()
}

struct Corner {
    point: Point<ScaledPixels>,
    tile: Bounds<ScaledPixels>,
    radius: f32,
    right: bool,
    bottom: bool,
}

impl Corner {
    fn new(bounds: Bounds<ScaledPixels>, radius: f32, right: bool, bottom: bool) -> Option<Self> {
        // Only sample centers strictly inside the corner square need an arc.
        let side = ScaledPixels((radius - 0.5).ceil().max(0.));
        if side.0 == 0. {
            return None;
        }
        let x = if right { bounds.right() } else { bounds.left() };
        let y = if bottom {
            bounds.bottom()
        } else {
            bounds.top()
        };
        let point = point(x, y);
        Some(Self {
            point,
            tile: Bounds::new(
                point
                    - gpui::point(
                        if right { side } else { ScaledPixels(0.) },
                        if bottom { side } else { ScaledPixels(0.) },
                    ),
                size(side, side),
            ),
            radius,
            right,
            bottom,
        })
    }

    fn shares_edge(&self, bounds: Bounds<ScaledPixels>, container: Bounds<ScaledPixels>) -> bool {
        let flush_x = if self.right {
            bounds.right() == container.right()
        } else {
            bounds.left() == container.left()
        };
        let flush_y = if self.bottom {
            bounds.bottom() == container.bottom()
        } else {
            bounds.top() == container.top()
        };
        flush_x || flush_y
    }

    fn conflicts_with_outline(
        &self,
        pane: Bounds<ScaledPixels>,
        container: Bounds<ScaledPixels>,
        arc_supported: bool,
    ) -> bool {
        let overlap = self.tile.intersect(&pane);
        if overlap.is_empty() {
            return false;
        }
        if self.shares_edge(pane, container) {
            return !arc_supported;
        }
        let x = if self.right {
            overlap.right()
        } else {
            overlap.left()
        };
        let y = if self.bottom {
            overlap.bottom()
        } else {
            overlap.top()
        };
        let dx = (x.0 - self.point.x.0).abs() + 0.5;
        let dy = (y.0 - self.point.y.0).abs() + 0.5;
        // The nearest outlined pixel must have full coverage under the cut.
        (self.radius - dx).hypot(self.radius - dy) > self.radius - 0.5
    }

    fn frame_clip(
        &self,
        frame: &Frame,
        container: Bounds<ScaledPixels>,
        scale: f32,
    ) -> Bounds<ScaledPixels> {
        let bounds = snap_bounds(frame.bounds, scale);
        if !self.shares_edge(bounds, container) {
            return Bounds::default();
        }
        // The straight frame already owns its snapped stroke pixels.
        let interior = bounds.dilate(ScaledPixels(-stroke_pixels(frame.width, scale)));
        if interior.is_empty() {
            return Bounds::default();
        }
        self.tile
            .intersect(&interior)
            .intersect(&cover_bounds(frame.clip, scale))
    }

    fn paint(
        &self,
        window: &mut Window,
        clip: Bounds<ScaledPixels>,
        outset: f32,
        stroke: f32,
        color: Hsla,
    ) {
        let scale = window.scale_factor();
        // Keep all clipped pixels in the quadrant whose origin is the corner.
        let side = ScaledPixels((self.radius + outset).ceil() * 2. + 2.);
        let lo = ScaledPixels(outset);
        let hi = side - lo;
        let origin = self.point
            - point(
                if self.right { hi } else { lo },
                if self.bottom { hi } else { lo },
            );
        let bounds = Bounds::new(origin, size(side, side)).map(|v| px(v.0 / scale));
        let radius = px((self.radius + outset) / scale);
        let mask = ContentMask {
            bounds: mask_bounds(clip, scale),
        };
        // The shader interpolates RGB even at alpha zero.
        window.with_content_mask(Some(mask), |window| {
            window.paint_quad(quad(
                bounds,
                radius,
                color.opacity(0.),
                px((stroke + outset) / scale),
                color,
                BorderStyle::default(),
            ));
        });
    }
}

fn round_to_pixel(value: f32) -> f32 {
    (value.abs() - 0.5).ceil().copysign(value)
}

pub(super) fn stroke_pixels(width: Pixels, scale: f32) -> f32 {
    round_to_pixel(f32::from(width).max(0.) * scale).max(1.)
}

fn snap_bounds(bounds: Bounds<Pixels>, scale: f32) -> Bounds<ScaledPixels> {
    let snap = |v: Pixels| ScaledPixels(round_to_pixel(f32::from(v) * scale));
    Bounds::from_corners(bounds.origin.map(snap), bounds.bottom_right().map(snap))
}

fn cover_bounds(bounds: Bounds<Pixels>, scale: f32) -> Bounds<ScaledPixels> {
    Bounds::from_corners(
        bounds
            .origin
            .map(|v| ScaledPixels((f32::from(v) * scale).floor())),
        bounds
            .bottom_right()
            .map(|v| ScaledPixels((f32::from(v) * scale).ceil())),
    )
}

fn mask_bounds(bounds: Bounds<ScaledPixels>, scale: f32) -> Bounds<Pixels> {
    // GPUI floors the near edge and ceils the far edge of a mask.
    // A quarter-pixel inset keeps both results stable through division.
    bounds.dilate(ScaledPixels(-0.25)).map(|v| px(v.0 / scale))
}

#[cfg(test)]
mod tests {
    use super::{
        Corner, Cover, Frame, Scope, arc_color, c, cover_bounds, mask_bounds, snap_bounds,
        stroke_pixels,
    };
    use crate::layout::Node;
    use gpui::{Bounds, Context, IntoElement, Render, Window, div, point, px, size};
    use serde_json::{Value, json};

    fn node(fields: Value) -> Node {
        let mut node = json!({
            "type": "row", "children": [],
            "corners": { "radii": [11, 11, 11, 11], "outside": "#101010" }
        });
        node.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        serde_json::from_value(node).unwrap()
    }

    #[test]
    fn corner_eligibility_respects_background_scope_and_look() {
        let ordinary = node(json!({}));
        let opaque = c("#101010");
        let available = Scope::root(false, opaque);
        let cover = Cover::new(&ordinary, available).unwrap();
        assert!(Cover::new(&ordinary, Scope::Active(&cover)).is_none());
        assert!(Cover::new(&ordinary, Scope::root(true, opaque)).is_none());
        assert!(Cover::new(&ordinary, Scope::root(false, opaque.opacity(0.5))).is_none());
        for fields in [
            json!({"radius": 11}),
            json!({"border": {"width": 1, "color": "#222222"}}),
            json!({"focus": {"border": {"width": 1, "color": "#222222"}}}),
            json!({"shadow": "md"}),
            json!({"corners": {"radii": [0, 0, 0, 0], "outside": "#101010"}}),
            json!({"corners": {"radii": [11, 0, 0, 0], "outside": "#10101080"}}),
            json!({"corners": {"radii": [11, 0, 0, 0], "outside": "unknown-color"}}),
        ] {
            assert!(Cover::new(&node(fields), available).is_none());
        }
    }

    #[test]
    fn invisible_node_looks_allow_rounded_corners() {
        for look in [
            json!({"radius": 0}),
            json!({"border": {"width": 0, "color": "#ffffff"}}),
            json!({"border": {"width": 1, "color": "#ffffff00"}}),
            json!({"focus": {"border": {"width": 0, "color": "#ffffff"}}}),
            json!({
                "border": {"width": 1, "color": "#ffffff00"},
                "focus": {"border": {"width": 1, "color": "#ffffff00"}}
            }),
            json!({"shadow": "none"}),
            json!({"shadow": "unknown"}),
        ] {
            let container = node(look);
            assert!(!super::conflicting_look(&container));
            assert!(Cover::new(&container, Scope::root(false, c("#101010"))).is_some());
        }
        for look in [
            json!({"focus": {"border": {"width": 1, "color": "#ffffff00"}}}),
            json!({
                "border": {"width": 1, "color": "#ffffff00"},
                "focus": {"border": {"width": 0, "color": "#ffffff00"}}
            }),
            json!({"shadow": "sm"}),
            json!({"shadow": "md"}),
            json!({"shadow": "lg"}),
        ] {
            let container = node(look);
            assert!(super::conflicting_look(&container));
            assert!(Cover::new(&container, Scope::root(false, c("#101010"))).is_none());
        }
    }

    #[test]
    fn only_shared_edges_get_arc_pieces() {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        let snapped = snap_bounds(bounds, 1.);
        let corner = Corner::new(snapped, 11., false, false).unwrap();
        for (x, y, draws_arc) in [
            (0., 0., true),
            (3., 0., true),
            (0., 3., true),
            (1., 1., false),
        ] {
            let pane = Frame {
                bounds: Bounds::new(point(px(x), px(y)), size(px(40.), px(40.))),
                clip: bounds,
                width: px(1.),
                color: c("#ffffff"),
            };
            assert_eq!(!corner.frame_clip(&pane, snapped, 1.).is_empty(), draws_arc);
        }
    }

    #[test]
    fn pane_corners_require_a_stable_backdrop_and_supported_frame() {
        let scope = Scope::root(false, c("#101010"));
        let frame = |fields: Value| {
            let mut style = json!({"corners": {"radii": [11, 8, 0, 4], "outside": "#101010"}});
            style.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
            serde_json::from_value::<crate::layout::PaneFrame>(style).unwrap()
        };
        let desk = node(json!({"background": "#101010"}));
        let tab = node(json!({"corners": null}));
        let frame_style = frame(json!({}));
        assert!(scope.for_tab(&desk, &tab, &frame_style).pane_cover().is_some());
        for backdrop in [
            json!({}),
            json!({"background": "#202020"}),
            json!({"background": "#10101080"}),
            json!({"background": {"gradient": ["#101010", "#202020"], "angle": 45}}),
            json!({"background": "#101010", "focus": {"background": "#222222"}}),
        ] {
            assert!(scope.for_tab(&node(backdrop), &tab, &frame_style).pane_cover().is_none());
        }
        for look in [
            json!({"radius": 1}),
            json!({"shadow": "sm"}),
            json!({"focus": {"width": 1, "color": "#ffffff80"}}),
        ] {
            assert!(scope.for_tab(&desk, &tab, &frame(look)).pane_cover().is_none());
        }
        let styled_split = node(json!({"corners": null, "background": "#202020", "children": [
            {"type": "block", "content": {"terminal": "t8"}}
        ]}));
        assert!(scope.for_tab(&desk, &styled_split, &frame_style).pane_cover().is_none());
        let container = Cover::new(&node(json!({})), scope).unwrap();
        assert!(Scope::Active(&container).for_tab(&desk, &tab, &frame_style).pane_cover().is_none());
    }

    #[test]
    fn translucent_arcs_match_lines_over_solid_frame_backgrounds() {
        let white = c("#ffffff80");
        assert_eq!(arc_color(white, Some(c("#101010"))), c("#888888"));
    }

    #[test]
    fn corner_eligibility_uses_every_visible_frame_line() {
        for focus_lone in [true, false] {
            let style: crate::layout::PaneFrame = serde_json::from_value(json!({
                "focus_lone": focus_lone,
                "border": {"width": 1, "color": "#ffffff"},
                "focus": {"width": 1, "color": "#00ff0080"}
            }))
            .unwrap();
            assert_eq!(super::frame_outline(&style, None), super::Outline::Conflict);
            assert_eq!(
                super::frame_outline(&style, Some(c("#101010"))),
                super::Outline::Supported
            );
        }
        for focus in [
            json!(null),
            json!({"width": 0, "color": "#00ff0080"}),
            json!({"width": 1, "color": "#00ff0000"}),
        ] {
            let style = serde_json::from_value(json!({"focus": focus})).unwrap();
            assert_eq!(super::frame_outline(&style, None), super::Outline::None);
        }
        let resting = serde_json::from_value(json!({
            "border": {"width": 1, "color": "#00ff0080"},
            "focus": {"width": 1, "color": "#ffffff"}
        }))
        .unwrap();
        assert_eq!(
            super::frame_outline(&resting, None),
            super::Outline::Conflict
        );
    }

    #[test]
    fn a_rounded_ancestor_disables_descendant_corners() {
        let rounded = node(json!({"radius": 11, "corners": null}));
        let plain = node(json!({"corners": null}));
        let cut = node(json!({}));
        let scope = Scope::root(false, c("#101010"));
        assert!(Cover::new(&cut, scope.below(&rounded).below(&plain)).is_none());
        assert!(Cover::new(&cut, scope.below(&plain)).is_some());
    }

    #[test]
    fn inset_outlines_only_conflict_where_the_cut_reaches_them() {
        let window = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        let window = snap_bounds(window, 1.);
        let corner = Corner::new(window, 11., false, false).unwrap();
        for (x, y, cut) in [
            (0., 1., false),
            (1., 1., true),
            (3., 3., true),
            (4., 4., false),
            (3., 4., false),
        ] {
            let pane = Bounds::new(point(px(x), px(y)), size(px(40.), px(40.)));
            assert_eq!(
                corner.conflicts_with_outline(snap_bounds(pane, 1.), window, true),
                cut
            );
        }
    }

    #[test]
    fn acrylic_corner_helpers_match_eligibility_and_inset() {
        let ordinary = node(json!({}));
        let cut = super::acrylic_node_cut(&ordinary).unwrap();
        assert_eq!(cut.radii, [11., 11., 11., 11.]);
        assert!(super::acrylic_node_cut(&node(json!({"radius": 8}))).is_none());
        assert!(super::acrylic_node_cut(&node(json!({"shadow": "sm"}))).is_none());

        let desk = node(json!({"background": "#101010"}));
        let tab = node(json!({"corners": null}));
        let frame: crate::layout::PaneFrame = serde_json::from_value(json!({
            "border": {"width": 1, "color": "#2f3239"},
            "corners": {"radii": [11, 11, 11, 11], "outside": "#101010"}
        }))
        .unwrap();
        let pane_cut = super::acrylic_pane_cut(&desk, &tab, &frame).unwrap();
        assert_eq!(pane_cut.radii, [11., 11., 11., 11.]);

        let mismatched = node(json!({"background": "#202020"}));
        assert!(super::acrylic_pane_cut(&mismatched, &tab, &frame).is_none());

        let inner = super::zoomed_corners([11., 0., 20., 11.], 1.);
        assert_eq!(inner.top_left, crate::settings::z(11.) - px(1.));
        assert_eq!(inner.top_right, px(0.));
        assert_eq!(inner.bottom_right, crate::settings::z(super::MAX_RADIUS) - px(1.));
        assert_eq!(inner.bottom_left, crate::settings::z(11.) - px(1.));
    }

    struct Empty;
    impl Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui::test]
    fn fractional_corner_masks_match_gpui_pixels(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Empty);
        for scale in [1., 1.25, 1.5, 1.75] {
            cx.simulate_scale_factor_change(scale);
            cx.update(|window, _| {
                assert_eq!(window.scale_factor(), scale);
                for x in [-5.5, -0.5, 0., 0.49, 0.5, 0.51, 4.25, 14.5, 15.75] {
                    let logical = px(x / scale);
                    let bounds = Bounds::new(point(logical, logical), size(px(83.75), px(16.25)));
                    let expected = Bounds::from_corners(
                        window.pixel_snap_point(bounds.origin),
                        window.pixel_snap_point(bounds.bottom_right()),
                    );
                    let snapped = snap_bounds(bounds, scale);
                    assert_eq!(super::snap_bounds(expected, scale), snapped);
                    assert_eq!(cover_bounds(mask_bounds(snapped, scale), scale), snapped);
                    if x > 0. {
                        let expected_stroke = window.pixel_snap(logical).max(px(1. / scale));
                        assert_eq!(px(stroke_pixels(logical, scale) / scale), expected_stroke);
                    }
                }
            });
        }
    }
}
