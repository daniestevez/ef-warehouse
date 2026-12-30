//! What the page looks like.

use ef_warehouse_core::fleet::Assembly;
use ef_warehouse_core::items::{self, Section};
use ef_warehouse_core::plan::{self, Line};
use ef_warehouse_core::{Address, amount};
use leptos::prelude::*;

use crate::examples::EXAMPLES;
use crate::state::{Notice, Session, State};

#[component]
pub fn App() -> impl IntoView {
    let state = State::new();
    provide_context(state);
    // Once the page is shown.
    Effect::new(move |_| state.start());
    view! {
        <Header />
        <main>
            <InTab />
            <Notices />
            {move || match state.session.get() {
                None => view! { <Welcome /> }.into_any(),
                Some(_) => view! { <Panels /> }.into_any(),
            }}
        </main>
        <footer>
            "Not affiliated with CCP Games. Reads the public Sui testnet; keeps nothing."
        </footer>
    }
}

fn state() -> State {
    expect_context()
}

/// Says what to do in the game's DAPP tab.
#[component]
fn InTab() -> impl IntoView {
    let state = state();
    view! {
        <Show when=move || state.in_tab.get()>
            <p class="notice">
                "The game's wallet does not work inside this tab, so here you can only look. To move things, open the "
                <a href="./" target="_blank">
                    "full page"
                </a> " with Ctrl+Click."
            </p>
        </Show>
    }
}

/// Links to the examples. They load the page again, as the address in it says
/// what to show.
#[component]
fn Examples() -> impl IntoView {
    let links = EXAMPLES
        .iter()
        .map(|e| view! { <li><a href=format!("?address={}", e.address)>{e.name}</a></li> })
        .collect_view();
    view! { <ul>{links}</ul> }
}

/// "0x1234…abcd".
fn short(address: Address) -> String {
    let s = address.to_string();
    format!("{}…{}", &s[..6], &s[s.len() - 4..])
}

#[component]
fn Header() -> impl IntoView {
    let state = state();
    let busy = move || state.busy.get().is_some();
    let session = move |s: Session| {
        let only_looking = s.wallet.is_none();
        view! {
            <span class="address" title=s.address.to_string()>
                {short(s.address)}
            </span>
            {move || {
                (only_looking && !state.in_tab.get())
                    .then(|| view! { <a href="./">"Go to your own warehouse"</a> })
            }}
            <button on:click=move |_| state.refresh() disabled=busy>
                "Refresh"
            </button>
            {s
                .wallet
                .is_some()
                .then(|| {
                    view! {
                        <button on:click=move |_| state.disconnect() disabled=busy>
                            "Disconnect"
                        </button>
                    }
                })}
        }
    };
    view! {
        <header>
            <h1>"EF Warehouse"</h1>
            <span class="busy" role="status">
                {move || state.busy.get()}
            </span>
            <details class="menu">
                <summary>"Example warehouses"</summary>
                <Examples />
            </details>
            {move || state.session.get().map(session)}
        </header>
    }
}

#[component]
fn Notices() -> impl IntoView {
    let state = state();
    let show = move |n: Notice| match n {
        Notice::Error(e) => {
            // As the node says it when the wallet cannot pay the gas.
            let poor = e.to_lowercase().contains("gas");
            view! {
                <div class="notice error" role="alert">
                    <p>{capitalized(&e)} "."</p>
                    {poor
                        .then(|| {
                            view! {
                                <p>
                                    "If your wallet has no testnet SUI to pay for the transaction, get some for free at "
                                    <a href="https://faucet.sui.io" target="_blank" rel="noopener">
                                        "faucet.sui.io"
                                    </a> "."
                                </p>
                            }
                        })}
                </div>
            }
            .into_any()
        }
        Notice::Done(digest, notes) => view! {
            <div class="notice done" role="status">
                <p>
                    "Done. "
                    <a
                        href=format!("https://suiscan.xyz/testnet/tx/{digest}")
                        target="_blank"
                        rel="noopener"
                    >
                        "See the transaction"
                    </a>
                </p>
                {notes.into_iter().map(|n| view! { <p>{n}</p> }).collect_view()}
            </div>
        }
        .into_any(),
    };
    move || state.notice.get().map(show)
}

fn capitalized(s: &str) -> String {
    let mut chars = s.trim_end_matches('.').chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[component]
fn Welcome() -> impl IntoView {
    let state = state();
    view! {
        <section class="welcome">
            <p>
                "Fit a Docking Exchange Storage on your ship and some more on your base, and use them as a warehouse. While your ship is docked, store everything it carries there with one click, or withdraw the quantities you want."
            </p>
            <p>
                "The storages do not have to be on: each transaction switches them on and off again, and burns no fuel. Every transaction is yours to approve in your wallet, and costs a little testnet SUI."
            </p>
            <div class="connect">
                {move || {
                    let wallets = state.wallets.get();
                    if state.in_tab.get() {
                        return ().into_any();
                    }
                    if wallets.is_empty() {
                        return view! {
                            <p>
                                "No wallet found. Install "
                                <a
                                    href="https://github.com/evefrontier/evevault/releases"
                                    target="_blank"
                                    rel="noopener"
                                >
                                    "EVE Vault"
                                </a> ", log in to it and reload this page."
                            </p>
                        }
                            .into_any();
                    }
                    wallets
                        .into_iter()
                        .map(|name| {
                            let label = format!("Connect {name}");
                            view! {
                                <button
                                    class="main"
                                    disabled=move || state.busy.get().is_some()
                                    on:click=move |_| state.connect(name.clone())
                                >
                                    {label}
                                </button>
                            }
                        })
                        .collect_view()
                        .into_any()
                }}
            </div>
            <h2>"Example warehouses"</h2>
            <p>"See how it looks in practice. You need no wallet, and can only look."</p>
            <Examples />
        </section>
    }
}

#[component]
fn Panels() -> impl IntoView {
    let state = state();
    let ship = Memo::new(move |_| state.assembly(state.ship.get()));
    let warehouse = Memo::new(move |_| state.assembly(state.warehouse.get()));
    let docked = Memo::new(move |_| match (ship.get(), warehouse.get()) {
        (Some(s), Some(w)) => s.reaches(&w),
        _ => false,
    });
    // Why nothing can be moved now.
    let obstacle = Memo::new(move |_| {
        let only_looking = state
            .session
            .with(|s| s.as_ref().is_none_or(|s| s.wallet.is_none()));
        if only_looking && state.in_tab.get() {
            // `InTab` says why.
            Some("")
        } else if only_looking {
            Some("You are only looking: just the owner can move things.")
        } else if !docked.get() {
            Some("Dock the ship with the warehouse to move things between them.")
        } else {
            None
        }
    });
    let blocked = Signal::derive(move || state.busy.get().is_some() || obstacle.get().is_some());
    let loaded = move || state.fleet.with(Option::is_some);
    view! {
        <Show when=loaded>
            <p class="docking" class:docked=move || docked.get()>
                {move || {
                    match (ship.get(), warehouse.get()) {
                        (Some(s), Some(w)) if docked.get() => {
                            format!("{} is docked with {}.", s.title(), w.title())
                        }
                        (Some(s), Some(w)) => {
                            format!("{} is not docked with {}.", s.title(), w.title())
                        }
                        _ => String::new(),
                    }
                }}
                " "
                {move || {
                    let both = ship.get().is_some() && warehouse.get().is_some();
                    obstacle.get().filter(|_| both)
                }}
            </p>
            <div class="panels">
                <section class="ship">
                    <Picker
                        label="Ship"
                        ships=true
                        selected=state.ship
                        select=move |id| state.select_ship(id)
                    />
                    <ShipPanel ship blocked />
                </section>
                <section class="store">
                    <Picker
                        label="Warehouse"
                        ships=false
                        selected=state.warehouse
                        select=move |id| state.select_warehouse(id)
                    />
                    <WarehousePanel warehouse ship blocked />
                </section>
            </div>
        </Show>
    }
}

/// Chooses which ship or structure to show.
#[component]
fn Picker(
    label: &'static str,
    ships: bool,
    selected: RwSignal<Option<Address>>,
    select: impl Fn(Option<Address>) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let state = state();
    let options = Memo::new(move |_| {
        state.fleet.with(|f| {
            f.iter()
                .flatten()
                .filter(|a| a.ship == ships)
                .map(|a| (a.id, a.title()))
                .collect::<Vec<_>>()
        })
    });
    view! {
        <h2>{label}</h2>
        {move || {
            let options = options.get();
            match options.as_slice() {
                [] if ships => {
                    view! {
                        <p class="empty">
                            "None of your ships has a Docking Exchange Storage. Fit one to use this page."
                        </p>
                    }
                        .into_any()
                }
                [] => {
                    view! {
                        <p class="empty">
                            "You have nothing without engines or thrusters that has a Docking Exchange Storage. Build one on your base to use this page."
                        </p>
                    }
                        .into_any()
                }
                [(_, name)] => view! { <p class="name">{name.clone()}</p> }.into_any(),
                _ => {
                    view! {
                        <select
                            aria-label=label
                            disabled=move || state.busy.get().is_some()
                            on:change=move |e| select(event_target_value(&e).parse().ok())
                        >
                            {options
                                .iter()
                                .map(|(id, name)| {
                                    let id = *id;
                                    view! {
                                        <option
                                            value=id.to_string()
                                            selected=move || selected.get() == Some(id)
                                        >
                                            {name.clone()}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                    }
                        .into_any()
                }
            }
        }}
    }
}

/// How full the storages of `a` are.
fn fill(a: &Assembly) -> impl IntoView + use<> {
    let used = a.storages.values().map(|s| s.used).sum();
    let capacity = capacity(a);
    let percent = amount::percent(used, capacity);
    let storages = a.storages.len();
    view! {
        <meter min="0" max="100" value=percent aria-label="Used"></meter>
        <p class="fill">
            {format!(
                "{} of {} m³ used ({}), {storages} storage{}",
                amount::volume(used),
                amount::volume(capacity),
                amount::share(used, capacity),
                if storages == 1 { "" } else { "s" },
            )}
        </p>
        {(!a.open.is_empty())
            .then(|| {
                let ids: Vec<String> = a.open.iter().map(u64::to_string).collect();
                view! {
                    <p class="warning">
                        "Others can take things out of storage " {ids.join(", ")}
                        ". This page puts nothing there."
                    </p>
                }
            })}
    }
}

/// What `a` holds, by section.
fn sections(a: &Assembly) -> Vec<(Section, Vec<Line>)> {
    let mut out: Vec<(Section, Vec<Line>)> = Vec::new();
    let mut lines = plan::lines(a.storages.values());
    let section = |l: &Line| items::item(l.type_id).map_or(Section::Other, |i| i.section);
    lines.sort_by_key(section);
    for l in lines {
        let s = section(&l);
        match out.last_mut() {
            Some((last, lines)) if *last == s => lines.push(l),
            _ => out.push((s, vec![l])),
        }
    }
    out
}

fn unit(l: &Line) -> &'static str {
    if l.decimals == 0 { "×" } else { "kg" }
}

/// How much the storages of `a` can hold, in nano-m³.
fn capacity(a: &Assembly) -> u64 {
    a.storages.values().map(|s| s.capacity).sum()
}

/// The cells about an item, with its share of `capacity`.
fn cells(l: &Line, capacity: u64) -> impl IntoView + use<> {
    view! {
        <th scope="row">{items::name(l.type_id)}</th>
        <td>{amount::quantity(l.quantity, l.decimals)} <span class="unit">{unit(l)}</span></td>
        <td>{amount::volume(l.volume)} <span class="unit">"m³"</span></td>
        <td class="share">{amount::share(l.volume, capacity)}</td>
    }
}

#[component]
fn ShipPanel(ship: Memo<Option<Assembly>>, blocked: Signal<bool>) -> impl IntoView {
    let state = state();
    let empty = move || {
        ship.with(|s| {
            s.iter()
                .flat_map(|s| s.storages.values())
                .all(|s| s.contents.is_empty())
        })
    };
    move || {
        let s = ship.get()?;
        let tied = s.storages.values().any(|s| plan::ties(&s.contents));
        let capacity = capacity(&s);
        let rows = sections(&s)
            .into_iter()
            .flat_map(|(_, lines)| lines)
            .map(|l| view! { <tr>{cells(&l, capacity)}</tr> })
            .collect_view();
        Some(view! {
            {fill(&s)}
            <button
                class="main"
                disabled=move || blocked.get() || empty()
                on:click=move |_| state.store()
            >
                "Store everything"
            </button>
            {tied
                .then(|| {
                    view! {
                        <p class="warning">
                            "The game will show nothing here: two stacks of an item have the same quantity. Store them, or part of one."
                        </p>
                    }
                })}
            {if empty() {
                view! { <p class="empty">"Empty."</p> }.into_any()
            } else {
                view! { <table><tbody>{rows}</tbody></table> }.into_any()
            }}
        })
    }
}

#[component]
fn WarehousePanel(
    warehouse: Memo<Option<Assembly>>,
    ship: Memo<Option<Assembly>>,
    blocked: Signal<bool>,
) -> impl IntoView {
    let state = state();
    let search = RwSignal::new(String::new());
    let nothing = move || {
        state
            .wanted
            .with(|w| w.values().all(|t| t.trim().is_empty()))
    };
    let row = move |l: Line, capacity: u64| {
        let id = l.type_id;
        let name = items::name(id);
        let label = format!("Withdraw {name}");
        let hidden = {
            let name = name.to_lowercase();
            move || !name.contains(search.get().trim().to_lowercase().as_str())
        };
        let text = move || {
            state
                .wanted
                .with(|w| w.get(&id).cloned().unwrap_or_default())
        };
        let write = move |t: String| {
            state.wanted.update(|w| {
                w.insert(id, t);
            });
        };
        let all = amount::quantity(l.quantity, l.decimals);
        view! {
            <tr class:hidden=hidden class:wanted=move || !text().trim().is_empty()>
                {cells(&l, capacity)}
                <td class="take">
                    <input
                        type="text"
                        inputmode="decimal"
                        autocomplete="off"
                        aria-label=label
                        prop:value=text
                        on:input=move |e| write(event_target_value(&e))
                    />
                    <button type="button" on:click=move |_| write(all.clone())>
                        "All"
                    </button>
                </td>
            </tr>
        }
    };
    let targets = move || {
        let s = ship.get().filter(|s| s.storages.len() > 1)?;
        let options = s
            .storages
            .iter()
            .filter(|(id, _)| !s.open.contains(id))
            .map(|(&id, s)| {
                let label = format!("storage {id} ({} m³ free)", amount::volume(s.free()));
                view! {
                    <option value=id.to_string() selected=move || state.target.get() == Some(id)>
                        {label}
                    </option>
                }
            })
            .collect_view();
        Some(view! {
            <label>
                "to "
                <select on:change=move |e| {
                    state.target.set(event_target_value(&e).parse().ok())
                }>{options}</select>
            </label>
        })
    };
    move || {
        let w = warehouse.get()?;
        let capacity = capacity(&w);
        let sections = sections(&w);
        let empty = sections.is_empty();
        let bodies = sections
            .into_iter()
            .map(|(section, lines)| {
                let volume = lines.iter().map(|l| l.volume).sum();
                view! {
                    <tbody>
                        <tr class="section">
                            <th colspan="2" scope="rowgroup">
                                {section.name()}
                            </th>
                            <td>{amount::volume(volume)} <span class="unit">"m³"</span></td>
                            <td class="share">{amount::share(volume, capacity)}</td>
                            <td></td>
                        </tr>
                        {lines.into_iter().map(|l| row(l, capacity)).collect_view()}
                    </tbody>
                }
            })
            .collect_view();
        Some(view! {
            {fill(&w)}
            {if empty {
                view! { <p class="empty">"Empty."</p> }.into_any()
            } else {
                view! {
                    <form on:submit=move |e| {
                        e.prevent_default();
                        if !blocked.get_untracked() && !untrack(nothing) {
                            state.withdraw();
                        }
                    }>
                        <div class="actions">
                            <button class="main" disabled=move || blocked.get() || nothing()>
                                "Withdraw"
                            </button>
                            {targets}
                            <input
                                type="search"
                                placeholder="Search"
                                aria-label="Search"
                                prop:value=move || search.get()
                                on:input=move |e| search.set(event_target_value(&e))
                            />
                        </div>
                        <table>{bodies}</table>
                    </form>
                }
                    .into_any()
            }}
        })
    }
}
