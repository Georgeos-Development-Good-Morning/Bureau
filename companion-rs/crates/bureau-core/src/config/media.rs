//! `[media]`: what the Music tab adds. Today one thing: `lyrics = true`, synced lyrics from LRCLIB,
//! which asks the internet for every new track, so only the boolean `true` turns it on.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MediaSection {
    pub lyrics: bool,
}

/// Only the boolean `true` turns lyrics on; anything else written there is a note.
pub fn read(rest: &toml::Table, notes: &mut Vec<String>) -> MediaSection {
    let lyrics = match rest.get("media") {
        None => false,
        Some(toml::Value::Table(t)) => match t.get("lyrics") {
            None => false,
            Some(toml::Value::Boolean(on)) => *on,
            Some(_) => {
                notes.push("[media] lyrics must be true or false; lyrics are off".into());
                false
            }
        },
        Some(_) => {
            notes.push("[media] must be a table; lyrics are off".into());
            false
        }
    };
    MediaSection { lyrics }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_true_turns_lyrics_on_and_a_wrong_value_is_noted() {
        let said = |text: &str| {
            let mut notes = Vec::new();
            let on = read(&text.parse().unwrap(), &mut notes).lyrics;
            (on, notes.len())
        };
        assert_eq!(said(""), (false, 0));
        assert_eq!(said("[media]\n"), (false, 0));
        assert_eq!(said("[media]\nlyrics = false\n"), (false, 0));
        assert_eq!(said("[media]\nlyrics = true\n"), (true, 0));
        for wrong in ["\"true\"", "1", "[true]", "{ on = true }"] {
            assert_eq!(
                said(&format!("[media]\nlyrics = {wrong}\n")),
                (false, 1),
                "{wrong}"
            );
        }
        assert_eq!(said("media = true\n"), (false, 1));
    }
}
