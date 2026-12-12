use ed25519_dalek::{Signer, SigningKey};
use korus_handy_hotkeys::release_manifest::{
    INSTALLER_NAME, MANIFEST_NAME, ReleaseManifest, SIGNATURE_NAME,
};
use semver::Version;
use std::error::Error;
use std::fs::{self, File};
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let tag = args.next().ok_or("Expected the v<version> tag")?;
    let path = args.next().ok_or("Expected the package directory")?;
    if args.next().is_some() || tag != concat!("v", env!("CARGO_PKG_VERSION")) {
        return Err(
            "Expected the exact version tag matching Cargo.toml and one package directory".into(),
        );
    }
    let signing_key = std::env::var("KORUS_UPDATE_SIGNING_KEY")?;
    let public_key = std::env::var("KORUS_UPDATE_PUBLIC_KEY")?;
    let mut secret = [0; 32];
    let mut public = [0; 32];
    hex::decode_to_slice(signing_key, &mut secret)?;
    hex::decode_to_slice(public_key, &mut public)?;
    let key = SigningKey::from_bytes(&secret);
    if key.verifying_key().to_bytes() != public {
        return Err("The signing key does not match the public key embedded in the release".into());
    }

    let package = Path::new(&path);
    let installer = package.join(INSTALLER_NAME);
    let manifest = ReleaseManifest::for_installer(
        Version::parse(env!("CARGO_PKG_VERSION"))?,
        File::open(&installer)?,
    )?;
    let bytes = serde_json::to_vec_pretty(&manifest)?;
    let signature = key.sign(&bytes).to_bytes();
    ReleaseManifest::verify(&bytes, &signature, &key.verifying_key())?
        .verify_installer(File::open(installer)?)?;
    fs::write(package.join(MANIFEST_NAME), bytes)?;
    fs::write(package.join(SIGNATURE_NAME), signature)?;
    Ok(())
}
