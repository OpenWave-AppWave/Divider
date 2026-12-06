//! The compare tab's patch (spec 016 research R13): the disk text against
//! the buffer as a unified diff with 3 lines of context, which gpui-kit's
//! `Diff` shows side by side.

/// A unified patch from `disk` (old, "On disk") to `buffer` (new, "Your changes").
pub fn patch(path: &str, disk: &str, buffer: &str) -> String {
    similar::TextDiff::from_lines(disk, buffer)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hunks_and_missing_final_newline() {
        let disk = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let mine = "a\nb\nC\nd\ne\nf\ng\nh";
        let p = patch("src/x.rs", disk, mine);
        let lines: Vec<&str> = p.lines().collect();
        assert_eq!(lines[0], "--- a/src/x.rs");
        assert_eq!(lines[1], "+++ b/src/x.rs");
        assert!(lines.iter().any(|l| l.starts_with("@@ -1,")), "{p}");
        assert!(lines.contains(&"-c") && lines.contains(&"+C"));
        assert!(p.contains("\\ No newline at end of file"), "{p}");
        assert_eq!(patch("x", "same\n", "same\n"), "", "no changes, no hunks");
    }
}
