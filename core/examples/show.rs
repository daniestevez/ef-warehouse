//! Shows the storages of a wallet's ships and structures, and simulates
//! storing and withdrawing where they are docked. Signs and sends nothing.
//!
//!     cargo run --example show WALLET

use std::rc::Rc;

use anyhow::{Context, Result};
use ef_warehouse_core::chain::{Chain, DEFAULT_NODE};
use ef_warehouse_core::fleet::{self, Assembly};
use ef_warehouse_core::grpc::{CONTENT_TYPE, Reply, Transport};
use ef_warehouse_core::plan::{self, Goods, Plan};
use ef_warehouse_core::transfer::{self, Movement, Place};
use ef_warehouse_core::{Address, amount, items};
use futures::FutureExt;
use futures::future::LocalBoxFuture;

struct Http(ureq::Agent);

impl Transport for Http {
    fn post(&self, url: String, body: Vec<u8>) -> LocalBoxFuture<'_, Result<Reply>> {
        async move {
            let mut r = self
                .0
                .post(url)
                .header("content-type", CONTENT_TYPE)
                .send(body)?;
            let header = |n: &str| Some(r.headers().get(n)?.to_str().ok()?.to_owned());
            Ok(Reply {
                status: r.status().as_u16(),
                grpc_status: header("grpc-status"),
                grpc_message: header("grpc-message"),
                body: r.body_mut().read_to_vec()?,
            })
        }
        .boxed_local()
    }
}

fn main() -> Result<()> {
    let wallet: Address = std::env::args()
        .nth(1)
        .context("which wallet?")?
        .parse()
        .context("bad wallet address")?;
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    futures::executor::block_on(run(Rc::new(Http(agent)), wallet))
}

async fn run(http: Rc<dyn Transport>, wallet: Address) -> Result<()> {
    let chain = Chain::connect(http, DEFAULT_NODE).await?;
    let all = fleet::load(&chain, wallet).await?;
    for a in &all {
        let kind = if a.ship { "Ship" } else { "Structure" };
        println!("{kind} {}: {} storages", a.title(), a.storages.len());
        for (id, s) in &a.storages {
            let open = if a.open.contains(id) { ", OPEN" } else { "" };
            let (used, capacity) = (amount::volume(s.used), amount::volume(s.capacity));
            println!("  {id}: {used} of {capacity} m³{open}");
        }
        for l in plan::lines(a.storages.values()) {
            let q = amount::quantity(l.quantity, l.decimals);
            println!("    {q} {}", items::name(l.type_id));
        }
    }
    for a in &all {
        within(&chain, wallet, a).await?;
    }
    for ship in all.iter().filter(|a| a.ship) {
        for base in all.iter().filter(|a| !a.ship && a.reaches(ship)) {
            println!("{} is docked with {}", ship.title(), base.title());
            let pair = [ship, base];
            report(&chain, wallet, &pair, "store", plan::store(ship, base)?).await?;
            let some: Vec<Goods> = plan::lines(base.storages.values())
                .iter()
                .rev()
                .take(3)
                .map(|l| Goods {
                    type_id: l.type_id,
                    quantity: l.quantity,
                })
                .collect();
            let to = *ship.storages.keys().next().context("no storage")?;
            let plan = plan::withdraw(ship, to, base, &some)?;
            report(&chain, wallet, &pair, "withdraw", plan).await?;
        }
    }
    Ok(())
}

/// Simulates moving a stack between two storages of `a`, for when nothing is
/// docked.
async fn within(chain: &Chain, wallet: Address, a: &Assembly) -> Result<()> {
    let place = |storage| Place {
        assembly: a.id,
        storage,
    };
    let from = a.storages.iter().find(|(_, s)| !s.contents.is_empty());
    let to = a.storages.iter().find(|(_, s)| s.contents.is_empty());
    let (Some((&from, s)), Some((&to, _))) = (from, to) else {
        return Ok(());
    };
    let (key, balance) = &s.contents[0];
    let moves = vec![Movement {
        from: place(from),
        to: place(to),
        stacks: vec![(key.clone(), balance.quantity)],
    }];
    let plan = Plan {
        moves,
        ..Plan::default()
    };
    report(chain, wallet, &[a], "move", plan).await
}

async fn report(
    chain: &Chain,
    wallet: Address,
    pair: &[&Assembly],
    what: &str,
    plan: Plan,
) -> Result<()> {
    for m in &plan.moves {
        println!("  {what} {} → {}:", m.from.storage, m.to.storage);
        for (k, n) in &m.stacks {
            println!("    {n} of {}", items::name(k.type_id));
        }
    }
    for n in &plan.notes {
        println!("  {n}");
    }
    if !plan.moves.is_empty() {
        let p = transfer::prepare(chain, wallet, pair, &plan.moves).await?;
        println!(
            "  works: {} bytes, {:.6} SUI",
            p.bytes.len(),
            p.gas as f64 / 1e9
        );
    }
    Ok(())
}
