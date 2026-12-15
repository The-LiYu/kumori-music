use std::time::Duration;

pub(super) const ROWS: usize = 8;
const STAGGER_MS: u64 = 7;
const SWEEP_MS: u64 = 88;
pub(super) const TOTAL: Duration = Duration::from_millis(SWEEP_MS + (ROWS as u64 - 1) * STAGGER_MS);

pub(super) fn fraction(row: usize, elapsed: Duration) -> f32 {
    if row >= ROWS || elapsed >= TOTAL {
        return 1.0;
    }
    let delay = Duration::from_millis(row as u64 * STAGGER_MS);
    let t = elapsed.saturating_sub(delay).as_secs_f32() * 1000.0 / SWEEP_MS as f32;
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stagger_finishes_quickly_even_when_frames_are_skipped() {
        for step in [5, 7, 11, 17, 33] {
            let mut before = [0.0; ROWS];
            for ms in (0..200).step_by(step) {
                let elapsed = Duration::from_millis(ms);
                for row in 0..ROWS {
                    let p = fraction(row, elapsed);
                    assert!((before[row]..=1.0).contains(&p));
                    if row > 0 {
                        assert!(before[row - 1] >= p);
                    }
                    before[row] = p;
                }
            }
            assert_eq!(before, [1.0; ROWS]);
        }
        assert!(TOTAL <= Duration::from_millis(140));
        assert_eq!(fraction(ROWS, Duration::ZERO), 1.0);
    }
}
