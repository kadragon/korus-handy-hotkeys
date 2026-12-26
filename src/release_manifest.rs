use ed25519_dalek::{Signature, VerifyingKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::error::Error;
use std::io::{self, Read};

pub const MANIFEST_NAME: &str = "update.json";
pub const SIGNATURE_NAME: &str = "update.json.sig";
pub const INSTALLER_NAME: &str = "KorusHandyHotkeys-Setup-x64.exe";
pub const MAX_MANIFEST_BYTES: usize = 8 * 1024;
pub const MAX_INSTALLER_BYTES: u64 = 64 * 1024 * 1024;
const PLATFORM: &str = "windows-x86_64";

pub fn trusted_release_key() -> Result<Option<VerifyingKey>, Box<dyn Error>> {
    let Some(value) = option_env!("KORUS_UPDATE_PUBLIC_KEY") else {
        return Ok(None);
    };
    let mut bytes = [0; 32];
    hex::decode_to_slice(value, &mut bytes)?;
    let key = VerifyingKey::from_bytes(&bytes)?;
    if key.is_weak() {
        return Err("Invalid trusted release key".into());
    }
    Ok(Some(key))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseManifest {
    schema: u32,
    version: Version,
    platform: String,
    installer: String,
    installer_bytes: u64,
    sha256: String,
}

impl ReleaseManifest {
    pub fn for_installer(version: Version, installer: impl Read) -> Result<Self, Box<dyn Error>> {
        let (installer_bytes, sha256) = digest(installer, MAX_INSTALLER_BYTES)?;
        let manifest = Self {
            schema: 1,
            version,
            platform: PLATFORM.into(),
            installer: INSTALLER_NAME.into(),
            installer_bytes,
            sha256,
        };
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn verify(
        bytes: &[u8],
        signature: &[u8],
        key: &VerifyingKey,
    ) -> Result<Self, Box<dyn Error>> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err("Update manifest exceeds the size limit".into());
        }
        key.verify_strict(bytes, &Signature::from_slice(signature)?)?;
        let manifest: Self = serde_json::from_slice(bytes)?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn version(&self) -> &Version {
        &self.version
    }

    pub fn installer_bytes(&self) -> u64 {
        self.installer_bytes
    }

    pub fn verify_installer(&self, installer: impl Read) -> Result<(), Box<dyn Error>> {
        let (bytes, sha256) = digest(installer, self.installer_bytes)?;
        if bytes != self.installer_bytes || !sha256.eq_ignore_ascii_case(&self.sha256) {
            return Err(
                "Installer size or SHA-256 digest did not match the signed manifest".into(),
            );
        }
        Ok(())
    }

    fn validate(&self) -> Result<(), Box<dyn Error>> {
        if self.schema != 1 || self.platform != PLATFORM || self.installer != INSTALLER_NAME {
            return Err("Unsupported manifest schema, platform or installer name".into());
        }
        if !self.version.pre.is_empty() || !self.version.build.is_empty() {
            return Err("The manifest requires a stable version".into());
        }
        if !(1..=MAX_INSTALLER_BYTES).contains(&self.installer_bytes) {
            return Err("Installer size is outside the accepted range".into());
        }
        hex::decode_to_slice(&self.sha256, &mut [0; 32])?;
        Ok(())
    }
}

fn digest(installer: impl Read, limit: u64) -> io::Result<(u64, String)> {
    let mut installer = installer.take(limit + 1);
    let mut digest = Sha256::new();
    let mut bytes = 0;
    let mut buffer = [0; 8192];
    loop {
        match installer.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                digest.update(&buffer[..read]);
                bytes += read as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok((bytes, hex::encode(digest.finalize())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn binds_the_exact_manifest_and_installer_to_the_signing_key() {
        let key = SigningKey::from_bytes(&[42; 32]);
        let other = SigningKey::from_bytes(&[43; 32]);
        let artifact = b"synthetic installer";
        let manifest =
            ReleaseManifest::for_installer(Version::new(1, 2, 3), &artifact[..]).unwrap();
        let mut bytes = serde_json::to_vec(&manifest).unwrap();
        let signature = key.sign(&bytes).to_bytes();
        let verified = ReleaseManifest::verify(&bytes, &signature, &key.verifying_key()).unwrap();
        assert_eq!(verified.version(), &Version::new(1, 2, 3));
        verified.verify_installer(&artifact[..]).unwrap();
        assert!(
            verified
                .verify_installer(&b"synthetic installar"[..])
                .is_err()
        );
        assert!(
            verified
                .verify_installer(&b"synthetic installer\0"[..])
                .is_err()
        );
        assert!(ReleaseManifest::verify(&bytes, &signature, &other.verifying_key()).is_err());
        bytes.push(b' ');
        assert!(ReleaseManifest::verify(&bytes, &signature, &key.verifying_key()).is_err());
    }

    #[test]
    fn rejects_signed_metadata_for_other_platforms_paths_or_unstable_versions() {
        let key = SigningKey::from_bytes(&[42; 32]);
        let manifest =
            ReleaseManifest::for_installer(Version::new(1, 2, 3), &b"fixture"[..]).unwrap();
        for (field, value) in [
            ("platform", "windows-arm64"),
            ("installer", "../setup.exe"),
            ("version", "1.2.3-rc.1"),
        ] {
            let mut metadata = serde_json::to_value(&manifest).unwrap();
            metadata[field] = value.into();
            let bytes = serde_json::to_vec(&metadata).unwrap();
            let signature = key.sign(&bytes).to_bytes();
            assert!(ReleaseManifest::verify(&bytes, &signature, &key.verifying_key()).is_err());
        }
    }
}
