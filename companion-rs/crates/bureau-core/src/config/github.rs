//! `[github]`: the GitHub tab's repositories and switches. The token is not here: it is a secret
//! (`secrets::GITHUB`), joined to this section where the feed is built.

use crate::text::printable;

/// Repositories (tiles) on the board, and in the settings window.
pub const MAX_REPOS: usize = 6;

/// The section, as the feed and the settings window both use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubSection {
    /// "owner/name" that pass `valid_repo`, in the order of the board's tiles, at most
    /// `MAX_REPOS`. What the file lists beyond that, or that isn't a repository, is left out
    /// with a note.
    pub repos: Vec<String>,
    /// Send the year's contributions (the chart's weeks, total and streak).
    pub show_contributions: bool,
    /// "owner/name" of the repository that publishes the board's firmware ("" = none). Empty in
    /// `[github]` means `[updates] repo`.
    pub firmware_repo: String,
    /// The plan's included Actions minutes, which no API returns.
    pub actions_included_minutes: Option<u32>,
    /// Whose Actions minutes to read ("" = the owner of the first listed repository).
    pub minutes_owner: String,
    /// Show the month's Actions minutes (off unless asked for).
    pub minutes: bool,
}

impl Default for GithubSection {
    fn default() -> Self {
        Self {
            repos: Vec::new(),
            show_contributions: true,
            firmware_repo: String::new(),
            actions_included_minutes: None,
            minutes_owner: String::new(),
            minutes: false,
        }
    }
}

/// `owner/name` as GitHub spells them: letters, digits, `-`, `_` and `.` on both sides, each side
/// 1 to 100 characters, not `.` or `..` and with no `..` anywhere (which would walk a path).
/// The one rule for the settings window, the feed and the pull-request addresses it builds.
pub fn valid_repo(repo: &str) -> bool {
    let part = |p: &str| {
        (1..=100).contains(&p.len())
            && p != "."
            && p != ".."
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    repo.split_once('/')
        .is_some_and(|(o, n)| part(o) && part(n))
        && !repo.contains("..")
}

/// The `[github]` section; None when the file has none (the GitHub tab is then off and its token
/// is never asked for). What it leaves out goes in `notes`.
pub fn read(rest: &toml::Table, notes: &mut Vec<String>) -> Option<GithubSection> {
    let section = rest.get("github")?;
    let mut repos = Vec::new();
    if let Some(list) = section.get("repos").and_then(toml::Value::as_array) {
        for r in list {
            // As written: the feed never trimmed, so " you/x" is left out in the window too.
            let text = r.as_str().map_or_else(|| r.to_string(), str::to_owned);
            if !valid_repo(&text) {
                notes.push(format!(
                    "[github] repos: {:?} is not owner/name; it is left out",
                    printable(&text, 80)
                ));
            } else if repos.len() == MAX_REPOS {
                notes.push(format!(
                    "[github] repos: the board shows {MAX_REPOS}; {:?} is left out",
                    printable(&text, 80)
                ));
            } else {
                repos.push(text);
            }
        }
    }
    let text = |key: &str| {
        section
            .get(key)
            .and_then(toml::Value::as_str)
            .map(|s| s.trim().to_owned())
    };
    let firmware_repo = text("firmware_repo")
        .filter(|s| !s.is_empty())
        .or_else(|| {
            rest.get("updates")
                .and_then(|u| u.get("repo"))
                .and_then(toml::Value::as_str)
                .map(|s| s.trim().to_owned())
        })
        .unwrap_or_default();
    let included = section
        .get("actions_included_minutes")
        .and_then(toml::Value::as_integer)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n <= 1_000_000_000);
    Some(GithubSection {
        repos,
        show_contributions: section
            .get("show_contributions")
            .and_then(toml::Value::as_bool)
            .unwrap_or(true),
        firmware_repo,
        actions_included_minutes: included,
        minutes_owner: text("minutes_owner").unwrap_or_default(),
        minutes: section
            .get("minutes")
            .and_then(toml::Value::as_bool)
            .unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_text(text: &str) -> (Option<GithubSection>, Vec<String>) {
        let mut notes = Vec::new();
        let s = read(&text.parse().unwrap(), &mut notes);
        (s, notes)
    }

    #[test]
    fn no_section_is_none_and_an_empty_one_has_the_defaults() {
        assert_eq!(read_text(""), (None, vec![]));
        assert_eq!(
            read_text("[github]\n"),
            (Some(GithubSection::default()), vec![])
        );
    }

    #[test]
    fn the_section_is_read_with_its_fallbacks() {
        let (s, notes) = read_text(
            "[updates]\nrepo = \" me/fw \"\n[github]\nrepos = [\"a/b\", \"c/d\"]\nshow_contributions = false\nactions_included_minutes = 3000\nminutes_owner = \" org \"\nminutes = true\n",
        );
        assert!(notes.is_empty(), "{notes:?}");
        let s = s.unwrap();
        assert_eq!(s.repos, ["a/b", "c/d"]);
        assert!(!s.show_contributions && s.minutes);
        assert_eq!(s.firmware_repo, "me/fw", "[updates] repo when not given");
        assert_eq!(s.actions_included_minutes, Some(3000));
        assert_eq!(s.minutes_owner, "org");
        let (s, _) = read_text(
            "[github]\nfirmware_repo = \"x/y\"\nactions_included_minutes = -1\n[updates]\nrepo = \"me/fw\"\n",
        );
        let s = s.unwrap();
        assert_eq!(s.firmware_repo, "x/y");
        assert_eq!(s.actions_included_minutes, None);
    }

    #[test]
    fn a_repository_that_is_not_owner_name_or_past_six_is_left_out_with_a_note() {
        let long = "a".repeat(101);
        let (s, notes) = read_text(&format!(
            "[github]\nrepos = [\"a/1\", \" a/2\", 5, \"{long}/x\", \"a/3\", \"a/4\", \"a/5\", \"a/6\", \"a/7\"]\n"
        ));
        assert_eq!(s.unwrap().repos, ["a/1", "a/3", "a/4", "a/5", "a/6", "a/7"]);
        assert_eq!(notes.len(), 3, "{notes:?}");
        let (s, notes) = read_text(
            "[github]\nrepos = [\"a/1\", \"a/2\", \"a/3\", \"a/4\", \"a/5\", \"a/6\", \"a/7\"]\n",
        );
        assert_eq!(s.unwrap().repos.len(), MAX_REPOS);
        assert!(notes[0].contains("shows 6"), "{notes:?}");
    }

    #[test]
    fn repository_names_follow_githubs_spelling() {
        for ok in [
            "a/b",
            "Owner-1/repo_name.x",
            &format!("{}/{}", "o".repeat(100), "n".repeat(100)),
        ] {
            assert!(valid_repo(ok), "{ok}");
        }
        for bad in [
            "",
            "a",
            "a/",
            "/b",
            "a/b/c",
            "./b",
            "a/..",
            "a..b/c",
            "a/b c",
            " a/b",
            "a/b?x",
            "me/app\n",
            "a/.",
            "me/\u{e4}",
            "me/app#",
            "https://x/y",
            &format!("{}/b", "o".repeat(101)),
            &format!("a/{}", "n".repeat(101)),
        ] {
            assert!(!valid_repo(bad), "{bad:?}");
        }
    }
}
