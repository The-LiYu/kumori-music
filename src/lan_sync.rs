//! Playback alignment policy. Positions describe decoded media, never PCM data.
const SOFT_DRIFT_MS: u64 = 180;
const MAX_CLOCK_UNCERTAINTY_MS: u64 = 350;
const MIN_PLAYABLE_TAIL_MS: u64 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alignment {
    Hold,
    Pause,
    Resume(u64),
    Seek(u64),
    Park(u64),
}

/// Avoid seeking repeatedly during I/O stalls, and do not wrap to zero when
/// a member's edition of the song ends before the room's advertised position.
pub(crate) fn alignment(
    desired_ms: u64,
    local_ms: u64,
    duration_ms: u64,
    wants_play: bool,
    playing: bool,
    exhausted: bool,
    buffering: bool,
    discontinuity: bool,
    uncertainty_ms: Option<u64>,
) -> Alignment {
    let target_ms = if duration_ms == 0 {
        desired_ms
    } else {
        desired_ms.min(duration_ms)
    };
    if !wants_play {
        if playing {
            return Alignment::Pause;
        }
        return if local_ms != target_ms {
            Alignment::Park(target_ms)
        } else {
            Alignment::Hold
        };
    }
    if duration_ms != 0 && duration_ms.saturating_sub(target_ms) < MIN_PLAYABLE_TAIL_MS {
        return if playing && !exhausted {
            Alignment::Pause
        } else {
            Alignment::Hold
        };
    }
    if !playing || (exhausted && discontinuity) {
        return Alignment::Resume(target_ms);
    }
    if exhausted || (buffering && !discontinuity) {
        return Alignment::Hold;
    }
    let correction_threshold =
        SOFT_DRIFT_MS.saturating_add(uncertainty_ms.unwrap_or(MAX_CLOCK_UNCERTAINTY_MS));
    if (discontinuity && local_ms.abs_diff(target_ms) >= 30)
        || (uncertainty_ms.is_some_and(|value| value <= MAX_CLOCK_UNCERTAINTY_MS)
            && local_ms.abs_diff(target_ms) > correction_threshold)
    {
        Alignment::Seek(target_ms)
    } else {
        Alignment::Hold
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_player_and_corrects_real_drift() {
        assert_eq!(
            alignment(5000, 4830, 8000, true, true, false, false, false, Some(10)),
            Alignment::Hold
        );
        assert_eq!(
            alignment(5000, 4640, 8000, true, true, false, false, false, Some(10)),
            Alignment::Seek(5000)
        );
    }

    #[test]
    fn never_seek_to_near_end_or_loop_at_shorter_local_end() {
        assert_eq!(
            alignment(8200, 8000, 8000, true, true, true, false, false, Some(0)),
            Alignment::Hold
        );
        assert_eq!(
            alignment(8200, 7900, 8000, true, true, false, false, false, Some(0)),
            Alignment::Pause
        );
    }

    #[test]
    fn buffering_wont_create_a_seek_storm_but_explicit_seek_is_honored() {
        assert_eq!(
            alignment(6000, 1000, 9000, true, true, false, true, false, Some(0)),
            Alignment::Hold
        );
        assert_eq!(
            alignment(1000, 6000, 9000, true, true, false, true, true, Some(0)),
            Alignment::Seek(1000)
        );
    }

    #[test]
    fn park_after_host_pause_resume_at_room_clock() {
        assert_eq!(
            alignment(3000, 3200, 9000, false, true, false, false, false, Some(0)),
            Alignment::Pause
        );
        assert_eq!(
            alignment(3000, 3200, 9000, false, false, false, false, false, Some(0)),
            Alignment::Park(3000)
        );
        assert_eq!(
            alignment(5200, 3000, 9000, true, false, false, false, true, Some(0)),
            Alignment::Resume(5200)
        );
    }

    #[test]
    fn refuses_clock_inferred_drift_when_no_good_sample_is_available() {
        for uncertainty in [None, Some(1000)] {
            assert_eq!(
                alignment(
                    5000,
                    3500,
                    9000,
                    true,
                    true,
                    false,
                    false,
                    false,
                    uncertainty
                ),
                Alignment::Hold
            );
        }
    }
}
