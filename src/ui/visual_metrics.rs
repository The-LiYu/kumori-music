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

/// Finite, zero-bounce critical response. Ease in the first few milliseconds
/// to keep a long shared-element move visually anchored on a 60Hz display.
pub(crate) fn spring(elapsed: Duration, duration: Duration) -> f64 {
    if elapsed >= duration {
        return 1.0;
    }
    let t = elapsed.as_secs_f64() / duration.as_secs_f64();
    let response = |x: f64| 1.0 - (1.0 + x) * (-x).exp();
    response(8.0 * t.powf(1.40)) / response(8.0)
}

/// The outgoing surface crossfades without relocating any controls.
pub(crate) fn page_opacity(elapsed: Duration) -> u8 {
    let t = (elapsed.as_secs_f32() / 0.210).clamp(0.0, 1.0);
    (255.0 * (1.0 - t * t * (3.0 - 2.0 * t))).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn critical_spring_starts_and_stops_without_overshoot() {
        let total = Duration::from_millis(285);
        assert_eq!(spring(Duration::ZERO, total), 0.0);
        assert_eq!(spring(total, total), 1.0);
        assert_eq!(spring(total * 2, total), 1.0);
        let mut before = 0.0;
        for ms in 0..=305 {
            let next = spring(Duration::from_millis(ms), total);
            assert!((before..=1.0).contains(&next));
            before = next;
        }
        assert!(spring(Duration::from_millis(16), total) < 0.013);
    }

    #[test]
    fn page_fade_settles_monotonically_even_with_dropped_ticks() {
        let mut opacity = page_opacity(Duration::ZERO);
        assert_eq!(opacity, 255);
        for tick in [16, 32, 49, 65, 105, 170, 200, 210, 213, 2000] {
            let next = page_opacity(Duration::from_millis(tick));
            assert!(next <= opacity);
            opacity = next;
        }
        assert_eq!(opacity, 0);
        assert_eq!(page_opacity(Duration::from_millis(105)), 128);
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
