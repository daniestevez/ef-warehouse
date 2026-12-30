//! The player's wallet (EVE Vault), through `wallet.js`.

use anyhow::{Context, Result, anyhow};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use ef_warehouse_core::Address;
use wasm_bindgen::prelude::*;

mod js {
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(module = "/src/wallet.js")]
    extern "C" {
        pub fn watch(found: &Closure<dyn FnMut(String)>);
        #[wasm_bindgen(catch)]
        pub async fn connect(name: &str, silent: bool) -> Result<JsValue, JsValue>;
        #[wasm_bindgen(catch)]
        pub async fn disconnect(name: &str) -> Result<JsValue, JsValue>;
        #[wasm_bindgen(catch, js_name = onChange)]
        pub fn on_change(
            name: &str,
            changed: &Closure<dyn FnMut(Option<String>)>,
        ) -> Result<(), JsValue>;
        #[wasm_bindgen(catch)]
        pub async fn execute(name: &str, address: &str, tx: &str) -> Result<JsValue, JsValue>;
    }
}

fn error(e: JsValue) -> anyhow::Error {
    let message = js_sys::Reflect::get(&e, &"message".into())
        .ok()
        .and_then(|m| m.as_string())
        .or_else(|| e.as_string())
        .unwrap_or_else(|| "the wallet failed without saying why".to_owned());
    anyhow!(message)
}

fn address(s: Option<String>) -> Result<Option<Address>> {
    s.map(|s| s.parse().context("the wallet has a bad address"))
        .transpose()
}

/// Whether using this wallet here would crash the page: the game's own wallet
/// does, as of 2026-12-30, in the DAPP tab of an assembly, which is a frame.
pub fn crashes_here(name: &str) -> bool {
    let window = leptos::prelude::window();
    let framed = !matches!(window.top(), Ok(Some(top)) if top == window);
    framed && name.starts_with("EVE Frontier Client Wallet")
}

/// Calls `found` with the name of each wallet, now or when it appears.
pub fn watch(found: impl FnMut(String) + 'static) {
    let found = Closure::new(found);
    js::watch(&found);
    // For as long as the page is open.
    found.forget();
}

/// The wallet's address. If `silent`, the wallet asks nothing of the player.
pub async fn connect(name: &str, silent: bool) -> Result<Option<Address>> {
    let got = js::connect(name, silent).await.map_err(error)?;
    address(got.as_string())
}

pub async fn disconnect(name: &str) -> Result<()> {
    js::disconnect(name).await.map_err(error)?;
    Ok(())
}

/// Calls `changed` when the wallet changes to another account, or to none.
pub fn on_change(name: &str, mut changed: impl FnMut(Option<Address>) + 'static) -> Result<()> {
    let changed = Closure::new(move |s| changed(address(s).ok().flatten()));
    js::on_change(name, &changed).map_err(error)?;
    changed.forget();
    Ok(())
}

/// Has the player approve a transaction in the wallet, which sends it. Returns
/// its digest.
pub async fn execute(name: &str, address: Address, tx: &[u8]) -> Result<String> {
    let tx = BASE64_STANDARD.encode(tx);
    js::execute(name, &address.to_string(), &tx)
        .await
        .map_err(error)?
        .as_string()
        .context("the wallet did not say what it sent")
}
