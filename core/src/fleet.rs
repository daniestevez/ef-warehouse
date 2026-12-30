//! The ships and structures of a player that have on-chain storages.
//!
//! The wallet holds each character's `AccessCap`; each character holds the
//! `AccessCap`s of its ships and structures (assemblies). All of them are
//! `Entity` objects, whose components are dynamic fields.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use ef_warehouse_world::character::identity::Identity;
use ef_warehouse_world::core::access_cap::AccessCap;
use ef_warehouse_world::core::action::Action;
use ef_warehouse_world::core::component::Component;
use ef_warehouse_world::core::entity::{
    AdminActionsKey, ComponentKey, DockedEntitiesKey, Entity, OwnerActionsKey, PolicyKey,
};
use ef_warehouse_world::core::entity_key::EntityKey;
use ef_warehouse_world::core::policy::Policy;
use ef_warehouse_world::generic_module::generic_module::GenericModule;
use ef_warehouse_world::inventory::inventory::Inventory;
use ef_warehouse_world::inventory::item::Balance;
use ef_warehouse_world::metadata::metadata::Metadata;
use ef_warehouse_world::sui_framework::object::ID;
use ef_warehouse_world::sui_framework::vec_map::VecMap;
use ef_warehouse_world::sui_framework::vec_set::VecSet;
use ef_warehouse_world::variant::variant::VariantKey;
use ef_warehouse_world::{MoveType, packages};
use futures::future::{try_join, try_join_all};
use serde::{Deserialize, Serialize};
use sui_sdk_types::{Address, TypeTag};

use crate::chain::{Chain, DynamicField};
use crate::items;

/// `0x2::linked_table::Node`, an entry of a storage.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Node<K, V> {
    prev: Option<K>,
    next: Option<K>,
    value: V,
}

impl<K: MoveType, V: MoveType> MoveType for Node<K, V> {
    fn type_tag() -> TypeTag {
        ef_warehouse_world::struct_tag(
            "0x0000000000000000000000000000000000000000000000000000000000000002",
            "linked_table",
            "Node",
            vec![K::type_tag(), V::type_tag()],
        )
    }
}

/// What a storage holds: each variant and its balance.
pub type Contents = Vec<(VariantKey, Balance)>;

/// An on-chain storage.
#[derive(Debug, Clone, PartialEq)]
pub struct Storage {
    /// In nano-m³.
    pub capacity: u64,
    /// In nano-m³.
    pub used: u64,
    pub contents: Contents,
}

impl Storage {
    /// In nano-m³.
    pub fn free(&self) -> u64 {
        self.capacity.saturating_sub(self.used)
    }
}

/// An object and the capability that gives control of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) id: Address,
    pub(crate) cap: Address,
}

/// A ship or structure with on-chain storages.
#[derive(Debug, Clone, PartialEq)]
pub struct Assembly {
    /// Its object ID.
    pub id: Address,
    /// Its ID in the game.
    pub game_id: u64,
    /// The name its owner gave it, or an empty string.
    pub name: String,
    /// Whether it is a ship: whether it has engines or thrusters.
    pub ship: bool,
    pub(crate) cap: Address,
    /// The character that owns it.
    pub(crate) character: Held,
    /// The storages, by module ID.
    pub storages: BTreeMap<u64, Storage>,
    /// Those that others can take things out of.
    pub open: BTreeSet<u64>,
    /// The assemblies docked with it.
    docked: BTreeSet<Address>,
    /// The names of the game's own actions on it.
    pub(crate) admin_actions: BTreeSet<String>,
}

impl Assembly {
    /// Whether things can be moved between its storages and `other`'s.
    pub fn reaches(&self, other: &Assembly) -> bool {
        self.id == other.id || self.docked.contains(&other.id) || other.docked.contains(&self.id)
    }

    /// What to call it.
    pub fn title(&self) -> String {
        match (self.name.as_str(), self.ship) {
            ("", true) => format!("Unnamed ship {}", self.game_id),
            ("", false) => format!("Unnamed structure {}", self.game_id),
            (name, _) => name.to_owned(),
        }
    }

    /// Reads assembly `id`, which `character` has, or `None` if it no longer
    /// exists or has no storages.
    async fn load(chain: &Chain, id: Address, character: Held) -> Result<Option<Self>> {
        // Merging an assembly into another deletes it, but leaves its
        // `AccessCap` with the character.
        let Some(entity) = chain.find_object::<Entity>(id).await? else {
            return Ok(None);
        };
        let mut parts = Parts::default();
        for f in chain.dynamic_fields(id).await? {
            parts.add(&f)?;
        }
        for c in entity.component_ids.iter() {
            ensure!(parts.components.contains(c), "component {c} is missing");
        }
        if parts.inventories.is_empty() {
            return Ok(None);
        }
        let policy = parts.policy.context("it has no access policy")?;
        let open = parts
            .inventories
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| others_can_take(&policy, &parts.owner_actions, *id))
            .collect();
        let storages = try_join_all(parts.inventories.into_iter().map(async |(id, inv)| {
            let contents = contents(chain, &inv)
                .await
                .with_context(|| format!("storage {id}"))?;
            anyhow::Ok((
                id,
                Storage {
                    capacity: inv.capacity,
                    used: inv.used,
                    contents,
                },
            ))
        }))
        .await?;
        Ok(Some(Self {
            id,
            game_id: entity.key.id,
            name: parts.name,
            ship: parts.propulsion,
            cap: entity
                .access_cap_id
                .context("it has no access capability")?
                .bytes,
            character,
            storages: storages.into_iter().collect(),
            open,
            docked: parts.docked,
            admin_actions: parts.admin_actions,
        }))
    }

    /// Reads it again.
    pub async fn reload(&self, chain: &Chain) -> Result<Self> {
        Self::load(chain, self.id, self.character)
            .await?
            .with_context(|| format!("{} no longer has storages", self.title()))
    }
}

/// What the dynamic fields of an assembly say.
#[derive(Default)]
struct Parts {
    components: BTreeSet<u64>,
    inventories: Vec<(u64, Inventory)>,
    name: String,
    propulsion: bool,
    policy: Option<Policy>,
    owner_actions: Vec<(String, Action)>,
    admin_actions: BTreeSet<String>,
    docked: BTreeSet<Address>,
}

impl Parts {
    fn add(&mut self, f: &DynamicField) -> Result<()> {
        if let Some(key) = f.name_as::<ComponentKey>() {
            let id = key?.pos0;
            self.components.insert(id);
            if let Some(c) = f.value_as::<Component<Inventory>>() {
                self.inventories.push((id, c?.inner));
            } else if let Some(c) = f.value_as::<Component<GenericModule>>() {
                self.propulsion |= items::item(c?.inner.type_id).is_some_and(|i| i.propulsion);
            } else if let Some(c) = f.value_as::<Component<Metadata>>() {
                self.name = c?.inner.name.trim().to_owned();
            }
        } else if let Some(key) = f.name_as::<PolicyKey>() {
            key?;
            self.policy = Some(value(f, "policy")?);
        } else if let Some(key) = f.name_as::<OwnerActionsKey>() {
            key?;
            let actions: VecMap<String, Action> = value(f, "actions")?;
            self.owner_actions = actions
                .contents
                .into_iter()
                .map(|e| (e.key, e.value))
                .collect();
        } else if let Some(key) = f.name_as::<AdminActionsKey>() {
            key?;
            let actions: VecMap<String, Action> = value(f, "actions")?;
            self.admin_actions = actions.contents.into_iter().map(|e| e.key).collect();
        } else if let Some(key) = f.name_as::<DockedEntitiesKey>() {
            key?;
            let ids: VecSet<ID> = value(f, "docked assemblies")?;
            self.docked = ids.iter().map(ID::address).collect();
        }
        Ok(())
    }
}

fn value<T: MoveType + serde::de::DeserializeOwned>(f: &DynamicField, what: &str) -> Result<T> {
    f.value_as()
        .with_context(|| format!("unexpected type of {what}"))?
}

async fn contents(chain: &Chain, inventory: &Inventory) -> Result<Contents> {
    let table = inventory.items.balances.id.address();
    let mut out = Contents::new();
    for f in chain.dynamic_fields(table).await? {
        let key = f.name_as::<VariantKey>().context("unexpected key")??;
        let node: Node<VariantKey, Balance> = value(&f, "entry")?;
        out.push((key, node.value));
    }
    // The node lists them in no useful order.
    out.sort_by_key(|(k, _)| (k.type_id, k.variant_id));
    Ok(out)
}

/// Whether a Move type name (`…::module::Name`) is `module::Name`.
fn is_named(type_name: &[u8], short: &str) -> bool {
    std::str::from_utf8(type_name)
        .ok()
        .and_then(|t| t.split_once("::"))
        .is_some_and(|(_, rest)| rest == short)
}

/// Whether anyone at all has a permission on an action.
fn is_public(policy: &Policy, permission: &str, action: &str) -> bool {
    let rule = |action: Option<&str>| {
        policy
            .rules
            .iter()
            .find(|(k, _)| {
                is_named(&k.permission.bytes, permission) && k.action.as_deref() == action
            })
            .map(|(_, r)| r)
    };
    match rule(Some(action)).or_else(|| rule(None)) {
        Some(r) => r.is_empty(),
        None => policy.open,
    }
}

/// Whether others can take things out of a storage: in the game, or with an
/// action of the owner's that is open to anyone.
fn others_can_take(policy: &Policy, owner_actions: &[(String, Action)], storage: u64) -> bool {
    is_public(
        policy,
        "inventory::GameCargoOut",
        &format!("bridge_out_{storage}"),
    ) || owner_actions.iter().any(|(name, a)| {
        a.requirements
            .iter()
            .any(|r| r.component_id == Some(storage))
            && is_public(policy, "inventory::CargoOut", name)
    })
}

/// The registry of characters, ships and structures, which their object IDs are
/// derived from: new with every cycle.
const REGISTRY: Address =
    Address::from_static("0x38c29224449f6ddac6ea6c0d0680ebb318c4c373daeb25d6847e9c366f0e2ac8");

/// The object ID of the character, ship or structure with this ID in the game.
fn object_id(game_id: u64) -> Result<Address> {
    let key = EntityKey {
        id: game_id,
        tenant: packages::TENANT.to_owned(),
    };
    let bytes = bcs::to_bytes(&key).context("encoding an ID")?;
    Ok(REGISTRY.derive_object_id(&EntityKey::type_tag(), &bytes))
}

/// The object ID and the owner's wallet of the ship or structure with this ID
/// in the game.
pub async fn find_owner(chain: &Chain, game_id: u64) -> Result<(Address, Address)> {
    let id = object_id(game_id)?;
    let owner = async {
        let entity: Entity = chain.object(id).await?;
        let cap = entity.access_cap_id.context("it has no owner")?;
        let character = chain.owner(cap.bytes).await?;
        let identity = chain
            .dynamic_fields(character)
            .await?
            .iter()
            .find_map(|f| f.value_as::<Component<Identity>>())
            .context("its owner is not a character")??;
        anyhow::Ok(identity.inner.owner)
    };
    let owner = owner
        .await
        .with_context(|| format!("looking for the owner of {game_id}"))?;
    Ok((id, owner))
}

/// The assemblies with storages of the characters of `wallet`: ships first,
/// then by name.
pub async fn load(chain: &Chain, wallet: Address) -> Result<Vec<Assembly>> {
    let caps = chain.owned::<AccessCap>(wallet).await?;
    let found = try_join_all(
        caps.iter()
            .map(|cap| of_character(chain, wallet, cap.entity.address(), cap.id.address())),
    )
    .await?;
    let mut out: Vec<Assembly> = found.into_iter().flatten().collect();
    out.sort_by_key(|a| (!a.ship, a.name.is_empty(), a.name.to_lowercase(), a.game_id));
    Ok(out)
}

/// The assemblies of `character`, if it is one and belongs to `wallet`.
async fn of_character(
    chain: &Chain,
    wallet: Address,
    character: Address,
    cap: Address,
) -> Result<Vec<Assembly>> {
    let (entity, fields) = try_join(
        chain.find_object::<Entity>(character),
        chain.dynamic_fields(character),
    )
    .await?;
    let is_players = entity.is_some_and(|e| e.key.tenant == packages::TENANT)
        && fields
            .iter()
            .filter_map(|f| f.value_as::<Component<Identity>>())
            .collect::<Result<Vec<_>>>()?
            .iter()
            .any(|c| c.inner.owner == wallet);
    if !is_players {
        return Ok(Vec::new());
    }
    let held = Held { id: character, cap };
    let caps = chain.owned::<AccessCap>(character).await?;
    let found = try_join_all(caps.iter().map(async |cap| {
        let id = cap.entity.address();
        Assembly::load(chain, id, held)
            .await
            .with_context(|| format!("reading assembly {id}"))
    }))
    .await?;
    Ok(found.into_iter().flatten().collect())
}
