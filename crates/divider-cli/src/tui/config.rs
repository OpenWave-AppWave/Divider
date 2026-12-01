//! The owner's optional `tui.toml` (contracts/cli.md): `prefix` and `theme`.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::theme::ThemeSetting;

#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// `ctrl+b` when unset.
    pub prefix: Option<String>,
    pub theme: ThemeSetting,
}

/// `$XDG_CONFIG_HOME/divider/tui.toml` or `~/.config/divider/tui.toml`;
/// `%APPDATA%\divider\tui.toml` on Windows.
pub fn path() -> Option<PathBuf> {
    let var = |k: &str| {
        std::env::var_os(k)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let dir = if cfg!(windows) {
        var("APPDATA")?
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))?
    };
    Some(dir.join("divider").join("tui.toml"))
}

/// The config at `path`; defaults when the file does not exist. A file that
/// cannot be read or parsed is an error naming it (the owner wrote it).
pub fn load(path: Option<&Path>) -> Result<Config, String> {
    let Some(path) = path else {
        return Ok(Config::default());
    };
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_values_and_errors() {
        let dir = std::env::temp_dir().join(format!("divider-tui-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("tui.toml");
        assert_eq!(load(Some(&file)).unwrap(), Config::default());
        assert_eq!(load(None).unwrap(), Config::default());
        std::fs::write(&file, "prefix = \"ctrl+a\"\ntheme = \"dawn\"\n").unwrap();
        assert_eq!(
            load(Some(&file)).unwrap(),
            Config {
                prefix: Some("ctrl+a".into()),
                theme: ThemeSetting::Dawn
            }
        );
        for bad in [
            "prefix = 3",
            "theme = \"sepia\"",
            "prefx = \"ctrl+a\"",
            "[[",
        ] {
            std::fs::write(&file, bad).unwrap();
            let err = load(Some(&file)).unwrap_err();
            assert!(err.contains("tui.toml"), "{bad}: {err}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
