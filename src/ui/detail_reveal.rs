use std::time::Duration;

pub(super) const ROWS: usize = 5;
const STAGGER_MS: u64 = 42;
const SWEEP_MS: u64 = 145;
pub(super) const TOTAL: Duration = Duration::from_millis(SWEEP_MS + (ROWS as u64 - 1) * STAGGER_MS);

// The supplied width is the detail's padded content width, in logical pixels.
pub(super) fn compact_cover_size(content_width: i32) -> i32 {
    (content_width * 48 / 250).clamp(145, 188)
}

pub(super) fn compact_rows_top(intro: i32, cover: i32) -> i32 {
    intro + cover + 28
}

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
    fn only_five_rows_staircase_even_when_frames_are_skipped() {
        for step in [5, 7, 11, 17, 33] {
            let mut before = [0.0; ROWS];
            for ms in (0..390).step_by(step) {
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
        assert_eq!(TOTAL, Duration::from_millis(313));
        for row in 1..ROWS {
            let before = Duration::from_millis(row as u64 * STAGGER_MS - 1);
            assert_eq!(fraction(row, before), 0.0);
            assert!(fraction(row - 1, before) > 0.0);
        }
        assert_eq!(fraction(ROWS, Duration::ZERO), 1.0);
    }
    #[test]
    fn default_1104_by_702_client_fits_five_complete_song_rows() {
        let content_width = 1104 - 2 * 62;
        let row_height = 64;
        let rows_top = compact_rows_top(75, compact_cover_size(content_width));
        // Footer 64px, and 25px of clearance above it for status/footer.
        let bottom = 702 - 64 - 25;
        assert!(rows_top + 5 * row_height <= bottom);
        assert!(rows_top + 6 * row_height > bottom);
        for dpi in [96, 120, 144, 168, 192, 288] {
            assert!((rows_top + 5 * row_height) * dpi / 96 <= bottom * dpi / 96);
        }
    }
}
