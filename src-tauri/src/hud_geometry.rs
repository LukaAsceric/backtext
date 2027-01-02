//! Pure macOS/cross-platform global logical-point geometry for positioning the floating
//! Dictation HUD (`minimal`, `radial`, `detailed`) accurately across single, multi-monitor,
//! negative-coordinate, and mixed-DPI (Retina + 1x) display setups.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl LogicalRect {
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.width && py >= self.y && py < self.y + self.height
    }

    pub fn squared_distance_to(&self, px: f64, py: f64) -> f64 {
        let clamped_x = px.clamp(self.x, self.x + self.width);
        let clamped_y = py.clamp(self.y, self.y + self.height);
        let dx = px - clamped_x;
        let dy = py - clamped_y;
        dx * dx + dy * dy
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorLogicalArea {
    pub bounds: LogicalRect,
    pub work_area: LogicalRect,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ComputedHudPlacement {
    pub x: f64,
    pub y: f64,
    pub center_x: f64,
    pub center_y: f64,
}

/// Pseudo HUD style for the "word added to dictionary" pill (all configured HUD modes).
pub const AUTO_WORD_TOAST: &str = "auto_word_toast";

/// Logical dimensions `(width, height)` for each Dictation HUD style.
pub fn hud_logical_size(hud_detail: &str) -> (f64, f64) {
    match hud_detail {
        "detailed" => (504.0, 172.0),
        "radial" => (340.0, 340.0),
        AUTO_WORD_TOAST => (360.0, 56.0),
        _ => (268.0, 56.0),
    }
}

/// Converts Tauri's `cursor_position()` (which `tao` on macOS scales by the *primary* monitor's
/// scale factor) into global top-left logical points matching `CGDisplayBounds` / `NSScreen`.
pub fn cursor_physical_to_logical(cp_x: f64, cp_y: f64, primary_scale: f64) -> (f64, f64) {
    let s = primary_scale.max(1.0);
    (cp_x / s, cp_y / s)
}

/// Selects the monitor currently containing `cursor_log`, falling back to the nearest monitor
/// (for exact display edges) or the first/primary monitor if cursor is unavailable.
pub fn select_monitor_for_cursor(
    monitors: &[MonitorLogicalArea],
    cursor_log: Option<(f64, f64)>,
) -> Option<MonitorLogicalArea> {
    if monitors.is_empty() {
        return None;
    }
    let Some((cx, cy)) = cursor_log else {
        return Some(monitors[0]);
    };
    if let Some(hit) = monitors.iter().find(|m| m.bounds.contains(cx, cy)) {
        return Some(*hit);
    }
    monitors
        .iter()
        .min_by(|a, b| {
            a.bounds
                .squared_distance_to(cx, cy)
                .total_cmp(&b.bounds.squared_distance_to(cx, cy))
        })
        .copied()
}

/// Computes the exact top-left global logical coordinates for the Dictation HUD on the active
/// monitor's usable `work_area`:
/// - `minimal`: offset slightly below the current mouse cursor (flipping above near bottom edge)
/// - `radial`: centered directly around the current mouse cursor, clamped inside the active display
/// - `detailed` & [`AUTO_WORD_TOAST`]: centered horizontally near the bottom of the monitor containing the mouse cursor
pub fn compute_dictation_hud_placement(
    hud_detail: &str,
    monitor: MonitorLogicalArea,
    cursor_log: Option<(f64, f64)>,
) -> ComputedHudPlacement {
    let (w, h) = hud_logical_size(hud_detail);
    let wa = monitor.work_area;
    let margin = 12.0;

    let min_x = wa.x + margin;
    let max_x = (wa.x + wa.width - w - margin).max(min_x);
    let min_y = wa.y + margin;
    let max_y = (wa.y + wa.height - h - margin).max(min_y);

    let (x, y) = match hud_detail {
        "radial" => {
            let (cx, cy) = cursor_log.unwrap_or((wa.x + wa.width / 2.0, wa.y + wa.height / 2.0));
            (
                (cx - w / 2.0).clamp(min_x, max_x),
                (cy - h / 2.0).clamp(min_y, max_y),
            )
        }
        "detailed" | AUTO_WORD_TOAST => {
            let x = (wa.x + (wa.width - w) / 2.0).clamp(min_x, max_x);
            let y = (wa.y + wa.height - h - 28.0).clamp(min_y, max_y);
            (x, y)
        }
        _ => {
            // Minimal pill: offset below the active mouse cursor (flips above if too close to bottom)
            if let Some((cx, cy)) = cursor_log {
                let offset_x = 18.0;
                let offset_y = 22.0;
                let below_y = cy + offset_y;
                let desired_y = if below_y + h <= wa.y + wa.height - margin {
                    below_y
                } else {
                    cy - h - 18.0
                };
                (
                    (cx - w / 2.0 + offset_x).clamp(min_x, max_x),
                    desired_y.clamp(min_y, max_y),
                )
            } else {
                let x = (wa.x + (wa.width - w) / 2.0).clamp(min_x, max_x);
                let y = (wa.y + wa.height - h - 28.0).clamp(min_y, max_y);
                (x, y)
            }
        }
    };

    ComputedHudPlacement {
        x,
        y,
        center_x: x + w / 2.0,
        center_y: y + h / 2.0,
    }
}

/// Width of the live answer card and the cheat sheet. Their height follows the content.
pub const ASSIST_WIDTH: f64 = 520.0;
pub const CHEAT_SHEET_WIDTH: f64 = 380.0;

/// Limits a content height to what the overlays may cover.
pub fn clamp_overlay_height(height: f64) -> f64 {
    if height.is_finite() {
        height.clamp(56.0, 560.0)
    } else {
        56.0
    }
}

/// The answer card sits at the top centre, close to the camera. The cheat sheet sits in the bottom
/// right corner, clear of the answer card and of the dictation HUD at the bottom centre.
pub fn compute_live_overlay_placement(
    cheat_sheet: bool,
    monitor: MonitorLogicalArea,
    height: f64,
) -> (f64, f64) {
    let wa = monitor.work_area;
    let margin = 12.0;
    if cheat_sheet {
        (
            (wa.x + wa.width - CHEAT_SHEET_WIDTH - margin).max(wa.x),
            (wa.y + wa.height - height - margin).max(wa.y),
        )
    } else {
        (
            (wa.x + (wa.width - ASSIST_WIDTH) / 2.0).max(wa.x),
            wa.y + margin,
        )
    }
}

/// Places the [`AUTO_WORD_TOAST`] right above the text cursor (below it when there is no room).
/// Without a cursor position it falls back to the bottom of the monitor.
pub fn compute_auto_word_toast_placement(
    monitor: MonitorLogicalArea,
    anchor: Option<LogicalRect>,
) -> ComputedHudPlacement {
    let Some(anchor) = anchor else {
        return compute_dictation_hud_placement(AUTO_WORD_TOAST, monitor, None);
    };
    let (w, h) = hud_logical_size(AUTO_WORD_TOAST);
    let wa = monitor.work_area;
    let margin = 12.0;
    // The pill is centred in a transparent window, which already leaves a visible gap.
    let gap = 2.0;
    let min_x = wa.x + margin;
    let max_x = (wa.x + wa.width - w - margin).max(min_x);
    let min_y = wa.y + margin;
    let max_y = (wa.y + wa.height - h - margin).max(min_y);
    let above = anchor.y - h - gap;
    let y = if above >= min_y {
        above
    } else {
        anchor.y + anchor.height + gap
    };
    let x = (anchor.x + anchor.width / 2.0 - w / 2.0).clamp(min_x, max_x);
    let y = y.clamp(min_y, max_y);
    ComputedHudPlacement {
        x,
        y,
        center_x: x + w / 2.0,
        center_y: y + h / 2.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_overlays_do_not_cover_each_other_or_the_dictation_hud() {
        let wa = LogicalRect {
            x: -1440.0,
            y: 25.0,
            width: 1440.0,
            height: 800.0,
        };
        let monitor = MonitorLogicalArea {
            bounds: wa,
            work_area: wa,
        };
        let (ax, ay) = compute_live_overlay_placement(false, monitor, 300.0);
        let (sx, sy) = compute_live_overlay_placement(true, monitor, 560.0);
        assert!(ax >= wa.x && ay >= wa.y);
        assert!(
            ax + ASSIST_WIDTH <= sx,
            "answer card ends left of the cheat sheet"
        );
        assert!(sx + CHEAT_SHEET_WIDTH <= wa.x + wa.width && sy + 560.0 <= wa.y + wa.height);
        let hud = compute_dictation_hud_placement("detailed", monitor, None);
        assert!(hud.x + hud_logical_size("detailed").0 <= sx);
        assert_eq!(clamp_overlay_height(f64::NAN), 56.0);
        assert_eq!(clamp_overlay_height(9_000.0), 560.0);
    }

    fn primary_retina() -> MonitorLogicalArea {
        MonitorLogicalArea {
            bounds: LogicalRect {
                x: 0.0,
                y: 0.0,
                width: 1512.0,
                height: 982.0,
            },
            work_area: LogicalRect {
                x: 0.0,
                y: 38.0,
                width: 1512.0,
                height: 890.0,
            },
        }
    }

    fn left_external_1x() -> MonitorLogicalArea {
        MonitorLogicalArea {
            bounds: LogicalRect {
                x: -2560.0,
                y: -200.0,
                width: 2560.0,
                height: 1440.0,
            },
            work_area: LogicalRect {
                x: -2560.0,
                y: -175.0,
                width: 2560.0,
                height: 1415.0,
            },
        }
    }

    #[test]
    fn mixed_dpi_cursor_selects_negative_coordinate_secondary_monitor() {
        let monitors = [primary_retina(), left_external_1x()];
        // Cursor at logical (-1200, 400) reported by tao scaled by primary 2.0x -> (-2400, 800)
        let cursor_log = cursor_physical_to_logical(-2400.0, 800.0, 2.0);
        assert_eq!(cursor_log, (-1200.0, 400.0));

        let mon = select_monitor_for_cursor(&monitors, Some(cursor_log)).unwrap();
        assert_eq!(mon, left_external_1x());
    }

    #[test]
    fn minimal_hud_appears_offset_below_cursor_and_flips_near_bottom() {
        let mon = left_external_1x();
        let p = compute_dictation_hud_placement("minimal", mon, Some((-1200.0, 400.0)));
        assert!(p.y > 400.0, "minimal HUD should sit below cursor");
        assert!((p.y - 422.0).abs() < 0.01);
        assert!(p.x >= mon.work_area.x + 12.0);

        // Near bottom of secondary monitor -> flips above cursor instead of covering/clipping offscreen
        let near_bottom_y = mon.work_area.y + mon.work_area.height - 20.0;
        let flipped =
            compute_dictation_hud_placement("minimal", mon, Some((-1200.0, near_bottom_y)));
        assert!(
            flipped.y + 56.0 < near_bottom_y,
            "minimal HUD should flip above cursor when near bottom edge"
        );
    }

    #[test]
    fn radial_hud_centers_on_secondary_monitor_cursor_and_clamps_to_work_area() {
        let mon = left_external_1x();
        let p = compute_dictation_hud_placement("radial", mon, Some((-1200.0, 400.0)));
        assert!((p.center_x - (-1200.0)).abs() < 0.01);
        assert!((p.center_y - 400.0).abs() < 0.01);

        // Top-left corner clamp inside negative-coordinate display
        let edge = compute_dictation_hud_placement("radial", mon, Some((-2555.0, -170.0)));
        assert!((edge.x - (mon.work_area.x + 12.0)).abs() < 0.01);
        assert!((edge.y - (mon.work_area.y + 12.0)).abs() < 0.01);
    }

    #[test]
    fn detailed_hud_centers_at_bottom_of_cursor_monitor() {
        let mon = left_external_1x();
        let p = compute_dictation_hud_placement("detailed", mon, Some((-600.0, 200.0)));
        let expected_x = mon.work_area.x + (mon.work_area.width - 504.0) / 2.0;
        let expected_y = mon.work_area.y + mon.work_area.height - 172.0 - 28.0;
        assert!((p.x - expected_x).abs() < 0.01);
        assert!((p.y - expected_y).abs() < 0.01);
    }

    #[test]
    fn auto_word_toast_sits_above_text_cursor_and_stays_on_its_monitor() {
        let mon = left_external_1x();
        let caret = |x: f64, y: f64| {
            Some(LogicalRect {
                x,
                y,
                width: 2.0,
                height: 18.0,
            })
        };
        let p = compute_auto_word_toast_placement(mon, caret(-1200.0, 400.0));
        assert!((p.center_x - (-1199.0)).abs() < 0.01);
        assert!((p.y - (400.0 - 56.0 - 2.0)).abs() < 0.01);

        // No room above: below the line instead of on top of it.
        let top = mon.work_area.y + 20.0;
        let p = compute_auto_word_toast_placement(mon, caret(-2555.0, top));
        assert!((p.y - (top + 18.0 + 2.0)).abs() < 0.01);
        assert!((p.x - (mon.work_area.x + 12.0)).abs() < 0.01);

        // Unknown cursor: bottom centre as before.
        assert_eq!(
            compute_auto_word_toast_placement(mon, None),
            compute_dictation_hud_placement(AUTO_WORD_TOAST, mon, None)
        );
    }
}
