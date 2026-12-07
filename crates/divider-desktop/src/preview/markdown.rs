//! Markdown preview helpers (spec 022 research R6): which top-level block
//! a source line belongs to (approximate editor → preview scroll sync) and
//! how long to wait after typing before rendering again.

use std::time::Duration;

/// The first source line (0-based) of each top-level block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockMap {
    pub starts: Vec<u32>,
}

/// Top-level blocks of `source` (GFM: tables, task lists, front matter).
pub fn block_map(source: &str) -> BlockMap {
    let mut opts = markdown::ParseOptions::gfm();
    opts.constructs.frontmatter = true;
    let Ok(root) = markdown::to_mdast(source, &opts) else {
        return BlockMap::default();
    };
    let starts = root
        .children()
        .map(|c| {
            c.iter()
                .filter_map(|n| n.position())
                .map(|p| p.start.line.saturating_sub(1) as u32)
                .collect()
        })
        .unwrap_or_default();
    BlockMap { starts }
}

/// The block shown for an editor whose top visible line is `top_line`.
pub fn block_for_line(map: &BlockMap, top_line: u32) -> usize {
    map.starts
        .partition_point(|s| *s <= top_line)
        .saturating_sub(1)
}

/// The pause after typing before the preview renders again.
pub fn debounce(len: usize) -> Duration {
    if len > 1024 * 1024 {
        Duration::from_millis(600)
    } else {
        Duration::from_millis(300)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "---\ntitle: x\n---\n# Title\n\nPara one\ncontinues.\n\n- a\n- b\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```rust\nfn x() {}\n```\n";

    #[test]
    fn lines_map_to_blocks() {
        let m = block_map(DOC);
        assert_eq!(m.starts, vec![0, 3, 5, 8, 11, 15]);
        assert_eq!(block_for_line(&m, 0), 0);
        assert_eq!(block_for_line(&m, 4), 1);
        assert_eq!(block_for_line(&m, 6), 2);
        assert_eq!(block_for_line(&m, 9), 3);
        assert_eq!(block_for_line(&m, 13), 4);
        assert_eq!(block_for_line(&m, 99), 5);
    }

    #[test]
    fn empty_and_edited_documents() {
        let m = block_map("");
        assert!(m.starts.is_empty());
        assert_eq!(block_for_line(&m, 10), 0);
        let edited = format!("New intro.\n\n{DOC}");
        let m2 = block_map(&edited);
        assert_eq!(m2.starts[0], 0);
        // The front matter fence is a rule and text once it is not first.
        assert_eq!(m2.starts.len(), 8);
        assert_eq!(debounce(10), Duration::from_millis(300));
        assert_eq!(debounce(2 << 20), Duration::from_millis(600));
    }
}
