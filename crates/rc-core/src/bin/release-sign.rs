//! Offline release-author tool. The private key must never be in the repository.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rc_core::updater::{CURRENT_VERSION, ManifestPayload, SignedEnvelope, asset_url, file_hash};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use std::{io::Write, path::Path};

fn load_key(path: &str) -> Result<Ed25519KeyPair> {
    let data = std::fs::read(path).context("Cannot read release private key")?;
    Ed25519KeyPair::from_pkcs8(&data).map_err(|_| anyhow::anyhow!("Invalid release private key"))
}
fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [command, key] if command == "keygen" => {
            let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                .map_err(|_| anyhow::anyhow!("Key generation failed"))?;
            let pair = Ed25519KeyPair::from_pkcs8(doc.as_ref())
                .map_err(|_| anyhow::anyhow!("Invalid generated key"))?;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(key)
                .context("Private key must not already exist")?;
            file.write_all(doc.as_ref())?;
            file.sync_all()?;
            println!("{}", STANDARD.encode(pair.public_key().as_ref()));
        }
        [command, key] if command == "public-key" => {
            println!("{}", STANDARD.encode(load_key(key)?.public_key().as_ref()))
        }
        [command, key, repo, public, setup, output, notes] if command == "sign" => {
            let pair = load_key(key)?;
            ensure!(
                STANDARD.decode(public)? == pair.public_key().as_ref(),
                "Private key does not match configured public key"
            );
            ensure!(
                Path::new(setup).file_name().and_then(|n| n.to_str())
                    == Some("Rustsound-Setup.exe"),
                "Unexpected installer name"
            );
            let file = std::fs::File::open(setup)?;
            let size = file.metadata()?.len();
            ensure!(
                size > 0 && size <= 512 * 1024 * 1024,
                "Invalid installer size"
            );
            let notes = std::fs::read_to_string(notes)?;
            let changelog: Vec<String> = notes
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(str::to_owned)
                .collect();
            ensure!(
                changelog.len() <= 50 && changelog.iter().all(|l| l.len() <= 2048),
                "Changelog too long"
            );
            let payload = ManifestPayload {
                format: 1,
                version: CURRENT_VERSION.into(),
                target: "windows-x86_64".into(),
                download_url: asset_url(repo, CURRENT_VERSION)?,
                sha256: file_hash(&file)?,
                size,
                changelog,
            };
            let bytes = serde_json::to_vec(&payload)?;
            let envelope = SignedEnvelope {
                payload: STANDARD.encode(&bytes),
                signature: STANDARD.encode(pair.sign(&bytes).as_ref()),
            };
            let json = serde_json::to_vec(&envelope)?;
            ensure!(json.len() <= 64 * 1024, "Signed manifest too large");
            std::fs::write(output, json)?;
        }
        _ => bail!(
            "Usage: release-sign keygen <key> | public-key <key> | sign <key> <owner/repo> <public-base64> <Rustsound-Setup.exe> <latest.json> <notes.txt>"
        ),
    }
    Ok(())
}
