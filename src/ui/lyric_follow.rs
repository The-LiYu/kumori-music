//! Animate just the lyrics column in the live window. The lyrics sheet's
//! own entrance overlay and the page beneath it are not part of this motion.

use super::*;

#[path = "lyric_scroll.rs"]
pub(super) mod curve;
use curve::{Sample, Tween};

pub(in crate::ui) const TIMER: usize = 10;

struct Scroll {
    owner: HWND,
    clock: page_transition::SceneClock,
    started: Instant,
    tween: Tween,
    frame: Sample,
}

thread_local! {
    static SCROLL: RefCell<Option<Scroll>> = const { RefCell::new(None) };
}

pub(super) fn offset() -> i32 {
    SCROLL.with_borrow(|slot| slot.as_ref().map_or(0, |scroll| scroll.frame.offset))
}

pub(super) fn timer_handle() -> Option<HANDLE> {
    SCROLL.with_borrow(|slot| slot.as_ref().and_then(|scroll| scroll.clock.handle()))
}

pub(in crate::ui) unsafe fn settle(owner: HWND) {
    let old = SCROLL.with_borrow_mut(Option::take);
    if let Some(scroll) = old {
        KillTimer(scroll.owner, TIMER);
        if scroll.owner == owner && scroll.frame.offset != 0 {
            pages::invalidate_lyrics_column(owner);
        }
    }
}

pub(super) unsafe fn start(owner: HWND, delta: i32, size: SIZE, duration: Duration) {
    if delta == 0 {
        settle(owner);
        return;
    }
    let previous = SCROLL.with_borrow_mut(Option::take);
    let (clock, velocity) = match previous {
        Some(old) if old.owner == owner => (old.clock, old.frame.velocity),
        _ => (page_transition::SceneClock::new(owner, size), 0.0),
    };
    let tween = Tween::new(delta, velocity, duration);
    let mut next = Scroll {
        owner,
        clock,
        started: Instant::now(),
        frame: tween.at(Duration::ZERO),
        tween,
    };
    if next.clock.arm(owner, TIMER) {
        SCROLL.replace(Some(next));
    } else {
        KillTimer(owner, TIMER);
    }
}

pub(in crate::ui) unsafe fn tick(owner: HWND) {
    let Some(mut scroll) = SCROLL.with_borrow_mut(Option::take) else {
        return;
    };
    if scroll.owner != owner
        || !VISUAL.with_borrow(|state| state.layout.lyrics)
        || !client_motion_enabled()
        || IsWindowVisible(owner) == 0
        || IsIconic(owner) != 0
    {
        KillTimer(scroll.owner, TIMER);
        if scroll.owner == owner {
            pages::invalidate_lyrics_column(owner);
        }
        return;
    }
    let elapsed = scroll.started.elapsed();
    let next = scroll.tween.at(elapsed);
    let dirty = next.offset != scroll.frame.offset;
    scroll.frame = next;
    if elapsed < scroll.tween.duration() && scroll.clock.arm(owner, TIMER) {
        SCROLL.replace(Some(scroll));
        if dirty {
            pages::invalidate_lyrics_column(owner);
        }
    } else {
        KillTimer(owner, TIMER);
        pages::invalidate_lyrics_column(owner);
    }
}
