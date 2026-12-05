//! Which project a folder belongs to (spec 010 research R4): the repository
//! root, and for a linked git worktree its main repository folder.

use std::path::{Path, PathBuf};

use divider_proto::rpc::VaultResolveResult;

/// The main repository folder of a linked worktree rooted at `root`
/// (`.git` file → `gitdir:` → `commondir` → the common dir's parent), or
/// `None` for a plain repository or a non-repository folder.
pub fn main_of(root: &Path) -> Option<PathBuf> {
    let dotgit = root.join(".git");
    if !dotgit.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(&dotgit).ok()?;
    let gitdir = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
    let gitdir = root.join(gitdir);
    let common = std::fs::read_to_string(gitdir.join("commondir")).ok()?;
    let common = gitdir.join(common.trim()).canonicalize().ok()?;
    let main = common.parent()?.to_path_buf();
    // A bare common dir has no work tree to compare with.
    (common.file_name()? == ".git" && main.is_dir()).then_some(main)
}

/// Whether a session whose project is `session_project` may hold a key of
/// the vault project at `grant_project`: the same folder, or a linked
/// worktree of it. Nested independent repositories do not match.
pub fn matches(session_project: &str, grant_project: &str) -> bool {
    let Ok(grant) = Path::new(grant_project).canonicalize() else {
        return false;
    };
    let Ok(session) = Path::new(session_project).canonicalize() else {
        return false;
    };
    session == grant || main_of(&session).is_some_and(|m| m == grant)
}

/// `vault.resolve`: the project of `path` (`~` expanded), which must be an
/// existing directory.
pub fn resolve(path: &str) -> Result<VaultResolveResult, String> {
    let expanded = match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\') => {
            let home = crate::paths::home_dir().ok_or("the home folder is unknown")?;
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(path),
    };
    let canon = expanded
        .canonicalize()
        .map_err(|e| format!("{path}: {e}"))?;
    if !canon.is_dir() {
        return Err(format!("{path} is not a folder"));
    }
    let project = PathBuf::from(crate::session::project_of(&canon));
    let main = main_of(&project);
    Ok(VaultResolveResult {
        project: project.to_string_lossy().into_owned(),
        main: main.map(|m| m.to_string_lossy().into_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_repo_linked_worktree_nested_and_plain_folders() {
        let base = crate::daemon::tests::test_dir("vault-project");
        let main = base.join("shop");
        std::fs::create_dir_all(main.join(".git/worktrees/wt1")).unwrap();
        std::fs::create_dir_all(main.join("src/deep")).unwrap();
        // A linked worktree: `.git` file → gitdir → commondir.
        let wt = base.join("shop-wt1");
        std::fs::create_dir_all(wt.join("src")).unwrap();
        std::fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", main.join(".git/worktrees/wt1").display()),
        )
        .unwrap();
        std::fs::write(main.join(".git/worktrees/wt1/commondir"), "../..\n").unwrap();
        // A nested independent repository.
        let nested = main.join("vendor/lib");
        std::fs::create_dir_all(nested.join(".git")).unwrap();
        let plain = base.join("notes");
        std::fs::create_dir_all(&plain).unwrap();
        let s = |p: &Path| p.canonicalize().unwrap().to_string_lossy().into_owned();

        let r = resolve(main.join("src/deep").to_str().unwrap()).unwrap();
        assert_eq!(r.project, s(&main));
        assert_eq!(r.main, None);
        let r = resolve(wt.join("src").to_str().unwrap()).unwrap();
        assert_eq!(r.project, s(&wt));
        assert_eq!(r.main, Some(s(&main)));
        assert_eq!(
            resolve(nested.to_str().unwrap()).unwrap().project,
            s(&nested)
        );
        // A folder outside any repository is its own project (here the test
        // directory may sit inside a checkout: its root then).
        let plain_project = crate::session::project_of(&plain.canonicalize().unwrap());
        assert_eq!(
            resolve(plain.to_str().unwrap()).unwrap().project,
            plain_project
        );
        assert!(resolve(base.join("missing").to_str().unwrap()).is_err());
        std::fs::write(base.join("file"), "x").unwrap();
        assert!(resolve(base.join("file").to_str().unwrap()).is_err());

        assert!(matches(&s(&main), &s(&main)));
        assert!(
            matches(&s(&wt), &s(&main)),
            "a linked worktree matches its main folder"
        );
        assert!(!matches(&s(&main), &s(&wt)), "not the other way round");
        assert!(
            !matches(&s(&nested), &s(&main)),
            "nested repositories are separate"
        );
        assert!(!matches(&plain_project, &s(&main)));
        assert!(!matches(&s(&main), "/nonexistent/x"));
    }
}
