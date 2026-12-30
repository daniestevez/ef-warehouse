//! A simplified, serialisable form of the Move package metadata returned by the
//! Sui full node. It is what the generator works from, and what is cached.

use serde::{Deserialize, Serialize};

/// A published Move package (one version of it).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Package {
    /// Object ID of this version of the package.
    pub storage_id: String,
    /// Object ID of the package's first version (the ID in its types' names).
    pub original_id: String,
    /// Version number (1 for the first version).
    pub version: u64,
    /// Datatypes, in the order the node returned them.
    pub datatypes: Vec<Datatype>,
}

/// A Move struct or enum.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Datatype {
    /// Package that first defined the type (part of its type name).
    pub defining_id: String,
    /// Module name.
    pub module: String,
    /// Type name.
    pub name: String,
    /// Type parameters, in order.
    pub type_params: Vec<TypeParam>,
    /// Fields or variants.
    pub body: Body,
}

/// A type parameter of a datatype.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypeParam {
    /// Whether the parameter is phantom (not used in any field).
    pub phantom: bool,
}

/// The fields of a struct, or the variants of an enum.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Body {
    /// A struct, with its fields in declaration (and encoding) order.
    Struct(Vec<Field>),
    /// An enum, with its variants in declaration (and tag) order.
    Enum(Vec<Variant>),
}

/// A field of a struct or enum variant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// Field name (`pos0`, `pos1`, … for positional fields).
    pub name: String,
    /// Field type.
    pub ty: Ty,
}

/// A variant of an enum.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Variant {
    /// Variant name.
    pub name: String,
    /// Fields, in declaration order.
    pub fields: Vec<Field>,
}

/// A Move type as used in a field.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Ty {
    /// `bool`.
    Bool,
    /// `u8`.
    U8,
    /// `u16`.
    U16,
    /// `u32`.
    U32,
    /// `u64`.
    U64,
    /// `u128`.
    U128,
    /// `u256`.
    U256,
    /// `address`.
    Address,
    /// `vector<T>`.
    Vector(Box<Ty>),
    /// A struct or enum, with its type arguments.
    Datatype(DatatypeRef),
    /// The datatype's type parameter with this index.
    Param(u32),
}

/// A reference to a datatype, by its full name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DatatypeRef {
    /// Defining package ID (normalised: `0x` and 64 lowercase hex digits).
    pub address: String,
    /// Module name.
    pub module: String,
    /// Type name.
    pub name: String,
    /// Type arguments.
    pub args: Vec<Ty>,
}

impl DatatypeRef {
    /// The datatype's identity, without type arguments.
    pub fn key(&self) -> (String, String, String) {
        (self.address.clone(), self.module.clone(), self.name.clone())
    }
}

impl Datatype {
    /// The datatype's identity.
    pub fn key(&self) -> (String, String, String) {
        (
            self.defining_id.clone(),
            self.module.clone(),
            self.name.clone(),
        )
    }

    /// All field types, of all variants.
    pub fn field_types(&self) -> impl Iterator<Item = &Ty> {
        let fields: Vec<&Field> = match &self.body {
            Body::Struct(fields) => fields.iter().collect(),
            Body::Enum(variants) => variants.iter().flat_map(|v| v.fields.iter()).collect(),
        };
        fields.into_iter().map(|f| &f.ty)
    }
}

impl Ty {
    /// Calls `f` for every datatype referenced by this type.
    pub fn visit_datatypes<'a>(&'a self, f: &mut impl FnMut(&'a DatatypeRef)) {
        match self {
            Ty::Vector(inner) => inner.visit_datatypes(f),
            Ty::Datatype(d) => {
                f(d);
                for a in &d.args {
                    a.visit_datatypes(f);
                }
            }
            _ => {}
        }
    }
}

/// Normalises a Sui address to `0x` and 64 lowercase hex digits.
pub fn normalize_address(s: &str) -> Option<String> {
    let hex = s.strip_prefix("0x").unwrap_or(s);
    if hex.is_empty() || hex.len() > 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("0x{:0>64}", hex.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_addresses() {
        assert_eq!(
            normalize_address("0x2").unwrap(),
            format!("0x{}2", "0".repeat(63))
        );
        assert_eq!(
            normalize_address("0xABC").unwrap(),
            format!("0x{}abc", "0".repeat(61))
        );
        assert!(normalize_address("0xg").is_none());
        assert!(normalize_address(&format!("0x{}", "1".repeat(65))).is_none());
    }
}
