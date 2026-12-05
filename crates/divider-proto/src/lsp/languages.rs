//! The one language table both sides use (research R6, R7): LSP language
//! ids, file names, the desktop's grammar and line-comment token, and the
//! built-in language servers with their root markers.

/// A language the editor knows.
#[derive(Debug, PartialEq, Eq)]
pub struct Language {
    /// LSP `languageId`.
    pub id: &'static str,
    /// Exact file names (`Cargo.lock`) and `*.ext` patterns.
    pub names: &'static [&'static str],
    /// gpui-kit grammar name (a desktop feature), if highlighted.
    pub grammar: Option<&'static str>,
    pub line_comment: Option<&'static str>,
    /// Built-in server names, first found wins.
    pub servers: &'static [&'static str],
}

/// A language server Divider knows without settings.
#[derive(Debug, PartialEq, Eq)]
pub struct BuiltinServer {
    pub name: &'static str,
    pub command: &'static [&'static str],
    /// Root markers (outermost within the repository wins).
    pub markers: &'static [&'static str],
    /// `initializationOptions` as JSON.
    pub init_options: Option<&'static str>,
}

const PY: &[&str] = &["pyright-langserver", "basedpyright-langserver", "pylsp"];
const TS: &[&str] = &["typescript-language-server"];
const C: &[&str] = &["clangd"];

pub static LANGUAGES: &[Language] = &[
    Language {
        id: "rust",
        names: &["*.rs"],
        grammar: Some("rust"),
        line_comment: Some("//"),
        servers: &["rust-analyzer"],
    },
    Language {
        id: "typescript",
        names: &["*.ts", "*.mts", "*.cts"],
        grammar: Some("typescript"),
        line_comment: Some("//"),
        servers: TS,
    },
    Language {
        id: "typescriptreact",
        names: &["*.tsx"],
        grammar: Some("tsx"),
        line_comment: Some("//"),
        servers: TS,
    },
    Language {
        id: "javascript",
        names: &["*.js", "*.mjs", "*.cjs"],
        grammar: Some("javascript"),
        line_comment: Some("//"),
        servers: TS,
    },
    Language {
        id: "javascriptreact",
        names: &["*.jsx"],
        grammar: Some("javascript"),
        line_comment: Some("//"),
        servers: TS,
    },
    Language {
        id: "python",
        names: &["*.py", "*.pyi"],
        grammar: Some("python"),
        line_comment: Some("#"),
        servers: PY,
    },
    Language {
        id: "go",
        names: &["*.go"],
        grammar: Some("go"),
        line_comment: Some("//"),
        servers: &["gopls"],
    },
    Language {
        id: "c",
        names: &["*.c", "*.h"],
        grammar: Some("c"),
        line_comment: Some("//"),
        servers: C,
    },
    Language {
        id: "cpp",
        names: &["*.cc", "*.cpp", "*.cxx", "*.hpp", "*.hh"],
        grammar: Some("cpp"),
        line_comment: Some("//"),
        servers: C,
    },
    Language {
        id: "jsonc",
        names: &["tsconfig.json", ".eslintrc", "*.jsonc"],
        grammar: Some("json"),
        line_comment: Some("//"),
        servers: &["vscode-json-language-server"],
    },
    Language {
        id: "json",
        names: &["*.json"],
        grammar: Some("json"),
        line_comment: None,
        servers: &["vscode-json-language-server"],
    },
    Language {
        id: "yaml",
        names: &["*.yml", "*.yaml"],
        grammar: Some("yaml"),
        line_comment: Some("#"),
        servers: &["yaml-language-server"],
    },
    Language {
        id: "toml",
        names: &["Cargo.lock", "*.toml"],
        grammar: Some("toml"),
        line_comment: Some("#"),
        servers: &["taplo"],
    },
    Language {
        id: "shellscript",
        names: &[".bashrc", ".profile", ".bash_profile", "*.sh", "*.bash"],
        grammar: Some("bash"),
        line_comment: Some("#"),
        servers: &["bash-language-server"],
    },
    Language {
        id: "css",
        names: &["*.css"],
        grammar: Some("css"),
        line_comment: None,
        servers: &["vscode-css-language-server"],
    },
    Language {
        id: "html",
        names: &["*.html", "*.htm"],
        grammar: Some("html"),
        line_comment: None,
        servers: &["vscode-html-language-server"],
    },
    Language {
        id: "markdown",
        names: &["*.md", "*.markdown"],
        grammar: Some("markdown"),
        line_comment: None,
        servers: &["marksman"],
    },
    Language {
        id: "diff",
        names: &["*.diff", "*.patch"],
        grammar: Some("diff"),
        line_comment: None,
        servers: &[],
    },
];

const PY_MARKERS: &[&str] = &[
    "pyproject.toml",
    "pyrightconfig.json",
    "setup.py",
    "setup.cfg",
    "requirements.txt",
];

pub static SERVERS: &[BuiltinServer] = &[
    BuiltinServer {
        name: "rust-analyzer",
        command: &["rust-analyzer"],
        markers: &["Cargo.toml"],
        init_options: None,
    },
    BuiltinServer {
        name: "typescript-language-server",
        command: &["typescript-language-server", "--stdio"],
        markers: &["tsconfig.json", "jsconfig.json", "package.json"],
        init_options: None,
    },
    BuiltinServer {
        name: "pyright-langserver",
        command: &["pyright-langserver", "--stdio"],
        markers: PY_MARKERS,
        init_options: None,
    },
    BuiltinServer {
        name: "basedpyright-langserver",
        command: &["basedpyright-langserver", "--stdio"],
        markers: PY_MARKERS,
        init_options: None,
    },
    BuiltinServer {
        name: "pylsp",
        command: &["pylsp"],
        markers: PY_MARKERS,
        init_options: None,
    },
    BuiltinServer {
        name: "gopls",
        command: &["gopls"],
        markers: &["go.work", "go.mod"],
        // gopls relies on the client's file watching otherwise (research R8).
        init_options: Some(r#"{"fileWatcher":"fsnotify"}"#),
    },
    BuiltinServer {
        name: "clangd",
        command: &["clangd"],
        markers: &["compile_commands.json", ".clangd", "CMakeLists.txt"],
        init_options: None,
    },
    BuiltinServer {
        name: "vscode-json-language-server",
        command: &["vscode-json-language-server", "--stdio"],
        markers: &[],
        init_options: None,
    },
    BuiltinServer {
        name: "yaml-language-server",
        command: &["yaml-language-server", "--stdio"],
        markers: &[],
        init_options: None,
    },
    BuiltinServer {
        name: "taplo",
        command: &["taplo", "lsp", "stdio"],
        markers: &[],
        init_options: None,
    },
    BuiltinServer {
        name: "bash-language-server",
        command: &["bash-language-server", "start"],
        markers: &[],
        init_options: None,
    },
    BuiltinServer {
        name: "vscode-css-language-server",
        command: &["vscode-css-language-server", "--stdio"],
        markers: &[],
        init_options: None,
    },
    BuiltinServer {
        name: "vscode-html-language-server",
        command: &["vscode-html-language-server", "--stdio"],
        markers: &[],
        init_options: None,
    },
    BuiltinServer {
        name: "marksman",
        command: &["marksman", "server"],
        markers: &[],
        init_options: None,
    },
];

/// The grammars the desktop enables (gpui-kit features, plus JSON in the base set).
pub const GRAMMARS: &[&str] = &[
    "rust",
    "toml",
    "yaml",
    "markdown",
    "bash",
    "python",
    "javascript",
    "typescript",
    "tsx",
    "go",
    "c",
    "cpp",
    "html",
    "css",
    "diff",
    "json",
];

/// The language of a file name (no folders): exact names before `*.ext`
/// patterns, extensions compared case-insensitively.
pub fn language_for(file_name: &str) -> Option<&'static Language> {
    let name = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    if let Some(l) = LANGUAGES
        .iter()
        .find(|l| l.names.iter().any(|n| !n.starts_with("*.") && *n == name))
    {
        return Some(l);
    }
    let (_, ext) = name.rsplit_once('.')?;
    if ext.is_empty() || name.starts_with('.') && !name[1..].contains('.') {
        return None;
    }
    LANGUAGES.iter().find(|l| {
        l.names.iter().any(|n| {
            n.strip_prefix("*.")
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        })
    })
}

/// A language by its LSP id.
pub fn language(id: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|l| l.id == id)
}

pub fn builtin(name: &str) -> Option<&'static BuiltinServer> {
    SERVERS.iter().find(|s| s.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(name: &str) -> Option<&'static str> {
        language_for(name).map(|l| l.id)
    }

    #[test]
    fn every_listed_name() {
        for l in LANGUAGES {
            for n in l.names {
                let file = n.replace("*.", "file.");
                // `*.json` loses to exact jsonc names only for those names.
                assert_eq!(id(&file), Some(l.id), "{file}");
                if let Some(ext) = n.strip_prefix("*.") {
                    assert_eq!(id(&format!("X.{}", ext.to_uppercase())), Some(l.id));
                }
            }
        }
        assert_eq!(id("Cargo.lock"), Some("toml"));
        assert_eq!(id(".bashrc"), Some("shellscript"));
        assert_eq!(id("tsconfig.json"), Some("jsonc"));
        assert_eq!(id("package.json"), Some("json"));
        assert_eq!(id("/home/kc/src/main.RS"), Some("rust"));
        assert_eq!(id("C:\\x\\a.Py"), Some("python"));
        for unknown in ["README", "a.xyz", ".gitignore", "Makefile", "a.", ".rs"] {
            assert_eq!(id(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn servers_and_grammars() {
        let mut names: Vec<_> = SERVERS.iter().map(|s| s.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), SERVERS.len(), "server names are unique");
        for l in LANGUAGES {
            if let Some(g) = l.grammar {
                assert!(GRAMMARS.contains(&g), "{g}");
            }
            for s in l.servers {
                assert!(builtin(s).is_some(), "{s}");
            }
        }
        assert_eq!(GRAMMARS.len(), 16);
        let gopls = builtin("gopls").unwrap();
        let opts: serde_json::Value = serde_json::from_str(gopls.init_options.unwrap()).unwrap();
        assert_eq!(opts["fileWatcher"], "fsnotify");
    }
}
