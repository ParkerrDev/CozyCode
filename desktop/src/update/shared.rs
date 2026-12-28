//! Pairing only grants transport. The builder's public key travels inside
//! both apps, independently of the paired computer and the downloaded index.
use super::{Meter, Offer, Source, version};
use anyhow::{Context, Result, bail, ensure};
use omarchycode_remote::{SyncProfile, computers};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

pub(super) const SIGNER: Option<&str> = option_env!("COZYCODE_SIGNER");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    channel: String,
    version: String,
    build: u64,
    packages: BTreeMap<String, Package>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
struct Package {
    size: u64,
    sha256: String,
}

#[derive(Clone)]
pub(super) struct Shared {
    profile: Arc<SyncProfile>,
    build: u64,
    package: Package,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("build", &self.build)
            .finish_non_exhaustive()
    }
}

fn verified(raw: &[u8], signer: &str) -> Result<Release> {
    let envelope: Envelope = serde_json::from_slice(raw)?;
    UnparsedPublicKey::new(&ED25519, hex::decode(signer)?)
        .verify(
            envelope.payload.as_bytes(),
            &hex::decode(envelope.signature)?,
        )
        .map_err(|_| anyhow::anyhow!("Unrecognized desktop build signature"))?;
    let release: Release = serde_json::from_str(&envelope.payload)?;
    ensure!(
        release.channel == "cozycode-desktop-v1" && release.build > 0,
        "Invalid build channel"
    );
    version(&release.version)?;
    for target in ["macos-aarch64", "linux-x86_64"] {
        let package = release
            .packages
            .get(target)
            .context("Incomplete desktop release")?;
        ensure!(
            (1..=536_870_912).contains(&package.size)
                && package.sha256.len() == 64
                && package.sha256.bytes().all(|v| v.is_ascii_hexdigit()),
            "Invalid desktop package"
        );
    }
    Ok(release)
}

impl Release {
    fn newer(&self, current: ([u32; 3], u64)) -> Result<bool> {
        Ok((version(&self.version)?, self.build) > current)
    }

    fn offer(self, profile: SyncProfile, name: &str) -> Result<Offer> {
        let target = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        let package = self
            .packages
            .get(&target)
            .context("No build for this computer")?
            .clone();
        Ok(Offer {
            tag: format!("v{} · Build {}", self.version, self.build),
            size: package.size,
            notes: vec![format!("Signed desktop build from {name}")],
            shared: Some(Shared {
                profile: Arc::new(profile),
                build: self.build,
                package,
            }),
            ..Offer::default()
        })
    }
}

impl Shared {
    pub(super) fn download(&self, path: &Path, meter: &Meter) -> Result<()> {
        self.profile
            .desktop_package(path, self.package.size, &self.package.sha256, |bytes| {
                meter.done.store(bytes, Ordering::Relaxed);
                !meter.stop.load(Ordering::Relaxed)
            })
    }
}

fn read(
    peer: &omarchycode_remote::Computer,
    signer: &str,
) -> Result<Option<(Release, SyncProfile)>> {
    let profile = SyncProfile::inspect(&peer.path)?;
    ensure!(profile.workspace() == peer.id, "Computer pairing changed");
    let Some(raw) = profile.desktop_index()? else {
        return Ok(None);
    };
    Ok(Some((verified(&raw, signer)?, profile)))
}

impl Source {
    pub(super) fn shared(&self, asked: bool) -> Result<Option<(Offer, bool)>> {
        let Some(signer) = SIGNER else {
            return Ok(None);
        };
        let home = self.home.as_ref().context("Missing home folder")?;
        let peers = computers(&home.join(".local/share/omarchycode"))?;
        let mut best = None;
        let mut current = (
            version(env!("CARGO_PKG_VERSION"))?,
            env!("COZYCODE_BUILD").parse::<u64>()?,
        );
        let mut seen = false;
        let mut error = None;
        let started = Instant::now();
        for peer in peers.into_iter().filter(|p| asked || p.auto) {
            if started.elapsed().as_secs() >= 18 {
                break;
            }
            match read(&peer, signer) {
                Ok(Some((release, profile))) => {
                    seen = true;
                    let candidate = (version(&release.version)?, release.build);
                    if release.newer(current)? {
                        current = candidate;
                        best = Some(release.offer(profile, &peer.name)?);
                    }
                }
                Ok(None) => (),
                Err(e) => error = Some(e),
            }
        }
        if let Some(offer) = best {
            return Ok(Some((offer, true)));
        }
        if seen {
            return Ok(Some((Offer::default(), false)));
        }
        if let Some(e) = error {
            bail!("Could not check the paired desktop. {e}");
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

    #[test]
    fn signed_builds_distinguish_same_version_and_reject_a_changed_package() -> Result<()> {
        let key = Ed25519KeyPair::from_seed_unchecked(&[1; 32])
            .map_err(|_| anyhow::anyhow!("test key"))?;
        let signer = hex::encode(key.public_key().as_ref());
        let package = json!({"size":100,"sha256":"a".repeat(64)});
        let payload = json!({"channel":"cozycode-desktop-v1","version":"0.1.0","build":12,
            "packages":{"macos-aarch64":package,"linux-x86_64":package}})
        .to_string();
        let sign = |s: &str| {
            json!({"payload":s,"signature":hex::encode(key.sign(s.as_bytes()).as_ref())})
                .to_string()
        };
        let envelope = sign(&payload);
        let release = verified(envelope.as_bytes(), &signer)?;
        assert!(release.newer((version("0.1.0")?, 11))?);
        assert!(!release.newer((version("0.1.0")?, 12))?);
        assert!(!release.newer((version("0.1.0")?, 13))?);
        assert!(!release.newer((version("0.2.0")?, 1))?);
        assert!(verified(envelope.replace("100", "101").as_bytes(), &signer).is_err());
        assert!(verified(envelope.as_bytes(), &"0".repeat(64)).is_err());
        assert!(
            verified(
                sign(&payload.replace("macos-aarch64", "win")).as_bytes(),
                &signer
            )
            .is_err()
        );
        assert!(
            verified(
                sign(&payload.replace("100", "536870913")).as_bytes(),
                &signer
            )
            .is_err()
        );
        Ok(())
    }
}
