//! Uses the on-chain storages (Docking Exchange Storages) of EVE Frontier
//! ships and structures as a warehouse: reads what they hold from the Sui
//! chain, plans what goes where, and builds the transactions, for a wallet to
//! sign. Works in the browser: the only thing it needs from outside is a way
//! to send HTTP requests ([`grpc::Transport`]).

#![forbid(unsafe_code)]

pub mod amount;
pub mod chain;
pub mod fleet;
pub mod grpc;
pub mod items;
pub mod plan;
mod proto;
pub mod transfer;

pub use sui_sdk_types::Address;
