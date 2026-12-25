//! Tests of the room a list keeps at its end (`fast::list_tail`). They come from
//! Zui, with those of what is different here at the bottom.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::{
    self as gpui, AnyElement, AppContext as _, Context, Entity, FollowMode,
    InteractiveElement as _, IntoElement, ListAlignment, ListOffset, ListState, ParentElement as _,
    Pixels, Render, Styled as _, TestAppContext, VisualTestContext, Window, div, list, point, px,
    size,
};

/// A list of 100px-wide items whose heights the test controls.
struct SizedItems {
    state: ListState,
    heights: Rc<RefCell<Vec<f32>>>,
    rendered: Rc<Cell<usize>>,
}

impl Render for SizedItems {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (heights, rendered) = (self.heights.clone(), self.rendered.clone());
        list(self.state.clone(), move |index, _, _| {
            rendered.set(rendered.get() + 1);
            div()
                .h(px(heights.borrow()[index]))
                .w_full()
                .into_any_element()
        })
        .w_full()
        .h_full()
    }
}

struct Items {
    state: ListState,
    heights: Rc<RefCell<Vec<f32>>>,
    rendered: Rc<Cell<usize>>,
    view: Entity<SizedItems>,
}

fn sized_items(cx: &mut VisualTestContext, heights: Vec<f32>, overdraw: f32) -> Items {
    let state = ListState::new(heights.len(), ListAlignment::Top, px(overdraw));
    let heights = Rc::new(RefCell::new(heights));
    let rendered = Rc::new(Cell::new(0));
    let view = cx.update(|_, cx| {
        cx.new(|_| SizedItems {
            state: state.clone(),
            heights: heights.clone(),
            rendered: rendered.clone(),
        })
    });
    Items {
        state,
        heights,
        rendered,
        view,
    }
}

impl Items {
    fn draw(&self, cx: &mut VisualTestContext, height: f32) {
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(height)), |_, _| {
            self.view.clone().into_any_element()
        });
    }

    fn top(&self, ix: usize) -> Pixels {
        self.state.bounds_for_item(ix).unwrap().top()
    }

    fn height(&self, ix: usize) -> Pixels {
        self.state.bounds_for_item(ix).unwrap().size.height
    }
}

#[gpui::test]
fn lets_an_item_scroll_to_the_inset(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    // 150px of content in a 200px viewport cannot scroll at all on its own.
    let items = sized_items(cx, vec![30.; 5], 200.);
    let state = &items.state;
    state.set_tail_reservation(Some((3, px(20.))));
    state.scroll_to_end();
    items.draw(cx, 200.);

    // Items 3 and 4 (60px) are extended to span 200 - 20 = 180px, so item 3 can be
    // scrolled up to 20px below the top of the viewport, and no further.
    assert_eq!(items.top(3), px(20.));
    assert_eq!(items.height(4), px(150.));
    assert_eq!(state.offset_for_item(5), px(270.));
    assert_eq!(state.max_offset_for_scrollbar().y, px(70.));

    state.set_tail_reservation(None);
    items.draw(cx, 200.);
    assert_eq!(state.offset_for_item(5), px(150.));
    assert_eq!(items.height(4), px(30.));
    assert_eq!(state.max_offset_for_scrollbar().y, px(0.));
    assert_eq!(items.top(3), px(90.));
}

#[gpui::test]
fn growing_and_appended_items_take_its_space(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let items = sized_items(cx, vec![30.; 5], 200.);
    let state = &items.state;
    state.set_tail_reservation(Some((3, px(20.))));
    state.scroll_to_end();
    items.draw(cx, 200.);
    assert_eq!(items.top(3), px(20.));

    // The last item grows: the space shrinks in the same layout, so the item kept
    // near the top stays put and the content is as tall as it was.
    items.heights.borrow_mut()[4] = 70.;
    state.remeasure_items(4..5);
    items.draw(cx, 200.);
    assert_eq!(items.top(3), px(20.));
    assert_eq!(state.offset_for_item(5), px(270.));
    assert_eq!(items.height(4), px(150.));

    // The last item shrinks again: the space takes that too.
    items.heights.borrow_mut()[4] = 10.;
    state.remeasure_items(4..5);
    items.draw(cx, 200.);
    assert_eq!(items.top(3), px(20.));
    assert_eq!(state.offset_for_item(5), px(270.));

    // Appended items take theirs from it as well.
    items.heights.borrow_mut().extend([40., 40.]);
    state.splice(5..5, 2);
    items.draw(cx, 200.);
    assert_eq!(items.top(3), px(20.));
    assert_eq!(state.offset_for_item(7), px(270.));
    assert_eq!(items.height(6), px(100.));

    // Once the items fill the viewport themselves, nothing is added.
    items.heights.borrow_mut()[6] = 200.;
    state.remeasure_items(6..7);
    items.draw(cx, 200.);
    assert_eq!(items.height(6), px(200.));
    assert_eq!(state.offset_for_item(7), px(370.));
}

#[gpui::test]
fn follows_the_viewport_as_it_resizes(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let items = sized_items(cx, vec![30.; 5], 200.);
    let state = &items.state;
    state.set_tail_reservation(Some((3, px(20.))));
    state.scroll_to_end();
    for height in [200., 300., 120., 250.] {
        items.draw(cx, height);
        // The content never ends short of the viewport, nor leaves more room to
        // scroll into.
        assert_eq!(state.viewport_bounds().size.height, px(height));
        assert_eq!(state.max_offset_for_scrollbar().y, px(70.));
        assert_eq!(items.top(3), px(20.));
    }
}

#[gpui::test]
fn does_not_take_unknown_heights_for_empty(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let items = sized_items(cx, vec![30.; 100], 0.);
    let state = &items.state;
    state.set_tail_reservation(Some((0, px(0.))));
    state.reset(100);
    state.scroll_to(ListOffset {
        item_ix: 99,
        offset_in_item: px(0.),
    });
    items.draw(cx, 200.);

    // A jump straight to the end leaves most items before it unmeasured. Taking
    // them for empty would extend the last item by nearly a viewport.
    assert_eq!(
        state.offset_for_item(100) - state.offset_for_item(99),
        px(30.)
    );
}

/// The last item, in the overdraw and measured, is not laid out again for its
/// space to be worked out: what it was given is told apart from its own height.
#[gpui::test]
fn an_item_out_of_view_keeps_its_own_height(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let items = sized_items(cx, vec![30., 30., 30., 100., 30.], 500.);
    let state = &items.state;
    state.set_tail_reservation(Some((3, px(20.))));
    items.draw(cx, 150.);
    assert_eq!(state.offset_for_item(5), px(220.), "130 the items' own");
    items.rendered.set(0);
    // Item 4 begins past the viewport, 190px down.
    for (height, total) in [(180., 250.), (150., 220.), (120., 220.), (180., 250.)] {
        items.draw(cx, height);
        assert_eq!(state.offset_for_item(5), px(total), "in {height}");
    }
    assert!(
        items.rendered.get() <= 4 * 4,
        "the last item stays as it is"
    );
}

/// Followed to its end, the list rests where the reservation puts it, whatever is
/// measured anew: a width change forgets every height, or keeps it as a hint.
#[gpui::test]
fn holds_as_every_item_is_measured_again(cx: &mut TestAppContext) {
    for all in [false, true] {
        let cx = cx.add_empty_window();
        let mut items = sized_items(cx, vec![30.; 5], 200.);
        if all {
            items.state = items.state.clone().measure_all();
        }
        let state = &items.state;
        state.set_follow_mode(FollowMode::Tail);
        state.set_tail_reservation(Some((3, px(20.))));
        for width in [100., 80., 120., 60.] {
            for _ in 0..3 {
                cx.draw(point(px(0.), px(0.)), size(px(width), px(200.)), |_, _| {
                    items.view.clone().into_any_element()
                });
                assert_eq!(state.offset_for_item(5), px(270.), "all: {all}");
                assert_eq!(items.top(3), px(20.), "all: {all}, {width} wide");
            }
        }
        state.remeasure();
        items.draw(cx, 200.);
        assert_eq!(state.offset_for_item(5), px(270.), "all: {all}, remeasured");
        assert_eq!(items.top(3), px(20.));
        state.reset(5);
        state.set_follow_mode(FollowMode::Tail);
        items.draw(cx, 200.);
        assert_eq!(state.offset_for_item(5), px(270.), "all: {all}, reset");
    }
}

/// A view that shows where an item is, beside the list.
struct Reader(ListState, Rc<Cell<Pixels>>);

impl Render for Reader {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.1.set(self.0.offset_for_item(5));
        div()
    }
}

struct Beside {
    reader: Entity<Reader>,
    list: Entity<SizedItems>,
}

impl Render for Beside {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let children: [AnyElement; 2] = [
            div()
                .h(px(200.))
                .w_full()
                .child(self.list.clone())
                .into_any_element(),
            self.reader.clone().into_any_element(),
        ];
        div().id("beside").size_full().children(children)
    }
}

/// A view kept from the last frame is drawn again as the reservation moves what it
/// read.
#[gpui::test]
fn a_view_that_read_an_offset_sees_the_reservation_change(cx: &mut TestAppContext) {
    let read = Rc::new(Cell::new(px(0.)));
    let state = ListState::new(5, ListAlignment::Top, px(0.));
    let (_, cx) = cx.add_window_view(|_, cx| Beside {
        reader: cx.new(|_| Reader(state.clone(), read.clone())),
        list: cx.new(|_| SizedItems {
            state: state.clone(),
            heights: Rc::new(RefCell::new(vec![30.; 5])),
            rendered: Rc::default(),
        }),
    });
    // Read before the list measured its items, the first time; what a list measures
    // as it is laid out draws nothing again.
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(read.get(), px(150.));
    state.set_tail_reservation(Some((3, px(20.))));
    read.set(px(0.));
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert_eq!(
        read.get(),
        px(150.),
        "drawn again, before the list was laid out"
    );
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(read.get(), px(270.));
}
