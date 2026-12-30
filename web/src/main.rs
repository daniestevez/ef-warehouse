//! A web page to use EVE Frontier on-chain storages (Docking Exchange
//! Storages) as a warehouse: it shows what the player's ships and structures
//! hold, and moves things between a ship and the structure it is docked with.

#![forbid(unsafe_code)]

mod examples;
mod node;
mod state;
mod view;
mod wallet;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(view::App);
    if let Some(loading) = leptos::prelude::document().get_element_by_id("loading") {
        loading.remove();
    }
}
