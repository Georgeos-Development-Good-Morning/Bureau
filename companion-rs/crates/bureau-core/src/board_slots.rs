//! The board's slots: how much of each text the board keeps, which ids it can name back, and
//! fitting text into a slot.
//!
//! The board copies each string it is sent into a fixed C buffer (`firmware/main/ui_types.h`,
//! `hub_proto.h`), cutting it at a whole character. A slot's limit here is that buffer's size
//! minus the terminator, in bytes of UTF-8, named after what the board stores in it. Every feed,
//! config reader and setup command that makes text for the board uses these and nothing else, so
//! a buffer that changes on the board changes here once.
//!
//! `protocol/fixtures/<type>/full-slots.json` carries a value of exactly each limit: the firmware's
//! host tests check the board keeps it whole (`firmware/tests/test_fixtures.c`), and
//! `tests/board_slots.rs` checks it is as long as the limit here.
//!
//! The mock board (`bureau-mock-board/src/checks.rs`) keeps its own copy, written from the
//! firmware and PROTOCOL.md: it must not trust this module to check what this module made.

use crate::text::{clip_utf8, printable};

// ---- ids the board names back in `action` -------------------------------------------------

/// A light's, a group's or a shortcut's id (`UI_ID_LEN`, `ui_light_t.id[24]`,
/// `ui_light_entry_t.id[24]`).
pub const ID: usize = 23;

// ---- the companion itself (`hello`, `pair`) ----------------------------------------------

/// The computer's name, shown on the board's companion card (`HUB_COMPUTER_LEN`, `hub_proto.h`).
pub const COMPUTER_NAME: usize = 31;

// ---- lights -------------------------------------------------------------------------------

/// A light's or a group's name on its card and in `all` (`name[32]`).
pub const LIGHT_NAME: usize = 31;
/// A light's own scene, as its button shows it (`ui_light_scene_t.name[24]`).
pub const SCENE_NAME: usize = 23;
/// A scene's id, named back in `<light>:scene:<id>` (`ui_light_scene_t.id[8]`): the board keeps
/// it only whole (1-7 ASCII letters, digits, `-` or `_`), so it is never longer.
pub const SCENE_ID: usize = 7;
/// How far a colour the light reports may be from the one asked for, per channel, and still be
/// the one asked for (the board's `TAP_RGB_TOL`, `ui_taps.h`): Govee may round a colour.
pub const COLOR_TOLERANCE: u8 = 8;
/// The same for a white, in kelvin (the board's `TAP_CT_TOL`).
pub const KELVIN_TOLERANCE: u16 = 100;

// ---- shortcuts (`config`) -----------------------------------------------------------------

/// A shortcut's label (`UI_LABEL_LEN`); its icon name is sent no longer.
pub const SHORTCUT_LABEL: usize = 23;

// ---- media and lyrics ---------------------------------------------------------------------

/// A track's title or artist as the board keeps it (`UI_TITLE_LEN`, `ui_model.h`: `title[96]`,
/// `artist[96]`; the parser's `HUB_MEDIA_TEXT_LEN` keeps more, the model cuts it).
pub const MEDIA_TEXT: usize = 95;
/// A lyric line: PROTOCOL.md `lyrics` says at most 150 (the board would keep 159,
/// `HUB_LYRIC_TEXT_LEN`), which keeps each message small.
pub const LYRIC_LINE: usize = 150;

// ---- agents (`claude`) --------------------------------------------------------------------

/// A session's project: the last part of its working directory (`project[32]`).
pub const AGENT_PROJECT: usize = 31;
/// What a session waits on: the tool's name (`detail[24]`).
pub const AGENT_DETAIL: usize = 23;
/// Which AI tool the session belongs to (`agent[16]`).
pub const AGENT_NAME: usize = 15;
/// The model a weekly limit is on (`model_label[16]`).
pub const AGENT_MODEL_LABEL: usize = 15;
/// A model's name in the token totals (`tokens.models[].name`, `ui_claude_model_t.name[16]`).
pub const AGENT_TOKEN_MODEL: usize = 15;
/// A session's short id, named back in `show:<id>` (`ui_claude_session_t.id[9]`): the board
/// keeps it only whole, so it is exactly this long (`claude::session_id8`).
pub const AGENT_SESSION_ID: usize = 8;

// ---- GitHub -------------------------------------------------------------------------------

/// A repository's short id (`UI_GH_ID_LEN`, `ui_gh_repo_t.id[8]`): kept only whole.
pub const GITHUB_REPO_ID: usize = 7;
/// A pull request's id, `<repo id>:<number>`, named back in `pr:<id>` (`UI_GH_PR_ID`,
/// `ui_gh_pr_t.id[16]`): the board drops a longer one, so it is never sent.
pub const GITHUB_PR_ID: usize = 15;
/// The user's login (`user[40]`).
pub const GITHUB_USER: usize = 39;
/// A repository's name, on its tile and in `ci` (`name[32]`, `ci[].repo[32]`).
pub const GITHUB_REPO: usize = 31;
/// A pull request's title (`title[48]`).
pub const GITHUB_PR_TITLE: usize = 47;
/// The branch whose CI a tile shows (`branch_name[24]`).
pub const GITHUB_BRANCH: usize = 23;
/// A release's tag or a firmware version (`release[16]`, `fw_latest[16]`, `fw_board[16]`).
pub const GITHUB_TAG: usize = 15;

// ---- transit, countdowns, uptime, action results ------------------------------------------

/// A departure's route (`route[8]`).
pub const TRANSIT_ROUTE: usize = 7;
/// A departure's label (`label[40]`).
pub const TRANSIT_LABEL: usize = 39;
/// A metro line's id (`ui_transit_line_t.id[4]`).
pub const TRANSIT_LINE_ID: usize = 3;
/// What is wrong on a metro line (`ui_transit_line_t.text[256]`).
pub const TRANSIT_LINE_TEXT: usize = 255;
/// A countdown's title (`ui_countdown_t.title[64]`).
pub const COUNTDOWN_TITLE: usize = 63;
/// A watched site's name (`name[32]`).
pub const SITE_NAME: usize = 31;
/// Why an action failed (`UI_ACT_ERROR_LEN`).
pub const ACTION_ERROR: usize = 40;

// ---- the rules ----------------------------------------------------------------------------

/// Whether the board can take this id and name it back byte for byte: at most `ID` bytes of
/// UTF-8 and no control character (C0, DEL or C1, U+0080 to U+009F). The board cuts a longer
/// id and alters a control character, and every tap would then name something this companion
/// has never heard of; so such an id is never sent.
pub fn takes_id(id: &str) -> bool {
    id.len() <= ID && !id.chars().any(char::is_control)
}

/// The longest prefix of `text` that fits in `slot` bytes without cutting a character: what the
/// board would keep of it.
pub fn fit(text: &str, slot: usize) -> &str {
    clip_utf8(text, slot)
}

/// `text` safe to show, then fitted to `slot`: no control or invisible characters
/// (`text::printable`), cut at a whole character.
pub fn fit_printable(text: &str, slot: usize) -> String {
    printable(text, slot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_rule_is_bytes_not_characters() {
        assert!(takes_id(&"a".repeat(23)));
        assert!(!takes_id(&"a".repeat(24)));
        assert!(takes_id(&"é".repeat(11))); // 22 bytes
        assert!(!takes_id(&"é".repeat(12))); // 12 characters, 24 bytes
    }

    #[test]
    fn the_id_rule_refuses_every_control_character() {
        for c in [
            '\0', '\t', '\n', '\u{1f}', '\u{7f}', '\u{80}', '\u{85}', '\u{9f}',
        ] {
            assert!(!takes_id(&format!("desk{c}lamp")), "{:?}", c);
        }
        // Just outside C1: a no-break space and a printable Latin-1 letter are kept.
        assert!(takes_id("desk\u{a0}lamp"));
        assert!(takes_id("caf\u{e9}"));
        assert!(takes_id(""), "emptiness is each caller's own rule");
    }

    #[test]
    fn fit_keeps_whole_characters() {
        assert_eq!(fit("abc", 23), "abc");
        assert_eq!(fit(&"é".repeat(16), LIGHT_NAME), "é".repeat(15));
        assert_eq!(fit("ab\u{1b}", 2), "ab");
        assert_eq!(fit_printable("a\u{1b}[31mb", 3), "a[3");
    }
}
