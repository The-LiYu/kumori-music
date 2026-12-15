//! A QR poll and a form request can run at the same time. The first accepted
//! session invalidates both lanes; a late result never replaces that session.

#[derive(Default)]
pub(super) struct Request {
    generation: u64,
    busy: bool,
}

impl Request {
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn start(&mut self) -> Option<u64> {
        if self.busy {
            return None;
        }
        self.invalidate();
        self.busy = true;
        Some(self.generation)
    }

    pub fn complete(&mut self, generation: u64) -> bool {
        if !self.busy || self.generation != generation {
            return false;
        }
        self.busy = false;
        true
    }

    pub fn invalidate(&mut self) {
        self.busy = false;
        self.generation = self.generation.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poll_does_not_block_the_form_and_late_responses_cannot_replace_a_session() {
        let (mut qr, mut form) = (Request::default(), Request::default());
        let polling = qr.start().unwrap();
        let logging_in = form.start().unwrap();
        assert!(qr.is_busy() && form.is_busy());
        assert_eq!(form.start(), None);
        assert!(form.complete(logging_in));
        // Password sign-in succeeded; the controller invalidates both lanes.
        qr.invalidate();
        form.invalidate();
        assert!(!qr.complete(polling));
        assert!(!form.complete(logging_in));
    }

    #[test]
    fn changing_the_right_form_does_not_discard_the_left_qr_request() {
        let (mut qr, mut form) = (Request::default(), Request::default());
        let token = qr.start().unwrap();
        let old_form = form.start().unwrap();
        form.invalidate();
        let new_form = form.start().unwrap();
        assert!(!form.complete(old_form));
        assert!(form.is_busy());
        assert!(qr.complete(token));
        assert!(form.complete(new_form));
    }

    #[test]
    fn refreshing_qr_does_not_accept_old_polls_or_release_the_new_generation() {
        let mut qr = Request::default();
        let poll = qr.start().unwrap();
        qr.invalidate();
        let refresh = qr.start().unwrap();
        assert!(!qr.complete(poll));
        assert!(qr.is_busy());
        assert!(qr.complete(refresh));
        assert!(!qr.complete(refresh));
    }
}
