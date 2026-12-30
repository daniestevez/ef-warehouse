//! The connection to a Sui full node, with the browser's requests.

use std::cell::RefCell;
use std::rc::Rc;

use anyhow::{Context, Result};
use ef_warehouse_core::chain::{Chain, DEFAULT_NODE};
use ef_warehouse_core::grpc::{CONTENT_TYPE, Reply, Transport};
use futures::FutureExt;
use futures::future::LocalBoxFuture;
use gloo_net::http::Request;

struct Fetch;

impl Transport for Fetch {
    fn post(&self, url: String, body: Vec<u8>) -> LocalBoxFuture<'_, Result<Reply>> {
        async move {
            let r = Request::post(&url)
                .header("content-type", CONTENT_TYPE)
                .body(js_sys::Uint8Array::from(body.as_slice()))?
                .send()
                .await
                .context("the Sui node cannot be reached")?;
            Ok(Reply {
                status: r.status(),
                grpc_status: r.headers().get("grpc-status"),
                grpc_message: r.headers().get("grpc-message"),
                body: r.binary().await.context("the Sui node's reply was cut")?,
            })
        }
        .boxed_local()
    }
}

thread_local! {
    static CHAIN: RefCell<Option<Chain>> = const { RefCell::new(None) };
}

/// The connection, made the first time.
pub async fn chain() -> Result<Chain> {
    if let Some(c) = CHAIN.with_borrow(Clone::clone) {
        return Ok(c);
    }
    let c = Chain::connect(Rc::new(Fetch), DEFAULT_NODE).await?;
    CHAIN.set(Some(c.clone()));
    Ok(c)
}
