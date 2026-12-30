//! The parts used here of the messages of a Sui full node's gRPC interface
//! (`sui.rpc.v2`). `sui-rpc` has them all, but does not compile for the
//! browser. Fields left out are skipped when decoding.

use prost::{Enumeration, Message};

/// `google.protobuf.FieldMask`.
#[derive(Clone, PartialEq, Message)]
pub struct FieldMask {
    #[prost(string, repeated, tag = "1")]
    pub paths: Vec<String>,
}

impl FieldMask {
    pub fn of(paths: &[&str]) -> Option<Self> {
        let paths = paths.iter().map(|p| (*p).to_owned()).collect();
        Some(Self { paths })
    }
}

#[derive(Clone, PartialEq, Message)]
pub struct Bcs {
    /// The type.
    #[prost(string, optional, tag = "1")]
    pub name: Option<String>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub value: Option<Vec<u8>>,
}

#[derive(Clone, PartialEq, Message)]
pub struct GetServiceInfoRequest {}

#[derive(Clone, PartialEq, Message)]
pub struct GetServiceInfoResponse {
    #[prost(string, optional, tag = "1")]
    pub chain_id: Option<String>,
}

#[derive(Clone, PartialEq, Message)]
pub struct GetObjectRequest {
    #[prost(string, optional, tag = "1")]
    pub object_id: Option<String>,
    #[prost(message, optional, tag = "3")]
    pub read_mask: Option<FieldMask>,
}

#[derive(Clone, PartialEq, Message)]
pub struct GetObjectResponse {
    #[prost(message, optional, tag = "1")]
    pub object: Option<Object>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Object {
    #[prost(string, optional, tag = "2")]
    pub object_id: Option<String>,
    #[prost(uint64, optional, tag = "3")]
    pub version: Option<u64>,
    #[prost(string, optional, tag = "4")]
    pub digest: Option<String>,
    #[prost(message, optional, tag = "5")]
    pub owner: Option<Owner>,
    #[prost(message, optional, tag = "8")]
    pub contents: Option<Bcs>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Owner {
    #[prost(enumeration = "OwnerKind", optional, tag = "1")]
    pub kind: Option<i32>,
    #[prost(string, optional, tag = "2")]
    pub address: Option<String>,
    /// For a shared object, the version at which it was shared.
    #[prost(uint64, optional, tag = "3")]
    pub version: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Enumeration)]
#[repr(i32)]
pub enum OwnerKind {
    Unknown = 0,
    Address = 1,
    Object = 2,
    Shared = 3,
    Immutable = 4,
    ConsensusAddress = 5,
}

#[derive(Clone, PartialEq, Message)]
pub struct ListOwnedObjectsRequest {
    #[prost(string, optional, tag = "1")]
    pub owner: Option<String>,
    #[prost(uint32, optional, tag = "2")]
    pub page_size: Option<u32>,
    #[prost(bytes = "vec", optional, tag = "3")]
    pub page_token: Option<Vec<u8>>,
    #[prost(message, optional, tag = "4")]
    pub read_mask: Option<FieldMask>,
    #[prost(string, optional, tag = "5")]
    pub object_type: Option<String>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ListOwnedObjectsResponse {
    #[prost(message, repeated, tag = "1")]
    pub objects: Vec<Object>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub next_page_token: Option<Vec<u8>>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ListDynamicFieldsRequest {
    #[prost(string, optional, tag = "1")]
    pub parent: Option<String>,
    #[prost(uint32, optional, tag = "2")]
    pub page_size: Option<u32>,
    #[prost(bytes = "vec", optional, tag = "3")]
    pub page_token: Option<Vec<u8>>,
    #[prost(message, optional, tag = "4")]
    pub read_mask: Option<FieldMask>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ListDynamicFieldsResponse {
    #[prost(message, repeated, tag = "1")]
    pub dynamic_fields: Vec<DynamicField>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub next_page_token: Option<Vec<u8>>,
}

#[derive(Clone, PartialEq, Message)]
pub struct DynamicField {
    #[prost(message, optional, tag = "5")]
    pub name: Option<Bcs>,
    #[prost(message, optional, tag = "6")]
    pub value: Option<Bcs>,
    #[prost(string, optional, tag = "7")]
    pub value_type: Option<String>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Transaction {
    #[prost(message, optional, tag = "1")]
    pub bcs: Option<Bcs>,
}

#[derive(Clone, PartialEq, Message)]
pub struct SimulateTransactionRequest {
    #[prost(message, optional, tag = "1")]
    pub transaction: Option<Transaction>,
    #[prost(message, optional, tag = "2")]
    pub read_mask: Option<FieldMask>,
    #[prost(enumeration = "TransactionChecks", optional, tag = "3")]
    pub checks: Option<i32>,
    #[prost(bool, optional, tag = "4")]
    pub do_gas_selection: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Enumeration)]
#[repr(i32)]
pub enum TransactionChecks {
    Enabled = 0,
    Disabled = 1,
}

#[derive(Clone, PartialEq, Message)]
pub struct SimulateTransactionResponse {
    #[prost(message, optional, tag = "1")]
    pub transaction: Option<ExecutedTransaction>,
    #[prost(message, repeated, tag = "2")]
    pub command_outputs: Vec<CommandResult>,
}

#[derive(Clone, PartialEq, Message)]
pub struct CommandResult {
    #[prost(message, repeated, tag = "1")]
    pub return_values: Vec<CommandOutput>,
}

#[derive(Clone, PartialEq, Message)]
pub struct CommandOutput {
    #[prost(message, optional, tag = "2")]
    pub value: Option<Bcs>,
}

#[derive(Clone, PartialEq, Message)]
pub struct GetTransactionRequest {
    #[prost(string, optional, tag = "1")]
    pub digest: Option<String>,
    #[prost(message, optional, tag = "2")]
    pub read_mask: Option<FieldMask>,
}

#[derive(Clone, PartialEq, Message)]
pub struct GetTransactionResponse {
    #[prost(message, optional, tag = "1")]
    pub transaction: Option<ExecutedTransaction>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ExecutedTransaction {
    #[prost(message, optional, tag = "2")]
    pub transaction: Option<Transaction>,
    #[prost(message, optional, tag = "4")]
    pub effects: Option<TransactionEffects>,
}

#[derive(Clone, PartialEq, Message)]
pub struct TransactionEffects {
    #[prost(message, optional, tag = "4")]
    pub status: Option<ExecutionStatus>,
    #[prost(message, optional, tag = "6")]
    pub gas_used: Option<GasCostSummary>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ExecutionStatus {
    #[prost(bool, optional, tag = "1")]
    pub success: Option<bool>,
    #[prost(message, optional, tag = "2")]
    pub error: Option<ExecutionError>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ExecutionError {
    #[prost(string, optional, tag = "1")]
    pub description: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Message)]
pub struct GasCostSummary {
    /// In MIST, like the others.
    #[prost(uint64, optional, tag = "1")]
    pub computation_cost: Option<u64>,
    #[prost(uint64, optional, tag = "2")]
    pub storage_cost: Option<u64>,
    #[prost(uint64, optional, tag = "3")]
    pub storage_rebate: Option<u64>,
}
