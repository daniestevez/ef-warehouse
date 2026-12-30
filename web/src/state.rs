//! What the page knows, and what it does.

use std::collections::BTreeMap;

use anyhow::{Result, bail, ensure};
use ef_warehouse_core::amount::Amount;
use ef_warehouse_core::fleet::{self, Assembly};
use ef_warehouse_core::plan::{self, Goods, Plan};
use ef_warehouse_core::{Address, items, transfer};
use futures::future::try_join;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::{node, wallet};

/// Whose things are shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub address: Address,
    /// The wallet that signs, or nothing to only look.
    pub wallet: Option<String>,
}

/// Something to tell the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Error(String),
    /// A transaction that was sent, by its digest, and more to say.
    Done(String, Vec<String>),
}

/// The state of the page.
#[derive(Clone, Copy)]
pub struct State {
    /// The names of the wallets found.
    pub wallets: RwSignal<Vec<String>>,
    /// Whether the page is in the game's DAPP tab, where the wallet cannot be
    /// used.
    pub in_tab: RwSignal<bool>,
    pub session: RwSignal<Option<Session>>,
    /// The player's ships and structures with storages, once read.
    pub fleet: RwSignal<Option<Vec<Assembly>>>,
    /// What is being done, if anything: only one thing at a time.
    pub busy: RwSignal<Option<&'static str>>,
    pub notice: RwSignal<Option<Notice>>,
    /// The ship and the structure shown.
    pub ship: RwSignal<Option<Address>>,
    pub warehouse: RwSignal<Option<Address>>,
    /// The ship's storage to withdraw to.
    pub target: RwSignal<Option<u64>>,
    /// The quantities to withdraw, as written, by item type.
    pub wanted: RwSignal<BTreeMap<u64, String>>,
    /// How many things have been started.
    started: StoredValue<u64>,
}

/// How long to wait for what was sent to show on the chain, in seconds.
const PATIENCE: usize = 40;

impl State {
    pub fn new() -> Self {
        Self {
            wallets: RwSignal::default(),
            in_tab: RwSignal::default(),
            session: RwSignal::default(),
            fleet: RwSignal::default(),
            busy: RwSignal::default(),
            notice: RwSignal::default(),
            ship: RwSignal::default(),
            warehouse: RwSignal::default(),
            target: RwSignal::default(),
            wanted: RwSignal::default(),
            started: StoredValue::default(),
        }
    }

    /// Looks for wallets, and connects to one that already knows this page,
    /// unless the page's address says what to show.
    pub fn start(self) {
        let address = parameter("address").and_then(|a| a.parse().ok());
        if let Some(address) = address {
            self.open(Session {
                address,
                wallet: None,
            });
        }
        wallet::watch(move |name| {
            if wallet::crashes_here(&name) {
                self.in_tab.set(true);
                let item = parameter("itemId").and_then(|id| id.parse().ok());
                if let (None, Some(item)) = (address, item) {
                    self.look_at(item);
                }
                return;
            }
            self.wallets.update(|w| w.push(name.clone()));
            if address.is_some() {
                return;
            }
            spawn_local(async move {
                // Only a wallet that has something to ask gives an error.
                if let Ok(Some(address)) = wallet::connect(&name, true).await
                    && self.session.get_untracked().is_none()
                {
                    self.connected(name, address);
                }
            });
        });
    }

    /// Shows the ship or structure with this ID in the game, only to look.
    fn look_at(self, game_id: u64) {
        self.run("Reading the chain…", async move {
            let chain = node::chain().await?;
            let (id, address) = fleet::find_owner(&chain, game_id).await?;
            self.open(Session {
                address,
                wallet: None,
            });
            // Whichever it is, the other one is left to choose.
            self.ship.set(Some(id));
            self.warehouse.set(Some(id));
            Ok(())
        });
    }

    /// Asks the player to connect a wallet.
    pub fn connect(self, name: String) {
        self.run("Waiting for the wallet…", async move {
            match wallet::connect(&name, false).await? {
                Some(address) => self.connected(name, address),
                None => bail!("the wallet has no account: log in to it first"),
            }
            Ok(())
        });
    }

    fn connected(self, name: String, address: Address) {
        let same = name.clone();
        let watched = wallet::on_change(&name, move |changed| {
            let current = self.session.get_untracked();
            let Some(current) = current.filter(|s| s.wallet.as_ref() == Some(&same)) else {
                return;
            };
            match changed {
                Some(a) if a == current.address => {}
                Some(address) => self.open(Session { address, ..current }),
                None => self.close(),
            }
        });
        if let Err(e) = watched {
            self.fail(&e);
        }
        self.open(Session {
            address,
            wallet: Some(name),
        });
    }

    pub fn disconnect(self) {
        let name = self.session.get_untracked().and_then(|s| s.wallet);
        self.close();
        if let Some(name) = name {
            spawn_local(async move {
                if let Err(e) = wallet::disconnect(&name).await {
                    self.fail(&e);
                }
            });
        }
    }

    fn close(self) {
        self.session.set(None);
        self.forget();
    }

    fn forget(self) {
        self.fleet.set(None);
        self.notice.set(None);
        self.ship.set(None);
        self.warehouse.set(None);
        self.target.set(None);
        self.wanted.update(BTreeMap::clear);
    }

    fn open(self, session: Session) {
        self.forget();
        self.session.set(Some(session));
        self.refresh();
    }

    fn fail(self, e: &anyhow::Error) {
        self.notice.set(Some(Notice::Error(format!("{e:#}"))));
    }

    /// Does `work`, saying `what`, and shows its error if it fails.
    fn run(self, what: &'static str, work: impl Future<Output = Result<()>> + 'static) {
        self.busy.set(Some(what));
        self.notice.set(None);
        self.started.update_value(|n| *n += 1);
        let this = self.started.get_value();
        spawn_local(async move {
            let result = work.await;
            // Connecting a wallet starts reading its things.
            if self.started.get_value() == this {
                self.busy.set(None);
                if let Err(e) = result {
                    self.fail(&e);
                }
            }
        });
    }

    /// Reads everything again.
    pub fn refresh(self) {
        let Some(session) = self.session.get_untracked() else {
            return;
        };
        self.run("Reading the chain…", async move {
            let chain = node::chain().await?;
            let fleet = fleet::load(&chain, session.address).await?;
            // The player may have changed wallets meanwhile.
            if self.session.get_untracked().as_ref() == Some(&session) {
                self.show(fleet);
            }
            Ok(())
        });
    }

    /// Shows `fleet`, keeping what was selected where that still exists.
    fn show(self, fleet: Vec<Assembly>) {
        let keep = |id: Option<Address>, ship: bool| {
            id.filter(|id| fleet.iter().any(|a| a.id == *id && a.ship == ship))
        };
        let ships = || fleet.iter().filter(|a| a.ship);
        let bases = || fleet.iter().filter(|a| !a.ship);
        let docked = |s: &Assembly| bases().find(|b| b.reaches(s)).map(|b| b.id);

        let kept = keep(self.warehouse.get_untracked(), false);
        let near = || {
            let base = bases().find(|b| Some(b.id) == kept)?;
            ships().find(|s| s.reaches(base)).map(|s| s.id)
        };
        let ship = keep(self.ship.get_untracked(), true)
            .or_else(near)
            .or_else(|| ships().find(|s| docked(s).is_some()).map(|s| s.id))
            .or_else(|| ships().next().map(|s| s.id));
        let warehouse = kept
            .or_else(|| ships().find(|s| Some(s.id) == ship).and_then(docked))
            .or_else(|| bases().next().map(|b| b.id));
        self.fleet.set(Some(fleet));
        self.select_ship(ship);
        self.warehouse.set(warehouse);
    }

    /// Shows a ship, and the structure it is docked with, if any.
    pub fn select_ship(self, id: Option<Address>) {
        self.ship.set(id);
        let ship = self.find(id);
        let target = ship.as_ref().and_then(|s| {
            let current = self.target.get_untracked();
            let usable = || s.storages.iter().filter(|(id, _)| !s.open.contains(id));
            usable()
                .find(|(id, _)| Some(**id) == current)
                .or_else(|| usable().max_by_key(|(_, s)| s.free()))
                .map(|(id, _)| *id)
        });
        self.target.set(target);
        let docked = ship.and_then(|s| {
            let bases = self.fleet.get_untracked()?;
            let current = self.warehouse.get_untracked();
            let mut near = bases
                .iter()
                .filter(|b| !b.ship && b.reaches(&s))
                .map(|b| b.id);
            near.clone()
                .find(|b| Some(*b) == current)
                .or_else(|| near.next())
        });
        if docked.is_some() {
            self.select_warehouse(docked);
        }
    }

    /// Shows a structure.
    pub fn select_warehouse(self, id: Option<Address>) {
        if self.warehouse.get_untracked() != id {
            self.wanted.update(BTreeMap::clear);
            self.warehouse.set(id);
        }
    }

    /// An assembly, following its changes.
    pub fn assembly(self, id: Option<Address>) -> Option<Assembly> {
        self.fleet
            .with(|f| f.as_ref()?.iter().find(|a| Some(a.id) == id).cloned())
    }

    fn find(self, id: Option<Address>) -> Option<Assembly> {
        untrack(|| self.assembly(id))
    }

    /// The selected ship and structure.
    fn pair(self) -> Result<(Assembly, Assembly)> {
        let ship = self.find(self.ship.get_untracked());
        let warehouse = self.find(self.warehouse.get_untracked());
        match (ship, warehouse) {
            (Some(s), Some(w)) => Ok((s, w)),
            _ => bail!("select a ship and a warehouse first"),
        }
    }

    /// Moves everything on the ship to the warehouse.
    pub fn store(self) {
        self.transfer(plan::store);
    }

    /// Moves what was asked for from the warehouse to the ship.
    pub fn withdraw(self) {
        let wanted = self.wanted.get_untracked();
        let target = self.target.get_untracked();
        self.transfer(move |ship, warehouse| {
            let Some(target) = target else {
                bail!("{} has no storage to withdraw to", ship.title());
            };
            let mut goods = Vec::new();
            for l in plan::lines(warehouse.storages.values()) {
                let Some(text) = wanted.get(&l.type_id).filter(|t| !t.trim().is_empty()) else {
                    continue;
                };
                let name = items::name(l.type_id);
                let Some(amount) = Amount::parse(text, l.decimals) else {
                    bail!("{text:?} is not a quantity of {name}");
                };
                if amount.quantity > 0 {
                    goods.push(Goods {
                        type_id: l.type_id,
                        quantity: amount.of(l.quantity),
                    });
                }
            }
            ensure!(!goods.is_empty(), "write how much to withdraw first");
            plan::withdraw(ship, target, warehouse, &goods)
        });
    }

    /// Makes the moves that `plan` decides from what there is now, once the
    /// player approves them in the wallet.
    fn transfer(self, plan: impl FnOnce(&Assembly, &Assembly) -> Result<Plan> + 'static) {
        self.run("Preparing the transaction…", async move {
            let Some(Session {
                address,
                wallet: Some(wallet),
            }) = self.session.get_untracked()
            else {
                bail!("connect a wallet first");
            };
            let (ship, warehouse) = self.pair()?;
            let chain = node::chain().await?;
            // Things may have moved in the game since they were read.
            let (ship, warehouse) = try_join(ship.reload(&chain), warehouse.reload(&chain)).await?;
            self.replace(&[&ship, &warehouse]);
            let Plan { moves, notes } = plan(&ship, &warehouse)?;
            if moves.is_empty() {
                bail!(
                    "{}",
                    if notes.is_empty() {
                        "there is nothing to move".to_owned()
                    } else {
                        notes.join(" ")
                    }
                );
            }
            let tx = transfer::prepare(&chain, address, &[&ship, &warehouse], &moves).await?;

            self.busy
                .set(Some("Approve the transaction in your wallet…"));
            let digest = wallet::execute(&wallet, address, &tx.bytes).await?;

            self.busy.set(Some("Waiting for the chain…"));
            let mut outcome = None;
            for _ in 0..PATIENCE {
                outcome = chain.outcome(&digest).await?;
                if outcome.is_some() {
                    break;
                }
                TimeoutFuture::new(1000).await;
            }
            let Some(outcome) = outcome else {
                bail!(
                    "transaction {digest} was sent, but does not show on the chain yet: refresh \
                     in a while to see whether it was made"
                );
            };
            if let Some(e) = outcome.error {
                bail!("transaction {digest} failed, and nothing was moved: {e}");
            }
            self.wanted.update(BTreeMap::clear);
            self.notice.set(Some(Notice::Done(digest, notes)));
            // Not every part of the node has it at the same time.
            for _ in 0..PATIENCE {
                let (s, w) = try_join(ship.reload(&chain), warehouse.reload(&chain)).await?;
                if s.storages != ship.storages && w.storages != warehouse.storages {
                    self.replace(&[&s, &w]);
                    break;
                }
                TimeoutFuture::new(1000).await;
            }
            Ok(())
        });
    }

    /// Shows new readings of some assemblies.
    fn replace(self, new: &[&Assembly]) {
        let changed = self.fleet.with_untracked(|f| {
            f.iter()
                .flatten()
                .any(|a| new.iter().any(|n| n.id == a.id && *n != a))
        });
        if changed {
            self.fleet.update(|f| {
                for a in f.iter_mut().flatten() {
                    if let Some(n) = new.iter().find(|n| n.id == a.id) {
                        *a = (*n).clone();
                    }
                }
            });
        }
    }
}

/// A parameter in the page's address, such as `?address=0x…`.
fn parameter(name: &str) -> Option<String> {
    let search = window().location().search().ok()?;
    let params = web_sys::UrlSearchParams::new_with_str(&search).ok()?;
    params.get(name)
}
