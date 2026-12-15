//! Pixel and timing calculations independent of the Win32 drawing context.
use std::time::Duration;

/// Trailing edge of a half-open fill interval. Round once in device pixels.
pub(crate) fn volume_edge(left: i32, right: i32, volume: i32) -> i32 {
    let width = (right - left).max(0);
    left + (width * volume.clamp(0, 100) + 50) / 100
}

/// Fraction of the initial press offset remaining. Use elapsed time, not
/// timer ticks: the Windows message pump can coalesce or delay WM_TIMER.
pub(crate) fn release(elapsed: Duration) -> f32 {
    (1.0 - elapsed.as_secs_f32() / 0.16).max(0.0).powi(3)
}

pub(crate) fn page_excursion(dpi: i32) -> i32 {
    (8 * dpi + 48) / 96
}

/// The outgoing surface rises quickly, then settles as it fades away.
pub(crate) fn page_motion(elapsed: Duration, dpi: i32) -> (u8, i32) {
    let t = (elapsed.as_secs_f32() / 0.210).clamp(0.0, 1.0);
    let alpha = (255.0 * (1.0 - t * t * (3.0 - 2.0 * t))).round() as u8;
    let offset = (page_excursion(dpi) as f32 * (1.0 - (1.0 - t).powi(3))).round() as i32;
    (alpha, offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_fade_and_glide_settle_monotonically_even_with_dropped_ticks() {
        for dpi in [96, 120, 144, 192, 288] {
            let (mut opacity, mut offset) = page_motion(Duration::ZERO, dpi);
            assert_eq!((opacity, offset), (255, 0));
            for tick in [16, 32, 49, 65, 105, 170, 200, 210, 213, 2000] {
                let (next_opacity, next_offset) = page_motion(Duration::from_millis(tick), dpi);
                assert!(next_opacity <= opacity);
                assert!(next_offset >= offset && next_offset <= page_excursion(dpi));
                opacity = next_opacity;
                offset = next_offset;
            }
            assert_eq!((opacity, offset), (0, page_excursion(dpi)));
            let (mid_opacity, mid_offset) = page_motion(Duration::from_millis(105), dpi);
            assert_eq!(mid_opacity, 128);
            assert!(mid_offset >= page_excursion(dpi) / 2);
        }
    }

    #[test]
    fn both_volume_layouts_cover_the_rail_at_fractional_scale() {
        for dpi in [96, 120, 144, 168, 192, 240, 288] {
            for width in [58, 92] {
                let left = 6 * dpi / 96;
                let right = width * dpi / 96 - left;
                assert_eq!(volume_edge(left, right, -1), left);
                assert_eq!(volume_edge(left, right, 0), left);
                assert_eq!(volume_edge(left, right, 100), right);
                assert_eq!(volume_edge(left, right, 101), right);
                let mut previous = left;
                for volume in 0..=100 {
                    let edge = volume_edge(left, right, volume);
                    assert!((previous..=right).contains(&edge));
                    assert!(((edge - left) * 100 - (right - left) * volume).abs() <= 50);
                    previous = edge;
                }
            }
        }
    }

    #[test]
    fn delayed_ticks_settle_without_overshoot() {
        assert_eq!(release(Duration::ZERO), 1.0);
        assert_eq!(release(Duration::from_millis(80)), 0.125);
        assert_eq!(release(Duration::from_millis(160)), 0.0);
        assert_eq!(release(Duration::from_secs(3)), 0.0);
        let mut previous = 1.0;
        for ms in [4, 16, 45, 102, 154, 177] {
            let next = release(Duration::from_millis(ms));
            assert!((0.0..=previous).contains(&next));
            previous = next;
        }
    }
}
