//! Room kept at a list's end, and where an item is in its content.
//!
//! A chat brings the message just sent to the top of its viewport and leaves the
//! room under it to the answer. A list cannot be scrolled past its last item, so
//! while the answer is short the message could not rest there.
//! [`ListState::set_tail_reservation`] makes the items from one on span at least
//! the viewport, less an inset, with trailing space in the last item's box.
//!
//! The space is worked out from the items' own heights while the list lays them
//! out, before the scroll position is clamped and before anything is painted
//! ([`reserve`]): items that grow, or are appended, take their height from it in
//! the same frame, so neither the position nor the content's height moves.
//!
//! The last item's height in the list's tree includes the space, and
//! [`TailReservation::extra`] says how much of it is space: it is always what
//! that height, measured or a hint, was given. An item measured anew has none
//! ([`note_measured`]), and what replaces the items or the reservation takes it
//! away first ([`release`]).
//!
//! The list calls in here from hooks in `elements/list.rs`. The API, and the
//! tests at the bottom, come from Zui, where the last item is laid out again in
//! every frame instead of its space being told apart from its height: here a
//! scroll layer may show the item without the list laying it out.

use std::collections::VecDeque;

use sum_tree::{Bias, SumTree};

use crate::{Count, ItemLayout, ListItem, ListItemSummary, ListState, Pixels, StateInner, px};

/// The room a list keeps at its end, held by the list's state.
#[derive(Default)]
pub(crate) struct TailReservation {
    /// The first item it counts from, and how much shorter than the viewport the
    /// items from it on may be.
    reserved: Option<(usize, Pixels)>,
    /// How much of the last item's height is space added for it.
    extra: Pixels,
}

impl ListState {
    /// Reserves space after the last item so that the items from `start` through
    /// the end span at least the viewport's height less `inset`, given as
    /// `Some((start, inset))`; `None` takes the reservation away.
    ///
    /// The item `start` can then be scrolled to `inset` below the top of the
    /// viewport even while it and the items after it are shorter than that. The
    /// space is trailing space in the last item's box, worked out in every layout
    /// that reaches it: items that grow or are appended take theirs from it in
    /// the same frame. No other item is rendered for it, and items whose height
    /// is unknown are never taken for empty.
    pub fn set_tail_reservation(&self, reservation: Option<(usize, Pixels)>) {
        let state = &mut *self.0.borrow_mut();
        if state.fast_tail.reserved == reservation {
            return;
        }
        crate::fast::dependencies::StateVersion::bump(&state.version);
        release(state);
        state.fast_tail.reserved = reservation;
    }

    /// The distance from the top of the list's content to the top of the item at
    /// `ix`, from the heights of the items before it, measured or hinted. An item
    /// whose height is unknown counts for nothing. The item count gives the
    /// height of the whole content.
    pub fn offset_for_item(&self, ix: usize) -> Pixels {
        let state = self.0.borrow();
        crate::fast::layers::invalidate::note_offset_read(&state.version);
        let mut cursor = state.items.cursor::<ListItemSummary>(());
        cursor
            .summary::<_, ListItemSummary>(&Count(ix), Bias::Right)
            .height
    }
}

/// Called before the list's items are replaced: takes the space away from the
/// last item, which keeps the height it had without it as a hint.
pub(crate) fn release(state: &mut StateInner) {
    let extra = std::mem::take(&mut state.fast_tail.extra);
    let count = state.items.summary().count;
    if extra == px(0.) || count == 0 {
        return;
    }
    let mut cursor = state.items.cursor::<Count>(());
    let mut items = cursor.slice(&Count(count - 1), Bias::Right);
    if let Some(item) = cursor.item() {
        let size_hint = item.size_hint().map(|mut size| {
            size.height = (size.height - extra).max(px(0.));
            size
        });
        items.push(
            ListItem::Unmeasured {
                size_hint,
                focus_handle: item.focus_handle(),
            },
            (),
        );
    }
    drop(cursor);
    state.items = items;
}

/// Called where the items are all made anew: none has any space.
pub(crate) fn forget(state: &mut StateInner) {
    state.fast_tail.extra = px(0.);
}

/// Called where the item at `ix` was laid out and its height measured: if it is
/// the last one, that height has no space in it.
pub(crate) fn note_measured(state: &mut StateInner, ix: usize) {
    if ix + 1 == state.items.summary().count {
        forget(state);
    }
}

/// Called where a list measured every item it had not: `old_items` are the items
/// before it did.
pub(crate) fn note_all_measured(state: &mut StateInner, old_items: &SumTree<ListItem>) {
    if old_items.last().is_some_and(|last| last.size().is_none()) {
        forget(state);
    }
}

/// Called once the list measured the items from `measured_start` on: when they
/// reach the last one, gives it the space the reservation asks for, in place of
/// what it had. Returns how much taller the items became.
pub(crate) fn reserve(
    state: &mut StateInner,
    old_items: &SumTree<ListItem>,
    measured_start: usize,
    measured: &mut VecDeque<ListItem>,
    layouts: &mut VecDeque<ItemLayout>,
    viewport_height: Pixels,
) -> Pixels {
    let Some((start, inset)) = state.fast_tail.reserved else {
        return px(0.);
    };
    let count = old_items.summary().count;
    if measured.is_empty() || measured_start + measured.len() != count || start >= count {
        return px(0.);
    }
    let mut cursor = old_items.cursor::<ListItemSummary>(());
    cursor.seek(&Count(start), Bias::Right);
    let earlier: ListItemSummary = cursor.summary(&Count(measured_start.max(start)), Bias::Right);
    // After a jump over items never measured: the layout walks back over them
    // until they fill the viewport. Taking them for empty would leave a gap.
    if earlier.has_unknown_height {
        return px(0.);
    }
    let spanned = measured
        .iter()
        .skip(start.saturating_sub(measured_start))
        .filter_map(ListItem::size_hint)
        .fold(earlier.height, |height, size| height + size.height);
    let had = state.fast_tail.extra;
    let natural = spanned - had;
    let extra = (viewport_height - inset - natural).max(px(0.));
    let grown = extra - had;
    if grown == px(0.) {
        return px(0.);
    }
    match measured.back_mut() {
        Some(ListItem::Measured { size, .. }) => size.height += grown,
        // Not ready to be measured: its height is a hint, and no space goes on it.
        _ => return px(0.),
    }
    if let Some(layout) = layouts.back_mut()
        && layout.index + 1 == count
    {
        layout.size.height += grown;
    }
    state.fast_tail.extra = extra;
    grown
}
