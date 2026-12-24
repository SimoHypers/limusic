use std::ops::Range;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior, Hsla,
    InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent, Pixels, SharedString,
    StyledText, TextLayout, TextStyleRefinement, Window,
};

use crate::text_selection::press_on_text;
use crate::{TextSelectionHandle, TextSelectionRegistration, TextSelectionRun};

/// Plain text that participates in the window-scoped [`TextSelection`](crate::TextSelection).
///
/// Use [`Self::new`] for an independent run, or [`Self::with_handle`] when
/// several elements form one selectable document.
///
/// Applications must render one [`crate::TextSelectionLayer`] above their
/// content and call [`crate::init`] during startup. Selection and copy then
/// work without depending on `gpui-component`.
pub struct SelectableText {
    id: ElementId,
    handle: Option<TextSelectionHandle>,
    text: SharedString,
    styled_text: StyledText,
    /// LIMUSIC: what draws the text instead of `styled_text`, and its layout.
    inner: Option<(AnyElement, TextLayout)>,
    document_order: u64,
    text_style: Option<TextStyleRefinement>,
    selection_color: Option<Hsla>,
}

impl SelectableText {
    /// Creates a run that owns its own selection.
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self::build(id.into(), None, text.into())
    }

    /// Creates a run that joins the document `handle` belongs to.
    pub fn with_handle(
        id: impl Into<ElementId>,
        handle: TextSelectionHandle,
        text: impl Into<SharedString>,
    ) -> Self {
        Self::build(id.into(), Some(handle), text.into())
    }

    fn build(id: ElementId, handle: Option<TextSelectionHandle>, text: SharedString) -> Self {
        Self {
            id,
            handle,
            styled_text: StyledText::new(text.clone()),
            text,
            inner: None,
            document_order: 0,
            text_style: None,
            selection_color: None,
        }
    }

    /// LIMUSIC: `text` drawn by an element of its own, one with links in it say (an
    /// `InteractiveText`), whose glyphs are `layout`'s.
    pub fn over(
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        layout: TextLayout,
        inner: impl IntoElement,
    ) -> Self {
        let mut this = Self::new(id, text);
        this.inner = Some((inner.into_any_element(), layout));
        this
    }

    /// Places this run in reading order among the others sharing its handle.
    pub fn document_order(mut self, order: u64) -> Self {
        self.document_order = order;
        self
    }

    /// Sets the text style the run is laid out and painted with.
    pub fn text_style(mut self, style: TextStyleRefinement) -> Self {
        self.text_style = Some(style);
        self
    }

    /// Overrides the selection background, which defaults to the theme's
    /// `colors.selection` token.
    pub fn selection_color(mut self, color: Hsla) -> Self {
        self.selection_color = Some(color);
        self
    }

    fn paint_selection(
        layout: &gpui::TextLayout,
        range: Range<usize>,
        color: Hsla,
        window: &mut Window,
    ) {
        // LIMUSIC: drawn as `TextView` draws it. From the start's place to the end's, right-to-left text
        // showed nothing (its end is on the left).
        let align = window.text_style().text_align;
        let clip = window.content_mask().bounds;
        crate::text::paint_selected(layout, align, range, clip, |rect| {
            window.paint_quad(gpui::fill(rect, color))
        });
    }
}

impl IntoElement for SelectableText {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for SelectableText {
    type RequestLayoutState = TextSelectionHandle;
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let handle = self.handle.clone().unwrap_or_else(|| {
            window.with_element_state(
                global_id.expect("SelectableText must have a stable element id"),
                |retained: Option<TextSelectionHandle>, _| {
                    let handle = retained.unwrap_or_else(|| {
                        let handle = TextSelectionHandle::new(self.text.clone(), cx);
                        // LIMUSIC: a field that keeps the focus keeps Ctrl+C for itself.
                        handle.focus_with(
                            |window, cx| {
                                if window.context_stack().iter().any(|c| c.contains("Input")) {
                                    window.blur(cx);
                                }
                            },
                            cx,
                        );
                        handle
                    });
                    (handle.clone(), handle)
                },
            )
        });
        if let Some((inner, _)) = &mut self.inner {
            return (inner.request_layout(window, cx), handle);
        }
        let (layout_id, ()) = if let Some(style) = self.text_style.clone() {
            window.with_text_style(Some(style), |window| {
                self.styled_text
                    .request_layout(global_id, inspector_id, window, cx)
            })
        } else {
            self.styled_text
                .request_layout(global_id, inspector_id, window, cx)
        };
        (layout_id, handle)
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        handle: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        // LIMUSIC: the hitbox goes under an inner element's own, so its links keep their pointer.
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        match &mut self.inner {
            Some((inner, _)) => {
                inner.prepaint(window, cx);
            }
            None => {
                self.styled_text
                    .prepaint(global_id, inspector_id, bounds, &mut (), window, cx)
            }
        }
        // LIMUSIC: in paint order, as a `TextView`: with no order of its own, every text in the
        // window joined a selection across two of them.
        let registration = TextSelectionRegistration::new(hitbox.clone(), bounds)
            .in_paint_order()
            .with_text_bounds(vec![bounds])
            .with_rendered_element(handle, window, cx);
        handle.register(registration, window, cx);
        hitbox
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        handle: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = match &self.inner {
            Some((_, layout)) => layout.clone(),
            None => self.styled_text.layout().clone(),
        };
        // LIMUSIC: text cut to its box is selected as it is drawn.
        let run = if layout.len() == self.text.len() {
            TextSelectionRun::new(self.text.clone(), layout.clone(), bounds)
        } else {
            TextSelectionRun::new(layout.text(), layout.clone(), bounds).cut_from(self.text.clone())
        };
        let copy_text_before = handle.projected_copy_text(cx);
        let projection = handle.update_runs(
            &[run.with_document_order(self.document_order)],
            cx,
        );
        if copy_text_before != handle.projected_copy_text(cx) {
            window.refresh();
        }
        // LIMUSIC: see `press_on_text`.
        let hitbox = hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase.bubble() && event.button == MouseButton::Left && hitbox.is_hovered(window) {
                press_on_text(event, window, cx);
            }
        });
        let color = self
            .selection_color
            .unwrap_or_else(|| crate::Theme::global(cx).tokens.colors.selection);
        for range in projection.ranges().iter().flatten().cloned() {
            Self::paint_selection(&layout, range, color, window);
        }
        if let Some((inner, _)) = &mut self.inner {
            inner.paint(window, cx);
            return;
        }
        self.styled_text.paint(
            global_id,
            inspector_id,
            bounds,
            &mut (),
            &mut (),
            window,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui::{
        Bounds, Context, IntoElement, Modifiers, MouseButton, ParentElement as _, Render,
        Styled as _, TestAppContext, Window, div, point, px,
    };

    use super::SelectableText;
    use crate::{TextSelection, TextSelectionHandle, TextSelectionLayer};

    struct SelectableTextTestView;

    impl Render for SelectableTextTestView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(TextSelectionLayer).child(
                div()
                    .w(px(240.))
                    .h(px(32.))
                    .child(SelectableText::new("local", "alpha beta")),
            )
        }
    }

    #[gpui::test]
    fn explicit_handle_constructor_preserves_document_contract(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let handle = TextSelectionHandle::new("alpha beta", cx);
            let _ = SelectableText::with_handle("plain", handle, "alpha beta").document_order(42);
        });
    }

    #[gpui::test]
    fn local_handle_participates_in_window_selection(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| SelectableTextTestView);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        cx.simulate_mouse_down(
            gpui::point(px(1.), px(12.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.simulate_mouse_move(
            gpui::point(px(220.), px(12.)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        cx.simulate_mouse_up(
            gpui::point(px(220.), px(12.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            assert_eq!(TextSelection::selected_text(window, cx), "alpha beta");
        });
    }

    /// LIMUSIC: names side by side, a title too long for its box, and blank room under them.
    struct NamesTestView;

    impl Render for NamesTestView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let inner = gpui::StyledText::new("body");
            let layout = inner.layout().clone();
            div()
                .size_full()
                .child(TextSelectionLayer)
                .child(
                    div()
                        .flex()
                        .h(px(30.))
                        .child(div().flex_none().child(SelectableText::new("a", "Mara")))
                        .child(div().flex_none().child(SelectableText::new("and", " & ")))
                        .child(div().flex_none().child(SelectableText::new("b", "Tobin"))),
                )
                .child(
                    div()
                        .w(px(80.))
                        .h(px(30.))
                        .truncate()
                        .child(SelectableText::new("long", "A title far too long for its box")),
                )
                .child(
                    div()
                        .h(px(30.))
                        .child(SelectableText::over("over", "body", layout, inner)),
                )
        }
    }

    #[gpui::test]
    fn names_cut_text_and_inner_elements_copy_whole(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| NamesTestView);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let mut drag = |from: (f32, f32), to: (f32, f32)| {
            let at = |p: (f32, f32)| gpui::point(px(p.0), px(p.1));
            let held = Some(MouseButton::Left);
            cx.simulate_mouse_down(at(from), MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(at(to), held, Modifiers::default());
            cx.simulate_mouse_up(at(to), MouseButton::Left, Modifiers::default());
            cx.update(|window, cx| {
                let _ = window.draw(cx);
                TextSelection::selected_text(window, cx)
            })
        };
        assert_eq!(drag((1., 10.), (600., 10.)), "Mara & Tobin");
        assert_eq!(drag((1., 40.), (79., 40.)), "A title far too long for its box");
        assert_eq!(drag((1., 70.), (300., 70.)), "body");
        assert_eq!(drag((1., 200.), (300., 10.)), "", "a press off the text");
    }

    struct CopyCallbackTestView {
        handle: TextSelectionHandle,
    }

    impl Render for CopyCallbackTestView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(TextSelectionLayer)
                .child(SelectableText::new("local", "alpha beta"))
                .child(SelectableText::with_handle(
                    "custom",
                    self.handle.clone(),
                    "gamma",
                ))
        }
    }

    #[gpui::test]
    fn paint_does_not_resolve_window_selected_text(cx: &mut TestAppContext) {
        let copies = Rc::new(Cell::new(0));
        let handle = cx.update(|cx| {
            let handle = TextSelectionHandle::new("gamma", cx);
            let copies = copies.clone();
            handle.copy_with(
                move |_| {
                    copies.set(copies.get() + 1);
                    "gamma".into()
                },
                cx,
            );
            handle.set_local_selection(true, cx);
            handle
        });
        let (_, cx) = cx.add_window_view(|_, _| CopyCallbackTestView { handle });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        copies.set(0);

        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        assert_eq!(copies.get(), 0);
    }
}
