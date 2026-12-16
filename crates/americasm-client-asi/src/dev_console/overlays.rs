//! The console's own overlays: `cl_drawfps`, `cl_drawperf`, `netobjviewer` and `strdbg`.
//! `netgraph` and `resmon` keep their strips in [`crate::overlay_ui`] and
//! [`crate::resmon_hud`].

use crate::overlay_ui::{
    COL_ACCENT_BLUE, COL_BG_APP, COL_CONSOLE_BORDER, COL_DANGER, COL_STATUS_ONLINE,
    COL_STATUS_WARN, COL_TEXT_MUTED, COL_TEXT_PRIMARY, OverlayCanvas, OverlayFont,
};

use super::DevStats;

/// Rows `netobjviewer` lists.
pub const MAX_NET_OBJECT_ROWS: usize = 16;

/// A panel's place on the canvas, in logical pixels.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PanelRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

const MARGIN: i32 = 16;
/// The cash box, page badges (such as the inbox) and the weapon box take the top right corner down
/// to here.
const BELOW_WEAPON_BOX: i32 = 148;
/// The health bar and the voice badge take the bottom right corner up to here.
const HEALTH_AND_VOICE: i32 = 92;
/// The same plus the `netgraph` strip.
const ABOVE_HEALTH_BAR: i32 = 230;
const LINE_H: i32 = 17;
const FONT_PX: u16 = 12;

/// Formats bytes per second as `B/s`, `KiB/s` or `MiB/s`.
pub fn format_rate(bytes_per_sec: f32) -> String {
    let b = if bytes_per_sec.is_finite() {
        bytes_per_sec.max(0.0)
    } else {
        0.0
    };
    if b >= 1024.0 * 1024.0 {
        format!("{:.1} MiB/s", b / (1024.0 * 1024.0))
    } else if b >= 1024.0 {
        format!("{:.1} KiB/s", b / 1024.0)
    } else {
        format!("{b:.0} B/s")
    }
}

/// Formats a byte count as `B`, `KiB` or `MiB`.
pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn fps_color(fps: u32) -> [u8; 4] {
    if fps >= 50 {
        COL_STATUS_ONLINE
    } else if fps >= 30 {
        COL_STATUS_WARN
    } else {
        COL_DANGER
    }
}

/// The `netgraph` lines about traffic: packets and bytes in and out per second.
pub fn netgraph_traffic_line(stats: &DevStats) -> String {
    format!(
        "IN {:.0} pkt/s {} | OUT {:.0} pkt/s {}",
        stats.net.in_packets,
        format_rate(stats.net.in_bytes),
        stats.net.out_packets,
        format_rate(stats.net.out_bytes)
    )
}

/// Where the `netgraph` strip of this width goes: bottom right, above the health bar.
pub fn netgraph_strip_rect(canvas_w: i32, canvas_h: i32, strip_w: i32) -> PanelRect {
    let h = 28;
    PanelRect {
        x: (canvas_w - strip_w - 20).max(20),
        y: (canvas_h - h - HEALTH_AND_VOICE).max(20),
        w: strip_w,
        h,
    }
}

fn panel(canvas: &mut OverlayCanvas, rect: PanelRect, title: &str, accent: [u8; 4]) {
    canvas.fill_rect(rect.x, rect.y, rect.w, rect.h, COL_BG_APP);
    canvas.stroke_rect(rect.x, rect.y, rect.w, rect.h, 1, COL_CONSOLE_BORDER);
    canvas.fill_rect(rect.x, rect.y, 3, rect.h, accent);
    canvas.draw_text_clipped(
        rect.x + 10,
        rect.y + 6,
        (rect.w - 16).max(0),
        title,
        OverlayFont::Consolas,
        FONT_PX,
        700,
        accent,
    );
}

fn lines(canvas: &mut OverlayCanvas, rect: PanelRect, first_y: i32, rows: &[(String, [u8; 4])]) {
    for (i, (text, color)) in rows.iter().enumerate() {
        canvas.draw_text_clipped(
            rect.x + 10,
            first_y + i as i32 * LINE_H,
            (rect.w - 16).max(0),
            text,
            OverlayFont::Consolas,
            FONT_PX,
            500,
            *color,
        );
    }
}

/// `cl_drawfps`: the frame rate on the right, below the weapon box.
pub fn draw_fps(canvas: &mut OverlayCanvas, fps: u32) -> Option<PanelRect> {
    let w = canvas.width as i32;
    if w < 200 || canvas.height < 100 {
        return None;
    }
    let text = format!("{fps} FPS");
    let (tw, th) = OverlayCanvas::measure_text(&text, OverlayFont::Consolas, 14, 700);
    let rect = PanelRect {
        x: w - tw - 20 - MARGIN,
        y: BELOW_WEAPON_BOX,
        w: tw + 20,
        h: th + 10,
    };
    canvas.fill_rect(rect.x, rect.y, rect.w, rect.h, COL_BG_APP);
    canvas.fill_rect(rect.x, rect.y, 3, rect.h, fps_color(fps));
    canvas.draw_text_styled(
        rect.x + 11,
        rect.y + 5,
        &text,
        OverlayFont::Consolas,
        14,
        700,
        COL_TEXT_PRIMARY,
    );
    Some(rect)
}

/// `cl_drawperf`: FPS, frame time, ping, loss and client CPU, on the right below the weapon box.
pub fn draw_perf(canvas: &mut OverlayCanvas, stats: &DevStats, below_y: i32) -> Option<PanelRect> {
    let w = canvas.width as i32;
    if w < 320 || canvas.height < 200 {
        return None;
    }
    let frame_ms = if stats.fps > 0 {
        1000.0 / stats.fps as f32
    } else {
        0.0
    };
    let loss = if stats.loss_pct.is_finite() {
        stats.loss_pct.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let mut rows = vec![
        (
            format!("FPS   {:>5}  ({frame_ms:.1} ms)", stats.fps),
            fps_color(stats.fps),
        ),
        if stats.connected {
            (
                format!("PING  {:>5} ms", stats.ping_ms),
                if stats.ping_ms > 180 {
                    COL_DANGER
                } else if stats.ping_ms > 90 {
                    COL_STATUS_WARN
                } else {
                    COL_TEXT_PRIMARY
                },
            )
        } else {
            ("PING      -  (not connected)".to_owned(), COL_TEXT_MUTED)
        },
        (
            format!("LOSS  {loss:>5.1} %"),
            if loss >= 5.0 {
                COL_DANGER
            } else if loss >= 1.0 {
                COL_STATUS_WARN
            } else {
                COL_TEXT_PRIMARY
            },
        ),
    ];
    rows.push(match stats.cpu_pct {
        Some(cpu) => (
            format!("CPU   {cpu:>5.1} % (game process)"),
            COL_TEXT_PRIMARY,
        ),
        None => ("CPU       -".to_owned(), COL_TEXT_MUTED),
    });
    let rect = PanelRect {
        x: w - 260 - MARGIN,
        y: below_y.max(BELOW_WEAPON_BOX),
        w: 260,
        h: 28 + rows.len() as i32 * LINE_H,
    };
    panel(canvas, rect, "PERFORMANCE", COL_ACCENT_BLUE);
    lines(canvas, rect, rect.y + 24, &rows);
    Some(rect)
}

/// `netobjviewer`: counts of synced players, vehicles and NPCs and the nearest of them.
pub fn draw_net_objects(canvas: &mut OverlayCanvas, stats: &DevStats) -> Option<PanelRect> {
    let w = canvas.width as i32;
    let h = canvas.height as i32;
    if w < 480 || h < 300 {
        return None;
    }
    let mut rows = vec![(
        format!(
            "players {}  vehicles {}  npcs {}",
            stats.net_players, stats.net_vehicles, stats.net_npcs
        ),
        COL_TEXT_PRIMARY,
    )];
    rows.push((
        format!(
            "{:<8}{:>8}{:>7}{:>8}  {}",
            "TYPE", "NET ID", "OWNER", "DIST", "NAME"
        ),
        COL_TEXT_MUTED,
    ));
    for o in stats.net_objects.iter().take(MAX_NET_OBJECT_ROWS) {
        rows.push((
            format!(
                "{:<8}{:>8}{:>7}{:>7.0}m  {}",
                o.kind, o.id, o.owner, o.dist_m, o.label
            ),
            COL_TEXT_PRIMARY,
        ));
    }
    if stats.net_objects.len() > MAX_NET_OBJECT_ROWS {
        rows.push((
            format!("... {} more", stats.net_objects.len() - MAX_NET_OBJECT_ROWS),
            COL_TEXT_MUTED,
        ));
    }
    let panel_w = 460.min(w - MARGIN * 2);
    let panel_h = (28 + rows.len() as i32 * LINE_H).min(h - MARGIN * 2);
    let rect = PanelRect {
        x: w - panel_w - MARGIN,
        y: ((h - panel_h) / 2).max(MARGIN),
        w: panel_w,
        h: panel_h,
    };
    panel(canvas, rect, "NETWORK OBJECTS", COL_STATUS_ONLINE);
    let fit = ((panel_h - 28) / LINE_H).max(0) as usize;
    lines(canvas, rect, rect.y + 24, &rows[..rows.len().min(fit)]);
    Some(rect)
}

/// `strdbg`: what resource streaming has mounted and what the game registered.
pub fn draw_stream_debug(canvas: &mut OverlayCanvas, stats: &DevStats) -> Option<PanelRect> {
    let w = canvas.width as i32;
    let h = canvas.height as i32;
    if w < 400 || h < 240 {
        return None;
    }
    let s = &stats.stream;
    let rows = vec![
        (
            format!(
                "mounted assets   {:>6}  ({})",
                s.vfs_entries,
                format_bytes(s.vfs_bytes)
            ),
            COL_TEXT_PRIMARY,
        ),
        (
            format!("engine devices   {:>6}", s.engine_mounts),
            COL_TEXT_PRIMARY,
        ),
        (
            format!("engine files     {:>6}", s.engine_registered),
            COL_TEXT_PRIMARY,
        ),
        if s.engine_pending {
            ("queue            loading...".to_owned(), COL_STATUS_WARN)
        } else {
            ("queue            idle".to_owned(), COL_TEXT_MUTED)
        },
        (
            "strlist / strmem list the entries".to_owned(),
            COL_TEXT_MUTED,
        ),
    ];
    // On the right: the game's own minimap is at the bottom left.
    let panel_h = 28 + rows.len() as i32 * LINE_H;
    let rect = PanelRect {
        x: w - 340 - MARGIN,
        y: (h - panel_h - ABOVE_HEALTH_BAR).max(MARGIN),
        w: 340,
        h: panel_h,
    };
    panel(canvas, rect, "STREAMING", COL_STATUS_WARN);
    lines(canvas, rect, rect.y + 24, &rows);
    Some(rect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev_console::{NetObjectRow, StreamDebug};

    fn painted_outside(canvas: &OverlayCanvas, r: PanelRect) -> bool {
        let w = canvas.width as i32;
        let h = canvas.height as i32;
        for y in 0..h {
            for x in 0..w {
                let inside = x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
                let idx = ((y * w + x) * 4) as usize;
                if !inside && canvas.pixels[idx + 3] != 0 {
                    return true;
                }
            }
        }
        false
    }

    fn has_color(canvas: &OverlayCanvas, color: [u8; 4]) -> bool {
        canvas.pixels.chunks_exact(4).any(|p| p == color)
    }

    fn sample_stats() -> DevStats {
        DevStats {
            connected: true,
            fps: 58,
            ping_ms: 120,
            loss_pct: 2.5,
            cpu_pct: Some(17.5),
            net: crate::dev_console::netstats::NetRates {
                in_packets: 30.0,
                out_packets: 20.0,
                in_bytes: 4096.0,
                out_bytes: 512.0,
            },
            net_players: 2,
            net_vehicles: 1,
            net_npcs: 0,
            net_objects: (0..20)
                .map(|i| NetObjectRow {
                    kind: "player",
                    id: i,
                    owner: i as u16,
                    label: format!("p{i}"),
                    dist_m: i as f32 * 10.0,
                })
                .collect(),
            stream: StreamDebug {
                vfs_entries: 3,
                vfs_bytes: 3 * 1024 * 1024,
                engine_mounts: 1,
                engine_registered: 3,
                engine_pending: true,
            },
            ..DevStats::default()
        }
    }

    #[test]
    fn rates_and_sizes_read_well() {
        assert_eq!(format_rate(512.0), "512 B/s");
        assert_eq!(format_rate(2048.0), "2.0 KiB/s");
        assert_eq!(format_rate(3.5 * 1024.0 * 1024.0), "3.5 MiB/s");
        assert_eq!(format_rate(f32::NAN), "0 B/s");
        assert_eq!(format_bytes(10), "10 B");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(
            netgraph_traffic_line(&sample_stats()),
            "IN 30 pkt/s 4.0 KiB/s | OUT 20 pkt/s 512 B/s"
        );
    }

    #[test]
    fn each_overlay_draws_inside_its_panel_at_1080p_and_4k() {
        let stats = sample_stats();
        for (w, h) in [(1920u32, 1080u32), (3840, 2160)] {
            let mut c = OverlayCanvas::new(w, h);
            let r = draw_fps(&mut c, 58).expect("fps");
            assert!(!painted_outside(&c, r));
            assert!(r.x + r.w <= w as i32 && r.y >= 0);

            let mut c = OverlayCanvas::new(w, h);
            let r = draw_perf(&mut c, &stats, 50).expect("perf");
            assert!(!painted_outside(&c, r));
            assert!(
                has_color(&c, COL_STATUS_WARN),
                "warn colours for 120 ms and 2.5 % loss"
            );

            let mut c = OverlayCanvas::new(w, h);
            let r = draw_net_objects(&mut c, &stats).expect("net objects");
            assert!(!painted_outside(&c, r));
            assert!(r.h <= h as i32);

            let mut c = OverlayCanvas::new(w, h);
            let r = draw_stream_debug(&mut c, &stats).expect("stream");
            assert!(!painted_outside(&c, r));
            assert!(r.y >= 0);
        }
    }

    #[test]
    fn panels_keep_clear_of_the_hud_and_of_each_other_at_1080p() {
        let stats = sample_stats();
        let mut c = OverlayCanvas::new(1920, 1080);
        let fps = draw_fps(&mut c, 58).unwrap();
        let perf = draw_perf(&mut c, &stats, fps.y + fps.h + 6).unwrap();
        let objects = draw_net_objects(&mut c, &stats).unwrap();
        let stream = draw_stream_debug(&mut c, &stats).unwrap();
        let strip = netgraph_strip_rect(1920, 1080, 900);
        // Top right: cash box, page badges (inbox) and weapon box, down to y 138. Pages draw above
        // the overlay, so a panel there would be hidden. Bottom right: health and voice (y 994..).
        assert!(fps.y >= 138 && perf.y >= fps.y + fps.h);
        assert!(strip.y + strip.h <= 994, "{strip:?}");
        assert!(stream.y + stream.h <= strip.y, "{stream:?} {strip:?}");
        assert!(perf.y + perf.h <= objects.y, "{perf:?} {objects:?}");
        assert!(objects.y + objects.h <= stream.y, "{objects:?} {stream:?}");
        assert!(stream.y + stream.h <= 994);
        assert!(stream.x > 960, "the minimap is at the bottom left");
    }

    #[test]
    fn overlays_skip_tiny_canvases() {
        let stats = sample_stats();
        let mut c = OverlayCanvas::new(150, 80);
        assert!(draw_fps(&mut c, 60).is_none());
        assert!(draw_perf(&mut c, &stats, 0).is_none());
        assert!(draw_net_objects(&mut c, &stats).is_none());
        assert!(draw_stream_debug(&mut c, &stats).is_none());
        assert!(c.pixels.iter().all(|&b| b == 0));
    }
}
