//! A scroll area that paints scrollbars over the element it was called on.
//!
//! This lives here rather than being imported because the shell is built on
//! `gpui-base` alone: everything it draws has to be expressible in the base
//! layer, and a dependency on `gpui-component` would put the product component
//! library underneath a runtime that is supposed to sit beside it. The scrollbar
//! itself — [`gpui_base::Scrollbar`] — is a base type; only this wrapper had to
//! come along. `gpui-component` keeps its own copy behind a
//! `ScrollableElement` trait; the shell needs one call site, so it names
//! [`Scrollable`] directly and skips the trait.

use std::panic::Location;

use gpui::{
    App, Div, Element, ElementId, InteractiveElement, IntoElement, Overflow, ParentElement,
    PointRefinement, RenderOnce, ScrollHandle, StatefulInteractiveElement, StyleRefinement, Styled,
    Window, div, prelude::FluentBuilder,
};
use gpui_base::{ElementExt as _, InteractiveElementExt as _, Scrollbar, ScrollbarAxis, StyledExt as _};

/// A scrollable element wrapper that renders the original element as the scroll area and overlays scrollbars.
#[derive(IntoElement)]
pub(crate) struct Scrollable<E: InteractiveElement + Styled + ParentElement + Element> {
    id: ElementId,
    element: E,
    axis: ScrollbarAxis,
    // HERDR: `mode(...)` on an `overflow_*_scrollbar` element.
    mode: Option<gpui_base::ScrollbarMode>,
    owned_scroll: Option<crate::entities::PlainScrollHandle>,
}

impl<E> Scrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element,
{
    #[track_caller]
    pub(crate) fn new(element: E, axis: impl Into<ScrollbarAxis>) -> Self {
        Self {
            id: caller_id(),
            element,
            axis: axis.into(),
            mode: None,
            owned_scroll: None,
        }
    }

    pub(crate) fn track_scroll(mut self, handle: Option<crate::entities::PlainScrollHandle>) -> Self {
        self.owned_scroll = handle;
        self
    }

    pub(crate) fn mode(mut self, mode: Option<gpui_base::ScrollbarMode>) -> Self {
        self.mode = mode;
        self
    }

    /// Set a specific element id, default is the [`std::panic::Location::caller`].
    ///
    /// Only needed when one call site creates several scrollables, which would
    /// otherwise share a single scroll position.
    pub(crate) fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }
}

impl<E> Styled for Scrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element,
{
    fn style(&mut self) -> &mut StyleRefinement {
        self.element.style()
    }
}

impl<E> ParentElement for Scrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element,
{
    fn extend(&mut self, elements: impl IntoIterator<Item = gpui::AnyElement>) {
        self.element.extend(elements)
    }
}

impl<E> InteractiveElement for Scrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element,
{
    fn interactivity(&mut self) -> &mut gpui::Interactivity {
        self.element.interactivity()
    }
}

impl<E> RenderOnce for Scrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll_handle = self.owned_scroll.as_ref().map(|owned| owned.handle.clone())
            .unwrap_or_else(|| scroll_handle_for(&self.id, window, cx));
        let requested = self.owned_scroll.as_ref().and_then(|owned| owned.pending.take());

        // Preserve the caller-requested size on the wrapper, while keeping the
        // caller's element as the actual scroll-tracked layout container.
        let root_style = root_style_from(&mut self.element, self.axis);

        let root_id = self.id.clone();
        let area_id = (self.id.clone(), "area");
        let content_id = (self.id.clone(), "content");
        let scrollbar_id = (self.id.clone(), "scrollbar");

        let content = self
            .element
            .id(content_id)
            .flex_none()
            .map(|this| match self.axis {
                ScrollbarAxis::Vertical => this.h_auto().min_h_full(),
                ScrollbarAxis::Horizontal => this.w_auto().min_w_full(),
                ScrollbarAxis::Both => this.size_auto().min_size_full(),
            });

        // The wrapper's area has one content child, while script indices name
        // the content's children. Measure those without changing their layout.
        let content = if let Some(index) = requested {
            let items = ScrollHandle::default();
            let measured = items.clone();
            let area = scroll_handle.clone();
            let axis = self.axis;
            content.track_scroll(&items).on_prepaint(move |_, window, _| {
                let Some(child) = measured.bounds_for_item(index) else { return };
                let viewport = area.bounds();
                let mut offset = area.offset();
                if axis.has_horizontal() {
                    offset.x += reveal_delta(child.left(), child.right(), viewport.left(), viewport.right());
                }
                if axis.has_vertical() {
                    offset.y += reveal_delta(child.top(), child.bottom(), viewport.top(), viewport.bottom());
                }
                if offset != area.offset() {
                    window.on_next_frame(move |window, _| {
                        area.set_offset(offset);
                        window.refresh();
                    });
                }
            })
        } else {
            content
        };

        // Keep the scroll area in the normal flow: its content size must
        // propagate to auto-sized ancestors (e.g. a Dialog that grows with
        // its content). An absolutely positioned scroll area would collapse
        // such ancestors to zero height.
        let scroll_area = div()
            .id(area_id)
            .size_full()
            .flex()
            .track_scroll(&scroll_handle)
            .map(|this| match self.axis {
                ScrollbarAxis::Vertical => this.flex_col().overflow_y_scroll(),
                ScrollbarAxis::Horizontal => this.flex_row().overflow_x_scroll(),
                ScrollbarAxis::Both => this.overflow_scroll(),
            })
            // On a single-axis area gpui otherwise remaps the other axis' delta
            // onto ours, so a purely horizontal swipe scrolls this vertically.
            .lock_scroll_axis()
            .child(content);

        // No `size_full()`: it made `max_h(N)` take N px instead of sizing to the content.
        div()
            .id(root_id)
            .refine_style(&root_style)
            .relative()
            .child(scroll_area)
            .child(render_scrollbar(
                scrollbar_id,
                &scroll_handle,
                self.axis,
                self.mode,
                window,
                cx,
            ))
    }
}

fn reveal_delta(start: gpui::Pixels, end: gpui::Pixels, near: gpui::Pixels, far: gpui::Pixels) -> gpui::Pixels {
    if end - start > far - near || start < near {
        near - start
    } else if end > far {
        far - end
    } else {
        gpui::px(0.)
    }
}

#[inline]
#[track_caller]
fn caller_id() -> ElementId {
    ElementId::CodeLocation(*Location::caller())
}

#[inline]
fn scroll_handle_for(id: &ElementId, window: &mut Window, cx: &mut App) -> ScrollHandle {
    window
        .use_keyed_state(id.clone(), cx, |_, _| ScrollHandle::default())
        .read(cx)
        .clone()
}

/// Copies the outer layout styles from the element, so the wrapper can
/// participate in the parent's layout the same way the source element would.
///
/// The scrolled axis is marked clipped here for the same reason as in
/// `gpui_component::scroll::scrollable`: a flex item only drops its
/// content-based automatic minimum size when its own overflow is not
/// [`Overflow::Visible`], and the scrolled overflow lives on the inner scroll
/// area. Without it a scroll region used as a flex item pushes its siblings out
/// of the container instead of scrolling.
#[inline]
fn root_style_from<E>(element: &mut E, axis: ScrollbarAxis) -> StyleRefinement
where
    E: Styled,
{
    let style = element.style();
    StyleRefinement {
        size: style.size.clone(),
        min_size: style.min_size.clone(),
        max_size: style.max_size.clone(),
        flex_grow: style.flex_grow,
        flex_shrink: style.flex_shrink,
        flex_basis: style.flex_basis,
        align_self: style.align_self,
        overflow: PointRefinement {
            x: axis.has_horizontal().then_some(Overflow::Hidden),
            y: axis.has_vertical().then_some(Overflow::Hidden),
        },
        ..Default::default()
    }
}

#[inline]
fn render_scrollbar(
    id: impl Into<ElementId>,
    scroll_handle: &ScrollHandle,
    axis: ScrollbarAxis,
    mode: Option<gpui_base::ScrollbarMode>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    // Do not render scrollbar when inspector is picking elements,
    // to allow us to pick the background elements.
    let is_inspector_picking = window.is_inspector_picking(cx);
    if is_inspector_picking {
        return div();
    }

    div()
        .absolute()
        .inset_0()
        .debug_selector(|| "scrollbar-overlay".to_string())
        .child(
            Scrollbar::new(scroll_handle)
                .id(id)
                .axis(axis)
                .viewport_from_layout()
                .map(|bar| match mode {
                    Some(mode) => bar.mode(mode),
                    None => bar,
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Bounds, Context, Pixels, Render, TestAppContext, VisualTestContext, canvas, px};
    use std::{cell::Cell, rc::Rc};

    struct FlexItemScrollableTest {
        header_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        footer_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    }

    impl Render for FlexItemScrollableTest {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let header_bounds = self.header_bounds.clone();
            let footer_bounds = self.footer_bounds.clone();
            // A fixed-height column of header, flexible scroll area, footer.
            // The content is far taller than the room left for the area, so
            // the area must shrink into the remaining 60px and scroll.
            gpui_base::v_flex()
                .w(px(100.))
                .h(px(100.))
                .child(
                    div().h(px(20.)).flex_shrink_0().child(
                        canvas(
                            move |bounds, _, _| header_bounds.set(Some(bounds)),
                            |_, _, _, _| {},
                        )
                        .size_full(),
                    ),
                )
                .child(Scrollable::new(
                    gpui_base::v_flex()
                        .flex_1()
                        .children((0..6).map(|_| div().h(px(50.)).flex_shrink_0())),
                    ScrollbarAxis::Vertical,
                ))
                .child(
                    div().h(px(20.)).flex_shrink_0().child(
                        canvas(
                            move |bounds, _, _| footer_bounds.set(Some(bounds)),
                            |_, _, _, _| {},
                        )
                        .size_full(),
                    ),
                )
        }
    }

    #[gpui::test]
    fn scrollable_flex_item_shrinks_below_its_content(cx: &mut TestAppContext) {
        // Debug selectors are disabled in release builds; capture laid-out
        // bounds directly so the Shell's release test suite checks the layout.
        let header_bounds = Rc::new(Cell::new(None));
        let footer_bounds = Rc::new(Cell::new(None));
        let (_, cx) = cx.add_window_view(|_, _| FlexItemScrollableTest {
            header_bounds: header_bounds.clone(),
            footer_bounds: footer_bounds.clone(),
        });
        let cx: &mut VisualTestContext = cx;
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });

        // Header and footer stay inside the 100px column, so the area took the
        // 60px left over instead of its content height.
        assert_eq!(
            header_bounds.get().expect("header was laid out").top(),
            px(0.)
        );
        assert_eq!(
            footer_bounds.get().expect("footer was laid out").top(),
            px(80.)
        );
    }

    struct MaxHeightScrollableTest {
        short_footer: Rc<Cell<Option<Bounds<Pixels>>>>,
        tall_footer: Rc<Cell<Option<Bounds<Pixels>>>>,
    }

    impl Render for MaxHeightScrollableTest {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let short_footer = self.short_footer.clone();
            let tall_footer = self.tall_footer.clone();
            let footer = move |marker: Rc<Cell<Option<Bounds<Pixels>>>>| {
                div().h(px(10.)).flex_shrink_0().child(
                    canvas(
                        move |bounds, _, _| marker.set(Some(bounds)),
                        |_, _, _, _| {},
                    )
                    .size_full(),
                )
            };
            gpui_base::v_flex()
                .w(px(100.))
                .h(px(400.))
                .child(Scrollable::new(
                    gpui_base::v_flex()
                        .max_h(px(300.))
                        .child(div().h(px(30.)).flex_shrink_0()),
                    ScrollbarAxis::Vertical,
                ))
                .child(footer(short_footer))
                .child(Scrollable::new(
                    gpui_base::v_flex()
                        .max_h(px(300.))
                        .children((0..2).map(|_| div().h(px(300.)).flex_shrink_0())),
                    ScrollbarAxis::Vertical,
                ))
                .child(footer(tall_footer))
        }
    }

    #[gpui::test]
    fn scrollable_with_only_a_max_height_is_as_tall_as_its_content(cx: &mut TestAppContext) {
        let short_footer = Rc::new(Cell::new(None));
        let tall_footer = Rc::new(Cell::new(None));
        let (_, cx) = cx.add_window_view(|_, _| MaxHeightScrollableTest {
            short_footer: short_footer.clone(),
            tall_footer: tall_footer.clone(),
        });
        let cx: &mut VisualTestContext = cx;
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });

        assert_eq!(
            short_footer.get().expect("short footer was laid out").top(),
            px(30.)
        );
        assert_eq!(
            tall_footer.get().expect("tall footer was laid out").top(),
            px(340.)
        );
    }
}
