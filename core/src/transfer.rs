//! Transactions that move things between storages.

use std::collections::BTreeSet;

use anyhow::{Context, Result, anyhow, ensure};
use ef_warehouse_world::core::requirement::Requirement;
use ef_warehouse_world::power::power_grid::GridSnapshot;
use ef_warehouse_world::variant::variant::VariantKey;
use ef_warehouse_world::{MoveType, packages};
use futures::future::{try_join, try_join_all};
use futures::{TryFutureExt, try_join};
use sui_sdk_types::{Address, Digest, Identifier, Transaction};
use sui_transaction_builder::{Argument, Function, ObjectInput, TransactionBuilder};

use crate::chain::{CLOCK, Chain, Use};
use crate::fleet::{Assembly, Held};

/// A storage of an assembly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    /// The assembly's object ID.
    pub assembly: Address,
    /// The storage's module ID.
    pub storage: u64,
}

/// Stacks to move from one storage to another.
#[derive(Debug, Clone, PartialEq)]
pub struct Movement {
    pub from: Place,
    pub to: Place,
    pub stacks: Vec<(VariantKey, u64)>,
}

/// A transaction that is ready to be signed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// The transaction in BCS.
    pub bytes: Vec<u8>,
    /// What it will cost, in MIST (10⁻⁹ SUI): less than nothing if it frees
    /// more space on the chain than it takes.
    pub gas: i64,
}

/// Name of the action that is added to an assembly to move things, and removed
/// in the same transaction.
const ACTION: &str = "ef_warehouse_move";

fn function(package: Address, module: &str, name: &str) -> Function {
    Function::new(
        package,
        Identifier::new(module).expect("valid module name"),
        Identifier::new(name).expect("valid function name"),
    )
}

/// The transaction in `tx`, with no coins to pay for its gas.
fn build(mut tx: TransactionBuilder, sender: Address) -> Result<Transaction> {
    tx.set_sender(sender);
    // The builder insists on these.
    tx.set_gas_budget(MAX_GAS);
    tx.set_gas_price(REFERENCE_GAS_PRICE);
    tx.add_gas_objects([ObjectInput::owned(Address::ZERO, 0, Digest::ZERO)]);
    let mut tx = tx.try_build().context("building the transaction")?;
    tx.gas_payment.objects.clear();
    Ok(tx)
}

/// The price of gas on the testnet, in MIST.
const REFERENCE_GAS_PRICE: u64 = 1000;

/// The most that a transaction may cost, in MIST: the chain's limit.
const MAX_GAS: u64 = 50_000_000_000;

/// The latest versions of the world packages used.
struct Packages {
    core: Address,
    inventory: Address,
    power: Address,
    variant: Address,
}

impl Packages {
    async fn find(chain: &Chain) -> Result<Self> {
        let (core, inventory, power, variant) = try_join!(
            chain.latest(&packages::CORE),
            chain.latest(&packages::INVENTORY),
            chain.latest(&packages::POWER),
            chain.latest(&packages::VARIANT),
        )?;
        Ok(Self {
            core,
            inventory,
            power,
            variant,
        })
    }
}

/// The objects needed to act on an assembly as its owner.
struct Inputs {
    assembly: ObjectInput,
    character: ObjectInput,
    character_cap: ObjectInput,
    cap: ObjectInput,
}

impl Inputs {
    async fn find(chain: &Chain, wallet: Address, a: &Assembly) -> Result<Self> {
        let Held { id, cap } = a.character;
        let (assembly, character, character_cap, cap) = try_join!(
            chain.input(a.id, Use::SharedMut),
            chain.input(id, Use::SharedMut),
            chain.input(cap, Use::Owned(wallet)),
            chain.input(a.cap, Use::Receiving(id)),
        )?;
        Ok(Self {
            assembly,
            character,
            character_cap,
            cap,
        })
    }
}

/// An assembly's access capability, borrowed from its character for the rest
/// of a transaction, to act on the assembly as its owner.
struct Access<'a> {
    packages: &'a Packages,
    assembly: Argument,
    character: Argument,
    cap: Argument,
    receipt: Argument,
}

impl<'a> Access<'a> {
    fn borrow(tx: &mut TransactionBuilder, packages: &'a Packages, inputs: Inputs) -> Result<Self> {
        let assembly = tx.object(inputs.assembly);
        let character = tx.object(inputs.character);
        let character_cap = tx.object(inputs.character_cap);
        let cap = tx.object(inputs.cap);
        let borrowed = tx.move_call(
            function(packages.core, "entity", "borrow_access"),
            vec![character, character_cap, cap],
        );
        let [cap, receipt]: [_; 2] = borrowed
            .to_nested(2)
            .try_into()
            .map_err(|_| anyhow!("borrow_access returns two values"))?;
        Ok(Self {
            packages,
            assembly,
            character,
            cap,
            receipt,
        })
    }

    /// Calls a function of the core package on the assembly.
    fn core(
        &self,
        tx: &mut TransactionBuilder,
        module: &str,
        name: &str,
        args: &[Argument],
    ) -> Argument {
        let args = std::iter::once(self.assembly)
            .chain(args.iter().copied())
            .collect();
        tx.move_call(function(self.packages.core, module, name), args)
    }

    /// Meets the request's next requirement, a permission that a function
    /// asked for, as the owner.
    fn permit(&self, tx: &mut TransactionBuilder, request: Argument) {
        self.core(tx, "access", "verify_owner", &[request, self.cap]);
    }

    /// Meets the owner check of a request that changes the assembly, and
    /// completes it.
    fn approve(&self, tx: &mut TransactionBuilder, request: Argument) {
        self.core(tx, "entity", "verify_owner", &[request, self.cap]);
        self.core(tx, "entity", "complete_request", &[request]);
    }

    /// Switches modules on or off.
    fn switch(&self, tx: &mut TransactionBuilder, clock: Argument, ids: &[u64], online: bool) {
        let action = tx.pure(&"set_desired_state".to_owned());
        let request = self.core(tx, "entity", "interact", &[action]);
        let ids = tx.pure(&ids.to_vec());
        let online = tx.pure(&online);
        // Meets the action's grid requirement and asks for permission to
        // operate the modules, which the owner then gives.
        tx.move_call(
            function(self.packages.power, "grid_load", "set_desired_states"),
            vec![self.assembly, request, ids, online, clock],
        );
        self.permit(tx, request);
        self.core(tx, "entity", "complete_request", &[request]);
    }

    /// Meets what each withdrawal and deposit asks for: that the storage has
    /// power, and the permission.
    fn meet(&self, tx: &mut TransactionBuilder, clock: Argument, request: Argument) {
        tx.move_call(
            function(self.packages.power, "grid_load", "assert_online"),
            vec![self.assembly, request, clock],
        );
        self.permit(tx, request);
    }

    /// Puts the capability back in the character.
    fn give_back(self, tx: &mut TransactionBuilder) {
        tx.move_call(
            function(self.packages.core, "entity", "return_access"),
            vec![self.character, self.cap, self.receipt],
        );
    }
}

/// The keys and quantities of `stacks`, as arguments for a batch.
fn batch(
    tx: &mut TransactionBuilder,
    packages: &Packages,
    stacks: &[(VariantKey, u64)],
) -> (Argument, Argument) {
    let keys: Vec<Argument> = stacks
        .iter()
        .map(|(k, _)| {
            let args = vec![
                tx.pure(&k.tenant),
                tx.pure(&k.type_id),
                tx.pure(&k.variant_id),
            ];
            tx.move_call(function(packages.variant, "variant", "new_key"), args)
        })
        .collect();
    let keys = tx.make_move_vec(Some(VariantKey::type_tag()), keys);
    let quantities = tx.pure(&stacks.iter().map(|(_, n)| *n).collect::<Vec<u64>>());
    (keys, quantities)
}

/// An assembly that takes part in a transfer.
struct Party<'a> {
    assembly: &'a Assembly,
    inputs: Inputs,
    /// Its storages to switch on, and off again.
    off: Vec<u64>,
}

/// Prepares a transaction of `wallet` that makes `moves` between storages of
/// `assemblies`, as their owner: everything is moved or nothing is. Storages
/// that are off are on only within the transaction: no time passes in it, so
/// that burns no fuel.
pub async fn prepare(
    chain: &Chain,
    wallet: Address,
    assemblies: &[&Assembly],
    moves: &[Movement],
) -> Result<Prepared> {
    let at = |p: Place| {
        assemblies
            .iter()
            .copied()
            .find(|a| a.id == p.assembly && a.storages.contains_key(&p.storage))
            .context("a move from or to an unknown storage")
    };
    ensure!(!moves.is_empty(), "there is nothing to move");
    for m in moves {
        let (from, to) = (at(m.from)?, at(m.to)?);
        // Never put the owner's things where others can take them.
        ensure!(
            !to.open.contains(&m.to.storage),
            "others can take things out of storage {} of {}",
            m.to.storage,
            to.title()
        );
        ensure!(
            to.reaches(from),
            "{} and {} are not docked with each other",
            from.title(),
            to.title()
        );
    }

    let (packages, clock) =
        try_join(Packages::find(chain), chain.input(CLOCK, Use::SharedRef)).await?;
    let used = assemblies.iter().copied().filter_map(|a| {
        let storages: BTreeSet<u64> = moves
            .iter()
            .flat_map(|m| [m.from, m.to])
            .filter(|p| p.assembly == a.id)
            .map(|p| p.storage)
            .collect();
        (!storages.is_empty()).then_some((a, storages))
    });
    let parties = try_join_all(used.map(|(assembly, storages)| {
        let (packages, clock) = (&packages, &clock);
        async move {
            ensure!(
                !assembly.admin_actions.contains(ACTION),
                "the game has an action called {ACTION}"
            );
            let (inputs, off) = try_join(
                Inputs::find(chain, wallet, assembly),
                to_switch_on(chain, packages, clock, assembly, &storages)
                    .map_err(|e| e.context(assembly.title())),
            )
            .await?;
            Ok(Party {
                assembly,
                inputs,
                off,
            })
        }
    }))
    .await?;
    let tx = build(transfer(&packages, clock, parties, moves)?, wallet)?;
    let (bytes, gas) = chain.complete(tx).await?;
    Ok(Prepared { bytes, gas })
}

fn transfer(
    packages: &Packages,
    clock: ObjectInput,
    parties: Vec<Party>,
    moves: &[Movement],
) -> Result<TransactionBuilder> {
    let mut tx = TransactionBuilder::new();
    let clock = tx.object(clock);
    let name = tx.pure(&ACTION.to_owned());

    // Each assembly with its request and what to switch off again.
    let mut used: Vec<(Address, Access, Argument, Vec<u64>)> = Vec::new();
    for Party {
        assembly: &Assembly { id, .. },
        inputs,
        off,
    } in parties
    {
        let access = Access::borrow(&mut tx, packages, inputs)?;
        if !off.is_empty() {
            access.switch(&mut tx, clock, &off, true);
        }
        // An action that exists only within this transaction, asking for what
        // follows: first every withdrawal, then every deposit.
        let requirements: Vec<Argument> = moves
            .iter()
            .map(|m| ("withdraw_requirement", m.from))
            .chain(moves.iter().map(|m| ("deposit_requirement", m.to)))
            .filter(|(_, p)| p.assembly == id)
            .map(|(f, p)| {
                let any = tx.pure(&None::<u64>);
                let storage = tx.pure(&p.storage);
                tx.move_call(
                    function(packages.inventory, "inventory", f),
                    vec![storage, any, any, any, any],
                )
            })
            .collect();
        let list = tx.make_move_vec(Some(Requirement::type_tag()), requirements);
        let action = tx.move_call(function(packages.core, "action", "new"), vec![list]);
        let request = access.core(&mut tx, "entity", "enable_action", &[name, action]);
        access.approve(&mut tx, request);
        let request = access.core(&mut tx, "entity", "interact", &[name]);
        used.push((id, access, request, off));
    }

    let party = |p: Place| {
        used.iter()
            .find(|(id, ..)| *id == p.assembly)
            .map(|(_, access, request, _)| (access, *request))
            .expect("every assembly of a move takes part")
    };
    let mut taken = Vec::new();
    for m in moves {
        let (access, request) = party(m.from);
        let (keys, quantities) = batch(&mut tx, packages, &m.stacks);
        taken.push(tx.move_call(
            function(packages.inventory, "inventory", "withdraw_batch"),
            vec![access.assembly, request, keys, quantities],
        ));
        access.meet(&mut tx, clock, request);
    }
    for (m, items) in moves.iter().zip(taken) {
        let (access, request) = party(m.to);
        tx.move_call(
            function(packages.inventory, "inventory", "deposit_batch"),
            vec![access.assembly, request, items],
        );
        access.meet(&mut tx, clock, request);
    }
    for (_, access, request, off) in used {
        access.core(&mut tx, "entity", "complete_request", &[request]);
        let request = access.core(&mut tx, "entity", "disable_action", &[name]);
        access.approve(&mut tx, request);
        if !off.is_empty() {
            access.switch(&mut tx, clock, &off, false);
        }
        access.give_back(&mut tx);
    }
    Ok(tx)
}

/// Which of an assembly's `storages` are off, having checked that its power
/// grid can carry them all.
async fn to_switch_on(
    chain: &Chain,
    packages: &Packages,
    clock: &ObjectInput,
    assembly: &Assembly,
    storages: &BTreeSet<u64>,
) -> Result<Vec<u64>> {
    let mut tx = TransactionBuilder::new();
    let args = vec![
        tx.object(chain.input(assembly.id, Use::SharedRef).await?),
        tx.object(clock.clone()),
    ];
    tx.move_call(
        function(packages.power, "power_grid", "projected_snapshot"),
        args,
    );
    let grid: GridSnapshot = chain
        .view(&build(tx, Address::ZERO)?)
        .await
        .context("reading the power grid")?;
    ensure!(
        grid.on,
        "its power grid is off: turn it on first, in the game"
    );
    let mut off = Vec::new();
    let mut needed = grid.used_mw;
    for id in storages {
        let m = grid
            .modules
            .get(id)
            .with_context(|| format!("storage {id} is not on the power grid"))?;
        if !m.state.desired_online {
            off.push(*id);
            needed += m.state.module_spec.power_req;
        }
    }
    ensure!(
        needed <= grid.capacity_mw,
        "its power grid has too little power left for the storages: turn something off first, in \
         the game"
    );
    Ok(off)
}
