//! Warehouses of players who agreed to show them, for others to see how this
//! works.

use ef_warehouse_core::Address;

pub struct Example {
    pub name: &'static str,
    /// The player's wallet.
    pub address: Address,
}

/// To add one, ask the player first.
pub const EXAMPLES: &[Example] = &[Example {
    name: "Meredith's Secret Base",
    address: Address::from_static(
        "0x3990ba0bc4d24d6e3b7f06a132214e31728013482de2156a85577e36fb4385f5",
    ),
}];
