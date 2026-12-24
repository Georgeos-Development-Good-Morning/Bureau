//! What the settings window's layout editor shows for a draft (`review`): the entries in board
//! order with the ones the board gets, why a field or a save would be refused, and whether the
//! file moved on under the draft. The window keeps the draft and draws this; the rules stay here.

use serde::{Deserialize, Serialize};

use super::{
    LayoutEdit, MAX_MEMBERS, STALE_NOTE, apply_layout, check_sizes, id_problem, name_problem,
};
use crate::board_slots;
use crate::config;
use crate::lights::MAX_LIGHTS;
use crate::text::printable;

/// The group the window's "New group" form would add: its name, and the id the person typed
/// (None: one is made from the name).
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct NewGroup {
    pub name: String,
    pub id: Option<String>,
}

/// A card in board order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewedEntry {
    pub id: String,
    pub name: String,
    /// Some: a group, with its members' light ids.
    pub members: Option<Vec<String>>,
    pub hidden: bool,
    /// Among the entries the board is sent (the first `max_shown` not hidden).
    pub on_board: bool,
}

/// Why one field can't be taken: `name:<group id>` or `members:<group id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub field: String,
    pub text: String,
}

/// The "New group" form's answer: the id it would get, and why it can't be added (None: it can).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NewGroupReview {
    pub id: String,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LayoutReview {
    /// Lights in no group, then groups, each once: the draft's order first, the rest after.
    pub entries: Vec<ReviewedEntry>,
    pub problems: Vec<Problem>,
    /// Why saving this draft would be refused now; None: it can be saved.
    pub refused: Option<String>,
    /// Set when the file's layout is no longer the one the draft began from.
    pub stale: Option<String>,
    pub new_group: Option<NewGroupReview>,
    pub max_shown: usize,
    pub max_members: usize,
    pub max_id_bytes: usize,
}

/// `edit` over the lights of `text` (config.toml as it is now). `base` is the fingerprint the
/// draft began from. Err: the file can't be read as a config, so there is nothing to lay out, or
/// the edit's lists are longer than any layout (checked before anything is built from them).
pub fn review(
    text: &str,
    edit: &LayoutEdit,
    new_group: Option<&NewGroup>,
    base: Option<&str>,
) -> Result<LayoutReview, String> {
    check_sizes(edit)?;
    let cfg = config::parse(text).map_err(|e| e.to_string())?;
    let lights = cfg.lights().0;
    let now = cfg.light_layout().map(|l| l.fingerprint()).ok();
    let stale = base
        .filter(|base| now.as_deref() != Some(*base))
        .map(|_| STALE_NOTE.to_string());

    let grouped = |id: &str| {
        edit.groups
            .iter()
            .any(|g| g.members.iter().any(|m| m == id))
    };
    let mut natural: Vec<ReviewedEntry> = lights
        .iter()
        .filter(|l| !grouped(&l.id))
        .map(|l| (l.id.clone(), l.name.clone(), None))
        .chain(
            edit.groups
                .iter()
                .map(|g| (g.id.clone(), g.name.clone(), Some(g.members.clone()))),
        )
        .map(|(id, name, members)| ReviewedEntry {
            hidden: edit.hidden.contains(&id),
            name: printable(&name, 64),
            id,
            members,
            on_board: false,
        })
        .collect();
    let mut entries = Vec::with_capacity(natural.len());
    for id in &edit.order {
        if let Some(at) = natural.iter().position(|e| &e.id == id) {
            entries.push(natural.remove(at));
        }
    }
    entries.append(&mut natural);
    for e in entries.iter_mut().filter(|e| !e.hidden).take(MAX_LIGHTS) {
        e.on_board = true;
    }

    let mut problems = Vec::new();
    let mut refused = None;
    for g in &edit.groups {
        let mut say = |field: &str, text: String, save: String| {
            problems.push(Problem {
                field: format!("{field}:{}", g.id),
                text,
            });
            refused.get_or_insert(save);
        };
        if let Some(why) = name_problem(&g.name) {
            say("name", why.clone(), why);
        }
        if g.members.is_empty() {
            say(
                "members",
                "Pick at least one light.".into(),
                format!(
                    "Group {} has no lights: pick one or delete it.",
                    printable(&g.name, 64)
                ),
            );
        } else if g.members.len() > MAX_MEMBERS {
            let why = format!("A group takes at most {MAX_MEMBERS} lights.");
            say("members", why.clone(), why);
        }
    }
    if refused.is_none() {
        refused = apply_layout(text, edit).err();
    }

    let taken = |id: &str| {
        if lights.iter().any(|l| l.id == id) {
            Some("That id is already a light's.".to_string())
        } else if edit.groups.iter().any(|g| g.id == id) {
            Some("Another group already has that id.".to_string())
        } else {
            None
        }
    };
    let new_group = new_group.map(|n| {
        let id =
            n.id.clone()
                .unwrap_or_else(|| id_from_name(&n.name, &|id| taken(id).is_none()));
        let problem = name_problem(&n.name)
            .or_else(|| id_problem(&id))
            .or_else(|| taken(&id));
        NewGroupReview { id, problem }
    });

    Ok(LayoutReview {
        entries,
        problems,
        refused,
        stale,
        new_group,
        max_shown: MAX_LIGHTS,
        max_members: MAX_MEMBERS,
        max_id_bytes: board_slots::ID,
    })
}

/// An id from a name: lowercase letters and digits joined by dashes (accented Latin letters
/// lose their accents), made unique with `-2`, `-3`… until `free` takes it. A blank name: "".
fn id_from_name(name: &str, free: &dyn Fn(&str) -> bool) -> String {
    if name.trim().is_empty() {
        return String::new();
    }
    let mut folded = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        match c {
            'a'..='z' | '0'..='9' => folded.push(c),
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => folded.push('a'),
            'ç' => folded.push('c'),
            'è' | 'é' | 'ê' | 'ë' => folded.push('e'),
            'ì' | 'í' | 'î' | 'ï' => folded.push('i'),
            'ñ' => folded.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => folded.push('o'),
            'ù' | 'ú' | 'û' | 'ü' => folded.push('u'),
            'ý' | 'ÿ' => folded.push('y'),
            'æ' => folded.push_str("ae"),
            'œ' => folded.push_str("oe"),
            'ß' => folded.push_str("ss"),
            _ => folded.push('-'),
        }
    }
    let mut base = folded
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    // room for "-NN"; all ASCII, so bytes are characters
    base.truncate(board_slots::ID - 3);
    let base = match base.trim_end_matches('-') {
        "" => "group",
        b => b,
    };
    let mut id = base.to_string();
    let mut n = 2;
    while !free(&id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::light_layout::LightGroup;

    const FILE: &str = "[[lights]]\nid = \"a\"\nname = \"Desk\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n\n[[lights]]\nid = \"b\"\nname = \"Lamp\"\nkind = \"govee\"\nip = \"10.0.0.2\"\n\n[[lights]]\nid = \"c\"\nkind = \"govee\"\nip = \"10.0.0.3\"\n\n";

    fn group(id: &str, name: &str, members: &[&str]) -> LightGroup {
        LightGroup {
            id: id.into(),
            name: name.into(),
            members: members.iter().map(|m| m.to_string()).collect(),
        }
    }

    fn ids(r: &LayoutReview) -> Vec<&str> {
        r.entries.iter().map(|e| e.id.as_str()).collect()
    }

    fn base(text: &str) -> String {
        config::parse(text)
            .unwrap()
            .light_layout()
            .unwrap()
            .fingerprint()
    }

    #[test]
    fn the_draft_is_put_in_board_order_with_the_entries_the_board_gets() {
        let edit = LayoutEdit {
            groups: vec![group("room", "Room", &["b", "c"])],
            // an unknown id, a grouped light and a repeat are dropped
            order: ["room", "x", "b", "room", "a"].map(String::from).to_vec(),
            hidden: ["a", "ghost"].map(String::from).to_vec(),
        };
        let r = review(FILE, &edit, None, None).unwrap();
        assert_eq!(ids(&r), ["room", "a"]);
        assert_eq!(
            r.entries[0].members,
            Some(vec!["b".to_string(), "c".to_string()])
        );
        assert!(r.entries[0].on_board && !r.entries[0].hidden);
        assert!(!r.entries[1].on_board && r.entries[1].hidden);
        assert_eq!((r.problems.len(), r.refused.as_deref()), (0, None));
        assert_eq!((r.max_shown, r.max_members, r.max_id_bytes), (6, 8, 23));
        // what is not in the order comes after, lights first
        let r = review(FILE, &LayoutEdit::default(), None, None).unwrap();
        assert_eq!(ids(&r), ["a", "b", "c"]);
        assert!(r.entries.iter().all(|e| e.on_board));
    }

    /// Lists longer than any layout are refused before anything is built from them.
    #[test]
    fn an_edit_too_long_for_any_layout_is_refused_first() {
        let many = |n: usize| (0..n).map(|i| format!("x{i}")).collect::<Vec<_>>();
        let order = LayoutEdit {
            order: many(100_000),
            ..LayoutEdit::default()
        };
        assert_eq!(
            review(FILE, &order, None, None).err().as_deref(),
            Some("order is too long")
        );
        let members = LayoutEdit {
            groups: vec![LightGroup {
                members: many(65),
                ..group("room", "Room", &[])
            }],
            ..LayoutEdit::default()
        };
        assert_eq!(
            review(FILE, &members, None, None).err().as_deref(),
            Some("members is too long")
        );
    }

    #[test]
    fn only_the_first_six_not_hidden_reach_the_board() {
        let file: String = (0..8)
            .map(|i| {
                format!("[[lights]]\nid = \"l{i}\"\nkind = \"govee\"\nip = \"10.0.0.{i}\"\n\n")
            })
            .collect();
        let edit = LayoutEdit {
            hidden: vec!["l1".into()],
            ..LayoutEdit::default()
        };
        let r = review(&file, &edit, None, None).unwrap();
        let on: Vec<&str> = r
            .entries
            .iter()
            .filter(|e| e.on_board)
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(on, ["l0", "l2", "l3", "l4", "l5", "l6"]);
    }

    #[test]
    fn a_field_the_rules_refuse_is_named_and_the_save_says_why() {
        let edit = LayoutEdit {
            groups: vec![group("room", "", &["a"]), group("bare", "Bare", &[])],
            ..LayoutEdit::default()
        };
        let r = review(FILE, &edit, None, None).unwrap();
        let fields: Vec<(&str, &str)> = r
            .problems
            .iter()
            .map(|p| (p.field.as_str(), p.text.as_str()))
            .collect();
        assert_eq!(
            fields,
            [
                ("name:room", "Give the group a name."),
                ("members:bare", "Pick at least one light."),
            ]
        );
        assert_eq!(r.refused.as_deref(), Some("Give the group a name."));
        let bare = LayoutEdit {
            groups: vec![group("bare", "Bare", &[])],
            ..LayoutEdit::default()
        };
        assert_eq!(
            review(FILE, &bare, None, None).unwrap().refused.as_deref(),
            Some("Group Bare has no lights: pick one or delete it.")
        );
        let long = LayoutEdit {
            groups: vec![group("room", &"n".repeat(65), &["a"])],
            ..LayoutEdit::default()
        };
        assert_eq!(
            review(FILE, &long, None, None).unwrap().problems[0].text,
            "The name is over 64 bytes."
        );
        // what only the file's rules see is refused as a save would be
        let twice = LayoutEdit {
            groups: vec![group("one", "One", &["a"]), group("two", "Two", &["a"])],
            ..LayoutEdit::default()
        };
        let r = review(FILE, &twice, None, None).unwrap();
        assert!(r.problems.is_empty());
        assert_eq!(r.refused, apply_layout(FILE, &twice).err());
        assert!(r.refused.unwrap().contains("already in group one"));
    }

    #[test]
    fn a_draft_from_another_layout_is_stale() {
        let edit = LayoutEdit::default();
        let from = base(FILE);
        assert_eq!(review(FILE, &edit, None, Some(&from)).unwrap().stale, None);
        let moved = format!("{FILE}[light_board]\nhidden = [\"a\"]\n");
        assert_eq!(
            review(&moved, &edit, None, Some(&from))
                .unwrap()
                .stale
                .as_deref(),
            Some(STALE_NOTE)
        );
        assert_eq!(review(&moved, &edit, None, None).unwrap().stale, None);
        assert!(review("[[lights]\n", &edit, None, None).is_err());
    }

    #[test]
    fn a_new_group_gets_a_free_id_from_its_name_or_is_told_why_not() {
        let edit = LayoutEdit {
            groups: vec![group("salle-a-manger", "x", &["a"])],
            ..LayoutEdit::default()
        };
        let ask = |name: &str, id: Option<&str>| {
            let n = NewGroup {
                name: name.into(),
                id: id.map(String::from),
            };
            review(FILE, &edit, Some(&n), None)
                .unwrap()
                .new_group
                .unwrap()
        };
        let made = ask("Salle à manger", None);
        assert_eq!((made.id.as_str(), made.problem), ("salle-a-manger-2", None));
        assert_eq!(ask("  Living  room! ", None).id, "living-room");
        assert_eq!(ask("!!!", None).id, "group");
        assert!(ask(&"long ".repeat(10), None).id.len() <= 20);
        let refused = |name: &str, id: &str| ask(name, Some(id)).problem.unwrap();
        assert_eq!(refused("", "x"), "Give the group a name.");
        assert_eq!(refused("Desk", ""), "Give the group an id.");
        assert_eq!(refused("Desk", "a"), "That id is already a light's.");
        assert_eq!(
            refused("Desk", "salle-a-manger"),
            "Another group already has that id."
        );
        assert_eq!(refused("Desk", &"i".repeat(24)), "The id is over 23 bytes.");
        assert_eq!(refused("Desk", "a\u{7}"), "The id has control characters.");
        assert_eq!(ask("Desk", Some("desk")).problem, None);
    }
}
