//! Presentation-only state for the Together Listen entry. The encrypted room
//! stays authoritative for membership, roles, chat, and the request queue.

use std::time::{Duration, Instant};

const REVIEW_ACK_WAIT: Duration = Duration::from_secs(3);

/// A local, deferred command token. Identifiers are unique within a room,
/// not across rooms. The ownership epoch also changes on every hand-off.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Review {
    pub(super) room: u64,
    pub(super) epoch: u64,
    pub(super) request_id: u64,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Input {
    /// Fresh generation from the main window for each attached LanSession.
    pub(super) room: u64,
    /// Positive member ID from a connected snapshot (zero while connecting).
    pub(super) self_id: u64,
    /// Present only while authenticated as the current host.
    pub(super) host_epoch: Option<u64>,
    /// True when the chat is actually in view (foreground, chat visible);
    /// callers can leave it false while the chat is scrolled away from newest.
    pub(super) chat_readable: bool,
    /// Main app foreground/unminimized, usable popup anchor, and room review
    /// controls not already in view. Include the owned popup when activating it.
    pub(super) may_popup: bool,
    pub(super) now: Instant,
}

#[derive(Default)]
pub(super) struct State {
    identity: Option<(u64, u64)>,
    seen_message: u64,
    unread: bool,
    host_epoch: Option<u64>,
    may_popup: bool,
    current: Vec<u64>,
    dismissed: Vec<u64>,
    submitted: Option<(Review, Instant)>,
}

impl State {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn update(
        &mut self,
        input: Input,
        messages: impl IntoIterator<Item = (u64, u64)>,
        request_ids: impl IntoIterator<Item = u64>,
    ) {
        if input.room == 0 || input.self_id == 0 {
            self.clear();
            return;
        }

        let identity = (input.room, input.self_id);
        let initial = self.identity != Some(identity);
        if initial {
            self.clear();
            self.identity = Some(identity);
            // Chat, membership and request IDs share a monotonic allocator.
            // Messages which precede the recipient's join cannot be new.
            self.seen_message = input.self_id;
        }

        // The complete chat tail may be cached or truncated. Base every item's
        // newness on the previous watermark, not its order within the snapshot.
        let before = self.seen_message;
        let mut new_from_peer = false;
        for (id, sender) in messages {
            if id > before {
                self.seen_message = self.seen_message.max(id);
                new_from_peer |= sender != 0 && sender != input.self_id;
            }
        }
        self.unread = !input.chat_readable && (self.unread || (!initial && new_from_peer));

        let epoch = input.host_epoch.filter(|&v| v != 0);
        if self.host_epoch != epoch {
            self.dismissed.clear();
            self.submitted = None;
            self.host_epoch = epoch;
        }
        self.may_popup = input.may_popup && !input.chat_readable;
        self.current.clear();
        if epoch.is_none() {
            return;
        }

        // Consume the authoritative list in arrival order. A dismissal is only
        // local, so it is kept while that request still exists in this epoch.
        for id in request_ids {
            if id != 0 && !self.current.contains(&id) {
                self.current.push(id);
            }
        }
        self.dismissed.retain(|id| self.current.contains(id));

        if self.submitted.is_some_and(|(review, sent)| {
            !self.current.contains(&review.request_id)
                || input.now.saturating_duration_since(sent) >= REVIEW_ACK_WAIT
        }) {
            // Reflected removal is an acknowledgement. If the command was
            // dropped, expose the request again after a short wait; never
            // automatically resend it (a full approved queue can reject it).
            self.submitted = None;
        }
    }

    pub(super) fn unread(&self) -> bool {
        self.unread
    }

    pub(super) fn popup(&self) -> Option<Review> {
        if !self.may_popup || self.submitted.is_some() {
            return None;
        }
        let (room, _) = self.identity?;
        let epoch = self.host_epoch?;
        let request_id = self
            .current
            .iter()
            .copied()
            .find(|id| !self.dismissed.contains(id))?;
        Some(Review {
            room,
            epoch,
            request_id,
        })
    }

    /// Compare with the exact currently actionable toast. The caller must
    /// refresh from the current LanSession on click and pass review.epoch to
    /// the room command path so the worker can validate it again.
    pub(super) fn authorizes(&self, review: Review) -> bool {
        self.popup() == Some(review)
    }

    /// Hide this popup without resolving the request on the server. It remains
    /// actionable in the full room and the next request can show a popup.
    pub(super) fn dismiss(&mut self, review: Review) -> bool {
        if !self.authorizes(review) {
            return false;
        }
        self.dismissed.push(review.request_id);
        true
    }

    /// Mark an action as in flight only after it was successfully enqueued.
    /// This eliminates repeated clicks without misreporting approval/rejection.
    pub(super) fn submitted(&mut self, review: Review, now: Instant) -> bool {
        if !self.authorizes(review) {
            return false;
        }
        self.submitted = Some((review, now));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(now: Instant) -> Input {
        Input {
            room: 1,
            self_id: 3,
            host_epoch: Some(1),
            chat_readable: false,
            may_popup: true,
            now,
        }
    }

    #[test]
    fn initial_history_and_own_messages_do_not_show_badge_and_repeat_does_not_relatch() {
        let mut state = State::default();
        let mut i = input(Instant::now());
        state.update(i, [(2, 1), (8, 4)], []);
        assert!(!state.unread());
        state.update(i, [(8, 4), (9, 3)], []);
        assert!(!state.unread());
        // Even in a reordered tail, a higher own message must not hide a new peer.
        state.update(i, [(13, 3), (11, 1)], []);
        assert!(state.unread());
        i.chat_readable = true;
        state.update(i, [(11, 1), (13, 3)], []);
        assert!(!state.unread());
        i.chat_readable = false;
        state.update(i, [(11, 1), (13, 3)], []);
        assert!(!state.unread());
    }

    #[test]
    fn unread_survives_bounded_history_and_inactive_room_until_actually_visible() {
        let mut state = State::default();
        let mut i = input(Instant::now());
        i.may_popup = false;
        state.update(i, [], []);
        state.update(i, [(6, 1)], []);
        assert!(state.unread());
        state.update(i, [(52, 3)], []);
        state.update(i, [], []);
        assert!(state.unread());
        i.chat_readable = true;
        state.update(i, [(56, 1)], []);
        assert!(!state.unread());
        i.chat_readable = false;
        state.update(i, [(56, 1), (64, 1)], []);
        assert!(state.unread());
    }

    #[test]
    fn dismiss_is_not_a_decision_and_does_not_repeat_or_hide_the_next_request() {
        let mut state = State::default();
        let i = input(Instant::now());
        state.update(i, [], [8, 12, 12]);
        let first = state.popup().unwrap();
        assert_eq!(first.request_id, 8);
        assert!(state.dismiss(first));
        assert!(!state.authorizes(first));
        assert!(!state.dismiss(first));
        state.update(i, [], [8, 12]);
        assert_eq!(state.popup().unwrap().request_id, 12);
        assert!(!state.submitted(first, i.now));
        assert!(state.dismiss(state.popup().unwrap()));
        state.update(i, [], [8, 12]);
        assert!(state.popup().is_none());
    }

    #[test]
    fn suppression_by_focus_leaves_pending_review_intact_without_showing_stale_actions() {
        let mut state = State::default();
        let mut i = input(Instant::now());
        state.update(i, [], [7]);
        let review = state.popup().unwrap();
        i.may_popup = false;
        state.update(i, [], [7]);
        assert!(!state.authorizes(review));
        i.may_popup = true;
        i.chat_readable = true;
        state.update(i, [], [7]);
        assert!(state.popup().is_none());
        i.chat_readable = false;
        state.update(i, [], [7]);
        assert_eq!(state.popup(), Some(review));
    }

    #[test]
    fn successful_submission_blocks_double_click_until_reflected_or_timed_out() {
        let mut state = State::default();
        let mut i = input(Instant::now());
        state.update(i, [], [8, 9]);
        let first = state.popup().unwrap();
        assert!(state.submitted(first, i.now));
        assert!(!state.submitted(first, i.now));
        state.update(i, [], [8, 9]);
        assert!(state.popup().is_none());
        state.update(i, [], [9]);
        let second = state.popup().unwrap();
        assert_eq!(second.request_id, 9);
        assert!(state.submitted(second, i.now));
        i.now += REVIEW_ACK_WAIT;
        state.update(i, [], [9]);
        assert_eq!(state.popup(), Some(second));
    }

    #[test]
    fn handoff_including_a_fast_round_trip_invalidates_tokens_and_keeps_unread() {
        let mut state = State::default();
        let mut i = input(Instant::now());
        state.update(i, [], [8]);
        let before = state.popup().unwrap();
        state.update(i, [(10, 1)], [8]);
        assert!(state.unread());
        assert!(state.dismiss(before));
        i.host_epoch = None;
        state.update(i, [(10, 1)], [8, 12]);
        assert!(!state.authorizes(before));
        assert!(state.popup().is_none());
        i.host_epoch = Some(3);
        state.update(i, [(10, 1)], [8, 12]);
        let regained = state.popup().unwrap();
        assert_eq!(regained.epoch, 3);
        assert_eq!(regained.request_id, before.request_id);
        assert!(!state.authorizes(before));
        assert!(state.unread());

        i.host_epoch = Some(5); // Both intervening changes occurred between polls.
        state.update(i, [(10, 1)], [8, 12]);
        assert!(!state.authorizes(regained));
        assert_eq!(state.popup().unwrap().epoch, 5);
    }

    #[test]
    fn room_switch_or_disconnect_resets_chat_and_grant_even_with_reused_wire_ids() {
        let mut state = State::default();
        let mut i = input(Instant::now());
        state.update(i, [], [8]);
        let old = state.popup().unwrap();
        state.update(i, [(11, 1)], [8]);
        assert!(state.unread());
        state.clear(); // Leave; hiding the room must not call this.
        assert!(!state.unread());
        assert!(state.popup().is_none());
        i.room = 2;
        state.update(i, [(11, 1)], [8]);
        assert!(!state.unread());
        assert!(!state.authorizes(old));
        assert_eq!(state.popup().unwrap().room, 2);
        i.self_id = 0; // Connecting or disconnected; stale fields cannot revive a toast.
        state.update(i, [(19, 1)], [8]);
        assert!(!state.unread());
        assert!(state.popup().is_none());
    }
}
