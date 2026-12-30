# EF Warehouse

**<https://daniestevez.github.io/ef-warehouse/>**

A web page to use on-chain storages in [EVE Frontier](https://evefrontier.com)
as a warehouse. It connects to your wallet (EVE Vault), lists what your ships
and your bases have in their Docking Exchange Storages, and while a ship is
docked with a base:

- **Store everything** moves all that is in the ship's storages to the base's.
  The page decides what goes where: with the same things if it can, keeping
  whole storages empty for big things.
- **Withdraw** brings the quantities you write from the base to the ship.

In the game, you drag things between the ship's Docking Exchange Storage and
its Cargo Hold by hand; the page does the rest. A ship is anything with
engines or thrusters; anything else with a storage is a warehouse. You can
have several of each.

This is a proof of concept, for Cycle 8 (the Stillness server, on the Sui
testnet). It is not affiliated with CCP Games.

## Good to know

- Everything is read from the chain and nothing is kept anywhere else. There
  is no server: the page talks to a public Sui node and to your wallet.
- Each click is one transaction that you approve in your wallet, and either
  all of it happens or nothing does. You pay the gas, a few thousandths of a
  testnet SUI (free at [faucet.sui.io](https://faucet.sui.io)).
- The storages may be off. Each transaction switches on the ones it needs and
  off again; no time passes in between, so it burns no fuel. The power grids of
  the ship and the base must be on.
- Nothing is put in a storage that others can take things out of.
- If two stacks of an item have the same quantity, the game shows nothing of
  what is in a Docking Exchange Storage. A withdrawal avoids it by taking up to
  2 kg more or less of a material.
- You can set the page as the dApp URL of a ship or base, and open it in the
  game. As of December 2026, the game crashes a page that uses its wallet
  inside the DAPP tab (`web/frame-test.html` shows it), so there the page only
  shows what the assembly's owner has stored: Ctrl+Click the URL to open the
  full page.
- Add `?address=0x…` to the page's address to look at any wallet's storages.
  The menu "Example warehouses" has some to see (`web/src/examples.rs`).

## Building

You need [Rust](https://rustup.rs) with the `wasm32-unknown-unknown` target,
and [Trunk](https://trunkrs.dev) (`cargo install --locked trunk`):

    cd web
    trunk serve              # to try it, at http://127.0.0.1:8347
    trunk build --release    # leaves the static site in web/dist

The parts are:

- `core`: reads the storages, plans the moves and builds the transactions.
  `cargo run -p ef-warehouse-core --example show WALLET` tries it on a wallet
  without sending anything.
- `web`: the page, with [Leptos](https://leptos.dev).
- `world`, `world-build`: Rust types for the game's contracts, generated when
  building from the packages on the chain (needs network the first time).

`core/items.tsv` has the names of the item types, made from the game client's
data. Items newer than it show up by number.

## License

Licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or
the [MIT license](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall
be dual licensed as above, without any additional terms or conditions.
