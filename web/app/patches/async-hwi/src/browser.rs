//! Browsers: the devices they can't reach (added to upstream's async-hwi, see Cargo.toml).
//!
//! BitBox02, Coldcard, Jade and Specter are only reached over USB or a serial port. Their types are
//! here so that code naming them compiles in browsers; none has values, so none of it ever runs.

use crate::{AddressScript, DeviceKind, Error, Version, HWI};
use bitcoin::{
    bip32::{DerivationPath, Fingerprint, Xpub},
    psbt::Psbt,
    Network,
};
use std::{convert::Infallible, marker::PhantomData, sync::Arc};

/// A device that doesn't exist in browsers.
macro_rules! no_device {
    ($name:ident) => {
        #[derive(Debug)]
        pub struct $name<T> {
            never: Infallible,
            transport: PhantomData<T>,
        }

        #[async_trait::async_trait]
        impl<T: std::fmt::Debug + Send + Sync> HWI for $name<T> {
            fn device_kind(&self) -> DeviceKind {
                match self.never {}
            }
            async fn get_version(&self) -> Result<Version, Error> {
                match self.never {}
            }
            async fn get_master_fingerprint(&self) -> Result<Fingerprint, Error> {
                match self.never {}
            }
            async fn get_extended_pubkey(&self, _: &DerivationPath) -> Result<Xpub, Error> {
                match self.never {}
            }
            async fn register_wallet(&self, _: &str, _: &str) -> Result<Option<[u8; 32]>, Error> {
                match self.never {}
            }
            async fn is_wallet_registered(&self, _: &str, _: &str) -> Result<bool, Error> {
                match self.never {}
            }
            async fn display_address(&self, _: &AddressScript) -> Result<(), Error> {
                match self.never {}
            }
            async fn sign_tx(&self, _: &mut Psbt) -> Result<(), Error> {
                match self.never {}
            }
        }
    };
}

pub mod bitbox {
    use super::*;

    pub mod api {
        pub mod btc {
            pub use bitcoin::bip32::Fingerprint;
        }
        pub mod runtime {
            #[derive(Debug)]
            pub enum TokioRuntime {}
        }
        pub trait Threading: Send + Sync {}
    }

    #[derive(Debug)]
    pub struct ConfigError(pub String);

    impl std::fmt::Display for ConfigError {
        fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            write!(f, "{}", self.0)
        }
    }
    impl std::error::Error for ConfigError {}

    /// Same fields as bitbox-api's, so that a settings file holding one is kept as is.
    #[derive(Default, Clone, Debug, serde::Serialize, serde::Deserialize)]
    pub struct NoiseConfigData {
        pub app_static_privkey: Option<[u8; 32]>,
        pub device_static_pubkeys: Vec<Vec<u8>>,
    }

    pub trait NoiseConfig: api::Threading {
        fn read_config(&self) -> Result<NoiseConfigData, ConfigError> {
            Ok(NoiseConfigData::default())
        }
        fn store_config(&self, _: &NoiseConfigData) -> Result<(), ConfigError> {
            Ok(())
        }
    }

    #[derive(Debug)]
    pub struct PairingBitbox02<T> {
        never: Infallible,
        runtime: PhantomData<T>,
    }

    impl<T> PairingBitbox02<T> {
        pub async fn wait_confirm(self) -> Result<BitBox02<T>, Error> {
            match self.never {}
        }
    }

    no_device!(BitBox02);

    impl<T> BitBox02<T> {
        pub fn with_network(self, _: Network) -> Self {
            self
        }
        pub fn with_policy(self, _: &str) -> Result<Self, Error> {
            match self.never {}
        }
        pub async fn is_policy_registered(&self, _: &str) -> Result<bool, Error> {
            match self.never {}
        }
    }

    impl<T: std::fmt::Debug + Send + Sync + 'static> From<BitBox02<T>>
        for Arc<dyn HWI + Send + Sync>
    {
        fn from(device: BitBox02<T>) -> Self {
            Arc::new(device)
        }
    }
}

pub mod jade {
    use super::*;

    pub mod api {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum JadeState {
            Locked,
            Temp,
            Ready,
            Unsaved,
            Uninit,
        }
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum JadeNetworks {
            Main,
            Test,
            All,
        }
        #[derive(Debug, Clone)]
        pub struct GetInfoResponse {
            pub jade_version: String,
            pub jade_state: JadeState,
            pub jade_networks: JadeNetworks,
        }
    }

    #[derive(Debug)]
    pub enum SerialTransport {}

    no_device!(Jade);

    impl<T> Jade<T> {
        pub fn with_wallet(self, _: String) -> Self {
            self
        }
        pub async fn get_info(&self) -> Result<api::GetInfoResponse, Error> {
            match self.never {}
        }
        pub async fn auth(&self) -> Result<(), Error> {
            match self.never {}
        }
    }
}

pub mod coldcard {}

pub mod specter {}
