//! Where the caret of a text field was painted, for the window of an input method, which stands beside it.
use gpui::prelude::*;
use gpui::{Bounds, Pixels, Point, SharedString, StyledText, Window, WindowId, canvas, div, point, px, size};
use std::cell::RefCell;

thread_local! {
    static PAINTED: RefCell<Vec<(WindowId, Bounds<Pixels>)>> = const { RefCell::new(vec![]) };
}
/// More fields than can be typed in at once.
const MOST: usize = 32;

fn note(all: &mut Vec<(WindowId, Bounds<Pixels>)>, window: WindowId, at: Bounds<Pixels>) {
    if all.len() == MOST {
        all.remove(0);
    }
    all.push((window, at));
}
fn inside(all: &[(WindowId, Bounds<Pixels>)], window: WindowId, view: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
    all.iter().rev().find(|(w, at)| *w == window && view.contains(&at.origin)).map(|(_, at)| *at)
}
fn forget_inside(all: &mut Vec<(WindowId, Bounds<Pixels>)>, window: WindowId, view: Bounds<Pixels>) {
    all.retain(|(w, at)| *w != window || !view.contains(&at.origin));
}
fn painted(window: &Window, at: Point<Pixels>, height: Pixels) {
    let at = Bounds::new(at, size(px(1.), height));
    PAINTED.with_borrow_mut(|all| note(all, window.window_handle().window_id(), at));
}

/// A view is painted anew: what was noted in it is no longer there. Comes before its fields.
pub(crate) fn begin(window: &Window, view: Bounds<Pixels>) {
    PAINTED.with_borrow_mut(|all| forget_inside(all, window.window_handle().window_id(), view));
}
/// The caret in this view, or its corner when no field of it has one.
pub(crate) fn within(window: &Window, view: Bounds<Pixels>) -> Bounds<Pixels> {
    PAINTED.with_borrow(|all| inside(all, window.window_handle().window_id(), view)).unwrap_or(Bounds::new(view.origin, size(px(1.), px(18.))))
}

/// This text, with its caret before the byte `caret`.
pub(crate) fn text(shown: impl Into<SharedString>, caret: usize) -> gpui::Div {
    let shown = StyledText::new(shown);
    let layout = shown.layout().clone();
    let mark = move |view: Bounds<Pixels>, _: (), window: &mut Window, _: &mut gpui::App| {
        // Text that was cut off has no place for what is behind the cut.
        let at = layout.position_for_index(caret.min(layout.len())).unwrap_or(point(view.right(), view.top()));
        painted(window, point(at.x.min(view.right()), at.y), layout.line_height());
    };
    div().relative().min_w_0().child(shown).child(canvas(|_, _, _| {}, mark).absolute().size_full())
}
/// Goes into a caret that is an element of its own.
pub(crate) fn mark() -> impl IntoElement {
    canvas(|_, _, _| {}, |at, _, window, _| painted(window, at.origin, at.size.height)).absolute().size_full()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn area(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }
    #[test]
    fn each_view_has_the_caret_painted_last_in_it() {
        let (one, two) = (WindowId::from(1), WindowId::from(2));
        let (left, right) = (area(0., 0., 100., 100.), area(100., 0., 100., 100.));
        let mut all = vec![];
        note(&mut all, one, area(10., 10., 1., 18.));
        note(&mut all, one, area(110., 20., 1., 20.));
        note(&mut all, two, area(30., 30., 1., 18.));
        assert_eq!(inside(&all, one, left), Some(area(10., 10., 1., 18.)));
        assert_eq!(inside(&all, one, right), Some(area(110., 20., 1., 20.)));
        assert_eq!(inside(&all, two, right), None);
        note(&mut all, one, area(40., 10., 1., 18.));
        assert_eq!(inside(&all, one, left), Some(area(40., 10., 1., 18.)));
        // Painting the left one again leaves the others.
        forget_inside(&mut all, one, left);
        assert_eq!((inside(&all, one, left), all.len()), (None, 2));
        for x in 0..99 {
            note(&mut all, one, area(x as f32, 0., 1., 18.));
        }
        assert_eq!((all.len(), inside(&all, one, left)), (MOST, Some(area(98., 0., 1., 18.))));
    }
}
