//! Overdraw for the frame outside the client rect. Measure it in
//! device pixels, not DIPs, from the actual work-area-clipped window bounds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Insets {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Insets {
    pub(super) fn for_visible_frame(client: [i32; 4], visible: [i32; 4]) -> Self {
        if visible[0] > client[0]
            || visible[1] > client[1]
            || visible[2] < client[2]
            || visible[3] < client[3]
        {
            return Self::default();
        }
        Self {
            left: client[0] - visible[0],
            top: client[1] - visible[1],
            right: visible[2] - client[2],
            bottom: visible[3] - client[3],
        }
    }

    pub(super) fn size(self, width: i32, height: i32) -> (i32, i32) {
        (
            width + self.left + self.right,
            height + self.top + self.bottom,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openings_closings_and_reversals_agree_on_all_four_visible_edges() {
        // Normal window and maximized work area on either side of the
        // primary monitor, with an uneven inset (taskbar / invisible border).
        for area in [
            [0, 0, 1192, 789],
            [-1930, 0, -10, 1152],
            [10, 60, 2570, 1440],
        ] {
            for dpi in [96, 120, 144, 168, 192, 288, 384] {
                let p = |dip| dip * dpi / 96;
                for [l, t, r, b] in [[4, 4, 4, 4], [0, 0, 0, 0], [2, 1, 5, 4], [7, 2, 3, 8]] {
                    let client = [
                        area[0] + p(l),
                        area[1] + p(t),
                        area[2] - p(r),
                        area[3] - p(b),
                    ];
                    let inset = Insets::for_visible_frame(client, area);
                    let (w, h) = inset.size(client[2] - client[0], client[3] - client[1]);
                    let (x, y) = (client[0] - inset.left, client[1] - inset.top);
                    assert_eq!([x, y, x + w, y + h], area);
                    for _ in 0..3 {
                        // Swapping destinations must never change the footprint.
                        assert_eq!(Insets::for_visible_frame(client, area), inset);
                    }
                }
            }
        }
    }
}
