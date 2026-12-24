//! Signatures of releases (Ed25519). The list with the checksums of a release is signed with a
//! secret key that only the maker of CyberTux has; the public key is part of this program. So
//! someone who changes the files on the download page still can't get anything installed.
//!
//! How it works, and what to do when the key changes: `packaging/SIGNING.md`.

use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};

/// The file with the signature, beside `SHA256SUMS.txt`.
pub const FILE: &str = "SHA256SUMS.txt.sig";
/// The secret key for `--sign-update` is in this variable: on a command line, others could see it.
const VAR: &str = "CYBERTUX_SIGNING_KEY";

/// The key that releases have to be signed with, if there is one.
pub fn key() -> Option<&'static str> {
    Some(include_str!("../packaging/update-key.pub").trim()).filter(|k| !k.is_empty())
}

/// For tests, a release has a key of its own. (The updater only takes that from a server on this
/// same computer.)
pub fn test_key() -> Option<String> {
    std::env::var("CYBERTUX_UPDATE_TEST_KEY").ok().filter(|k| !k.trim().is_empty())
}

/// The version is signed too: an old list can't be passed off as that of a newer release.
fn message(version: &str, sums: &str) -> Vec<u8> {
    format!("CyberTux {version}\n{sums}").into_bytes()
}

pub fn check(key: &str, version: &str, sums: &str, signature: &str) -> Result<()> {
    let key = STANDARD.decode(key.trim()).context("the public key")?;
    let ok = STANDARD.decode(signature.trim()).ok().is_some_and(|s| UnparsedPublicKey::new(&ED25519, key).verify(&message(version, sums), &s).is_ok());
    ensure!(ok, "The signature of CyberTux {version} isn't right, so it wasn't installed. Someone may have changed the download. Please report this at {}/issues", env!("CARGO_PKG_REPOSITORY"));
    Ok(())
}

fn sign(secret: &str, version: &str, sums: &str) -> Result<(String, String)> {
    let pair = STANDARD.decode(secret.trim()).ok().and_then(|k| Ed25519KeyPair::from_pkcs8(&k).ok()).ok_or_else(|| anyhow!("this isn't a signing key"))?;
    Ok((STANDARD.encode(pair.sign(&message(version, sums))), STANDARD.encode(pair.public_key())))
}

fn new_key() -> Result<(String, String)> {
    let k = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).map_err(|_| anyhow!("no key could be made"))?;
    let pair = Ed25519KeyPair::from_pkcs8(k.as_ref()).map_err(|_| anyhow!("no key could be made"))?;
    Ok((STANDARD.encode(k.as_ref()), STANDARD.encode(pair.public_key())))
}

/// `cybertux --new-update-key FILE`: make a key. The secret part only goes into the file.
pub fn make(file: &str) -> Result<()> {
    use std::io::Write;
    let (secret, public) = new_key()?;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(file).with_context(|| format!("Can't make {file}"))?;
    writeln!(f, "{secret}")?;
    f.sync_all()?;
    std::fs::write(format!("{file}.pub"), format!("{public}\n"))?;
    println!("The secret key is in {file}. Keep a copy in a safe place, and never give it to anyone.");
    println!("The public key, for packaging/update-key.pub:\n\n{public}\n");
    Ok(())
}

/// `cybertux --sign-update VERSION SHA256SUMS.txt`, for when a release is made. Writes the signature
/// beside the list.
pub fn sign_file(version: &str, file: &str) -> Result<()> {
    let Some(public) = test_key().or_else(|| key().map(String::from)) else {
        println!("packaging/update-key.pub is empty: this release isn't signed.");
        return Ok(());
    };
    let secret = std::env::var(VAR).ok().filter(|s| !s.trim().is_empty());
    let Some(secret) = secret else { bail!("Releases have to be signed, but the secret {VAR} isn't there") };
    let sums = std::fs::read_to_string(file).with_context(|| format!("Can't read {file}"))?;
    let (signature, ours) = sign(&secret, version, &sums)?;
    ensure!(ours == public.trim(), "The secret key doesn't belong to packaging/update-key.pub. Nobody could update to this release");
    check(&public, version, &sums, &signature)?;
    std::fs::write(format!("{file}.sig"), signature + "\n")?;
    println!("Signed {file} of CyberTux {version}.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_real_one() {
        let (secret, public) = new_key().unwrap();
        let sums = "abc  CyberTux.zip\n";
        let (s, p) = sign(&secret, "1.2.3", sums).unwrap();
        assert_eq!(p, public);
        check(&public, "1.2.3", sums, &(s.clone() + "\n")).unwrap();
        assert!(check(&public, "1.2.4", sums, &s).is_err(), "another version");
        assert!(check(&public, "1.2.3", "abd  CyberTux.zip\n", &s).is_err(), "another list");
        assert!(check(&public, "1.2.3", sums, "").is_err() && check(&public, "1.2.3", sums, "?").is_err(), "no signature");
        let other = new_key().unwrap();
        assert!(check(&public, "1.2.3", sums, &sign(&other.0, "1.2.3", sums).unwrap().0).is_err(), "another key");
    }

    #[test]
    fn our_key_is_a_key() {
        // A mistake in that file would stop everybody's updates, or leave them unchecked.
        assert_eq!(STANDARD.decode(key().expect("packaging/update-key.pub is empty")).unwrap().len(), 32);
    }
}
