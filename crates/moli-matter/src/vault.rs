//! What the bridge must remember: who it is paired with, its code. All of
//! it opens the house's lamps, so it lives in the encrypted store, never in
//! a file of its own.

use std::collections::BTreeMap;

use moli_runtime::DurableSecrets;
use rs_matter::error::{Error, ErrorCode};
use rs_matter::pairing::{Spake2pVerifierPassword, Spake2pVerifierPasswordRef};
use rs_matter::persist::KvBlobStore;
use rs_matter::{BasicCommData, DevCommData};
use serde::{Deserialize, Serialize};

const IDENTITY: &str = "identity";
const STORE: &str = "store";

/// What an assistant proves it has read on Moli's screen. Each house has its
/// own, renewed when the pairings are forgotten.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    passcode: u32,
    discriminator: u16,
}

impl Identity {
    fn new() -> Self {
        let passcode = loop {
            let n = rand::random_range(1..=99_999_998);
            if !guessable(n) {
                break n;
            }
        };
        Self {
            passcode,
            discriminator: rand::random_range(0..4096),
        }
    }

    pub fn load(vault: &DurableSecrets) -> anyhow::Result<Self> {
        if let Some(known) = vault
            .get(IDENTITY)
            .and_then(|text| serde_json::from_str(&text).ok())
        {
            return Ok(known);
        }
        let new = Self::new();
        vault.set(IDENTITY, &serde_json::to_string(&new)?)?;
        Ok(new)
    }

    pub fn basic(self) -> BasicCommData {
        BasicCommData {
            password: Spake2pVerifierPassword::new_from_ref(Spake2pVerifierPasswordRef::new(
                &self.passcode.to_le_bytes(),
            )),
            discriminator: self.discriminator,
        }
    }

    pub fn comm(self) -> DevCommData<'static> {
        self.basic().into()
    }
}

/// The codes Matter forbids: one digit repeated, and the two sequences.
const fn guessable(n: u32) -> bool {
    n.is_multiple_of(11_111_111) || n == 12_345_678 || n == 87_654_321
}

/// Every pairing is forgotten, and the code that made them.
pub fn forget(vault: &DurableSecrets) -> anyhow::Result<()> {
    vault.set(STORE, "{}")?;
    vault.set(IDENTITY, &serde_json::to_string(&Identity::new())?)?;
    Ok(())
}

/// The library's storage, as one value of the encrypted store.
pub struct VaultStore {
    vault: DurableSecrets,
    blobs: BTreeMap<u16, String>,
}

impl VaultStore {
    /// An unreadable value is an error, not an empty store: a new start
    /// would silently drop the pairings.
    pub fn open(vault: DurableSecrets) -> anyhow::Result<Self> {
        let blobs = match vault.get(STORE) {
            Some(text) => serde_json::from_str(&text)?,
            None => BTreeMap::new(),
        };
        Ok(Self { vault, blobs })
    }

    fn save(&self) -> Result<(), Error> {
        let text = serde_json::to_string(&self.blobs).map_err(|_| ErrorCode::StdIoError)?;
        self.vault.set(STORE, &text).map_err(|error| {
            tracing::error!(%error, "matter: the encrypted store refused a pairing");
            ErrorCode::StdIoError.into()
        })
    }
}

impl KvBlobStore for VaultStore {
    fn load<'a>(&mut self, key: u16, buf: &'a mut [u8]) -> Result<Option<&'a [u8]>, Error> {
        let Some(text) = self.blobs.get(&key) else {
            return Ok(None);
        };
        let bytes = from_hex(text).ok_or(ErrorCode::InvalidData)?;
        let place = buf
            .get_mut(..bytes.len())
            .ok_or(ErrorCode::BufferTooSmall)?;
        place.copy_from_slice(&bytes);
        Ok(Some(place))
    }

    fn store(&mut self, key: u16, data: &[u8], _buf: &mut [u8]) -> Result<(), Error> {
        let text = hex(data);
        if self.blobs.get(&key) == Some(&text) {
            return Ok(());
        }
        self.blobs.insert(key, text);
        self.save()
    }

    fn remove(&mut self, key: u16, _buf: &mut [u8]) -> Result<(), Error> {
        if self.blobs.remove(&key).is_none() {
            return Ok(());
        }
        self.save()
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    text.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_never_one_anybody_would_try() {
        for bad in [11_111_111, 77_777_777, 12_345_678, 87_654_321] {
            assert!(guessable(bad));
        }
        for _ in 0..1000 {
            let identity = Identity::new();
            assert!(!guessable(identity.passcode) && identity.passcode < 99_999_999);
            assert!(identity.discriminator < 4096);
        }
        assert_ne!(Identity::new(), Identity::new());
    }

    #[test]
    fn bytes_go_there_and_back() {
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(from_hex(&hex(&bytes)), Some(bytes));
        assert_eq!(from_hex("zz"), None);
    }
}
