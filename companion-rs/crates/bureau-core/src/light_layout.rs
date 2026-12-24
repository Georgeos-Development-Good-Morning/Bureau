//! Which lights the board shows, in what order, and which of them are groups
//! (`[[light_groups]]` and `[light_board]` in config.toml; docs/superpowers/specs/
//! 2026-12-04-lights-redesign-design.md).
//!
//! The companion owns this: the board stores nothing about it and asks to hide or show an
//! entry. Everything here but the two file helpers is pure. The Python companion ignores both
//! tables (its config reader only looks at the sections it knows), so one file serves both.

use std::path::Path;

use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

use crate::board_slots::{self, takes_id};
use crate::config::edit::{EditError, IfMissing, edit};
use crate::config::{self, CONFIG_FILE};
use crate::lights::{LightConfig, MAX_LIGHTS};
use crate::text::printable;

/// Members of one group.
pub const MAX_MEMBERS: usize = 8;
/// Entries in `all` (PROTOCOL.md `lights`).
pub const MAX_ALL: usize = 16;
/// The most a settings write may carry in one list: far above any real layout.
const MAX_LIST: usize = 64;
/// A group name is only shown (the board cuts it to `board_slots::LIGHT_NAME`); this just bounds
/// what is stored.
const NAME_MAX_BYTES: usize = 64;
/// What a save made from a layout the file no longer has is told (and the editor, before it).
pub const STALE_NOTE: &str =
    "config.toml changed since this page loaded the lights. Discard your changes to load it again.";

mod review;
pub use review::{LayoutReview, NewGroup, NewGroupReview, Problem, ReviewedEntry, review};

/// One `[[light_groups]]` table.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LightGroup {
    pub id: String,
    pub name: String,
    pub members: Vec<String>,
}

/// `[light_board]`: `order` first, then the rest in file order; `hidden` is not sent.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LightBoard {
    pub order: Vec<String>,
    pub hidden: Vec<String>,
}

/// A card: a light that is in no group, or a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    /// Some: a group, with its members' light ids.
    pub group: Option<Vec<String>>,
    pub hidden: bool,
}

/// What `[[light_groups]]` and `[light_board]` come to, over the configured lights.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Layout {
    pub groups: Vec<LightGroup>,
    pub board: LightBoard,
    entries: Vec<Entry>,
    /// Ids in `order` or `hidden` that name no entry, as one line for the log.
    pub warning: Option<String>,
}

fn text(item: &toml::Value) -> Option<String> {
    match item {
        toml::Value::String(s) => Some(s.clone()),
        toml::Value::Integer(n) => Some(n.to_string()),
        _ => None,
    }
}

fn strings(table: &toml::Table, section: &str, key: &str) -> Result<Vec<String>, String> {
    match table.get(key) {
        None => Ok(Vec::new()),
        Some(toml::Value::Array(items)) => items
            .iter()
            .map(|v| match v {
                toml::Value::String(s) => Ok(s.clone()),
                _ => Err(format!("{section}.{key} must be a list of ids")),
            })
            .collect(),
        Some(_) => Err(format!("{section}.{key} must be a list of ids")),
    }
}

fn shown_id(id: &str) -> String {
    printable(id, 32)
}

fn read_groups(rest: &toml::Table) -> Result<Vec<LightGroup>, String> {
    let items = match rest.get("light_groups") {
        None => return Ok(Vec::new()),
        Some(toml::Value::Array(items)) => items,
        Some(_) => return Err("light_groups must be written [[light_groups]]".into()),
    };
    let mut out = Vec::new();
    for (n, item) in items.iter().enumerate() {
        let n = n + 1;
        let Some(t) = item.as_table() else {
            return Err(format!("light group {n}: not a table"));
        };
        let id = t.get("id").and_then(text).unwrap_or_default();
        if id.is_empty() {
            return Err(format!("light group {n}: it has no id"));
        }
        let name = match t.get("name") {
            None => id.clone(),
            Some(v) => text(v)
                .ok_or_else(|| format!("light group {}: name must be text", shown_id(&id)))?,
        };
        let members = strings(t, &format!("light group {}", shown_id(&id)), "members")?;
        out.push(LightGroup { id, name, members });
    }
    Ok(out)
}

fn read_board(rest: &toml::Table) -> Result<LightBoard, String> {
    match rest.get("light_board") {
        None => Ok(LightBoard::default()),
        Some(toml::Value::Table(t)) => Ok(LightBoard {
            order: strings(t, "light_board", "order")?,
            hidden: strings(t, "light_board", "hidden")?,
        }),
        Some(_) => Err("light_board must be a table".into()),
    }
}

/// The layout of `lights` (the `[[lights]]` of the same file) under `rest`'s `[[light_groups]]`
/// and `[light_board]`. `Err` names the entry at fault: a group id equal to a light id or
/// another group id, an id the board would drop, a member that is not a light, a light in two
/// groups, a group with no members or more than 8.
pub fn parse(rest: &toml::Table, lights: &[LightConfig]) -> Result<Layout, String> {
    let groups = read_groups(rest)?;
    let board = read_board(rest)?;
    let mut seen_groups: Vec<&str> = Vec::new();
    let mut grouped: Vec<(&str, &str)> = Vec::new(); // (light, the group that took it)
    for g in &groups {
        let id = shown_id(&g.id);
        if !takes_id(&g.id) {
            return Err(format!(
                "light group {id}: its id is over {} bytes or has control characters, which the board drops",
                board_slots::ID
            ));
        }
        if lights.iter().any(|l| l.id == g.id) {
            return Err(format!("light group {id}: the id is also a light's"));
        }
        if seen_groups.contains(&g.id.as_str()) {
            return Err(format!("light group {id}: the id is used by two groups"));
        }
        seen_groups.push(&g.id);
        if g.members.is_empty() {
            return Err(format!("light group {id}: it has no members"));
        }
        if g.members.len() > MAX_MEMBERS {
            return Err(format!(
                "light group {id}: it has {} members, at most {MAX_MEMBERS}",
                g.members.len()
            ));
        }
        let mut mine: Vec<&str> = Vec::new();
        for m in &g.members {
            let member = shown_id(m);
            if !lights.iter().any(|l| &l.id == m) {
                return Err(format!(
                    "light group {id}: member {member} is not a light in [[lights]]"
                ));
            }
            if mine.contains(&m.as_str()) {
                return Err(format!("light group {id}: member {member} is listed twice"));
            }
            if let Some((_, other)) = grouped.iter().find(|(l, _)| *l == m) {
                return Err(format!(
                    "light group {id}: member {member} is already in group {}",
                    shown_id(other)
                ));
            }
            mine.push(m);
            grouped.push((m, &g.id));
        }
    }
    // Entries in file order: lights that are in no group, then the groups.
    let natural: Vec<Entry> = lights
        .iter()
        .filter(|l| !grouped.iter().any(|(m, _)| *m == l.id))
        .map(|l| Entry {
            id: l.id.clone(),
            name: l.name.clone(),
            group: None,
            hidden: false,
        })
        .chain(groups.iter().map(|g| Entry {
            id: g.id.clone(),
            name: g.name.clone(),
            group: Some(g.members.clone()),
            hidden: false,
        }))
        .collect();
    let mut entries: Vec<Entry> = Vec::new();
    for id in &board.order {
        if entries.iter().all(|e| &e.id != id)
            && let Some(e) = natural.iter().find(|e| &e.id == id)
        {
            entries.push(e.clone());
        }
    }
    for e in &natural {
        if entries.iter().all(|x| x.id != e.id) {
            entries.push(e.clone());
        }
    }
    for e in &mut entries {
        e.hidden = board.hidden.contains(&e.id);
    }
    let unknown = |list: &[String]| -> Vec<String> {
        list.iter()
            .filter(|id| natural.iter().all(|e| &e.id != *id))
            .map(|id| shown_id(id))
            .collect()
    };
    let (u_order, u_hidden) = (unknown(&board.order), unknown(&board.hidden));
    let mut parts = Vec::new();
    if !u_order.is_empty() {
        parts.push(format!(
            "light_board.order names no light or group: {}",
            u_order.join(", ")
        ));
    }
    if !u_hidden.is_empty() {
        parts.push(format!(
            "light_board.hidden names no light or group: {}",
            u_hidden.join(", ")
        ));
    }
    Ok(Layout {
        groups,
        board,
        entries,
        warning: (!parts.is_empty()).then(|| format!("{}; ignored", parts.join("; "))),
    })
}

/// The layout of a loaded config's `rest` (no `[[lights]]` the board would drop are counted).
pub(crate) fn of_rest(rest: &toml::Table) -> Result<Layout, String> {
    parse(rest, &crate::lights::lights(rest).0)
}

impl Layout {
    /// The same problems as `warning`, one note per unknown id, so a change that fixes some of
    /// them is not mistaken for one that adds a problem (`config::edit` compares notes).
    pub fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        for (key, list) in [("order", &self.board.order), ("hidden", &self.board.hidden)] {
            for id in list {
                if self.entries.iter().all(|e| &e.id != id) {
                    notes.push(format!(
                        "light_board.{key} names no light or group: {}",
                        shown_id(id)
                    ));
                }
            }
        }
        notes
    }

    /// Every entry, shown or hidden, in board order (`entries()` of the spec).
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The entries the board is sent: the first 6 that are not hidden.
    pub fn shown(&self) -> Vec<&Entry> {
        self.entries
            .iter()
            .filter(|e| !e.hidden)
            .take(MAX_LIGHTS)
            .collect()
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// The same layout with only the lights `keep` accepts: a group loses the members it
    /// rejects, and goes if none is left (a light this build can't use is never shown).
    pub fn retain_lights(&mut self, keep: &dyn Fn(&str) -> bool) {
        for e in &mut self.entries {
            if let Some(members) = &mut e.group {
                members.retain(|m| keep(m));
            }
        }
        self.entries.retain(|e| match &e.group {
            Some(members) => !members.is_empty(),
            None => keep(&e.id),
        });
        self.groups.retain_mut(|g| {
            g.members.retain(|m| keep(m));
            !g.members.is_empty()
        });
    }

    /// A copy with `id` hidden or not (the file is written separately).
    pub fn with_hidden(&self, id: &str, hidden: bool) -> Layout {
        let mut out = self.clone();
        out.board.hidden.retain(|h| h != id);
        if hidden {
            out.board.hidden.push(id.to_string());
        }
        for e in &mut out.entries {
            if e.id == id {
                e.hidden = hidden;
            }
        }
        out
    }

    /// How many entries the board would show.
    pub fn shown_count(&self) -> usize {
        self.shown().len()
    }

    /// A short fingerprint of what the file says (groups, `order`, `hidden`), for the settings
    /// window to send back with a save: a layout changed by hand in between no longer matches,
    /// and the save is refused instead of overwriting it. Not a secret and not a security check.
    pub fn fingerprint(&self) -> String {
        let mut text = String::new();
        let mut add = |s: &str| {
            text.push_str(&s.len().to_string());
            text.push(':');
            text.push_str(s);
        };
        for g in &self.groups {
            add("g");
            add(&g.id);
            add(&g.name);
            for m in &g.members {
                add(m);
            }
        }
        add("o");
        for id in &self.board.order {
            add(id);
        }
        add("h");
        for id in &self.board.hidden {
            add(id);
        }
        // FNV-1a, 64 bits
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for b in text.bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        format!("{hash:016x}")
    }
}

// ---- writing --------------------------------------------------------------------------------

/// What the settings window sends: the whole layout it wants.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LayoutEdit {
    pub groups: Vec<LightGroup>,
    pub order: Vec<String>,
    pub hidden: Vec<String>,
}

fn string_array(items: &[String]) -> Array {
    items.iter().map(String::as_str).collect()
}

fn parse_doc(text: &str) -> Result<DocumentMut, String> {
    text.parse()
        .map_err(|e: toml_edit::TomlError| config::toml_fault(text, e.message(), e.span()))
}

/// The text must still load, layout rules included, or nothing is written.
fn checked(doc: &DocumentMut) -> Result<String, String> {
    let out = doc.to_string();
    config::parse(&out).map_err(|e| e.to_string())?;
    Ok(out)
}

fn board_table(doc: &mut DocumentMut) -> Result<&mut dyn toml_edit::TableLike, String> {
    let root = doc.as_table_mut();
    if !root.contains_key("light_board") {
        let mut t = Table::new();
        t.set_implicit(false);
        root.insert("light_board", Item::Table(t));
    }
    root.get_mut("light_board")
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| "[light_board] is not a table".to_string())
}

/// Makes `key` list `items`, editing the array already there when that is enough (items taken
/// out, or added at the end) so comments inside a multi-line array stay; else it is rebuilt.
fn set_list(section: &mut dyn toml_edit::TableLike, key: &str, items: &[String]) {
    if let Some(old) = section.get_mut(key).and_then(Item::as_array_mut) {
        let have: Vec<String> = old
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        if have.len() == old.len() {
            if have == items {
                return;
            }
            let kept: Vec<&String> = have.iter().filter(|h| items.contains(h)).collect();
            // (toml_edit gives a comment after a comma to the next item, so removing an item
            // takes the comment above it too.)
            let only_removed =
                kept.len() == items.len() && kept.iter().zip(items).all(|(a, b)| *a == b);
            if only_removed {
                old.retain(|v| v.as_str().is_some_and(|s| items.iter().any(|i| i == s)));
                // `["b", "a"]` minus "b" is `["a"]`, not `[ "a"]`
                if let Some(first) = old.get_mut(0) {
                    let blank = first
                        .decor()
                        .prefix()
                        .and_then(|p| p.as_str())
                        .is_some_and(|p| !p.is_empty() && p.trim().is_empty() && !p.contains('\n'));
                    if blank {
                        first.decor_mut().set_prefix("");
                    }
                }
                return;
            }
            if items.len() > have.len() && items[..have.len()] == have[..] {
                for extra in &items[have.len()..] {
                    old.push(extra.as_str());
                }
                return;
            }
        }
    }
    let mut new = string_array(items);
    // Keep the spacing and the comment at the end of the line, as `set_setting` does.
    if let Some(old) = section.get(key).and_then(Item::as_value) {
        *new.decor_mut() = old.decor().clone();
    }
    section.insert(key, value(new));
}

/// `text` with `id` added to or taken out of `[light_board] hidden`. Comments and the rest of
/// the file are kept. Whether `id` names an entry is the caller's business (the board only ever
/// gets to name one that exists).
pub fn apply_hidden(text: &str, id: &str, hidden: bool) -> Result<String, WriteError> {
    use WriteError::Refused;
    let mut doc = parse_doc(text).map_err(Refused)?;
    let mut list: Vec<String> = doc
        .get("light_board")
        .and_then(Item::as_table_like)
        .and_then(|t| t.get("hidden"))
        .and_then(Item::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if hidden {
        if !list.iter().any(|h| h == id) {
            list.push(id.to_string());
        }
    } else {
        list.retain(|h| h != id);
    }
    let table = board_table(&mut doc).map_err(Refused)?;
    set_list(table, "hidden", &list);
    let out = checked(&doc).map_err(Refused)?;
    if hidden {
        // The file as it is now, not the layout in memory (a hand edit may have changed it).
        let cfg = config::parse(&out).map_err(|e| Refused(e.to_string()))?;
        let layout = cfg.light_layout().map_err(Refused)?;
        if layout.entry(id).is_none() {
            return Err(WriteError::UnknownId);
        }
    }
    Ok(out)
}

/// Why `name` can't be a group's name, in the window's words; None: it can.
fn name_problem(name: &str) -> Option<String> {
    if name.trim().is_empty() {
        Some("Give the group a name.".into())
    } else if name.len() > NAME_MAX_BYTES {
        Some(format!("The name is over {NAME_MAX_BYTES} bytes."))
    } else if name.chars().any(char::is_control) {
        Some("The name has control characters.".into())
    } else {
        None
    }
}

/// Why `id` can't be a group's id whatever else is in the file, in the window's words.
fn id_problem(id: &str) -> Option<String> {
    if id.is_empty() {
        Some("Give the group an id.".into())
    } else if id.len() > board_slots::ID {
        Some(format!("The id is over {} bytes.", board_slots::ID))
    } else if !takes_id(id) {
        Some("The id has control characters.".into())
    } else {
        None
    }
}

/// How long `edit`'s lists may be, checked before anything is built from them.
fn check_sizes(edit: &LayoutEdit) -> Result<(), String> {
    if edit.groups.len() > MAX_LIST {
        return Err("too many groups".into());
    }
    let lists = [(&edit.order, "order"), (&edit.hidden, "hidden")]
        .into_iter()
        .chain(edit.groups.iter().map(|g| (&g.members, "members")));
    for (list, what) in lists {
        if list.len() > MAX_LIST {
            return Err(format!("{what} is too long"));
        }
    }
    Ok(())
}

fn check_edit(edit: &LayoutEdit) -> Result<(), String> {
    check_sizes(edit)?;
    let ids = |list: &[String], what: &str| -> Result<(), String> {
        for id in list {
            if id.is_empty() || !takes_id(id) {
                return Err(format!("{what} has an id the board can't keep"));
            }
        }
        Ok(())
    };
    ids(&edit.order, "order")?;
    ids(&edit.hidden, "hidden")?;
    for g in &edit.groups {
        let id = shown_id(&g.id);
        if id_problem(&g.id).is_some() {
            return Err(format!(
                "light group {id}: its id is empty, over {} bytes or has control characters",
                board_slots::ID
            ));
        }
        if name_problem(&g.name).is_some() {
            return Err(format!(
                "light group {id}: the name is empty, too long or has control characters"
            ));
        }
        ids(&g.members, "members")?;
    }
    Ok(())
}

/// `text` with `[[light_groups]]` and `[light_board]`'s `order` and `hidden` replaced by `edit`.
/// The result is parsed with `config::parse`, which holds the layout to the rules start-up
/// uses, before anything is returned.
pub fn apply_layout(text: &str, edit: &LayoutEdit) -> Result<String, String> {
    check_edit(edit)?;
    let mut doc = parse_doc(text)?;
    let root = doc.as_table_mut();
    match root.get("light_groups") {
        None | Some(Item::ArrayOfTables(_)) => {}
        Some(_) => return Err("light_groups is not written [[light_groups]]".into()),
    }
    root.remove("light_groups");
    if !edit.groups.is_empty() {
        let mut tables = ArrayOfTables::new();
        for g in &edit.groups {
            let mut t = Table::new();
            t.insert("id", value(g.id.as_str()));
            t.insert("name", value(g.name.as_str()));
            t.insert("members", value(string_array(&g.members)));
            tables.push(t);
        }
        root.insert("light_groups", Item::ArrayOfTables(tables));
    }
    let section = board_table(&mut doc)?;
    set_list(section, "order", &edit.order);
    set_list(section, "hidden", &edit.hidden);
    checked(&doc)
}

/// Why a write did not happen: the rules refused it (the text names the entry), the layout is no
/// longer the one the edit started from, or the file could not be read or replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteError {
    Refused(String),
    /// The file has no entry with this id.
    UnknownId,
    Stale,
    Io(String),
}

impl std::fmt::Display for WriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WriteError::Refused(t) | WriteError::Io(t) => f.write_str(t),
            WriteError::UnknownId => f.write_str("unknown id"),
            WriteError::Stale => f.write_str("the lights' layout changed since it was read"),
        }
    }
}

fn written(r: Result<config::Config, EditError<WriteError>>) -> Result<(), WriteError> {
    r.map(drop).map_err(|e| match e {
        EditError::Io(why) => WriteError::Io(why),
        EditError::Change(why) => why,
        EditError::Invalid(why) => WriteError::Refused(why),
    })
}

/// Records `id` as hidden or shown in the file at `path` (`dir/config.toml`), in one step
/// (`config::edit`). The file must exist, and a hidden id must be an entry of it.
pub fn write_hidden(path: &Path, id: &str, hidden: bool) -> Result<(), WriteError> {
    written(edit(path, IfMissing::Refuse, |text| {
        apply_hidden(text, id, hidden)
    }))
}

/// Replaces the layout in the file at `path`, in one step (`config::edit`).
///
/// `base` is the `Layout::fingerprint` the edit was made from: if the file's layout is another
/// one by now (an entry hidden on the board, a hand edit), this is `WriteError::Stale` and
/// nothing is written. Compared here, under the edit lock, because a comparison made before
/// taking it would miss a change that lands in between. None: replaces whatever is there.
pub fn write_layout(
    path: &Path,
    layout: &LayoutEdit,
    base: Option<&str>,
) -> Result<(), WriteError> {
    written(edit(path, IfMissing::Empty, |text| {
        if let Some(base) = base {
            let now = config::parse(text).map_err(|e| WriteError::Refused(e.to_string()))?;
            if now
                .light_layout()
                .map_err(WriteError::Refused)?
                .fingerprint()
                != base
            {
                return Err(WriteError::Stale);
            }
        }
        apply_layout(text, layout).map_err(WriteError::Refused)
    }))
}

/// The file `write_hidden` and `write_layout` edit, in a config folder.
pub fn config_path(dir: &Path) -> std::path::PathBuf {
    dir.join(CONFIG_FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lights(ids: &[&str]) -> String {
        ids.iter()
            .map(|id| {
                format!("[[lights]]\nid = \"{id}\"\nname = \"N-{id}\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n\n")
            })
            .collect()
    }

    fn layout(extra: &str) -> Result<Layout, String> {
        let cfg = config::parse(&format!("{}{extra}", lights(&["a", "b", "c", "d"])));
        // `config::parse` runs the same check, so a refusal may come from there.
        cfg.map_err(|e| e.to_string())
            .and_then(|c| c.light_layout())
    }

    fn ids(l: &Layout) -> Vec<&str> {
        l.entries().iter().map(|e| e.id.as_str()).collect()
    }

    #[test]
    fn without_tables_nothing_changes() {
        let l = layout("").unwrap();
        assert_eq!(ids(&l), ["a", "b", "c", "d"]);
        assert!(l.entries().iter().all(|e| e.group.is_none() && !e.hidden));
        assert_eq!(l.warning, None);
    }

    #[test]
    fn a_group_takes_its_members_and_goes_after_the_lights() {
        let l =
            layout("[[light_groups]]\nid = \"g\"\nname = \"Living\"\nmembers = [\"a\", \"c\"]\n")
                .unwrap();
        assert_eq!(ids(&l), ["b", "d", "g"]);
        let g = l.entry("g").unwrap();
        assert_eq!(g.name, "Living");
        assert_eq!(
            g.group.as_deref(),
            Some(&["a".to_string(), "c".to_string()][..])
        );
        assert!(
            l.entry("a").is_none(),
            "a light in a group has no entry of its own"
        );
    }

    #[test]
    fn a_group_name_defaults_to_its_id() {
        let l = layout("[[light_groups]]\nid = \"g\"\nmembers = [\"a\"]\n").unwrap();
        assert_eq!(l.entry("g").unwrap().name, "g");
    }

    #[test]
    fn order_comes_first_then_file_order_groups_last() {
        let l = layout(
            "[[light_groups]]\nid = \"g\"\nmembers = [\"a\", \"b\"]\n[light_board]\norder = [\"d\", \"g\", \"d\"]\n",
        )
        .unwrap();
        assert_eq!(ids(&l), ["d", "g", "c"], "a repeated id counts once");
        let l = layout("[light_board]\norder = [\"c\"]\n").unwrap();
        assert_eq!(ids(&l), ["c", "a", "b", "d"]);
    }

    #[test]
    fn the_board_gets_the_first_six_not_hidden() {
        let many: Vec<String> = (0..9).map(|n| format!("l{n}")).collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        let cfg = config::parse(&format!(
            "{}[light_board]\nhidden = [\"l1\", \"l2\"]\n",
            lights(&refs)
        ))
        .unwrap();
        let l = cfg.light_layout().unwrap();
        assert_eq!(l.entries().len(), 9);
        let shown: Vec<&str> = l.shown().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(shown, ["l0", "l3", "l4", "l5", "l6", "l7"]);
        assert!(l.entry("l1").unwrap().hidden && !l.entry("l8").unwrap().hidden);
    }

    #[test]
    fn unknown_ids_in_order_and_hidden_are_ignored_with_one_warning() {
        let l =
            layout("[light_board]\norder = [\"zz\", \"b\"]\nhidden = [\"yy\", \"a\"]\n").unwrap();
        assert_eq!(ids(&l), ["b", "a", "c", "d"]);
        assert!(l.entry("a").unwrap().hidden);
        let w = l.warning.unwrap();
        assert!(w.contains("zz") && w.contains("yy"), "{w}");
        // a light that sits in a group names no entry either
        let l = layout(
            "[[light_groups]]\nid = \"g\"\nmembers = [\"a\"]\n[light_board]\nhidden = [\"a\"]\n",
        )
        .unwrap();
        assert!(l.warning.as_ref().unwrap().contains("a"));
        assert!(!l.entry("g").unwrap().hidden);
    }

    #[test]
    fn every_refusal_names_the_entry() {
        for (extra, want) in [
            (
                "[[light_groups]]\nid = \"a\"\nmembers = [\"b\"]\n",
                "the id is also a light's",
            ),
            (
                "[[light_groups]]\nid = \"g\"\nmembers = [\"a\"]\n[[light_groups]]\nid = \"g\"\nmembers = [\"b\"]\n",
                "used by two groups",
            ),
            (
                "[[light_groups]]\nid = \"g\"\nmembers = [\"a\", \"nope\"]\n",
                "member nope is not a light",
            ),
            (
                "[[light_groups]]\nid = \"g\"\nmembers = [\"a\"]\n[[light_groups]]\nid = \"h\"\nmembers = [\"a\"]\n",
                "member a is already in group g",
            ),
            (
                "[[light_groups]]\nid = \"g\"\nmembers = [\"a\", \"a\"]\n",
                "listed twice",
            ),
            ("[[light_groups]]\nid = \"g\"\nmembers = []\n", "no members"),
            ("[[light_groups]]\nid = \"g\"\n", "no members"),
            (
                "[[light_groups]]\nmembers = [\"a\"]\n",
                "light group 1: it has no id",
            ),
            (
                "[[light_groups]]\nid = \"g\"\nmembers = \"a\"\n",
                "members must be a list",
            ),
            (
                "[light_board]\norder = \"a\"\n",
                "light_board.order must be a list",
            ),
            (
                "[light_board]\nhidden = [1]\n",
                "light_board.hidden must be a list",
            ),
        ] {
            let e = layout(extra).unwrap_err();
            assert!(e.contains(want), "{extra:?} gave {e:?}");
        }
        let long = "g".repeat(24);
        let e = layout(&format!(
            "[[light_groups]]\nid = \"{long}\"\nmembers = [\"a\"]\n"
        ))
        .unwrap_err();
        assert!(e.contains("over 23 bytes"), "{e}");
        // a C1 control character (U+0085) is a control character too
        let e = layout("[[light_groups]]\nid = \"g\\u0085\"\nmembers = [\"a\"]\n").unwrap_err();
        assert!(e.contains("control characters"), "{e}");
        let e = layout("[[light_groups]]\nid = \"g\"\nmembers = [\"a\",\"b\",\"c\",\"d\",\"a1\",\"a2\",\"a3\",\"a4\",\"a5\"]\n").unwrap_err();
        // nine names, but `a1` is not a light: the count is checked first
        assert!(e.contains("9 members, at most 8"), "{e}");
    }

    #[test]
    fn eight_members_are_fine() {
        let names: Vec<String> = (0..8).map(|n| format!("l{n}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let members = names
            .iter()
            .map(|n| format!("\"{n}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let cfg = config::parse(&format!(
            "{}[[light_groups]]\nid = \"g\"\nmembers = [{members}]\n",
            lights(&refs)
        ))
        .unwrap();
        assert_eq!(cfg.light_layout().unwrap().entries().len(), 1);
    }

    #[test]
    fn config_load_stops_on_a_bad_layout() {
        let e = config::parse("[[light_groups]]\nid = \"g\"\nmembers = [\"nope\"]\n")
            .unwrap_err()
            .to_string();
        assert!(e.contains("light group g") && e.contains("nope"), "{e}");
    }

    #[test]
    fn retain_drops_what_cannot_be_used() {
        let mut l = layout("[[light_groups]]\nid = \"g\"\nmembers = [\"a\", \"b\"]\n[[light_groups]]\nid = \"h\"\nmembers = [\"c\"]\n").unwrap();
        l.retain_lights(&|id| id != "b" && id != "c" && id != "d");
        assert_eq!(ids(&l), ["g"]);
        assert_eq!(
            l.entry("g").unwrap().group.as_deref(),
            Some(&["a".to_string()][..])
        );
    }

    const FILE: &str = "# my lights\n[[lights]]\nid = \"a\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n\n[[lights]]\nid = \"b\"\nkind = \"govee\"\nip = \"10.0.0.2\"\n\n# the board\n[light_board]\nhidden = [\"b\"]   # keep b off\n\n[updates]\nfirmware = true # keep\n";

    #[test]
    fn hiding_and_showing_keep_the_comments() {
        let out = apply_hidden(FILE, "a", true).unwrap();
        assert!(
            out.contains("# my lights")
                && out.contains("# keep b off")
                && out.contains("firmware = true # keep")
        );
        assert!(out.contains("hidden = [\"b\", \"a\"]"), "{out}");
        let back = apply_hidden(&out, "b", false).unwrap();
        assert!(
            back.contains("hidden = [\"a\"]") && back.contains("# keep b off"),
            "{back}"
        );
        let none = apply_hidden(FILE, "b", false).unwrap();
        assert!(none.contains("hidden = []"), "{none}");
        // no [light_board] yet
        let out = apply_hidden(
            "[[lights]]\nid = \"a\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n",
            "a",
            true,
        )
        .unwrap();
        assert!(
            out.contains("[light_board]") && out.contains("hidden = [\"a\"]"),
            "{out}"
        );
        // hiding twice records it once
        assert_eq!(
            apply_hidden(&apply_hidden(FILE, "a", true).unwrap(), "a", true)
                .unwrap()
                .matches("\"a\"")
                .count(),
            2, // its [[lights]] id, and once in hidden
        );
    }

    #[test]
    fn a_layout_write_replaces_groups_and_board_and_keeps_the_rest() {
        let edit = LayoutEdit {
            groups: vec![LightGroup {
                id: "pair".into(),
                name: "The pair".into(),
                members: vec!["a".into(), "b".into()],
            }],
            order: vec!["pair".into()],
            hidden: vec![],
        };
        let out = apply_layout(FILE, &edit).unwrap();
        assert!(
            out.contains("# my lights") && out.contains("firmware = true # keep"),
            "{out}"
        );
        let cfg = config::parse(&out).unwrap();
        let l = cfg.light_layout().unwrap();
        assert_eq!(ids(&l), ["pair"]);
        assert_eq!(l.groups, edit.groups);
        // an empty edit takes the groups away again
        let cleared = apply_layout(&out, &LayoutEdit::default()).unwrap();
        assert!(!cleared.contains("light_groups"), "{cleared}");
        assert_eq!(
            ids(&config::parse(&cleared).unwrap().light_layout().unwrap()),
            ["a", "b"]
        );
    }

    #[test]
    fn a_bad_layout_write_is_refused_before_anything_is_written() {
        let bad = |g: LightGroup| {
            apply_layout(
                FILE,
                &LayoutEdit {
                    groups: vec![g],
                    ..LayoutEdit::default()
                },
            )
            .unwrap_err()
        };
        let group = |id: &str, name: &str, members: &[&str]| LightGroup {
            id: id.into(),
            name: name.into(),
            members: members.iter().map(|m| m.to_string()).collect(),
        };
        assert!(bad(group("a", "x", &["b"])).contains("also a light's"));
        assert!(bad(group("g", "x", &["zz"])).contains("zz"));
        assert!(bad(group("g", "x", &[])).contains("no members"));
        assert!(bad(group("g", "", &["a"])).contains("name"));
        assert!(bad(group("g", "x\ny", &["a"])).contains("name"));
        assert!(bad(group("", "x", &["a"])).contains("id"));
        assert!(bad(group("g\n", "x", &["a"])).contains("id"));
        let e = apply_layout(
            FILE,
            &LayoutEdit {
                order: vec!["x".repeat(24)],
                ..LayoutEdit::default()
            },
        )
        .unwrap_err();
        assert!(e.contains("order"), "{e}");
        let e = apply_layout("[[lights", &LayoutEdit::default()).unwrap_err();
        assert!(!e.is_empty());
    }

    #[test]
    fn the_file_helpers_write_one_step_and_refuse_a_bad_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = config_path(dir.path());
        std::fs::write(&path, FILE).unwrap();
        write_hidden(&path, "a", true).unwrap();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("hidden = [\"b\", \"a\"]")
        );
        let before = std::fs::read_to_string(&path).unwrap();
        let bad = LayoutEdit {
            groups: vec![LightGroup {
                id: "g".into(),
                name: "G".into(),
                members: vec!["zz".into()],
            }],
            ..LayoutEdit::default()
        };
        assert!(write_layout(&path, &bad, None).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before, "untouched");
        write_layout(
            &path,
            &LayoutEdit {
                order: vec!["b".into()],
                ..LayoutEdit::default()
            },
            None,
        )
        .unwrap();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("order = [\"b\"]")
        );
    }
}

#[cfg(test)]
mod edit_tests {
    use super::*;

    const BASE: &str = "[[lights]]\nid = \"a\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n\n[[lights]]\nid = \"b\"\nkind = \"govee\"\nip = \"10.0.0.2\"\n\n[[lights]]\nid = \"c\"\nkind = \"govee\"\nip = \"10.0.0.3\"\n\n";

    #[test]
    fn comments_inside_a_multi_line_hidden_list_survive() {
        let text = format!(
            "{BASE}[light_board]\nhidden = [\n  # the attic\n  \"a\",\n  \"b\", # about b\n]\n"
        );
        let out = apply_hidden(&text, "c", true).unwrap();
        assert!(
            out.contains("# the attic") && out.contains("# about b"),
            "{out}"
        );
        assert!(out.contains("\"c\""), "{out}");
        let out = apply_hidden(&out, "b", false).unwrap();
        assert!(out.contains("# the attic"), "{out}");
        let cfg = config::parse(&out).unwrap();
        assert_eq!(cfg.light_layout().unwrap().board.hidden, ["a", "c"]);
        // a whole-layout write that only takes an entry off keeps them too
        let edit = LayoutEdit {
            hidden: vec!["a".into()],
            ..LayoutEdit::default()
        };
        let out = apply_layout(&text, &edit).unwrap();
        assert!(out.contains("# the attic"), "{out}");
    }

    #[test]
    fn hiding_what_is_already_hidden_changes_nothing() {
        let text = format!("{BASE}[light_board]\nhidden = [\"a\", \"b\"] # two\n");
        assert_eq!(apply_hidden(&text, "a", true).unwrap(), text);
    }

    #[test]
    fn hide_refuses_a_missing_file_and_an_id_the_file_does_not_have() {
        let dir = tempfile::tempdir().unwrap();
        let path = config_path(dir.path());
        assert!(matches!(
            write_hidden(&path, "a", true),
            Err(WriteError::Io(_))
        ));
        assert!(!path.exists(), "nothing was created");
        std::fs::write(&path, BASE).unwrap();
        let before = std::fs::read_to_string(&path).unwrap();
        assert!(matches!(
            write_hidden(&path, "gone", true),
            Err(WriteError::UnknownId)
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    fn fingerprint_of(path: &Path) -> String {
        let cfg = config::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
        cfg.light_layout().unwrap().fingerprint()
    }

    fn hiding(ids: &[&str]) -> LayoutEdit {
        LayoutEdit {
            hidden: ids.iter().map(|i| i.to_string()).collect(),
            ..LayoutEdit::default()
        }
    }

    #[test]
    fn a_layout_made_from_an_older_one_is_refused_and_the_file_is_left_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = config_path(dir.path());
        std::fs::write(&path, BASE).unwrap();
        let base = fingerprint_of(&path);
        // the board hides b after the window read the layout
        write_hidden(&path, "b", true).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert_eq!(
            write_layout(&path, &hiding(&["a"]), Some(&base)),
            Err(WriteError::Stale)
        );
        assert_eq!(std::fs::read(&path).unwrap(), before, "byte for byte");
        // from what the file says now, or with no base at all, it goes through
        write_layout(&path, &hiding(&["a"]), Some(&fingerprint_of(&path))).unwrap();
        write_layout(&path, &hiding(&["c"]), None).unwrap();
        // a file that isn't there has the empty layout
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            write_layout(&path, &hiding(&[]), Some(&base)),
            Ok(()),
            "BASE has no layout tables either"
        );
    }

    /// The comparison belongs under the edit lock: a hide that holds the lock when the save
    /// comes must be seen by it, not overwritten.
    #[test]
    fn a_hide_that_lands_while_the_save_waits_for_the_lock_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = config_path(dir.path());
        std::fs::write(&path, BASE).unwrap();
        let base = fingerprint_of(&path);
        let editing = crate::atomic::config_edit_lock(&path).unwrap();
        let saving = {
            let path = path.clone();
            std::thread::spawn(move || write_layout(&path, &hiding(&["a"]), Some(&base)))
        };
        // Long enough for the save to be waiting; were it slower, the test could only pass.
        std::thread::sleep(std::time::Duration::from_millis(200));
        let hidden = apply_hidden(BASE, "b", true).unwrap();
        std::fs::write(&path, &hidden).unwrap();
        drop(editing);
        assert_eq!(saving.join().unwrap(), Err(WriteError::Stale));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), hidden);
    }

    #[test]
    fn board_and_settings_writes_at_once_lose_nothing() {
        use crate::settings::{self, Checked};
        let dir = tempfile::tempdir().unwrap();
        let path = config_path(dir.path());
        // 40 distinct lights: the board hides each of them while the settings side writes.
        let text: String = (0..40)
            .map(|i| format!("[[lights]]\nid = \"l{i}\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n\n"))
            .collect();
        std::fs::write(&path, text).unwrap();
        let start = std::sync::Arc::new(std::sync::Barrier::new(2));
        let (d, p2, s1, s2) = (dir.path().to_path_buf(), path.clone(), start.clone(), start);
        let hider = std::thread::spawn(move || {
            s1.wait();
            for i in 0..40 {
                write_hidden(&p2, &format!("l{i}"), true).unwrap();
            }
        });
        let setter = std::thread::spawn(move || {
            let setting = settings::find("board.tls_port").unwrap();
            s2.wait();
            for n in 0..40 {
                settings::write_config(&d, &[(setting, Checked::Number(8000 + n))]).unwrap();
            }
        });
        hider.join().unwrap();
        setter.join().unwrap();
        let cfg = config::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(cfg.board.tls_port, 8039, "the last settings write is kept");
        let l = cfg.light_layout().unwrap();
        let hidden = l.entries().iter().filter(|e| e.hidden).count();
        assert_eq!(hidden, 40, "every hide is kept");
    }
}
