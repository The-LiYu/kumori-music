//! Compact collection layout; rows render without an entrance animation.
// The supplied width is the detail's padded content width, in logical pixels.
pub(super) fn compact_cover_size(content_width: i32) -> i32 {
    (content_width * 48 / 250).clamp(145, 188)
}

pub(super) fn compact_rows_top(intro: i32, cover: i32) -> i32 {
    intro + cover + 28
}

#[cfg(test)]
mod tests {
    use super::*;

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
