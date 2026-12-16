//! `strlist` and `strmem`: what resource streaming mounted (the resources' `stream/` files) and
//! what the game registered from them.

use americasm_vfs::mount::StreamingManifestEntry;

use super::overlays::format_bytes;

/// Most entry lines one report prints (a filter narrows it).
pub const MAX_REPORT_LINES: usize = 150;

fn matches(filter: &str, text: &str) -> bool {
    filter.is_empty() || text.to_ascii_lowercase().contains(filter)
}

/// The lines of `strlist [filter]` (`by_size == false`) or `strmem [filter]` (`by_size ==
/// true`). `engine` is `(engine path, streaming index)` of the files the game registered.
/// Sizes are the files' sizes as streamed; the game's own memory for an asset is not known.
pub fn streaming_report(
    entries: &[StreamingManifestEntry],
    engine: &[(String, u32)],
    by_size: bool,
    filter: &str,
) -> Vec<String> {
    let filter = filter.trim().to_ascii_lowercase();
    let total: u64 = entries.iter().map(|e| e.size_bytes).sum();
    let mut out = vec![format!(
        "STREAMING: {} mounted asset(s), {} | game registered {} file(s)",
        entries.len(),
        format_bytes(total),
        engine.len()
    )];
    let mut shown: Vec<&StreamingManifestEntry> = entries
        .iter()
        .filter(|e| matches(&filter, &e.resource) || matches(&filter, &e.virtual_path))
        .collect();
    if by_size {
        shown.sort_by(|a, b| {
            b.size_bytes
                .cmp(&a.size_bytes)
                .then_with(|| a.virtual_path.cmp(&b.virtual_path))
        });
        // Per resource totals first.
        let mut per_res: Vec<(String, u64, usize)> = Vec::new();
        for e in &shown {
            match per_res.iter_mut().find(|(r, _, _)| *r == e.resource) {
                Some(row) => {
                    row.1 += e.size_bytes;
                    row.2 += 1;
                }
                None => per_res.push((e.resource.clone(), e.size_bytes, 1)),
            }
        }
        per_res.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out.push("BY RESOURCE (size on disk):".to_owned());
        for (r, bytes, n) in per_res.iter().take(32) {
            out.push(format!(
                "  {:>10}  {r} ({n} asset(s))",
                format_bytes(*bytes)
            ));
        }
        out.push("BY ASSET:".to_owned());
    } else {
        shown.sort_by(|a, b| {
            a.resource
                .cmp(&b.resource)
                .then_with(|| a.virtual_path.cmp(&b.virtual_path))
        });
        out.push("MOUNTED:".to_owned());
    }
    for e in shown.iter().take(MAX_REPORT_LINES) {
        out.push(format!(
            "  {:>10}  {:<8} {}",
            format_bytes(e.size_bytes),
            e.category.as_str(),
            e.virtual_path
        ));
    }
    if shown.len() > MAX_REPORT_LINES {
        out.push(format!(
            "  ... {} more (add a filter)",
            shown.len() - MAX_REPORT_LINES
        ));
    }
    if !by_size {
        let engine_shown: Vec<&(String, u32)> =
            engine.iter().filter(|(p, _)| matches(&filter, p)).collect();
        if !engine_shown.is_empty() {
            out.push("REGISTERED WITH THE GAME:".to_owned());
            for (path, idx) in engine_shown.iter().take(MAX_REPORT_LINES / 2) {
                out.push(format!("  {path} -> index {idx}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use americasm_vfs::mount::AssetCategory;

    fn entry(res: &str, path: &str, size: u64) -> StreamingManifestEntry {
        StreamingManifestEntry {
            virtual_path: format!("{res}/{path}"),
            path_hash: 0,
            resource: res.to_owned(),
            category: AssetCategory::Vehicle,
            blake3_hex: String::new(),
            size_bytes: size,
        }
    }

    #[test]
    fn strlist_groups_by_resource_and_lists_engine_files() {
        let entries = vec![
            entry("cars", "b.zft", 10),
            entry("cars", "a.zft", 2048),
            entry("map", "x.zmap", 5),
        ];
        let engine = vec![("amres_cars:/a.zft".to_owned(), 77)];
        let lines = streaming_report(&entries, &engine, false, "");
        assert_eq!(
            lines[0],
            "STREAMING: 3 mounted asset(s), 2.0 KiB | game registered 1 file(s)"
        );
        let a = lines
            .iter()
            .position(|l| l.ends_with("cars/a.zft"))
            .unwrap();
        let b = lines
            .iter()
            .position(|l| l.ends_with("cars/b.zft"))
            .unwrap();
        let m = lines
            .iter()
            .position(|l| l.ends_with("map/x.zmap"))
            .unwrap();
        assert!(a < b && b < m);
        assert!(lines.iter().any(|l| l == "  amres_cars:/a.zft -> index 77"));
        let filtered = streaming_report(&entries, &engine, false, "MAP");
        assert!(filtered.iter().any(|l| l.ends_with("map/x.zmap")));
        assert!(!filtered.iter().any(|l| l.ends_with("cars/a.zft")));
    }

    #[test]
    fn strmem_sorts_by_size_with_resource_totals() {
        let entries = vec![
            entry("small", "s.zft", 100),
            entry("big", "b1.zft", 5000),
            entry("big", "b2.zft", 3000),
        ];
        let lines = streaming_report(&entries, &[], true, "");
        let by_res = lines
            .iter()
            .position(|l| l == "BY RESOURCE (size on disk):")
            .unwrap();
        assert!(lines[by_res + 1].contains("big (2 asset(s))"));
        assert!(lines[by_res + 2].contains("small (1 asset(s))"));
        let by_asset = lines.iter().position(|l| l == "BY ASSET:").unwrap();
        assert!(lines[by_asset + 1].ends_with("big/b1.zft"));
        assert!(lines[by_asset + 3].ends_with("small/s.zft"));
    }

    #[test]
    fn long_reports_are_capped() {
        let entries: Vec<_> = (0..MAX_REPORT_LINES + 10)
            .map(|i| entry("r", &format!("{i:04}.zft"), 1))
            .collect();
        let lines = streaming_report(&entries, &[], false, "");
        assert!(lines.last().unwrap().contains("10 more"));
        assert!(lines.len() <= MAX_REPORT_LINES + 3);
    }
}
