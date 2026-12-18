//! Key combos like `ctrl+shift+m` as Windows virtual-key codes, and the order they are pressed
//! in. Pure: the keyboard layout is a closure, so this runs anywhere.

use bureau_core::actions::ActionError;

pub const MAX_KEYS: usize = 8;

fn not_configured() -> ActionError {
    ActionError::new("not configured")
}

/// Named keys (pynput's names, so a config works on every OS) to VK_* codes.
fn named(part: &str) -> Option<u8> {
    Some(match part {
        "backspace" => 0x08,
        "tab" => 0x09,
        "enter" | "return" => 0x0D,
        "shift" => 0x10,
        "shift_l" => 0xA0,
        "shift_r" => 0xA1,
        "ctrl" | "control" => 0x11,
        "ctrl_l" => 0xA2,
        "ctrl_r" => 0xA3,
        "alt" | "option" => 0x12,
        "alt_l" => 0xA4,
        "alt_r" | "alt_gr" => 0xA5,
        "pause" => 0x13,
        "caps_lock" => 0x14,
        "esc" | "escape" => 0x1B,
        "space" => 0x20,
        "page_up" => 0x21,
        "page_down" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "print_screen" => 0x2C,
        "insert" => 0x2D,
        "delete" => 0x2E,
        "win" | "cmd" | "super" | "command" | "cmd_l" | "win_l" => 0x5B,
        "cmd_r" | "win_r" => 0x5C,
        "menu" => 0x5D,
        "num_lock" => 0x90,
        "scroll_lock" => 0x91,
        "media_volume_mute" => 0xAD,
        "media_volume_down" => 0xAE,
        "media_volume_up" => 0xAF,
        "media_next" => 0xB0,
        "media_previous" => 0xB1,
        "media_stop" => 0xB2,
        "media_play_pause" => 0xB3,
        f if f.starts_with('f') => {
            let n: u8 = f[1..].parse().ok().filter(|n| (1..=24).contains(n))?;
            0x6F + n
        }
        _ => return None,
    })
}

pub fn is_extended(vk: u8) -> bool {
    matches!(vk, 0x21..=0x28 | 0x2C | 0x2D | 0x2E | 0x5B | 0x5C | 0x5D | 0xA3 | 0xA5 | 0xAD..=0xB3)
}

/// `layout` answers for characters that aren't letters or digits (Windows: `VkKeyScanW`).
pub fn parse_combo(
    combo: &str,
    layout: &dyn Fn(char) -> Option<u8>,
) -> Result<Vec<u8>, ActionError> {
    let raw = combo.trim();
    if raw.is_empty() {
        return Err(not_configured());
    }
    let mut vks = Vec::new();
    for part in raw.to_lowercase().split('+') {
        let part = part.trim();
        if part.is_empty() {
            return Err(not_configured());
        }
        if let Some(vk) = named(part) {
            vks.push(vk);
            continue;
        }
        let alias = match part {
            "plus" => "+",
            "minus" => "-",
            "equal" | "equals" => "=",
            other => other,
        };
        let mut chars = alias.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return Err(not_configured());
        };
        vks.push(match c {
            'a'..='z' => c.to_ascii_uppercase() as u8,
            '0'..='9' => c as u8,
            _ => layout(c).ok_or_else(not_configured)?,
        });
    }
    if vks.len() > MAX_KEYS {
        return Err(not_configured());
    }
    Ok(vks)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub vk: u8,
    pub up: bool,
    pub extended: bool,
}

/// Everything down in the order given, then everything up in reverse.
pub fn key_events(vks: &[u8]) -> Vec<KeyEvent> {
    let ev = |vk: u8, up: bool| KeyEvent {
        vk,
        up,
        extended: is_extended(vk),
    };
    vks.iter()
        .map(|&v| ev(v, false))
        .chain(vks.iter().rev().map(|&v| ev(v, true)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A US keyboard for the characters that aren't letters or digits.
    fn us(c: char) -> Option<u8> {
        match c {
            '-' => Some(0xBD),
            '=' => Some(0xBB),
            '+' => Some(0xBB),
            ',' => Some(0xBC),
            _ => None,
        }
    }

    fn vks(s: &str) -> Result<Vec<u8>, ActionError> {
        parse_combo(s, &us)
    }

    #[test]
    fn letters_digits_and_named_keys() {
        assert_eq!(vks("ctrl+shift+m"), Ok(vec![0x11, 0x10, b'M']));
        assert_eq!(vks("CTRL + Alt + 5"), Ok(vec![0x11, 0x12, b'5']));
        assert_eq!(vks("win+d"), Ok(vec![0x5B, b'D']));
        assert_eq!(vks("f24"), Ok(vec![0x87]));
        assert_eq!(vks("f1"), Ok(vec![0x70]));
        assert_eq!(vks("media_play_pause"), Ok(vec![0xB3]));
        assert_eq!(vks("esc"), vks("escape"));
        assert_eq!(vks("return"), vks("enter"));
    }

    #[test]
    fn punctuation_goes_through_the_keyboard_layout() {
        assert_eq!(vks("ctrl+plus"), Ok(vec![0x11, 0xBB]));
        assert_eq!(vks("ctrl+minus"), Ok(vec![0x11, 0xBD]));
        assert_eq!(vks("ctrl+,"), Ok(vec![0x11, 0xBC]));
        assert_eq!(
            vks("ctrl+;"),
            Err(ActionError::new("not configured")),
            "the layout has no such key"
        );
    }

    #[test]
    fn nonsense_is_not_configured() {
        for bad in [
            "",
            "   ",
            "+",
            "ctrl+",
            "ctrl++m",
            "ctrl+nonsense",
            "ctrl+ab",
        ] {
            assert_eq!(vks(bad), Err(ActionError::new("not configured")), "{bad:?}");
        }
    }

    #[test]
    fn at_most_8_keys() {
        assert!(vks("a+b+c+d+e+f+g+h").is_ok());
        assert_eq!(
            vks("a+b+c+d+e+f+g+h+i"),
            Err(ActionError::new("not configured"))
        );
    }

    #[test]
    fn keys_go_down_in_order_and_up_in_reverse() {
        let ev = key_events(&[0x11, 0x10, b'M']);
        let shape: Vec<(u8, bool)> = ev.iter().map(|e| (e.vk, e.up)).collect();
        assert_eq!(
            shape,
            [
                (0x11, false),
                (0x10, false),
                (b'M', false),
                (b'M', true),
                (0x10, true),
                (0x11, true)
            ]
        );
    }

    #[test]
    fn navigation_keys_are_sent_as_extended() {
        let ev = key_events(&[0x25, b'A']);
        assert!(ev[0].extended && !ev[1].extended);
        assert!(is_extended(0x5B) && is_extended(0xAF) && !is_extended(0x11));
    }
}
