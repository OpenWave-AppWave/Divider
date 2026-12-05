//! Remote files in the desktop (spec 015), the platform-independent part: the explorer's model,
//! quick open, the search panel, transfers and drag-out's temporary copies. The GPUI views are
//! in `ui::files`; files open in the editor (spec 016, `crate::editor`).

pub mod drag_out;
pub mod explorer;
pub mod quick_open;
pub mod search;
pub mod transfers;

/// `999 B`, `4.2 KB`, `840 MB`, `1.2 GB` (binary units, as the OS shows them).
pub fn human_size(n: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1024.0;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if v < 10.0 {
        format!("{v:.1} {}", UNITS[u])
    } else {
        format!("{v:.0} {}", UNITS[u])
    }
}

/// The message for an older host (contracts/desktop.md).
pub fn older_host(host: &str) -> String {
    format!("{host} runs an older Divider without file features. Update it from the Hosts view.")
}

#[cfg(test)]
mod tests {
    #[test]
    fn sizes() {
        assert_eq!(super::human_size(999), "999 B");
        assert_eq!(super::human_size(4300), "4.2 KB");
        assert_eq!(super::human_size(880_803_840), "840 MB");
    }
}
