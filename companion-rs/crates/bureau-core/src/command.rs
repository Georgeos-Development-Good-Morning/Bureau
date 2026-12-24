//! What this program's command line is called, in the texts that tell a person to run it.
//!
//! The installer ships it as `bureau-cli` (Windows file names ignore case, and the tray app is
//! `Bureau.exe`); built by cargo it is `bureau`. A text names the one that sits beside the
//! running program, so what a person is told to type exists on their computer. Every such text
//! says it through `run`, here and nowhere else (`every_command_the_texts_name_exists` reads the
//! calls).

use std::path::Path;
use std::sync::OnceLock;

/// The installed command line program's name (what `installer/build.sh` copies it to).
pub const INSTALLED: &str = "bureau-cli";
/// What cargo calls it.
pub const BUILT: &str = "bureau";

/// `INSTALLED` when that program is in `dir`, else `BUILT`.
pub fn beside(dir: &Path) -> &'static str {
    let there = ["bureau-cli.exe", "bureau-cli"]
        .iter()
        .any(|n| dir.join(n).is_file());
    if there { INSTALLED } else { BUILT }
}

/// The command's name next to the running program (found once).
pub fn name() -> &'static str {
    static NAME: OnceLock<&'static str> = OnceLock::new();
    NAME.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(beside))
            .unwrap_or(BUILT)
    })
}

/// `sub` as a person types it: `bureau-cli pair`.
pub fn run(sub: &str) -> String {
    format!("{} {sub}", name())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installed_name_is_used_only_where_that_program_is() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(beside(dir.path()), BUILT);
        std::fs::write(dir.path().join("bureau-cli.exe"), "").unwrap();
        assert_eq!(beside(dir.path()), INSTALLED);
        assert_eq!(beside(&dir.path().join("missing")), BUILT);
    }

    #[test]
    fn a_command_is_the_name_and_what_follows() {
        assert_eq!(run("pair"), format!("{} pair", name()));
    }
}
