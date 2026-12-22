//! Where attachment files live (0036). [`Storage`] is the extension
//! point; [`DiskStorage`] keeps them in a directory that is never served
//! directly: files go out only through a handler that checks access first.
//! Files are named by a random [`StorageKey`], never by their original name.

pub(crate) mod jpeg;
pub(crate) mod sniff;

use std::path::{Path, PathBuf};

use ring::rand::{SecureRandom, SystemRandom};

/// A stored file's name: 32 lowercase hexadecimal digits, random.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StorageKey(String);

impl StorageKey {
    /// A new random key.
    ///
    /// # Errors
    ///
    /// Returns an error if the system's random generator fails.
    pub fn generate() -> anyhow::Result<Self> {
        let mut bytes = [0_u8; 16];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| anyhow::anyhow!("random generator unavailable"))?;
        Ok(Self(
            bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
        ))
    }

    /// A key read back from the database; anything but 32 lowercase
    /// hexadecimal digits is refused, so a key can never name another path.
    pub fn parse(text: &str) -> Option<Self> {
        let well_formed = text.len() == 32
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        well_formed.then(|| Self(text.to_owned()))
    }

    /// The key as stored in `stored_files.storage_key`.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Stores, reads and deletes files by key.
pub trait Storage: Send + Sync + 'static {
    /// Stores `bytes` under `key`, replacing nothing: a key is used once.
    fn put(
        &self,
        key: &StorageKey,
        bytes: &[u8],
    ) -> impl Future<Output = anyhow::Result<()>> + Send;

    /// The bytes stored under `key`.
    fn get(&self, key: &StorageKey) -> impl Future<Output = anyhow::Result<Vec<u8>>> + Send;

    /// Deletes what is stored under `key`; deleting a missing key is not an
    /// error, so a retried deletion succeeds.
    fn delete(&self, key: &StorageKey) -> impl Future<Output = anyhow::Result<()>> + Send;
}

/// Files in a directory, spread over 256 subdirectories by the key's first
/// two digits.
#[derive(Debug, Clone)]
pub struct DiskStorage {
    root: PathBuf,
}

impl DiskStorage {
    /// Storage under `root`, created when the first file is stored.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn path_of(&self, key: &StorageKey) -> PathBuf {
        self.root.join(&key.0[..2]).join(&key.0)
    }
}

impl Storage for DiskStorage {
    async fn put(&self, key: &StorageKey, bytes: &[u8]) -> anyhow::Result<()> {
        let path = self.path_of(key);
        let directory = path.parent().unwrap_or(Path::new("."));
        tokio::fs::create_dir_all(directory).await?;
        // Written under a temporary name, then renamed: a reader never sees
        // half a file.
        let partial = path.with_extension("partial");
        tokio::fs::write(&partial, bytes).await?;
        tokio::fs::rename(&partial, &path).await?;
        Ok(())
    }

    async fn get(&self, key: &StorageKey) -> anyhow::Result<Vec<u8>> {
        Ok(tokio::fs::read(self.path_of(key)).await?)
    }

    async fn delete(&self, key: &StorageKey) -> anyhow::Result<()> {
        match tokio::fs::remove_file(self.path_of(key)).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

/// What every [`Storage`] must do; each implementation's tests call it.
#[cfg(test)]
pub(crate) async fn trait_contract(storage: &impl Storage) {
    let key = StorageKey::generate().unwrap();
    storage.put(&key, b"first file").await.unwrap();
    assert_eq!(storage.get(&key).await.unwrap(), b"first file");

    let other = StorageKey::generate().unwrap();
    assert!(
        storage.get(&other).await.is_err(),
        "a missing key is an error"
    );
    storage.put(&other, b"second").await.unwrap();
    assert_eq!(
        storage.get(&key).await.unwrap(),
        b"first file",
        "keys stay apart"
    );

    storage.delete(&key).await.unwrap();
    assert!(storage.get(&key).await.is_err(), "deleted");
    storage.delete(&key).await.unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn disk_storage_keeps_the_contract() {
        let root = std::env::temp_dir().join(format!(
            "common-act-storage-{}",
            StorageKey::generate().unwrap().as_str()
        ));
        trait_contract(&DiskStorage::new(&root)).await;
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_key_never_names_another_path() {
        assert!(StorageKey::parse("0123456789abcdef0123456789abcdef").is_some());
        assert!(StorageKey::parse("../../etc/passwd").is_none());
        assert!(StorageKey::parse("0123456789ABCDEF0123456789ABCDEF").is_none());
        assert!(StorageKey::parse("abc").is_none());
    }
}
