//! Project roots (contracts/servers.md "Roots", research R7): the outermost
//! folder holding one of the server's markers, walking up from the file's
//! folder to its repository (or, without one, up to the home folder or the
//! filesystem root); else the repository; else the file's folder. Never
//! the home folder, an ancestor of it or a filesystem/drive root.

use std::path::{Path, PathBuf};

/// The root for `file`, or `None` (`no_root`).
pub fn root(file: &Path, markers: &[String], home: &Path) -> Option<PathBuf> {
    root_with(file, markers, home, &|p: &Path| p.exists())
}

/// `root` with `exists` answering whether a path exists (tests use a
/// virtual tree).
pub fn root_with(
    file: &Path,
    markers: &[String],
    home: &Path,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let dir = file.parent()?;
    let repo = dir
        .ancestors()
        .find(|a| !a.as_os_str().is_empty() && exists(&a.join(".git")));
    let mut found = None;
    for a in dir.ancestors() {
        let at_limit = match repo {
            Some(r) => a == r,
            None => a == home || a.parent().is_none(),
        };
        if repo.is_none() && at_limit {
            break;
        }
        if markers.iter().any(|m| exists(&a.join(m))) {
            found = Some(a);
        }
        if at_limit {
            break;
        }
    }
    let result = found.or(repo).unwrap_or(dir);
    let bad = result.parent().is_none() || home.starts_with(result);
    (!bad).then(|| result.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn tree(paths: &[&str]) -> impl Fn(&Path) -> bool {
        let set: HashSet<PathBuf> = paths.iter().map(PathBuf::from).collect();
        move |p: &Path| set.contains(p)
    }

    fn m(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn r(file: &str, markers: &[&str], t: &dyn Fn(&Path) -> bool) -> Option<String> {
        root_with(Path::new(file), &m(markers), Path::new("/home/kc"), t)
            .map(|p| p.to_string_lossy().into_owned())
    }

    #[test]
    fn markers_repos_and_limits() {
        let t = tree(&[
            "/home/kc/ws/.git",
            "/home/kc/ws/Cargo.toml",
            "/home/kc/ws/crates/a/Cargo.toml",
            "/home/kc/Cargo.toml",
        ]);
        // Cargo workspace: the outermost Cargo.toml within the repository.
        assert_eq!(
            r("/home/kc/ws/crates/a/src/lib.rs", &["Cargo.toml"], &t).as_deref(),
            Some("/home/kc/ws")
        );
        // Markers above the repository are ignored; no marker → the repository.
        let t = tree(&[
            "/home/kc/mono/.git",
            "/home/kc/mono/x/y/z.py",
            "/home/kc/pyproject.toml",
        ]);
        assert_eq!(
            r("/home/kc/mono/x/y/z.py", &["pyproject.toml"], &t).as_deref(),
            Some("/home/kc/mono")
        );
        // Monorepo package.json: the root one.
        let t = tree(&[
            "/srv/m/.git",
            "/srv/m/package.json",
            "/srv/m/packages/web/package.json",
            "/srv/m/packages/web/tsconfig.json",
        ]);
        assert_eq!(
            r(
                "/srv/m/packages/web/src/a.ts",
                &["tsconfig.json", "jsconfig.json", "package.json"],
                &t
            )
            .as_deref(),
            Some("/srv/m")
        );
        // go.work above go.mod.
        let t = tree(&["/srv/g/.git", "/srv/g/go.work", "/srv/g/svc/go.mod"]);
        assert_eq!(
            r("/srv/g/svc/main.go", &["go.work", "go.mod"], &t).as_deref(),
            Some("/srv/g")
        );
        // No repository: markers up to (excluding) home; else the folder.
        let t = tree(&["/home/kc/p/pyproject.toml", "/home/kc/pyproject.toml"]);
        assert_eq!(
            r("/home/kc/p/src/a.py", &["pyproject.toml"], &t).as_deref(),
            Some("/home/kc/p")
        );
        assert_eq!(
            r("/home/kc/loose/a.py", &["pyproject.toml"], &t).as_deref(),
            Some("/home/kc/loose")
        );
        assert_eq!(
            r("/opt/x/a.c", &["CMakeLists.txt"], &tree(&[])).as_deref(),
            Some("/opt/x")
        );
        // A loose file in home, at the root, or a repository at home: none.
        assert_eq!(r("/home/kc/a.py", &["pyproject.toml"], &t), None);
        assert_eq!(r("/a.py", &[], &tree(&[])), None);
        assert_eq!(r("/home/kc/x/a.rs", &[], &tree(&["/home/kc/.git"])), None);
        // Settings markers replace built-ins (the caller passes them).
        let t = tree(&[
            "/srv/s/.git",
            "/srv/s/sub/custom.marker",
            "/srv/s/Cargo.toml",
        ]);
        assert_eq!(
            r("/srv/s/sub/a.rs", &["custom.marker"], &t).as_deref(),
            Some("/srv/s/sub")
        );
    }

    #[test]
    fn real_tree() {
        let dir = crate::fs::test_dir("lsp-root");
        std::fs::create_dir_all(dir.join("ws/.git")).unwrap();
        std::fs::create_dir_all(dir.join("ws/crates/a/src")).unwrap();
        std::fs::write(dir.join("ws/Cargo.toml"), "").unwrap();
        std::fs::write(dir.join("ws/crates/a/Cargo.toml"), "").unwrap();
        let got = root(
            &dir.join("ws/crates/a/src/lib.rs"),
            &m(&["Cargo.toml"]),
            Path::new("/nonexistent-home"),
        );
        assert_eq!(got, Some(dir.join("ws")));
    }
}
