//! Fetching package metadata from a Sui full node, with an on-disk cache.
//!
//! A package object never changes once published, so the metadata of a
//! package version is cached for good. Which version is the latest is asked of
//! the chain each time; without network access, the versions from the last
//! successful fetch are used.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sui_rpc::Client;
use sui_rpc::field::{FieldMask, FieldMaskUtil};
use sui_rpc::proto::sui::rpc::v2::{
    self as proto, GetObjectRequest, GetPackageRequest, GetServiceInfoRequest,
};

use crate::ir::{self, normalize_address};

/// Where a package's latest version is found.
#[derive(Debug, Clone)]
pub enum Locator {
    /// An upgradeable package: its `UpgradeCap` object records the latest
    /// version.
    UpgradeCap(String),
    /// A system package (`0x1`, `0x2`, …): upgraded in place, so its ID always
    /// names the latest version.
    System(String),
}

/// A package to fetch.
#[derive(Debug, Clone)]
pub struct Wanted {
    /// Our name for the package.
    pub name: String,
    /// The package's original ID (checked against what the chain says).
    pub original_id: String,
    /// Where its latest version is found.
    pub locator: Locator,
}

/// The result of fetching.
#[derive(Debug)]
pub struct Fetched {
    /// The packages, by name.
    pub packages: BTreeMap<String, ir::Package>,
    /// Problems worth reporting (e.g. working offline).
    pub warnings: Vec<String>,
}

/// The `0x2::package::UpgradeCap` object.
#[derive(Debug, Deserialize)]
struct UpgradeCap {
    _id: [u8; 32],
    package: [u8; 32],
    version: u64,
    _policy: u8,
}

/// The latest versions seen, by package name (cached for offline builds).
#[derive(Debug, Default, Serialize, Deserialize)]
struct Latest {
    chain_id: String,
    packages: BTreeMap<String, LatestEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LatestEntry {
    storage_id: String,
    version: u64,
}

/// The cache directory for package metadata.
pub struct Cache {
    dir: PathBuf,
}

impl Cache {
    /// A cache in `dir` (created when first written).
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn package_path(&self, storage_id: &str, version: u64) -> PathBuf {
        self.dir
            .join("packages")
            .join(format!("{storage_id}-v{version}.json"))
    }

    fn latest_path(&self) -> PathBuf {
        self.dir.join("latest.json")
    }

    fn read_package(&self, storage_id: &str, version: u64) -> Option<ir::Package> {
        let data = fs::read(self.package_path(storage_id, version)).ok()?;
        serde_json::from_slice(&data).ok()
    }

    fn write_package(&self, p: &ir::Package) -> Result<()> {
        write_atomic(
            &self.package_path(&p.storage_id, p.version),
            &serde_json::to_vec_pretty(p)?,
        )
    }

    fn read_latest(&self) -> Option<Latest> {
        serde_json::from_slice(&fs::read(self.latest_path()).ok()?).ok()
    }

    fn write_latest(&self, latest: &Latest) -> Result<()> {
        write_atomic(&self.latest_path(), &serde_json::to_vec_pretty(latest)?)
    }
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().context("cache path has no parent")?;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    fs::write(&tmp, data).with_context(|| format!("writing {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("renaming to {}", path.display()))
}

/// Fetches the latest version of every wanted package. `chain_id` is the
/// expected chain identifier (first 4 bytes of the genesis checkpoint digest,
/// in hex, as Sui tools print it).
pub fn fetch(url: &str, chain_id: &str, wanted: &[Wanted], cache: &Cache) -> Result<Fetched> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    match runtime.block_on(fetch_online(url, chain_id, wanted, cache)) {
        Ok(packages) => Ok(Fetched {
            packages,
            warnings: Vec::new(),
        }),
        // Anything else (a wrong ID, another chain, data that does not
        // decode) is a real problem, not to be hidden by the cache.
        Err(e) if !is_unreachable(&e) => Err(e),
        Err(online_error) => {
            // Offline fallback: the versions from the last successful fetch.
            let latest = cache.read_latest().filter(|l| l.chain_id == chain_id);
            let Some(latest) = latest else {
                return Err(online_error.context(format!(
                    "cannot fetch the world packages from {url}, and none are cached"
                )));
            };
            let mut packages = BTreeMap::new();
            for w in wanted {
                let p = latest
                    .packages
                    .get(&w.name)
                    .and_then(|e| cache.read_package(&e.storage_id, e.version));
                let Some(p) = p else {
                    return Err(online_error.context(format!(
                        "cannot fetch package `{}` from {url}, and it is not cached",
                        w.name
                    )));
                };
                packages.insert(w.name.clone(), p);
            }
            Ok(Fetched {
                packages,
                warnings: vec![format!(
                    "could not reach {url} ({online_error:#}); using the cached world packages, \
                     which may be out of date"
                )],
            })
        }
    }
}

/// Whether `e` comes from a node that could not be reached or did not answer,
/// rather than from what it said.
fn is_unreachable(e: &anyhow::Error) -> bool {
    use tonic::Code;
    e.downcast_ref::<tonic::Status>().is_some_and(|s| {
        matches!(
            s.code(),
            Code::Unavailable
                | Code::DeadlineExceeded
                | Code::Cancelled
                | Code::ResourceExhausted
                | Code::Unknown
                | Code::Internal
        )
    })
}

async fn fetch_online(
    url: &str,
    chain_id: &str,
    wanted: &[Wanted],
    cache: &Cache,
) -> Result<BTreeMap<String, ir::Package>> {
    let mut client = Client::new(url).with_context(|| format!("connecting to {url}"))?;

    let info = client
        .ledger_client()
        .get_service_info(GetServiceInfoRequest::default())
        .await
        .context("GetServiceInfo")?
        .into_inner();
    let actual = info.chain_id.as_deref().map(chain_identifier).transpose()?;
    ensure!(
        actual.as_deref() == Some(chain_id),
        "{url} serves chain {actual:?}, not the expected chain {chain_id}"
    );

    let mut latest = Latest {
        chain_id: chain_id.to_owned(),
        ..Latest::default()
    };
    let mut packages = BTreeMap::new();
    for w in wanted {
        let (storage_id, version) = match &w.locator {
            Locator::UpgradeCap(cap_id) => {
                let cap: UpgradeCap =
                    get_object_bcs(&mut client, cap_id, "0x2::package::UpgradeCap")
                        .await
                        .with_context(|| format!("reading the UpgradeCap of `{}`", w.name))?;
                (to_hex(&cap.package), Some(cap.version))
            }
            Locator::System(id) => (
                normalize_address(id).context("bad system package ID")?,
                None,
            ),
        };
        // A system package keeps its ID across versions, so its cache key needs
        // the version, which only the package itself tells.
        let cached = version.and_then(|v| cache.read_package(&storage_id, v));
        let package = match cached {
            Some(p) => p,
            None => {
                let p = get_package(&mut client, &storage_id)
                    .await
                    .with_context(|| format!("fetching package `{}` ({storage_id})", w.name))?;
                cache.write_package(&p)?;
                p
            }
        };
        ensure!(
            package.original_id == w.original_id,
            "package `{}` has original ID {}, expected {}",
            w.name,
            package.original_id,
            w.original_id
        );
        if let Some(v) = version {
            ensure!(
                package.version == v,
                "package `{}`: UpgradeCap says version {v}, package says {}",
                w.name,
                package.version
            );
        }
        latest.packages.insert(
            w.name.clone(),
            LatestEntry {
                storage_id: package.storage_id.clone(),
                version: package.version,
            },
        );
        packages.insert(w.name.clone(), package);
    }
    cache.write_latest(&latest)?;
    Ok(packages)
}

/// The chain identifier as Sui tools print it: the first 4 bytes of the
/// genesis checkpoint digest (base58 in the API), in hex.
fn chain_identifier(digest: &str) -> Result<String> {
    let digest: sui_sdk_types::Digest = digest
        .parse()
        .with_context(|| format!("bad chain ID {digest:?}"))?;
    Ok(digest.inner()[..4]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn to_hex(bytes: &[u8; 32]) -> String {
    let mut s = String::from("0x");
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

async fn get_object_bcs<T: serde::de::DeserializeOwned>(
    client: &mut Client,
    id: &str,
    expected_type: &str,
) -> Result<T> {
    let mut req = GetObjectRequest::default();
    req.object_id = Some(id.to_owned());
    req.read_mask = Some(FieldMask::from_paths(["object_type", "contents"]));
    let object = client
        .ledger_client()
        .get_object(req)
        .await?
        .into_inner()
        .object
        .context("no object in response")?;
    let actual: sui_sdk_types::StructTag = object
        .object_type
        .as_deref()
        .context("object has no type")?
        .parse()?;
    let expected: sui_sdk_types::StructTag = expected_type.parse()?;
    ensure!(
        actual == expected,
        "object {id} has type {actual}, expected {expected}"
    );
    let bytes = object
        .contents
        .and_then(|c| c.value)
        .context("object has no contents")?;
    bcs::from_bytes(&bytes).with_context(|| format!("decoding object {id}"))
}

async fn get_package(client: &mut Client, id: &str) -> Result<ir::Package> {
    let mut req = GetPackageRequest::default();
    req.package_id = Some(id.to_owned());
    let p = client
        .package_client()
        .get_package(req)
        .await?
        .into_inner()
        .package
        .context("no package in response")?;
    convert_package(p)
}

fn addr(s: Option<&str>, what: &str) -> Result<String> {
    let s = s.with_context(|| format!("missing {what}"))?;
    normalize_address(s).with_context(|| format!("bad {what} {s:?}"))
}

fn convert_package(p: proto::Package) -> Result<ir::Package> {
    let mut datatypes = Vec::new();
    for m in &p.modules {
        for d in &m.datatypes {
            datatypes.push(
                convert_datatype(d).with_context(|| {
                    format!("datatype {}", d.type_name.as_deref().unwrap_or("?"))
                })?,
            );
        }
    }
    Ok(ir::Package {
        storage_id: addr(p.storage_id.as_deref(), "storage ID")?,
        original_id: addr(p.original_id.as_deref(), "original ID")?,
        version: p.version.context("missing version")?,
        datatypes,
    })
}

fn convert_datatype(d: &proto::DatatypeDescriptor) -> Result<ir::Datatype> {
    use proto::datatype_descriptor::DatatypeKind;
    let body = match d.kind.map(DatatypeKind::try_from) {
        Some(Ok(DatatypeKind::Struct)) => ir::Body::Struct(convert_fields(&d.fields)?),
        Some(Ok(DatatypeKind::Enum)) => {
            let mut variants: Vec<_> = d.variants.iter().collect();
            variants.sort_by_key(|v| v.position);
            for (i, v) in variants.iter().enumerate() {
                ensure!(
                    v.position == Some(i as u32),
                    "variant positions are not 0..n"
                );
            }
            ir::Body::Enum(
                variants
                    .into_iter()
                    .map(|v| {
                        Ok(ir::Variant {
                            name: v.name.clone().context("variant without name")?,
                            fields: convert_fields(&v.fields)?,
                        })
                    })
                    .collect::<Result<_>>()?,
            )
        }
        other => bail!("unsupported datatype kind {other:?}"),
    };
    Ok(ir::Datatype {
        defining_id: addr(d.defining_id.as_deref(), "defining ID")?,
        module: d.module.clone().context("missing module")?,
        name: d.name.clone().context("missing name")?,
        type_params: d
            .type_parameters
            .iter()
            .map(|t| ir::TypeParam {
                phantom: t.is_phantom.unwrap_or(false),
            })
            .collect(),
        body,
    })
}

fn convert_fields(fields: &[proto::FieldDescriptor]) -> Result<Vec<ir::Field>> {
    let mut fields: Vec<_> = fields.iter().collect();
    fields.sort_by_key(|f| f.position);
    for (i, f) in fields.iter().enumerate() {
        ensure!(f.position == Some(i as u32), "field positions are not 0..n");
    }
    fields
        .into_iter()
        .map(|f| {
            let name = f.name.clone().context("field without name")?;
            let ty = convert_type(f.r#type.as_ref().context("field without type")?)
                .with_context(|| format!("field `{name}`"))?;
            Ok(ir::Field { name, ty })
        })
        .collect()
}

fn convert_type(t: &proto::OpenSignatureBody) -> Result<ir::Ty> {
    use proto::open_signature_body::Type;
    let args = || -> Result<Vec<ir::Ty>> {
        t.type_parameter_instantiation
            .iter()
            .map(convert_type)
            .collect()
    };
    Ok(match t.r#type.map(Type::try_from) {
        Some(Ok(Type::Address)) => ir::Ty::Address,
        Some(Ok(Type::Bool)) => ir::Ty::Bool,
        Some(Ok(Type::U8)) => ir::Ty::U8,
        Some(Ok(Type::U16)) => ir::Ty::U16,
        Some(Ok(Type::U32)) => ir::Ty::U32,
        Some(Ok(Type::U64)) => ir::Ty::U64,
        Some(Ok(Type::U128)) => ir::Ty::U128,
        Some(Ok(Type::U256)) => ir::Ty::U256,
        Some(Ok(Type::Vector)) => {
            let [inner] = args()?
                .try_into()
                .map_err(|_| anyhow::anyhow!("vector without exactly one type argument"))?;
            ir::Ty::Vector(Box::new(inner))
        }
        Some(Ok(Type::Datatype)) => {
            let name = t.type_name.as_deref().context("datatype without name")?;
            let mut parts = name.split("::");
            let (Some(a), Some(m), Some(n), None) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                bail!("bad datatype name {name:?}");
            };
            ir::Ty::Datatype(ir::DatatypeRef {
                address: normalize_address(a).with_context(|| format!("bad address in {name}"))?,
                module: m.to_owned(),
                name: n.to_owned(),
                args: args()?,
            })
        }
        Some(Ok(Type::Parameter)) => {
            ir::Ty::Param(t.type_parameter.context("type parameter without index")?)
        }
        other => bail!("unsupported type {other:?}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unreachable_node_means_offline() {
        let rpc = |code| {
            anyhow::Error::new(tonic::Status::new(code, "x"))
                .context("GetServiceInfo")
                .context("fetching")
        };
        assert!(is_unreachable(&rpc(tonic::Code::Unavailable)));
        assert!(!is_unreachable(&rpc(tonic::Code::NotFound)));
        assert!(!is_unreachable(&anyhow::anyhow!("another chain")));
    }

    #[test]
    fn a_dead_address_counts_as_unreachable() {
        // Nothing listens on port 1; and with nothing cached, it is an error.
        let dir = std::env::temp_dir().join("ef-warehouse-no-such-cache");
        let e = fetch("http://127.0.0.1:1", "0", &[], &Cache::new(dir)).unwrap_err();
        assert!(is_unreachable(&e), "{e:#}");
    }
}
