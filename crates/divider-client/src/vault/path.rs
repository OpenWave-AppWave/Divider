//! Where the vault file lives (spec 010 contracts/vault-file.md "Location").

use std::io;
use std::path::PathBuf;

/// The folder of `vault.json`: `%APPDATA%\Divider` on Windows, else
/// `$XDG_CONFIG_HOME/divider` or `~/.config/divider`.
pub fn vault_dir() -> io::Result<PathBuf> {
    let missing =
        |what: &str| io::Error::new(io::ErrorKind::NotFound, format!("{what} is not set"));
    if cfg!(windows) {
        let appdata = std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .ok_or_else(|| missing("APPDATA"))?;
        return Ok(PathBuf::from(appdata).join("Divider"));
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Ok(xdg.join("divider"));
    }
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| missing("HOME"))?;
    Ok(PathBuf::from(home).join(".config").join("divider"))
}

/// The vault file of this machine.
pub fn vault_file() -> io::Result<PathBuf> {
    Ok(vault_dir()?.join("vault.json"))
}

/// Creates the folder (0700 on Unix; on Windows the profile's ACL applies).
pub fn create_dir(dir: &std::path::Path) -> io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn xdg_then_home() {
        // One test owns these variables (no other test in this crate reads them).
        let old_xdg = std::env::var_os("XDG_CONFIG_HOME");
        // SAFETY: tests in this module run in one thread for this block.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", "/cfg") };
        assert_eq!(
            vault_file().unwrap(),
            PathBuf::from("/cfg/divider/vault.json")
        );
        unsafe { std::env::set_var("XDG_CONFIG_HOME", "relative") };
        let home = std::env::var_os("HOME").unwrap();
        assert_eq!(
            vault_file().unwrap(),
            PathBuf::from(home).join(".config/divider/vault.json")
        );
        match old_xdg {
            Some(v) => unsafe { std::env::set_var("XDG_CONFIG_HOME", v) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
    }
}
