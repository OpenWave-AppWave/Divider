//! Write-back comments built only from facts Divider knows
//! (contracts/tracker.md "Write-back bodies"): GitHub markdown with a hidden
//! marker, Jira ADF with a visible one.

use divider_proto::task::CommentFacts;
use serde_json::{Value, json};

/// Subjects listed.
const SUBJECTS: usize = 20;
/// Longest subject.
const SUBJECT_MAX: usize = 200;

/// The comment's lines: the first sentence (as parts) and the list items.
struct Lines {
    /// "the agent <outcome> " then where.
    outcome: String,
    /// `Some(branch)` or the folder.
    place: Place,
    host: String,
    items: Vec<String>,
}

enum Place {
    Branch(String),
    Folder(String),
}

fn lines(f: &CommentFacts) -> Lines {
    let mut items = Vec::new();
    if f.commits == 0 {
        items.push(format!("No commits since {}.", tick(&f.base)));
    } else {
        let s = if f.commits == 1 { "" } else { "s" };
        let files = if f.files == 1 { "file" } else { "files" };
        items.push(format!(
            "{} commit{s} since {}, {} {files} changed, +{} −{}",
            f.commits,
            tick(&f.base),
            f.files,
            f.insertions,
            f.deletions
        ));
        for subject in f.subjects.iter().take(SUBJECTS) {
            items.push(subject_text(subject));
        }
        if f.commits as usize > SUBJECTS {
            items.push(format!("… and {} more", f.commits as usize - SUBJECTS));
        }
    }
    let place = match (&f.branch, &f.folder) {
        (Some(b), _) => Place::Branch(b.clone()),
        (None, Some(folder)) => Place::Folder(folder.clone()),
        (None, None) => Place::Folder("the repository".into()),
    };
    Lines {
        outcome: f.outcome.text(),
        place,
        host: f.host.clone(),
        items,
    }
}

fn tick(s: &str) -> String {
    format!("`{}`", s.replace('`', "'"))
}

/// One line, ≤ 200 characters, backticks and `<` escaped.
fn subject_text(s: &str) -> String {
    let line = s.lines().next().unwrap_or("");
    let mut out: String = line.chars().take(SUBJECT_MAX).collect();
    if line.chars().count() > SUBJECT_MAX {
        out.push('…');
    }
    out.replace('`', "\\`").replace('<', "&lt;")
}

/// The GitHub comment.
pub fn github_markdown(f: &CommentFacts) -> String {
    let l = lines(f);
    let place = match &l.place {
        Place::Branch(b) => format!("on branch {}", tick(b)),
        Place::Folder(d) => format!("in {}", tick(d)),
    };
    let mut s = format!(
        "**Divider** · the agent {} {place} (host {}).\n\n",
        l.outcome,
        tick(&l.host)
    );
    for item in &l.items {
        s.push_str("- ");
        s.push_str(item);
        s.push('\n');
    }
    s.push('\n');
    s.push_str(&crate::github::hidden_marker(&f.marker));
    s.push('\n');
    s
}

/// The Jira comment (an ADF document).
pub fn jira_adf(f: &CommentFacts) -> Value {
    let l = lines(f);
    let text = |t: &str| json!({"type": "text", "text": t});
    let code = |t: &str| json!({"type": "text", "text": t, "marks": [{"type": "code"}]});
    let (word, where_) = match &l.place {
        Place::Branch(b) => (" on branch ", b.as_str()),
        Place::Folder(d) => (" in ", d.as_str()),
    };
    let first = json!({"type": "paragraph", "content": [
        {"type": "text", "text": "Divider", "marks": [{"type": "strong"}]},
        text(&format!(" · the agent {}{word}", l.outcome)),
        code(where_),
        text(" (host "),
        code(&l.host),
        text(")."),
    ]});
    let items: Vec<Value> = l
        .items
        .iter()
        .map(|i| {
            // Markdown escapes are for GitHub only.
            let plain = i.replace("\\`", "`").replace("&lt;", "<");
            json!({"type": "listItem", "content": [{"type": "paragraph", "content": [text(&plain)]}]})
        })
        .collect();
    json!({"type": "doc", "version": 1, "content": [
        first,
        {"type": "bulletList", "content": items},
        {"type": "paragraph", "content": [text(&f.marker)]},
    ]})
}

#[cfg(test)]
mod tests {
    use super::*;
    use divider_proto::task::Outcome;

    fn facts() -> CommentFacts {
        CommentFacts {
            outcome: Outcome::Done,
            branch: Some("PROJ-12-fix-login".into()),
            folder: None,
            host: "vps-1".into(),
            base: "main".into(),
            commits: 3,
            subjects: vec![
                "Fix redirect after login".into(),
                "Add regression test".into(),
                "Update changelog".into(),
            ],
            files: 5,
            insertions: 120,
            deletions: 14,
            marker: "divider-task 7f3a9c21#2".into(),
        }
    }

    #[test]
    fn github_comment_matches_the_contract() {
        assert_eq!(
            github_markdown(&facts()),
            "**Divider** · the agent finished its turn on branch `PROJ-12-fix-login` (host `vps-1`).\n\n\
             - 3 commits since `main`, 5 files changed, +120 −14\n\
             - Fix redirect after login\n\
             - Add regression test\n\
             - Update changelog\n\n\
             <!-- divider-task 7f3a9c21#2 -->\n"
        );
    }

    #[test]
    fn no_worktree_no_commits_many_commits_and_escaping() {
        let mut f = facts();
        f.branch = None;
        f.folder = Some("shop".into());
        f.commits = 0;
        f.subjects.clear();
        f.outcome = Outcome::Exited(2);
        let md = github_markdown(&f);
        assert!(
            md.contains("the agent exited with code 2 in `shop`"),
            "{md}"
        );
        assert!(md.contains("- No commits since `main`.\n"), "{md}");
        let mut f = facts();
        f.commits = 25;
        f.subjects = (0..20)
            .map(|i| format!("s{i} `x` <b>\nsecond line"))
            .collect();
        let md = github_markdown(&f);
        assert!(md.contains("- s0 \\`x\\` &lt;b>\n"), "{md}");
        assert!(md.contains("- … and 5 more\n"));
        assert!(!md.contains("second line"));
        f.subjects = vec!["y".repeat(300)];
        assert!(github_markdown(&f).contains(&format!("- {}…\n", "y".repeat(200))));
    }

    #[test]
    fn jira_document_carries_the_same_facts_and_a_visible_marker() {
        let doc = jira_adf(&facts());
        let md = crate::adf::to_markdown(&doc, &Default::default());
        assert_eq!(
            md,
            "**Divider** · the agent finished its turn on branch `PROJ-12-fix-login` (host `vps-1`).\n\n\
             - 3 commits since `main`, 5 files changed, +120 −14\n\
             - Fix redirect after login\n\
             - Add regression test\n\
             - Update changelog\n\n\
             divider-task 7f3a9c21#2"
        );
        assert!(crate::adf::plain_text(&doc).contains("divider-task 7f3a9c21#2"));
    }
}
