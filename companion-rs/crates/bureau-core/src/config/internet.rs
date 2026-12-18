//! `[internet]`: the System page's Internet view. Off unless asked for: it contacts hosts outside
//! the network every few seconds.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InternetSection {
    pub enabled: bool,
}

/// Only the boolean `true` turns it on; anything else that was written there is a note.
pub fn read(rest: &toml::Table, notes: &mut Vec<String>) -> InternetSection {
    let enabled = match rest.get("internet") {
        None => false,
        Some(toml::Value::Table(t)) => match t.get("enabled") {
            None => false,
            Some(toml::Value::Boolean(on)) => *on,
            Some(_) => {
                notes.push("[internet] enabled must be true or false; it is off".into());
                false
            }
        },
        Some(_) => {
            notes.push("[internet] must be a table; it is off".into());
            false
        }
    };
    InternetSection { enabled }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_true_turns_it_on_and_a_wrong_value_is_noted() {
        let said = |text: &str| {
            let mut notes = Vec::new();
            let on = read(&text.parse().unwrap(), &mut notes).enabled;
            (on, notes.len())
        };
        assert_eq!(said(""), (false, 0));
        assert_eq!(said("[internet]\n"), (false, 0));
        assert_eq!(said("[internet]\nenabled = false\n"), (false, 0));
        assert_eq!(said("[internet]\nenabled = true\n"), (true, 0));
        assert_eq!(said("[internet]\nenabled = \"true\"\n"), (false, 1));
        assert_eq!(said("internet = true\n"), (false, 1));
    }
}
