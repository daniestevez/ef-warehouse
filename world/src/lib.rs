//! Rust bindings for the EVE Frontier world contracts on Sui.
//!
//! The bindings are generated at build time by `ef-warehouse-world-build`
//! from the packages deployed on the chain (see its `packages.toml`): one Rust
//! module per package (`core`, `power`, `inventory`, …, plus `move_stdlib` and
//! `sui_framework` for the framework types they use), one submodule per Move
//! module, and one Rust struct or enum per Move datatype, with the same BCS
//! encoding. [`decode`] checks an object's Move type and decodes it.
//!
//! [`packages`] describes the packages as found at build time.

#![forbid(unsafe_code)]

use sui_sdk_types::{Address, Identifier, StructTag, TypeTag};

include!(concat!(env!("OUT_DIR"), "/world.rs"));

/// A Rust type mirroring a Move type: it knows its Move type tag.
pub trait MoveType {
    /// The Move type, e.g. `0x2::vec_map::VecMap<u64, 0x…::power_grid::Fuel>`.
    fn type_tag() -> TypeTag;
}

/// A Move package as found at build time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageInfo {
    /// Our name for the package.
    pub name: &'static str,
    /// ID of its first version; its types are named after it.
    pub original_id: Address,
    /// ID of its latest version at build time; calls go to the latest version.
    pub storage_id: Address,
    /// Its latest version at build time.
    pub version: u64,
    /// Its `UpgradeCap` object, which records its latest version.
    pub upgrade_cap: Option<Address>,
}

/// A Move `u256`, little-endian (its BCS encoding).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct U256(pub [u8; 32]);

/// The type tag of a Move struct or enum. Used by the generated code.
#[doc(hidden)]
pub fn struct_tag(
    address: &'static str,
    module: &str,
    name: &str,
    params: Vec<TypeTag>,
) -> TypeTag {
    TypeTag::Struct(Box::new(StructTag::new(
        Address::from_static(address),
        Identifier::new(module).expect("generated module names are valid"),
        Identifier::new(name).expect("generated type names are valid"),
        params,
    )))
}

macro_rules! primitive {
    ($($t:ty => $tag:ident),* $(,)?) => {
        $(impl MoveType for $t {
            fn type_tag() -> TypeTag {
                TypeTag::$tag
            }
        })*
    };
}

primitive!(
    bool => Bool, u8 => U8, u16 => U16, u32 => U32, u64 => U64, u128 => U128,
    U256 => U256, Address => Address,
);

impl<T: MoveType> MoveType for Vec<T> {
    fn type_tag() -> TypeTag {
        TypeTag::Vector(Box::new(T::type_tag()))
    }
}

/// `0x1::option::Option<T>` (a vector of zero or one element in BCS).
impl<T: MoveType> MoveType for Option<T> {
    fn type_tag() -> TypeTag {
        struct_tag("0x1", "option", "Option", vec![T::type_tag()])
    }
}

/// `0x1::string::String` (UTF-8 bytes in BCS).
impl MoveType for String {
    fn type_tag() -> TypeTag {
        struct_tag("0x1", "string", "String", vec![])
    }
}

/// Errors decoding a Move value.
#[derive(Debug)]
pub enum DecodeError {
    /// The value is of another Move type.
    WrongType {
        /// The type expected.
        expected: TypeTag,
        /// The value's type.
        actual: String,
    },
    /// The bytes do not decode as the type.
    Bcs(bcs::Error),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::WrongType { expected, actual } => {
                write!(f, "value of type {actual}, expected {expected}")
            }
            DecodeError::Bcs(e) => write!(f, "cannot decode: {e}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Whether the Move type `actual` (as the node prints it) is `T`.
pub fn is_type<T: MoveType>(actual: &str) -> bool {
    actual
        .parse::<TypeTag>()
        .is_ok_and(|actual| actual == T::type_tag())
}

/// Decodes a Move value of type `actual` (as the node prints it) from its BCS
/// bytes, checking that the type is `T`.
pub fn decode<T: MoveType + serde::de::DeserializeOwned>(
    actual: &str,
    bytes: &[u8],
) -> Result<T, DecodeError> {
    if !is_type::<T>(actual) {
        return Err(DecodeError::WrongType {
            expected: T::type_tag(),
            actual: actual.to_owned(),
        });
    }
    bcs::from_bytes(bytes).map_err(DecodeError::Bcs)
}

// Conveniences for common framework types.

impl From<sui_framework::object::ID> for Address {
    fn from(id: sui_framework::object::ID) -> Self {
        id.bytes
    }
}

impl sui_framework::object::ID {
    /// The object ID as an address.
    pub fn address(&self) -> Address {
        self.bytes
    }
}

impl sui_framework::object::UID {
    /// The object ID as an address.
    pub fn address(&self) -> Address {
        self.id.bytes
    }
}

impl<K, V> sui_framework::vec_map::VecMap<K, V> {
    /// The entries, in order.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.contents.iter().map(|e| (&e.key, &e.value))
    }

    /// The value for `key`, if any.
    pub fn get(&self, key: &K) -> Option<&V>
    where
        K: PartialEq,
    {
        self.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.contents.len()
    }

    /// Whether there are no entries.
    pub fn is_empty(&self) -> bool {
        self.contents.is_empty()
    }
}

impl<T> sui_framework::vec_set::VecSet<T> {
    /// The elements, in order.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.contents.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_tags_match_the_chain_spelling() {
        // As the node prints them: full-length addresses.
        let grid = format!(
            "{}::component::Component<{}::power_grid::PowerGrid>",
            packages::CORE.original_id,
            packages::POWER.original_id
        );
        assert!(is_type::<
            crate::core::component::Component<crate::power::power_grid::PowerGrid>,
        >(&grid));
        assert!(!is_type::<
            crate::core::component::Component<crate::power::fuel_bay::FuelBay>,
        >(&grid));
        assert!(is_type::<Option<u64>>("0x1::option::Option<u64>"));
        assert!(is_type::<String>(
            "0x0000000000000000000000000000000000000000000000000000000000000001::string::String"
        ));
    }

    #[test]
    fn decodes_mapped_and_generic_types() {
        // Option<u64> = vector of 0/1 elements; String = UTF-8 bytes.
        let some: Option<u64> = bcs::from_bytes(&[1, 7, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(some, Some(7));
        let none: Option<u64> = bcs::from_bytes(&[0]).unwrap();
        assert_eq!(none, None);
        let s: String = bcs::from_bytes(&[2, b'h', b'i']).unwrap();
        assert_eq!(s, "hi");
        let wrong = decode::<u64>("0x1::string::String", &[0; 8]);
        assert!(matches!(wrong, Err(DecodeError::WrongType { .. })));
    }

    #[test]
    fn packages_are_consistent() {
        assert_eq!(packages::TENANT, "stillness");
        assert!(packages::ALL.len() >= 7);
        for p in packages::ALL {
            assert!(p.version >= 1, "{}", p.name);
        }
    }
}
