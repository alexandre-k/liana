//! Signing a Liana PSBT with a Ledger, through Ledger's own Bitcoin client.
//!
//! This mirrors what desktop Liana does through `async-hwi` (`async_hwi::ledger::Ledger`, used
//! by `liana-gui/src/hw.rs` and `liana-gui/src/app/state/psbt.rs`): the wallet descriptor is
//! turned into a Ledger wallet policy, registered once on the device (which returns an HMAC to
//! keep), then given with the HMAC for each signature. The device protocol is entirely in
//! `ledger_bitcoin_client`.

use ledger_bitcoin_client::{
    async_client::{BitcoinClient, Transport},
    error::BitcoinClientError,
    psbt::PartialSignature,
    wallet::Version as WalletVersion,
    SignPsbtYieldedObject, WalletPolicy, WalletPubKey,
};
use liana::{
    descriptors::LianaDescriptor,
    miniscript::bitcoin::{bip32::Fingerprint, psbt::Psbt},
};
use std::{fmt::Debug, str::FromStr};

#[derive(Debug)]
pub enum SignerError<E: Debug> {
    Device(BitcoinClientError<E>),
    /// The descriptor could not be turned into a Ledger wallet policy.
    Policy,
    /// The device returned a signature for an input the PSBT doesn't have.
    UnknownInput(usize),
}

impl<E: Debug> From<BitcoinClientError<E>> for SignerError<E> {
    fn from(e: BitcoinClientError<E>) -> Self {
        Self::Device(e)
    }
}

/// Split a descriptor into a Ledger descriptor template (`@0`, `@1`, ...) and its keys.
/// Same logic as `async_hwi::utils::extract_keys_and_template` (async-hwi 0.0.35).
pub fn extract_keys_and_template<T: FromStr>(policy: &str) -> Option<(String, Vec<T>)> {
    let re = regex::Regex::new(r"((\[.+?\])?[xyYzZtuUvV]pub[1-9A-HJ-NP-Za-km-z]{79,108})")
        .expect("valid regex");
    let mut descriptor_template = policy.to_string();
    let mut pubkeys_str: Vec<&str> = Vec::new();
    for capture in re.find_iter(policy) {
        if !pubkeys_str.contains(&capture.as_str()) {
            pubkeys_str.push(capture.as_str());
        }
    }
    let mut pubkeys: Vec<T> = Vec::new();
    for (i, key_str) in pubkeys_str.iter().enumerate() {
        descriptor_template = descriptor_template.replace(key_str, &format!("@{i}"));
        pubkeys.push(T::from_str(key_str).ok()?);
    }
    // Do not include the checksum in the descriptor template.
    match descriptor_template.rsplit_once('#') {
        Some((template, _checksum)) => Some((template.to_string(), pubkeys)),
        None => Some((descriptor_template, pubkeys)),
    }
}

/// The Ledger wallet policy for a Liana wallet, as desktop Liana registers it: the wallet's name
/// and its full multipath descriptor.
pub fn wallet_policy(name: &str, desc: &LianaDescriptor) -> Option<WalletPolicy> {
    let (template, keys) = extract_keys_and_template::<WalletPubKey>(&desc.to_string())?;
    Some(WalletPolicy::new(
        name.to_string(),
        WalletVersion::V2,
        template,
        keys,
    ))
}

/// Put the signatures returned by the device in the PSBT. Same as `async-hwi`'s
/// `Ledger::sign_tx`.
pub fn apply_signatures<E: Debug>(
    psbt: &mut Psbt,
    yielded: Vec<(usize, SignPsbtYieldedObject)>,
) -> Result<(), SignerError<E>> {
    for (i, obj) in yielded {
        let input = psbt.inputs.get_mut(i).ok_or(SignerError::UnknownInput(i))?;
        // Ignore MuSig2 and unknown payloads.
        if let SignPsbtYieldedObject::Partial(sig) = obj {
            match sig {
                PartialSignature::Sig(key, sig) => {
                    input.partial_sigs.insert(key, sig);
                }
                PartialSignature::TapScriptSig(key, Some(tapleaf_hash), sig) => {
                    input.tap_script_sigs.insert((key, tapleaf_hash), sig);
                }
                PartialSignature::TapScriptSig(_, None, sig) => {
                    input.tap_key_sig = Some(sig);
                }
            }
        }
    }
    Ok(())
}

/// A Ledger running the Bitcoin app, over any transport.
pub struct LedgerSigner<T: Transport> {
    client: BitcoinClient<T>,
}

impl<T: Transport> LedgerSigner<T> {
    pub fn new(transport: T) -> Self {
        LedgerSigner {
            client: BitcoinClient::new(transport),
        }
    }

    pub async fn master_fingerprint(&self) -> Result<Fingerprint, SignerError<T::Error>> {
        Ok(self.client.get_master_fingerprint().await?)
    }

    /// Register the wallet on the device. The user confirms the policy on the device screen.
    /// Returns the HMAC to store and pass to [`LedgerSigner::sign`].
    pub async fn register(
        &self,
        name: &str,
        desc: &LianaDescriptor,
    ) -> Result<[u8; 32], SignerError<T::Error>> {
        let policy = wallet_policy(name, desc).ok_or(SignerError::Policy)?;
        let (_id, hmac) = self.client.register_wallet(&policy).await?;
        Ok(hmac)
    }

    /// Show a wallet address on the device screen, so the user can check it.
    pub async fn display_address(
        &self,
        name: &str,
        desc: &LianaDescriptor,
        hmac: &[u8; 32],
        change: bool,
        index: u32,
    ) -> Result<(), SignerError<T::Error>> {
        let policy = wallet_policy(name, desc).ok_or(SignerError::Policy)?;
        self.client
            .get_wallet_address(&policy, Some(hmac), change, index, true)
            .await?;
        Ok(())
    }

    /// Sign the PSBT created by upstream `lianad`. The signed PSBT goes back to `update_spend`.
    pub async fn sign(
        &self,
        psbt: &mut Psbt,
        name: &str,
        desc: &LianaDescriptor,
        hmac: &[u8; 32],
    ) -> Result<(), SignerError<T::Error>> {
        let policy = wallet_policy(name, desc).ok_or(SignerError::Policy)?;
        let yielded = self.client.sign_psbt(psbt, &policy, Some(hmac)).await?;
        apply_signatures(psbt, yielded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_bitcoin_client::apdu::{APDUCommand, StatusWord};

    // A Liana descriptor with one key on both paths (taken from upstream's tests).
    const DESC: &str = "wsh(or_d(pk([19608592/48'/1'/0'/2']tpubDEjf1AbrUjxnw8jg6Gi12CunPqnCobLP6Ktoy4Hd52pa65d6QRPg5CSkdFrqPDjJ8BAUuMEDVDRQVjtuWWksMqBeZCqyABFucN9ErQq8oVX/<0;1>/*),and_v(v:pkh([19608592/48'/1'/0'/2']tpubDEjf1AbrUjxnw8jg6Gi12CunPqnCobLP6Ktoy4Hd52pa65d6QRPg5CSkdFrqPDjJ8BAUuMEDVDRQVjtuWWksMqBeZCqyABFucN9ErQq8oVX/<2;3>/*),older(52596))))#x6u6lmej";

    #[test]
    fn liana_descriptor_to_ledger_policy() {
        let desc = LianaDescriptor::from_str(DESC).unwrap();
        let (template, keys) =
            extract_keys_and_template::<WalletPubKey>(&desc.to_string()).unwrap();
        assert_eq!(
            template,
            "wsh(or_d(pk(@0/<0;1>/*),and_v(v:pkh(@0/<2;3>/*),older(52596))))"
        );
        assert_eq!(keys.len(), 1);
        assert!(wallet_policy("Friend's wallet", &desc).is_some());
    }

    /// A device that answers every command with the same status word, to drive the client.
    struct Refusing;

    #[async_trait::async_trait]
    impl Transport for Refusing {
        type Error = ();
        async fn exchange(&self, _cmd: &APDUCommand) -> Result<(StatusWord, Vec<u8>), ()> {
            Ok((StatusWord::Deny, Vec::new()))
        }
    }

    #[test]
    fn device_refusal_is_an_error() {
        let signer = LedgerSigner::new(Refusing);
        let desc = LianaDescriptor::from_str(DESC).unwrap();
        let res = futures::executor::block_on(signer.register("w", &desc));
        assert!(matches!(res, Err(SignerError::Device(_))));
    }
}
