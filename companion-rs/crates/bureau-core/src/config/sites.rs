//! `[[sites]]`: the websites the Agenda tab checks (and the settings window names, by host).

use crate::text::hostname;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub name: String,
    pub url: String,
}

/// `url`, and `name` (the host by default). An entry with no `url` is left out with a note
/// (Python's loader failed on it altogether).
pub fn read(rest: &toml::Table, notes: &mut Vec<String>) -> Vec<Site> {
    let Some(list) = rest.get("sites").and_then(toml::Value::as_array) else {
        return Vec::new();
    };
    let text = |v: &toml::Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
    let mut sites = Vec::new();
    for (i, entry) in list.iter().enumerate() {
        let Some(url) = entry.get("url") else {
            notes.push(format!(
                "[[sites]] entry {} has no url; it is left out",
                i + 1
            ));
            continue;
        };
        let url = text(url);
        let name = entry
            .get("name")
            .map_or_else(|| hostname(&url).unwrap_or_else(|| "site".into()), text);
        sites.push(Site { name, url });
    }
    sites
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_are_read_with_the_host_as_the_default_name_and_one_without_a_url_noted() {
        let table: toml::Table = "[[sites]]\nname = \"Client A\"\nurl = \"https://example.com\"\n\n[[sites]]\nurl = \"https://Shop.Example.org/x\"\n\n[[sites]]\nname = \"no url\"\n"
            .parse()
            .unwrap();
        let mut notes = Vec::new();
        let sites = read(&table, &mut notes);
        assert_eq!(
            sites,
            [
                Site {
                    name: "Client A".into(),
                    url: "https://example.com".into()
                },
                Site {
                    name: "shop.example.org".into(),
                    url: "https://Shop.Example.org/x".into()
                },
            ]
        );
        assert_eq!(notes, ["[[sites]] entry 3 has no url; it is left out"]);
        notes.clear();
        assert!(read(&toml::Table::new(), &mut notes).is_empty());
        assert!(notes.is_empty());
    }
}
