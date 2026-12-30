//! Files that only Ferrus reads back: the providers of a project, with their addresses and keys.
//!
//! Each file is encrypted with one key of this computer, which the keyring of the system has: the Keychain on
//! macOS, the Secret Service on Linux, and the Credential Manager on Windows. Where there is none, an owner-only
//! file has the key. That protects a copy of the data in another place, but not from programs of the same user.

use super::private;
use anyhow::{Context, Result, ensure};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
#[cfg_attr(target_os = "macos", path = "vault/macos.rs")]
#[cfg_attr(target_os = "linux", path = "vault/linux.rs")]
#[cfg_attr(windows, path = "vault/windows.rs")]
#[cfg_attr(test, allow(dead_code))]
mod keyring;

/// An owner-only file that has the key in place of the keyring. For tests, and for a computer
/// without a user who can answer it.
const KEY_FILE_ENV: &str = "FERRUS_VAULT_KEY_FILE";
/// Says that the keyring has the key. Without it, a session that cannot reach the keyring would make another
/// key, which opens nothing that is there.
#[cfg(any(target_os = "linux", windows))]
const IN_KEYRING: &str = "vault.keyring";
const MAGIC: &[u8] = b"ferrus sealed 1\n";
const KEY_BYTES: usize = 32;
const FILE_BYTES: u64 = 4 * 1024 * 1024;

type Key = [u8; KEY_BYTES];

/// The key, once this process has it. Asking again could ask the user again.
static KEY: Mutex<Option<Key>> = Mutex::new(None);

/// Whether a file can be opened now without asking the user.
pub(crate) fn is_ready() -> bool {
    KEY.try_lock().is_ok_and(|key| key.is_some())
}

/// What a file has, or `None` if there is none.
pub(crate) fn open(path: &Path) -> Result<Option<Vec<u8>>> {
    if !path.try_exists()? {
        return Ok(None);
    }

    let mut sealed = Vec::new();
    private::read_only_file(path)
        .with_context(|| format!("{} must be readable only by you", path.display()))?
        .take(FILE_BYTES)
        .read_to_end(&mut sealed)
        .with_context(|| format!("Cannot read {}", path.display()))?;
    let key = key(false)?;
    let bound = binding(path)?;
    unseal(&key, &bound, sealed).map(Some)
}

/// Replace a file as a whole.
pub(crate) fn save(path: &Path, plain: &[u8]) -> Result<()> {
    let sealed = seal(&key(true)?, &binding(path)?, plain)?;
    private::replace(path, &sealed)
}

/// A file belongs to its place: a copy in the folder of another project does not open.
fn binding(path: &Path) -> Result<String> {
    let name = |path: Option<&Path>| path?.file_name()?.to_str().map(str::to_owned);
    let folder = name(path.parent()).context("The folder of the project has no name")?;
    let file = name(Some(path)).context("The file has no name")?;
    Ok(format!("ferrus\n{folder}\n{file}"))
}

fn cipher(key: &Key) -> Result<LessSafeKey> {
    UnboundKey::new(&AES_256_GCM, key)
        .map(LessSafeKey::new)
        .map_err(|_| anyhow::anyhow!("The key of Ferrus is not valid"))
}

fn seal(key: &Key, bound: &str, plain: &[u8]) -> Result<Vec<u8>> {
    let failed = |_| anyhow::anyhow!("Cannot encrypt the file");
    let mut nonce = [0; NONCE_LEN];
    SystemRandom::new().fill(&mut nonce).map_err(failed)?;
    let mut text = plain.to_vec();
    cipher(key)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(bound.as_bytes()),
            &mut text,
        )
        .map_err(failed)?;
    Ok([MAGIC, &nonce, &text].concat())
}

fn unseal(key: &Key, bound: &str, sealed: Vec<u8>) -> Result<Vec<u8>> {
    const UNREADABLE: &str = "It was changed, or the key it was encrypted with is gone";
    let rest = sealed.strip_prefix(MAGIC).context(UNREADABLE)?;
    let (nonce, text) = rest.split_first_chunk::<NONCE_LEN>().context(UNREADABLE)?;
    let mut text = text.to_vec();
    let plain = cipher(key)?
        .open_in_place(
            Nonce::assume_unique_for_key(*nonce),
            Aad::from(bound.as_bytes()),
            &mut text,
        )
        .map_err(|_| anyhow::anyhow!(UNREADABLE))?
        .len();
    text.truncate(plain);
    Ok(text)
}

fn key(may_create: bool) -> Result<Key> {
    // Whoever comes while the user is asked waits for the same answer.
    let mut known = KEY.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(key) = *known {
        return Ok(key);
    }

    let place = Place::of_this_process()?;
    let key = match place.read()? {
        Some(key) => key,
        None => {
            ensure!(
                may_create,
                "The key of the settings is gone from {}",
                place.name()
            );
            place.create()?
        }
    };
    *known = Some(key);
    Ok(key)
}

/// Where the key is.
enum Place {
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    Keyring,
    File(PathBuf),
    /// No test asks the keyring of whoever runs it.
    #[cfg(test)]
    Fixed,
}

impl Place {
    fn of_this_process() -> Result<Self> {
        #[cfg(test)]
        return Ok(Self::Fixed);
        #[cfg(not(test))]
        {
            if let Some(path) = std::env::var_os(KEY_FILE_ENV).map(PathBuf::from) {
                ensure!(
                    path.is_absolute(),
                    "{KEY_FILE_ENV} must be an absolute path"
                );
                return Ok(Self::File(path));
            }
            #[cfg(target_os = "macos")]
            return Ok(Self::Keyring);
            #[cfg(not(target_os = "macos"))]
            Self::in_folder(&crate::project::global_dir()?)
        }
    }

    /// The key stays where it was made.
    #[cfg(not(target_os = "macos"))]
    #[cfg_attr(test, allow(dead_code))]
    fn in_folder(folder: &Path) -> Result<Self> {
        let file = folder.join("vault.key");
        #[cfg(any(target_os = "linux", windows))]
        if !file.try_exists()? && (folder.join(IN_KEYRING).try_exists()? || keyring::is_there()) {
            return Ok(Self::Keyring);
        }
        Ok(Self::File(file))
    }

    fn name(&self) -> String {
        match self {
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            Self::Keyring => keyring::NAME.into(),
            Self::File(path) => path.display().to_string(),
            #[cfg(test)]
            Self::Fixed => "the test".into(),
        }
    }

    fn read(&self) -> Result<Option<Key>> {
        let bytes = match self {
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            Self::Keyring => match keyring::read()? {
                Some(bytes) => bytes,
                None => return Ok(None),
            },
            Self::File(path) => {
                if !path.try_exists()? {
                    return Ok(None);
                }
                let mut bytes = Vec::new();
                private::read_only_file(path)
                    .with_context(|| format!("{} must be readable only by you", path.display()))?
                    .take(KEY_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)?;
                bytes
            }
            #[cfg(test)]
            Self::Fixed => vec![7; KEY_BYTES],
        };
        let key = Key::try_from(bytes);
        key.map(Some)
            .map_err(|_| anyhow::anyhow!("The key in {} is not one of Ferrus", self.name()))
    }

    /// Make a key, unless another process has done so in the meantime.
    fn create(&self) -> Result<Key> {
        let mut key = [0; KEY_BYTES];
        SystemRandom::new()
            .fill(&mut key)
            .map_err(|_| anyhow::anyhow!("Cannot make a key"))?;
        match self {
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            Self::Keyring => {
                let folder = crate::project::global_dir()?;
                std::fs::create_dir_all(&folder)?;
                // The keyring replaces a key that is there already, and with it every file would be lost.
                let lock = std::fs::File::create(folder.join("vault.lock"))?;
                lock.lock()?;
                if let Some(other) = self.read()? {
                    return Ok(other);
                }
                keyring::write(&key)?;
                #[cfg(any(target_os = "linux", windows))]
                std::fs::File::create(folder.join(IN_KEYRING))?;
            }
            Self::File(path) => {
                if let Some(folder) = path.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                // It must not exist yet.
                match private::file(path, true) {
                    Ok(mut file) => {
                        std::io::Write::write_all(&mut file, &key)?;
                        file.sync_all()?;
                    }
                    Err(error) => return self.read()?.ok_or(error),
                }
            }
            #[cfg(test)]
            Self::Fixed => {}
        }
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_opens_only_with_its_key_and_in_its_place() {
        let (key, other) = ([1; KEY_BYTES], [2; KEY_BYTES]);
        let sealed = seal(&key, "a", b"fixture-secret").unwrap();
        assert!(!sealed.windows(14).any(|part| part == b"fixture-secret"));
        assert_ne!(sealed, seal(&key, "a", b"fixture-secret").unwrap());
        assert_eq!(
            unseal(&key, "a", sealed.clone()).unwrap(),
            b"fixture-secret"
        );
        assert!(unseal(&other, "a", sealed.clone()).is_err());
        assert!(unseal(&key, "b", sealed.clone()).is_err());
        for changed in [0, MAGIC.len(), sealed.len() - 1] {
            let mut broken = sealed.clone();
            broken[changed] ^= 1;
            assert!(unseal(&key, "a", broken).is_err());
        }
        assert!(unseal(&key, "a", MAGIC.to_vec()).is_err());
    }

    #[test]
    fn a_saved_file_is_private_and_belongs_to_its_project() {
        let directory = tempfile::tempdir().unwrap();
        let [one, two] = ["one", "two"].map(|project| {
            let folder = directory.path().join(project);
            std::fs::create_dir(&folder).unwrap();
            folder.join("models.sealed")
        });
        assert_eq!(open(&one).unwrap(), None);
        save(&one, b"first").unwrap();
        save(&one, b"second").unwrap();
        assert_eq!(open(&one).unwrap().unwrap(), b"second");
        private::read_only_file(&one).unwrap();
        std::fs::copy(&one, &two).unwrap();
        assert!(open(&two).is_err());
    }

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn the_key_stays_where_it_was_made() {
        let directory = tempfile::tempdir().unwrap();
        let place = || Place::in_folder(directory.path()).unwrap();
        // A session that cannot reach the keyring must not make another key.
        std::fs::write(directory.path().join(IN_KEYRING), "").unwrap();
        assert!(matches!(place(), Place::Keyring));
        // A key from before there was a keyring opens what is there.
        std::fs::write(directory.path().join("vault.key"), "").unwrap();
        assert!(matches!(place(), Place::File(_)));
    }

    #[test]
    fn the_key_in_a_file_is_made_once() {
        let directory = tempfile::tempdir().unwrap();
        let place = Place::File(directory.path().join("new/vault.key"));
        assert_eq!(place.read().unwrap(), None);
        let key = place.create().unwrap();
        assert_eq!(place.read().unwrap(), Some(key));
        // Another process was faster.
        assert_eq!(place.create().unwrap(), key);
        let short = Place::File(directory.path().join("short"));
        let Place::File(path) = &short else { return };
        private::replace(path, b"short").unwrap();
        assert!(short.read().is_err());
    }
}
