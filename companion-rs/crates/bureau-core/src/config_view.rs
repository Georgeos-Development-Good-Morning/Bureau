//! What the settings window shows of config.toml and the keychain, read-only (stage E3).
//!
//! Only names and plain facts: a shortcut's id, label and kind (never its target, which can be a
//! URL with a key or a command line), a light's name and kind (never its address), a website's
//! name and host (never its path or query), the GitHub repositories, whether a key is saved
//! (never the key). `tests` below fill config.toml and the keychain with a sentinel in every
//! place and check it never comes out.

use serde::Serialize;

use crate::config::Config;
use crate::light_layout;
use crate::lights::MAX_LIGHTS;
use crate::secrets;
use crate::settings;
use crate::text::printable;

const MAX_LISTED: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShortcutView {
    pub id: String,
    pub label: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LightConfigView {
    pub id: String,
    pub name: String,
    pub kind: String,
}

/// A configured light as the layout editor needs it: the real id (it is sent back to name the
/// light in a group's members), the name, and the group that has it, if any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LayoutLightView {
    pub id: String,
    pub name: String,
    pub group: Option<String>,
}

/// A card on the board: a light in no group, or a group (then `members` is its light ids).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LayoutEntryView {
    pub id: String,
    pub name: String,
    pub members: Option<Vec<String>>,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GroupView {
    pub id: String,
    pub name: String,
    pub members: Vec<String>,
}

/// `[[light_groups]]` and `[light_board]` as the Lights page edits them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct LayoutView {
    /// Every entry, hidden or not, in board order.
    pub entries: Vec<LayoutEntryView>,
    pub groups: Vec<GroupView>,
    pub lights: Vec<LayoutLightView>,
    /// How many entries the board is sent now, and the most it takes.
    pub shown: usize,
    pub max_shown: usize,
    /// What reading the layout had to say (an id in `order` that names nothing, or why the
    /// layout could not be read).
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GithubView {
    /// `[github]` is in the file.
    pub configured: bool,
    pub repos: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TransitView {
    /// `Transit app`, `STM` or `none`.
    pub source: &'static str,
    pub stops: Vec<String>,
    /// When it asks, as written ("mon-fri 06:30-09:30"); empty: no limit written.
    pub hours: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SiteView {
    pub name: String,
    pub host: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SecretView {
    pub name: &'static str,
    pub label: &'static str,
    pub saved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigView {
    pub shortcuts: Vec<ShortcutView>,
    pub lights: Vec<LightConfigView>,
    pub layout: LayoutView,
    pub github: GithubView,
    pub transit: TransitView,
    pub websites: Vec<SiteView>,
    pub secrets: Vec<SecretView>,
}

/// The layout of the file's lights. A file `config::load` accepted has a readable one; if it is
/// not, the window gets an empty layout and the reason.
fn layout_view(rest: &toml::Table) -> LayoutView {
    let layout = match light_layout::of_rest(rest) {
        Ok(l) => l,
        Err(why) => {
            return LayoutView {
                max_shown: MAX_LIGHTS,
                warning: Some(printable(&why, 200)),
                ..LayoutView::default()
            };
        }
    };
    let (configured, _skipped) = crate::lights::lights(rest);
    let lights = configured
        .iter()
        .take(MAX_LISTED)
        .map(|l| LayoutLightView {
            id: l.id.clone(),
            name: printable(&l.name, 40),
            group: layout
                .groups
                .iter()
                .find(|g| g.members.contains(&l.id))
                .map(|g| g.id.clone()),
        })
        .collect();
    LayoutView {
        entries: layout
            .entries()
            .iter()
            .map(|e| LayoutEntryView {
                id: e.id.clone(),
                name: printable(&e.name, 64),
                members: e.group.clone(),
                hidden: e.hidden,
            })
            .collect(),
        groups: layout
            .groups
            .iter()
            .map(|g| GroupView {
                id: g.id.clone(),
                name: printable(&g.name, 64),
                members: g.members.clone(),
            })
            .collect(),
        lights,
        shown: layout.shown_count(),
        max_shown: MAX_LIGHTS,
        warning: layout.warning.clone(),
    }
}

fn str_of(t: &toml::Table, key: &str) -> Option<String> {
    match t.get(key)? {
        toml::Value::String(s) => Some(s.clone()),
        toml::Value::Integer(n) => Some(n.to_string()),
        _ => None,
    }
}

fn tables<'a>(rest: &'a toml::Table, key: &str) -> impl Iterator<Item = &'a toml::Table> {
    rest.get(key)
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
}

/// What shows where a host is unknown or isn't plain.
const DASH: &str = "\u{2014}";

/// The host of an address, for display. Parsed as a URL (no login, port, path, query or
/// fragment can come out of it) and shown only if it is plain: letters, digits, `.` and `-`, or
/// an IPv6 literal in brackets. Anything else (text that is not a URL, a host with odd
/// characters in it) shows as a dash, so a key pasted into the wrong field is never echoed.
pub fn host_of(url: &str) -> String {
    let plain = |h: &str| {
        !h.is_empty()
            && h.len() <= 253
            && h.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    };
    let ipv6 = |h: &str| {
        h.contains(':')
            && h.bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
    };
    match crate::text::hostname(url) {
        Some(h) if plain(&h) => h,
        Some(h) if ipv6(&h) => format!("[{h}]"),
        _ => DASH.to_string(),
    }
}

impl ConfigView {
    /// `saved(name)` says whether the secret `name` is in the keychain or the environment.
    pub fn new(cfg: &Config, saved: &dyn Fn(&str) -> bool) -> Self {
        let rest = &cfg.rest;
        let shortcuts = tables(rest, "shortcuts")
            .filter_map(|t| {
                let id = str_of(t, "id").filter(|s| !s.is_empty())?;
                Some(ShortcutView {
                    label: printable(&str_of(t, "label").unwrap_or_else(|| id.clone()), 40),
                    kind: printable(&str_of(t, "kind").unwrap_or_default(), 16),
                    id: printable(&id, 32),
                })
            })
            .take(MAX_LISTED)
            .collect();
        let (configured, _skipped) = crate::lights::lights(rest);
        let lights = configured
            .into_iter()
            .take(MAX_LISTED)
            .map(|l| LightConfigView {
                id: printable(&l.id, 32),
                name: printable(&l.name, 40),
                kind: printable(&l.kind, 16),
            })
            .collect();
        let github_table = rest.get("github").and_then(toml::Value::as_table);
        let github = GithubView {
            configured: rest.contains_key("github"),
            repos: github_table
                .and_then(|t| t.get("repos"))
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(toml::Value::as_str)
                .map(str::trim)
                .filter(|r| settings::repo_ok(r))
                .take(settings::MAX_REPOS)
                .map(str::to_string)
                .collect(),
        };
        let app = rest.get("transit_app").and_then(toml::Value::as_table);
        let stops: Vec<String> = app
            .map(|t| {
                tables_in(t, "stops")
                    .filter_map(|s| str_of(s, "label").or_else(|| str_of(s, "stop")))
                    .take(MAX_LISTED)
                    .map(|s| printable(&s, 40))
                    .collect()
            })
            .unwrap_or_default();
        let hours: Vec<String> = match app.and_then(|t| t.get("hours")) {
            Some(toml::Value::String(h)) => vec![printable(h, 40)],
            Some(toml::Value::Array(list)) => list
                .iter()
                .filter_map(toml::Value::as_str)
                .take(MAX_LISTED)
                .map(|h| printable(h, 40))
                .collect(),
            _ => Vec::new(),
        };
        let source = if !stops.is_empty() {
            "Transit app"
        } else if rest.contains_key("transit") {
            "STM"
        } else {
            "none"
        };
        let websites = tables(rest, "sites")
            .filter_map(|t| {
                let url = str_of(t, "url")?;
                let host = host_of(&url);
                Some(SiteView {
                    name: printable(&str_of(t, "name").unwrap_or_else(|| host.clone()), 40),
                    host,
                })
            })
            .take(MAX_LISTED)
            .collect();
        let secret_rows = settings::secret_names()
            .filter_map(secrets::by_name)
            .map(|s| SecretView {
                name: s.name,
                label: s.label,
                saved: saved(s.name),
            })
            .collect();
        Self {
            shortcuts,
            lights,
            layout: layout_view(rest),
            github,
            transit: TransitView {
                source,
                stops,
                hours,
            },
            websites,
            secrets: secret_rows,
        }
    }
}

fn tables_in<'a>(t: &'a toml::Table, key: &str) -> impl Iterator<Item = &'a toml::Table> {
    t.get(key)
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENTINEL: &str = "SENTINEL-CONFIG-VIEW-77b1";

    fn view(text: &str, saved: &dyn Fn(&str) -> bool) -> ConfigView {
        ConfigView::new(&crate::config::parse(text).unwrap(), saved)
    }

    #[test]
    fn an_empty_file_is_an_empty_view_with_every_key_not_set() {
        let v = view("", &|_| false);
        assert!(v.shortcuts.is_empty() && v.lights.is_empty() && v.websites.is_empty());
        assert_eq!(v.transit.source, "none");
        assert!(!v.github.configured);
        let names: Vec<_> = v.secrets.iter().map(|s| s.name).collect();
        assert_eq!(names, ["stm", "transit", "github", "govee"]);
        assert!(v.secrets.iter().all(|s| !s.saved));
    }

    #[test]
    fn it_lists_names_and_hides_targets_addresses_and_paths() {
        let text = format!(
            r#"
[[shortcuts]]
id = "lock"
label = "Lock"
kind = "lock"
target = "https://x.example/?key={SENTINEL}"
[[lights]]
id = "desk"
name = "Desk lamp"
kind = "govee"
ip = "10.9.8.7"
[github]
token = "{SENTINEL}"
repos = ["octo/cat", "a/b"]
[transit_app]
hours = ["mon-fri 06:30-09:30"]
api_key = "{SENTINEL}"
[[transit_app.stops]]
stop = "STM:101878"
label = "117"
[[sites]]
name = "Blog"
url = "https://user:{SENTINEL}@blog.example:8443/a/b?token={SENTINEL}#x"
"#
        );
        let v = view(&text, &|n| n == "github");
        assert_eq!(v.shortcuts[0].label, "Lock");
        assert_eq!(v.lights[0].name, "Desk lamp");
        assert_eq!(v.github.repos, ["octo/cat", "a/b"]);
        assert_eq!(v.transit.source, "Transit app");
        assert_eq!(v.transit.stops, ["117"]);
        assert_eq!(v.transit.hours, ["mon-fri 06:30-09:30"]);
        assert_eq!(v.websites[0].host, "blog.example");
        assert!(v.secrets.iter().any(|s| s.name == "github" && s.saved));
        let json = serde_json::to_string(&v).unwrap();
        assert!(!json.contains(SENTINEL), "{json}");
        assert!(!json.contains("10.9.8.7"), "{json}");
    }

    #[test]
    fn hosts_drop_login_port_path_query_and_fragment() {
        for (url, host) in [
            ("https://a.example/x?y#z", "a.example"),
            ("http://u:p@a.example:80/", "a.example"),
            ("https://[::1]:8080/", "[::1]"),
            ("https://A.Example/", "a.example"),
        ] {
            assert_eq!(host_of(url), host, "{url}");
        }
    }

    #[test]
    fn anything_that_is_not_a_plain_host_shows_a_dash_and_never_a_fragment_of_it() {
        for bad in [
            "https://admin:Pa/ss@nas.local",
            "https://x.example&key=SECRET",
            "x.example;SECRET",
            r"host\secretpath",
            "a.example",
            "my password is hunter2",
            "https://x.example;SECRET/",
            "https://x_y.example/",
            "",
        ] {
            let shown = host_of(bad);
            assert_eq!(shown, "\u{2014}", "{bad}");
        }
    }

    #[test]
    fn odd_shapes_in_the_file_are_skipped_not_fatal() {
        let v = view(
            "shortcuts = 3\nlights = \"x\"\n[github]\nrepos = [1, \"a/b\"]\n[[sites]]\nname = \"no url\"\n",
            &|_| false,
        );
        assert!(v.shortcuts.is_empty() && v.lights.is_empty() && v.websites.is_empty());
        assert_eq!(v.github.repos, ["a/b"]);
    }

    #[test]
    fn repositories_that_are_not_owner_slash_name_are_not_shown() {
        let v = view(
            "[github]\nrepos = [\"octo/cat\", \"../etc\", \"x y/z\", \"https://github.com/a/b\", \" a/b \", \"c/d\"]\n",
            &|_| false,
        );
        assert_eq!(v.github.repos, ["octo/cat", "a/b", "c/d"]);
    }

    #[test]
    fn the_layout_comes_in_board_order_with_hidden_and_the_shown_count() {
        let mut text = String::new();
        for id in ["a", "b", "c", "d", "e", "f", "g"] {
            text += &format!(
                "[[lights]]\nid = \"{id}\"\nname = \"Lamp {id}\"\nkind = \"govee\"\nip = \"10.9.8.7\"\n"
            );
        }
        text += "[[light_groups]]\nid = \"pair\"\nname = \"Pair\"\nmembers = [\"a\", \"b\"]\n";
        text += "[light_board]\norder = [\"g\", \"pair\", \"nowhere\"]\nhidden = [\"c\"]\n";
        let v = view(&text, &|_| false).layout;
        let ids: Vec<_> = v.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["g", "pair", "c", "d", "e", "f"]);
        assert_eq!(
            v.entries[1].members.as_deref(),
            Some(&["a".to_string(), "b".to_string()][..])
        );
        assert!(v.entries[0].members.is_none() && v.entries[2].hidden);
        assert_eq!((v.shown, v.max_shown), (5, 6));
        assert_eq!(v.groups.len(), 1);
        let a = v.lights.iter().find(|l| l.id == "a").unwrap();
        assert_eq!(a.group.as_deref(), Some("pair"));
        assert!(
            v.lights
                .iter()
                .find(|l| l.id == "g")
                .unwrap()
                .group
                .is_none()
        );
        assert!(v.warning.as_deref().unwrap().contains("nowhere"));
        let json = serde_json::to_string(&v).unwrap();
        assert!(!json.contains("10.9.8.7"), "{json}");
    }

    #[test]
    fn without_groups_every_light_is_an_entry_and_nothing_warns() {
        let v = view(
            "[[lights]]\nid = \"a\"\nname = \"A\"\nkind = \"govee\"\n",
            &|_| false,
        )
        .layout;
        assert_eq!(v.entries.len(), 1);
        assert!(v.groups.is_empty() && v.warning.is_none());
        assert_eq!(view("", &|_| false).layout.entries.len(), 0);
    }
}
