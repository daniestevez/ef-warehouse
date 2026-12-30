//! Names of the game's item types, and what matters here about them.

use std::collections::BTreeMap;
use std::sync::LazyLock;

/// Made from the game client's data.
const TABLE: &str = include_str!("../items.tsv");

/// An item type of the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    pub name: &'static str,
    pub section: Section,
    /// Whether it is counted in kg rather than in pieces.
    pub bulk: bool,
    /// Whether it is a module that moves a ship.
    pub propulsion: bool,
}

/// Which part of a list of things an item goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Fuel,
    Ore,
    Refined,
    Components,
    Modules,
    Other,
}

impl Section {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "Fuel" => Self::Fuel,
            "Ore" => Self::Ore,
            "Refined materials" => Self::Refined,
            "Components" => Self::Components,
            "Modules" => Self::Modules,
            "Other" => Self::Other,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Fuel => "Fuel",
            Self::Ore => "Ore",
            Self::Refined => "Refined materials",
            Self::Components => "Components",
            Self::Modules => "Modules",
            Self::Other => "Other",
        }
    }
}

fn parse(line: &'static str) -> Option<(u64, Item)> {
    let fields: Vec<&str> = line.split('\t').collect();
    let [id, name, section, unit, propulsion] = fields[..] else {
        return None;
    };
    let item = Item {
        name,
        section: Section::parse(section)?,
        bulk: match unit {
            "kg" => true,
            "unit" => false,
            _ => return None,
        },
        propulsion: match propulsion {
            "yes" => true,
            "no" => false,
            _ => return None,
        },
    };
    Some((id.parse().ok()?, item))
}

static ITEMS: LazyLock<BTreeMap<u64, Item>> = LazyLock::new(|| {
    TABLE
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| parse(l).unwrap_or_else(|| panic!("bad line in items.tsv: {l:?}")))
        .collect()
});

/// The item type `id`, unless it is newer than the table.
pub fn item(id: u64) -> Option<&'static Item> {
    ITEMS.get(&id)
}

/// The name of item type `id`.
pub fn name(id: u64) -> String {
    item(id).map_or_else(|| format!("Item type {id}"), |i| i.name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_good() {
        assert!(ITEMS.len() > 500);
        assert!(ITEMS.values().any(|i| i.propulsion && i.name == "Thruster"));
        for i in ITEMS.values().filter(|i| i.propulsion) {
            assert_eq!(i.section, Section::Modules, "{}", i.name);
        }
        let find = |n: &str| ITEMS.values().find(|i| i.name == n).unwrap();
        assert!(find("Feldspar").bulk);
        assert!(!find("Control Frame").bulk);
    }
}
