//! Encrypted wallet backup, safe to store in a cloud drive.
//!
//! What Liana needs to recover funds, besides the signing devices' seeds (which never leave the
//! devices and are never backed up here), is the wallet descriptor: without it, the recovery
//! keys alone can't find the coins nor build a recovery transaction.
//!
//! The descriptor is encrypted with BIP138 the same way desktop Liana does it
//! (`export_encrypted_descriptor` in `liana-gui/src/export.rs`): anyone holding one of the
//! wallet's spending keys can decrypt it, nobody else can. The output is byte-compatible with
//! desktop Liana's `.bip138` export, so a friend can restore it with upstream Liana.

use bip138::{descriptor::dpk_to_root_pk, Decrypted, EncryptedBackup};
use liana::descriptors::{bip341_nums, LianaDescriptor};

/// Suggested file name, matching desktop Liana's export.
pub const FILE_EXTENSION: &str = "bip138";

#[derive(Debug)]
pub enum BackupError {
    Encryption(bip138::Error),
    /// The encrypted backup failed one of the checks run after encryption.
    Verification(&'static str),
}

impl std::fmt::Display for BackupError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Encryption(e) => write!(f, "Encryption of the descriptor failed: {e:?}"),
            Self::Verification(msg) => write!(f, "Encrypted backup check failed: {msg}"),
        }
    }
}

impl std::error::Error for BackupError {}

impl From<bip138::Error> for BackupError {
    fn from(e: bip138::Error) -> Self {
        Self::Encryption(e)
    }
}

/// Encrypt the wallet descriptor, then check, as desktop Liana does, that each spending key can
/// decrypt it and that neither the unspendable internal key (Taproot) nor the BIP341 NUMS point
/// can.
pub fn encrypted_descriptor(
    desc: &LianaDescriptor,
    store_common_paths: bool,
) -> Result<Vec<u8>, BackupError> {
    let bytes = EncryptedBackup::new()
        .set_payload(desc.descriptor())?
        .set_store_common_paths(store_common_paths)
        .encrypt()?
        .bytes;

    for key in desc.spendable_keys() {
        let root = dpk_to_root_pk(&key).map_err(|_| BackupError::Verification("key origin"))?;
        let decrypted = EncryptedBackup::new()
            .set_encrypted_payload(&bytes)?
            .set_keys(vec![root])
            .decrypt()
            .map_err(|_| BackupError::Verification("a spending key cannot decrypt"))?;
        match decrypted.as_slice() {
            [Decrypted::Descriptor(d)] if desc.to_string() == d.to_string() => {}
            _ => return Err(BackupError::Verification("decrypted descriptor differs")),
        }
    }

    if let Some(unspendable) = desc.process_unspendable_key() {
        let unspendable = dpk_to_root_pk(&unspendable)
            .map_err(|_| BackupError::Verification("unspendable key origin"))?;
        if EncryptedBackup::new()
            .set_encrypted_payload(&bytes)?
            .set_keys(vec![unspendable])
            .decrypt()
            .is_ok()
        {
            return Err(BackupError::Verification("unspendable key can decrypt"));
        }
    }
    if EncryptedBackup::new()
        .set_encrypted_payload(&bytes)?
        .set_keys(vec![bip341_nums()])
        .decrypt()
        .is_ok()
    {
        return Err(BackupError::Verification("NUMS point can decrypt"));
    }

    Ok(bytes)
}

/// Decrypt a backup with one of the wallet's keys, for a restore.
pub fn decrypt_descriptor(
    bytes: &[u8],
    key: bip138::miniscript::bitcoin::secp256k1::PublicKey,
) -> Result<String, BackupError> {
    let decrypted = EncryptedBackup::new()
        .set_encrypted_payload(bytes)?
        .set_keys(vec![key])
        .decrypt()?;
    match decrypted.as_slice() {
        [Decrypted::Descriptor(d)] => Ok(d.to_string()),
        _ => Err(BackupError::Verification(
            "backup holds no single descriptor",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    // Keys need origin derivation paths for BIP138; this one uses the same key on both paths.
    const DESC: &str = "wsh(or_d(pk([19608592/48'/1'/0'/2']tpubDEjf1AbrUjxnw8jg6Gi12CunPqnCobLP6Ktoy4Hd52pa65d6QRPg5CSkdFrqPDjJ8BAUuMEDVDRQVjtuWWksMqBeZCqyABFucN9ErQq8oVX/<0;1>/*),and_v(v:pkh([19608592/48'/1'/0'/2']tpubDEjf1AbrUjxnw8jg6Gi12CunPqnCobLP6Ktoy4Hd52pa65d6QRPg5CSkdFrqPDjJ8BAUuMEDVDRQVjtuWWksMqBeZCqyABFucN9ErQq8oVX/<2;3>/*),older(52596))))#x6u6lmej";

    #[test]
    fn roundtrip_with_recovery_key() {
        let desc = LianaDescriptor::from_str(DESC).unwrap();
        let bytes = encrypted_descriptor(&desc, true).unwrap();
        // A wallet key alone can restore the descriptor.
        let recovery_key = desc.spendable_keys().pop().unwrap();
        let restored = decrypt_descriptor(&bytes, dpk_to_root_pk(&recovery_key).unwrap()).unwrap();
        assert_eq!(restored, desc.to_string());
        // An unrelated key cannot.
        assert!(decrypt_descriptor(&bytes, bip341_nums()).is_err());
    }
}
