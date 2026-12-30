//! Reading the Sui chain, decoding everything into the generated types of
//! `ef-warehouse-world`.

use std::rc::Rc;

use anyhow::{Context, Result, anyhow, bail, ensure};
use ef_warehouse_world::sui_framework::package::UpgradeCap;
use ef_warehouse_world::{MoveType, PackageInfo, decode, is_type, packages};
use serde::de::DeserializeOwned;
use sui_sdk_types::{Address, Digest, Transaction};
use sui_transaction_builder::ObjectInput;

use crate::grpc::{self, Status, Transport};
use crate::proto::{self, FieldMask, OwnerKind};

/// A public full node (Stillness runs on Sui testnet).
pub const DEFAULT_NODE: &str = "https://fullnode.testnet.sui.io";

/// The shared `Clock` object.
pub(crate) const CLOCK: Address = Address::from_static("0x6");

/// How many entries to ask for at a time.
const PAGE: u32 = 100;

/// A connection to a full node.
#[derive(Clone)]
pub struct Chain {
    transport: Rc<dyn Transport>,
    node: String,
}

/// A dynamic field of an object: its name and value, in BCS, with their types.
#[derive(Debug, Clone)]
pub(crate) struct DynamicField {
    name_type: String,
    name: Vec<u8>,
    value_type: String,
    value: Vec<u8>,
}

impl DynamicField {
    /// The name, if it is of type `T`.
    pub(crate) fn name_as<T: MoveType + DeserializeOwned>(&self) -> Option<Result<T>> {
        is_type::<T>(&self.name_type).then(|| {
            decode::<T>(&self.name_type, &self.name).context("decoding a dynamic field name")
        })
    }

    /// The value, if it is of type `T`.
    pub(crate) fn value_as<T: MoveType + DeserializeOwned>(&self) -> Option<Result<T>> {
        is_type::<T>(&self.value_type).then(|| {
            decode::<T>(&self.value_type, &self.value)
                .with_context(|| format!("decoding a dynamic field of type {}", self.value_type))
        })
    }
}

/// How a transaction uses an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Use {
    /// A shared object, mutably.
    SharedMut,
    /// A shared object, read-only.
    SharedRef,
    /// An object that this address owns.
    Owned(Address),
    /// An object sent to this one, which receives it in the transaction.
    Receiving(Address),
}

/// How a transaction went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// What went wrong, if it failed.
    pub error: Option<String>,
    /// What it cost, in MIST (10⁻⁹ SUI).
    pub gas: i64,
}

fn typed_bytes(b: Option<proto::Bcs>, what: &str) -> Result<(String, Vec<u8>)> {
    let b = b.with_context(|| format!("{what} is missing"))?;
    Ok((
        b.name.with_context(|| format!("{what} has no type"))?,
        b.value.with_context(|| format!("{what} has no bytes"))?,
    ))
}

fn failure(status: &proto::ExecutionStatus) -> Option<String> {
    let said = || status.error.as_ref()?.description.clone();
    (status.success != Some(true)).then(|| said().unwrap_or_else(|| "unknown error".to_owned()))
}

fn gas_used(tx: &proto::ExecutedTransaction) -> Result<proto::GasCostSummary> {
    tx.effects
        .as_ref()
        .and_then(|e| e.gas_used)
        .context("a transaction without its cost")
}

fn cost(gas: &proto::GasCostSummary) -> i64 {
    (gas.computation_cost() + gas.storage_cost()) as i64 - gas.storage_rebate() as i64
}

/// The gas to allow for a transaction that takes `gas` in a simulation, with
/// some margin, as Sui's own tools do.
fn budget(gas: &proto::GasCostSummary, price: u64) -> u64 {
    let computation = gas.computation_cost() + 1000 * price;
    computation + gas.storage_cost().saturating_sub(gas.storage_rebate())
}

impl Chain {
    /// Checks that the node serves the chain that the world is on.
    pub async fn connect(transport: Rc<dyn Transport>, node: &str) -> Result<Self> {
        let chain = Self {
            transport,
            node: node.to_owned(),
        };
        let info: proto::GetServiceInfoResponse = chain
            .call(
                "LedgerService/GetServiceInfo",
                &proto::GetServiceInfoRequest {},
            )
            .await?;
        let digest: Digest = info
            .chain_id
            .context("the node does not say which chain it serves")?
            .parse()
            .context("bad chain ID")?;
        let id: String = digest.inner()[..4]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        ensure!(
            id == packages::CHAIN_ID,
            "{node} serves chain {id}, but the game is on chain {}",
            packages::CHAIN_ID
        );
        Ok(chain)
    }

    async fn call<Q, A>(&self, method: &str, request: &Q) -> Result<A>
    where
        Q: prost::Message,
        A: prost::Message + Default,
    {
        let method = format!("sui.rpc.v2.{method}");
        grpc::call(&*self.transport, &self.node, &method, request).await
    }

    /// Reads parts of an object, or `None` if there is no such object.
    async fn read(&self, id: Address, parts: &[&str]) -> Result<Option<proto::Object>> {
        let request = proto::GetObjectRequest {
            object_id: Some(id.to_string()),
            read_mask: FieldMask::of(parts),
        };
        let reply: Result<proto::GetObjectResponse> =
            self.call("LedgerService/GetObject", &request).await;
        match reply {
            Ok(r) => Ok(Some(r.object.context("the node returned no object")?)),
            Err(e) if is_not_found(&e) => Ok(None),
            Err(e) => Err(e.context(format!("reading object {id}"))),
        }
    }

    /// Reads an object of type `T`, or `None` if there is no such object
    /// (deleted, or never created).
    pub(crate) async fn find_object<T: MoveType + DeserializeOwned>(
        &self,
        id: Address,
    ) -> Result<Option<T>> {
        let Some(object) = self.read(id, &["contents"]).await? else {
            return Ok(None);
        };
        let (ty, bytes) = typed_bytes(object.contents, "object contents")?;
        decode(&ty, &bytes)
            .with_context(|| format!("object {id}"))
            .map(Some)
    }

    /// Reads object `id`, which must be of type `T`.
    pub(crate) async fn object<T: MoveType + DeserializeOwned>(&self, id: Address) -> Result<T> {
        self.find_object(id)
            .await?
            .with_context(|| format!("object {id} does not exist"))
    }

    /// The objects of type `T` that `owner` (an address or an object) owns.
    pub(crate) async fn owned<T: MoveType + DeserializeOwned>(
        &self,
        owner: Address,
    ) -> Result<Vec<T>> {
        let mut out = Vec::new();
        let mut page_token = None;
        loop {
            let request = proto::ListOwnedObjectsRequest {
                owner: Some(owner.to_string()),
                page_size: Some(PAGE),
                page_token,
                read_mask: FieldMask::of(&["object_id", "contents"]),
                object_type: Some(T::type_tag().to_string()),
            };
            let reply: proto::ListOwnedObjectsResponse = self
                .call("StateService/ListOwnedObjects", &request)
                .await
                .with_context(|| format!("listing what {owner} owns"))?;
            for o in reply.objects {
                let (ty, bytes) = typed_bytes(o.contents, "object contents")?;
                out.push(decode(&ty, &bytes)?);
            }
            page_token = reply.next_page_token.filter(|t| !t.is_empty());
            if page_token.is_none() {
                return Ok(out);
            }
        }
    }

    /// The dynamic fields of object `parent`.
    pub(crate) async fn dynamic_fields(&self, parent: Address) -> Result<Vec<DynamicField>> {
        let mut out = Vec::new();
        let mut page_token = None;
        loop {
            let request = proto::ListDynamicFieldsRequest {
                parent: Some(parent.to_string()),
                page_size: Some(PAGE),
                page_token,
                read_mask: FieldMask::of(&["name", "value", "value_type"]),
            };
            let reply: proto::ListDynamicFieldsResponse = self
                .call("StateService/ListDynamicFields", &request)
                .await
                .with_context(|| format!("listing the dynamic fields of {parent}"))?;
            for f in reply.dynamic_fields {
                let (name_type, name) = typed_bytes(f.name, "dynamic field name")?;
                let (_, value) = typed_bytes(f.value, "dynamic field value")?;
                out.push(DynamicField {
                    name_type,
                    name,
                    value_type: f.value_type.context("dynamic field without value type")?,
                    value,
                });
            }
            page_token = reply.next_page_token.filter(|t| !t.is_empty());
            if page_token.is_none() {
                return Ok(out);
            }
        }
    }

    /// The ID of the latest version of a world package, which is what to call.
    pub(crate) async fn latest(&self, package: &PackageInfo) -> Result<Address> {
        let Some(cap) = package.upgrade_cap else {
            return Ok(package.storage_id);
        };
        let cap: UpgradeCap = self
            .object(cap)
            .await
            .with_context(|| format!("finding the latest `{}` package", package.name))?;
        Ok(cap.package.bytes)
    }

    /// The address or object that owns object `id`.
    pub(crate) async fn owner(&self, id: Address) -> Result<Address> {
        self.read(id, &["owner"])
            .await?
            .with_context(|| format!("object {id} does not exist"))?
            .owner
            .filter(|o| o.kind() == OwnerKind::Address)
            .and_then(|o| o.address)
            .with_context(|| format!("object {id} has no owner"))?
            .parse()
            .context("bad owner address")
    }

    /// Object `id` as an input of a transaction. Checks that its ownership
    /// allows that use.
    pub(crate) async fn input(&self, id: Address, how: Use) -> Result<ObjectInput> {
        let object = self
            .read(id, &["version", "digest", "owner"])
            .await?
            .with_context(|| format!("object {id} does not exist"))?;
        let version = object.version.context("object without version")?;
        let digest: Digest = object
            .digest
            .context("object without digest")?
            .parse()
            .context("bad object digest")?;
        let owner = object.owner.context("object without owner")?;
        match (how, owner.kind()) {
            (Use::SharedMut | Use::SharedRef, OwnerKind::Shared) => {
                let shared_at = owner.version.context("shared object without version")?;
                Ok(ObjectInput::shared(id, shared_at, how == Use::SharedMut))
            }
            (Use::Owned(expected) | Use::Receiving(expected), OwnerKind::Address) => {
                let owner: Address = owner
                    .address
                    .context("owned object without owner")?
                    .parse()
                    .context("bad owner address")?;
                ensure!(
                    owner == expected,
                    "object {id} is owned by {owner}, not {expected}"
                );
                Ok(match how {
                    Use::Owned(_) => ObjectInput::owned(id, version, digest),
                    _ => ObjectInput::receiving(id, version, digest),
                })
            }
            (how, kind) => bail!("object {id} is owned as {kind:?}, and cannot be used as {how:?}"),
        }
    }

    /// Runs a transaction of a single call without sending it nor checking
    /// who sends it, and returns what the call returns.
    pub(crate) async fn view<T: MoveType + DeserializeOwned>(&self, tx: &Transaction) -> Result<T> {
        let request = proto::SimulateTransactionRequest {
            transaction: Some(encode(tx)?),
            read_mask: FieldMask::of(&["command_outputs"]),
            checks: Some(proto::TransactionChecks::Disabled as i32),
            do_gas_selection: None,
        };
        let mut reply: proto::SimulateTransactionResponse = self
            .call("TransactionExecutionService/SimulateTransaction", &request)
            .await?;
        let mut values = reply
            .command_outputs
            .pop()
            .context("a call without result")?
            .return_values;
        ensure!(values.len() == 1, "a call should return one value");
        let (ty, bytes) = typed_bytes(values.remove(0).value, "returned value")?;
        Ok(decode(&ty, &bytes)?)
    }

    /// Simulates `tx`, which has no coins to pay for its gas.
    async fn simulate(
        &self,
        tx: &Transaction,
        checks: proto::TransactionChecks,
        parts: &[&str],
    ) -> Result<proto::ExecutedTransaction> {
        let request = proto::SimulateTransactionRequest {
            transaction: Some(encode(tx)?),
            read_mask: FieldMask::of(parts),
            checks: Some(checks as i32),
            do_gas_selection: Some(checks == proto::TransactionChecks::Enabled),
        };
        let reply: proto::SimulateTransactionResponse = self
            .call("TransactionExecutionService/SimulateTransaction", &request)
            .await?;
        let done = reply.transaction.context("nothing was simulated")?;
        let status = done.effects.as_ref().and_then(|e| e.status.as_ref());
        match failure(status.context("a transaction without status")?) {
            None => Ok(done),
            Some(e) => Err(anyhow!(e)),
        }
    }

    /// Limits the gas of `tx` to what it needs, has the node choose the coins
    /// that pay for it, and simulates it with all checks. Returns the complete
    /// transaction, in BCS, and its cost. Fails if the transaction would fail.
    pub(crate) async fn complete(&self, mut tx: Transaction) -> Result<(Vec<u8>, i64)> {
        use proto::TransactionChecks::{Disabled, Enabled};
        let trial = self
            .simulate(&tx, Disabled, &["transaction.effects"])
            .await
            .context("the transaction would fail")?;
        let gas = gas_used(&trial)?;
        tx.gas_payment.budget = budget(&gas, tx.gas_payment.price);
        let parts = ["transaction.transaction.bcs", "transaction.effects"];
        let done = self
            .simulate(&tx, Enabled, &parts)
            .await
            .context("the transaction would fail")?;
        let cost = cost(&gas_used(&done)?);
        let bytes = done
            .transaction
            .and_then(|t| t.bcs)
            .and_then(|b| b.value)
            .context("the node did not return the transaction")?;
        let complete: Transaction = bcs::from_bytes(&bytes).context("decoding the transaction")?;
        ensure!(
            complete.kind == tx.kind
                && complete.sender == tx.sender
                && complete.gas_payment.budget == tx.gas_payment.budget,
            "the node returned another transaction"
        );
        Ok((bytes, cost))
    }

    /// How a transaction went, or `None` if the node does not have it yet.
    pub async fn outcome(&self, digest: &str) -> Result<Option<Outcome>> {
        let request = proto::GetTransactionRequest {
            digest: Some(digest.to_owned()),
            read_mask: FieldMask::of(&["effects"]),
        };
        let reply: Result<proto::GetTransactionResponse> =
            self.call("LedgerService/GetTransaction", &request).await;
        match reply {
            Ok(r) => {
                let done = r.transaction.context("the node returned no transaction")?;
                let status = done.effects.as_ref().and_then(|e| e.status.as_ref());
                Ok(Some(Outcome {
                    error: failure(status.context("a transaction without status")?),
                    gas: cost(&gas_used(&done)?),
                }))
            }
            Err(e) if is_not_found(&e) => Ok(None),
            Err(e) => Err(e.context("looking for the transaction")),
        }
    }
}

fn is_not_found(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Status>()
        .is_some_and(|s| s.code == Status::NOT_FOUND)
}

fn encode(tx: &Transaction) -> Result<proto::Transaction> {
    Ok(proto::Transaction {
        bcs: Some(proto::Bcs {
            name: Some("Transaction".to_owned()),
            value: Some(bcs::to_bytes(tx).context("encoding a transaction")?),
        }),
    })
}
