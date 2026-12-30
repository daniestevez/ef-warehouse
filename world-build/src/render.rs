//! Rendering Rust bindings for Move datatypes.
//!
//! Every datatype of the world packages, and every datatype they use from
//! other packages (the Move standard library, the Sui framework), becomes a
//! Rust struct or enum whose serde (BCS) encoding is exactly the Move one:
//! fields in declaration order, enum variants in tag order. Each implements
//! `MoveType`, giving its exact Move type tag, so decoders can check an
//! object's type before decoding it.
//!
//! Two Move types are mapped to standard Rust types with the same encoding:
//! `0x1::option::Option<T>` (a vector of zero or one element) to `Option<T>`,
//! and `0x1::string::String` (UTF-8 bytes) to `String`.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};
use proc_macro2::{Ident, Span, TokenStream};
use quote::{format_ident, quote};

use crate::ir::{Body, Datatype, DatatypeRef, Field, Package, Ty, normalize_address};

/// A package to render, with the Rust module name to put it in.
pub struct PackageToRender<'a> {
    /// Rust module name.
    pub module: String,
    /// Our name for the package (as in the configuration).
    pub name: String,
    /// The package.
    pub package: &'a Package,
    /// Its `UpgradeCap`, if it has one.
    pub upgrade_cap: Option<String>,
    /// Whether all its datatypes are rendered (otherwise only those used).
    pub root: bool,
}

type Key = (String, String, String);

/// Renders the bindings for `packages`, plus constants describing them.
/// Besides the datatypes of the root packages and those they use, the
/// datatypes named in `extra` (`address::module::Name`) are rendered too.
pub fn render(
    packages: &[PackageToRender],
    extra: &[&str],
    chain_id: &str,
    tenant: &str,
) -> Result<TokenStream> {
    // Index every datatype by its identity.
    let mut index: BTreeMap<Key, (usize, &Datatype)> = BTreeMap::new();
    for (i, p) in packages.iter().enumerate() {
        for d in &p.package.datatypes {
            index.insert(d.key(), (i, d));
        }
    }

    // The datatypes to render: those of the root packages, and everything they
    // use, except the mapped ones.
    let mut wanted: BTreeSet<Key> = BTreeSet::new();
    let mut queue: Vec<Key> = packages
        .iter()
        .filter(|p| p.root)
        .flat_map(|p| p.package.datatypes.iter().map(Datatype::key))
        .collect();
    for name in extra {
        let mut parts = name.split("::");
        let (Some(a), Some(m), Some(n), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            bail!("bad extra datatype name {name:?}");
        };
        let a = normalize_address(a).with_context(|| format!("bad address in {name:?}"))?;
        queue.push((a, m.to_owned(), n.to_owned()));
    }
    while let Some(key) = queue.pop() {
        if is_mapped(&key) || !wanted.insert(key.clone()) {
            continue;
        }
        let (_, d) = index.get(&key).with_context(|| {
            format!(
                "datatype {}::{}::{} is in no fetched package",
                key.0, key.1, key.2
            )
        })?;
        let mut referenced = Vec::new();
        for ty in d.field_types() {
            ty.visit_datatypes(&mut |r| referenced.push(r.key()));
        }
        queue.extend(referenced);
    }

    // Group by package and module.
    let mut modules: BTreeMap<usize, BTreeMap<String, Vec<&Datatype>>> = BTreeMap::new();
    for key in &wanted {
        let (pkg, d) = index[key];
        modules
            .entry(pkg)
            .or_default()
            .entry(d.module.clone())
            .or_default()
            .push(d);
    }

    let ctx = Ctx {
        packages,
        index: &index,
    };
    let mut items = TokenStream::new();
    for (pkg, mods) in &modules {
        let p = &packages[*pkg];
        let pkg_ident = ident(&p.module);
        let doc = format!(
            " Bindings for package `{}` ({}), version {}.",
            p.name, p.package.original_id, p.package.version
        );
        let mut mod_items = TokenStream::new();
        for (module, datatypes) in mods {
            let mod_ident = ident(module);
            let mut defs = TokenStream::new();
            for d in datatypes {
                defs.extend(
                    ctx.render_datatype(d)
                        .with_context(|| format!("rendering {}::{}", d.module, d.name))?,
                );
            }
            let mdoc = format!(" Move module `{}::{module}`.", p.package.original_id);
            mod_items.extend(quote! {
                #[doc = #mdoc]
                pub mod #mod_ident {
                    #defs
                }
            });
        }
        items.extend(quote! {
            #[doc = #doc]
            #[allow(clippy::all, non_camel_case_types, non_snake_case, dead_code)]
            pub mod #pkg_ident {
                #mod_items
            }
        });
    }

    // Package constants.
    let mut consts = TokenStream::new();
    let mut all = Vec::new();
    for p in packages {
        let name = &p.name;
        let cname = format_ident!("{}", p.name.to_ascii_uppercase());
        let original = &p.package.original_id;
        let storage = &p.package.storage_id;
        let version = p.package.version;
        let cap = match &p.upgrade_cap {
            Some(c) => {
                let c = normalize_address(c).context("bad UpgradeCap ID")?;
                quote!(::core::option::Option::Some(::sui_sdk_types::Address::from_static(#c)))
            }
            None => quote!(::core::option::Option::None),
        };
        let doc = format!(" Package `{name}`, version {version} at build time.");
        consts.extend(quote! {
            #[doc = #doc]
            pub const #cname: crate::PackageInfo = crate::PackageInfo {
                name: #name,
                original_id: ::sui_sdk_types::Address::from_static(#original),
                storage_id: ::sui_sdk_types::Address::from_static(#storage),
                version: #version,
                upgrade_cap: #cap,
            };
        });
        all.push(cname);
    }
    Ok(quote! {
        #items

        /// The packages the bindings were generated from, as found on the
        /// chain at build time.
        pub mod packages {
            /// Chain identifier (first 4 bytes of the genesis checkpoint digest).
            pub const CHAIN_ID: &str = #chain_id;
            /// Game server (tenant) whose world packages these are.
            pub const TENANT: &str = #tenant;
            #consts
            /// All packages.
            pub const ALL: &[crate::PackageInfo] = &[#(#all),*];
        }
    })
}

/// Whether a Move datatype is mapped to a Rust type rather than rendered.
fn is_mapped(key: &Key) -> bool {
    let std = normalize_address("0x1").expect("valid");
    key.0 == std
        && ((key.1 == "option" && key.2 == "Option") || (key.1 == "string" && key.2 == "String"))
}

struct Ctx<'a> {
    packages: &'a [PackageToRender<'a>],
    index: &'a BTreeMap<Key, (usize, &'a Datatype)>,
}

impl Ctx<'_> {
    fn render_datatype(&self, d: &Datatype) -> Result<TokenStream> {
        let name = ident(&d.name);
        let params: Vec<Ident> = (0..d.type_params.len())
            .map(|i| format_ident!("T{i}"))
            .collect();
        let generics = if params.is_empty() {
            quote!()
        } else {
            quote!(<#(#params),*>)
        };
        let bounded = if params.is_empty() {
            quote!()
        } else {
            quote!(<#(#params: crate::MoveType),*>)
        };

        // Parameters no field uses need a PhantomData marker.
        let mut used = BTreeSet::new();
        for ty in d.field_types() {
            collect_params(ty, &mut used);
        }
        let unused: Vec<&Ident> = params
            .iter()
            .enumerate()
            .filter(|(i, _)| !used.contains(&(*i as u32)))
            .map(|(_, p)| p)
            .collect();
        let phantom_ty = quote!(::core::marker::PhantomData<fn() -> (#(#unused,)*)>);

        let doc = format!(" Move type `{}::{}::{}`.", d.defining_id, d.module, d.name);
        let derives = quote! {
            #[derive(Debug, Clone, PartialEq, Eq, ::serde::Serialize, ::serde::Deserialize)]
        };
        let body = match &d.body {
            Body::Struct(fields) => {
                let fields = self.render_fields(fields, true)?;
                let phantom = if unused.is_empty() {
                    quote!()
                } else {
                    quote! {
                        #[doc(hidden)]
                        #[serde(skip)]
                        pub _phantom: #phantom_ty,
                    }
                };
                quote! {
                    #[doc = #doc]
                    #derives
                    pub struct #name #generics {
                        #fields
                        #phantom
                    }
                }
            }
            Body::Enum(variants) => {
                let mut vs = TokenStream::new();
                for v in variants {
                    let vname = ident(&v.name);
                    if v.fields.is_empty() {
                        vs.extend(quote!(#vname,));
                    } else {
                        let fields = self.render_fields(&v.fields, false)?;
                        vs.extend(quote!(#vname { #fields },));
                    }
                }
                // Last, so it does not shift the variant tags.
                let phantom = if unused.is_empty() {
                    quote!()
                } else {
                    quote! {
                        #[doc(hidden)]
                        #[serde(skip)]
                        _Phantom(#phantom_ty),
                    }
                };
                quote! {
                    #[doc = #doc]
                    #derives
                    pub enum #name #generics {
                        #vs
                        #phantom
                    }
                }
            }
        };
        let address = &d.defining_id;
        let module = &d.module;
        let tname = &d.name;
        Ok(quote! {
            #body

            impl #bounded crate::MoveType for #name #generics {
                fn type_tag() -> ::sui_sdk_types::TypeTag {
                    crate::struct_tag(#address, #module, #tname, ::std::vec![#(<#params as crate::MoveType>::type_tag()),*])
                }
            }
        })
    }

    fn render_fields(&self, fields: &[Field], public: bool) -> Result<TokenStream> {
        let mut out = TokenStream::new();
        for f in fields {
            let name = ident(&f.name);
            let ty = self.render_type(&f.ty)?;
            out.extend(if public {
                quote!(pub #name: #ty,)
            } else {
                quote!(#name: #ty,)
            });
        }
        Ok(out)
    }

    fn render_type(&self, ty: &Ty) -> Result<TokenStream> {
        Ok(match ty {
            Ty::Bool => quote!(bool),
            Ty::U8 => quote!(u8),
            Ty::U16 => quote!(u16),
            Ty::U32 => quote!(u32),
            Ty::U64 => quote!(u64),
            Ty::U128 => quote!(u128),
            Ty::U256 => quote!(crate::U256),
            Ty::Address => quote!(::sui_sdk_types::Address),
            Ty::Vector(inner) => {
                let inner = self.render_type(inner)?;
                quote!(::std::vec::Vec<#inner>)
            }
            Ty::Param(i) => {
                let p = format_ident!("T{i}");
                quote!(#p)
            }
            Ty::Datatype(r) => self.render_ref(r)?,
        })
    }

    fn render_ref(&self, r: &DatatypeRef) -> Result<TokenStream> {
        let args: Vec<TokenStream> = r
            .args
            .iter()
            .map(|a| self.render_type(a))
            .collect::<Result<_>>()?;
        let key = r.key();
        if is_mapped(&key) {
            return Ok(match key.1.as_str() {
                "option" => {
                    let [a] = args.as_slice() else {
                        bail!("Option without exactly one type argument");
                    };
                    quote!(::core::option::Option<#a>)
                }
                _ => quote!(::std::string::String),
            });
        }
        let (pkg, d) = self
            .index
            .get(&key)
            .with_context(|| format!("unknown datatype {}::{}::{}", key.0, key.1, key.2))?;
        let pkg = ident(&self.packages[*pkg].module);
        let module = ident(&d.module);
        let name = ident(&d.name);
        Ok(if args.is_empty() {
            quote!(crate::#pkg::#module::#name)
        } else {
            quote!(crate::#pkg::#module::#name<#(#args),*>)
        })
    }
}

fn collect_params(ty: &Ty, out: &mut BTreeSet<u32>) {
    match ty {
        Ty::Param(i) => {
            out.insert(*i);
        }
        Ty::Vector(inner) => collect_params(inner, out),
        Ty::Datatype(d) => d.args.iter().for_each(|a| collect_params(a, out)),
        _ => {}
    }
}

/// A Rust identifier for a Move name, raw if it is a Rust keyword.
fn ident(name: &str) -> Ident {
    const KEYWORDS: &[&str] = &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod",
        "move", "mut", "pub", "ref", "return", "static", "struct", "trait", "true", "try", "type",
        "unsafe", "use", "where", "while", "abstract", "become", "box", "do", "final", "macro",
        "override", "priv", "typeof", "unsized", "virtual", "yield",
    ];
    match name {
        // These cannot be raw identifiers.
        "self" | "Self" | "super" | "crate" => Ident::new(&format!("{name}_"), Span::call_site()),
        _ if KEYWORDS.contains(&name) => Ident::new_raw(name, Span::call_site()),
        _ => Ident::new(name, Span::call_site()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{TypeParam, Variant};

    fn addr(s: &str) -> String {
        normalize_address(s).unwrap()
    }

    fn package(id: &str, datatypes: Vec<Datatype>) -> Package {
        Package {
            storage_id: addr(id),
            original_id: addr(id),
            version: 1,
            datatypes,
        }
    }

    #[test]
    fn renders_structs_enums_generics_and_mapped_types() {
        let std = package(
            "0x1",
            vec![Datatype {
                defining_id: addr("0x1"),
                module: "option".into(),
                name: "Option".into(),
                type_params: vec![TypeParam { phantom: false }],
                body: Body::Struct(vec![Field {
                    name: "vec".into(),
                    ty: Ty::Vector(Box::new(Ty::Param(0))),
                }]),
            }],
        );
        let opt_u64 = Ty::Datatype(DatatypeRef {
            address: addr("0x1"),
            module: "option".into(),
            name: "Option".into(),
            args: vec![Ty::U64],
        });
        let world = package(
            "0xabc",
            vec![
                Datatype {
                    defining_id: addr("0xabc"),
                    module: "m".into(),
                    name: "Wrapper".into(),
                    type_params: vec![TypeParam { phantom: false }, TypeParam { phantom: true }],
                    body: Body::Struct(vec![
                        Field {
                            name: "type".into(),
                            ty: Ty::Param(0),
                        },
                        Field {
                            name: "maybe".into(),
                            ty: opt_u64,
                        },
                    ]),
                },
                Datatype {
                    defining_id: addr("0xabc"),
                    module: "m".into(),
                    name: "Kind".into(),
                    type_params: vec![],
                    body: Body::Enum(vec![
                        Variant {
                            name: "A".into(),
                            fields: vec![],
                        },
                        Variant {
                            name: "B".into(),
                            fields: vec![Field {
                                name: "x".into(),
                                ty: Ty::U8,
                            }],
                        },
                    ]),
                },
            ],
        );
        let out = render(
            &[
                PackageToRender {
                    module: "move_stdlib".into(),
                    name: "move_stdlib".into(),
                    package: &std,
                    upgrade_cap: None,
                    root: false,
                },
                PackageToRender {
                    module: "world".into(),
                    name: "world".into(),
                    package: &world,
                    upgrade_cap: Some("0xcafe".into()),
                    root: true,
                },
            ],
            &[],
            "4c78adac",
            "stillness",
        )
        .unwrap();
        let file: syn::File = syn::parse2(out).unwrap();
        let text = prettyplease::unparse(&file);
        // The mapped Option is not rendered, and is used as a Rust Option.
        assert!(!text.contains("pub mod move_stdlib"), "{text}");
        assert!(
            text.contains("pub maybe: ::core::option::Option<u64>"),
            "{text}"
        );
        // Keyword field, phantom parameter, enum variant order.
        assert!(text.contains("pub r#type: T0"), "{text}");
        assert!(
            text.contains("_phantom: ::core::marker::PhantomData<fn() -> (T1,)>"),
            "{text}"
        );
        let (a, b) = (text.find("A,").unwrap(), text.find("B { x: u8 },").unwrap());
        assert!(a < b, "variants out of order: {text}");
        assert!(
            text.contains("pub const WORLD: crate::PackageInfo"),
            "{text}"
        );
    }
}
