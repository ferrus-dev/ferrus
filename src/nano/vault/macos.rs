//! The Keychain. It gives the key to the program that made it, and asks the user before any other gets it.
//!
//! It knows a release of Ferrus by the hash of its code, so that the next release is another program. A release
//! therefore leaves the key to the keeper, which stays the same. Any other build asks the Keychain itself, and the
//! user has to allow each one.

#[path = "keeper.rs"]
mod keeper;
// The other half of it is for the keeper.
#[allow(dead_code)]
#[path = "mach.rs"]
mod mach;

use anyhow::{Context, Result};
use mach::{Answer, DONE, KEY_BYTES, READ, REFUSED, Request, SIGNATURE_BYTES, WRITE};
use security_framework::{
    base::Error,
    passwords::{get_generic_password, set_generic_password},
};
use std::{fs::File, path::PathBuf};

pub(super) const NAME: &str = "the Keychain";
const SERVICE: &str = "Ferrus";
const ACCOUNT: &str = "Key of the project settings";
const NOT_FOUND: i32 = -25300;

pub(super) fn read() -> Result<Option<Vec<u8>>> {
    if let Some(answer) = Release::of_this_process().and_then(|release| release.ask(READ, None)) {
        return match answer.status {
            DONE => Ok(Some(answer.key.to_vec())),
            NOT_FOUND => Ok(None),
            status => Err(problem(Error::from_code(status))),
        };
    }

    match get_generic_password(SERVICE, ACCOUNT) {
        Ok(key) => Ok(Some(key)),
        Err(error) if error.code() == NOT_FOUND => Ok(None),
        Err(error) => Err(problem(error)),
    }
}

pub(super) fn write(key: &[u8; KEY_BYTES]) -> Result<()> {
    let release = Release::of_this_process();
    if let Some(answer) = release.and_then(|release| release.ask(WRITE, Some(key))) {
        return match answer.status {
            DONE if answer.key == *key => Ok(()),
            DONE => Err(anyhow::anyhow!("{NAME} has another key of Ferrus")),
            status => Err(problem(Error::from_code(status))),
        };
    }

    set_generic_password(SERVICE, ACCOUNT, key).map_err(problem)
}

/// What a release has next to `ferrus`.
struct Release {
    keeper: PathBuf,
    /// By it the keeper knows this program.
    signature: [u8; SIGNATURE_BYTES],
}

impl Release {
    fn of_this_process() -> Option<Self> {
        let program = std::env::current_exe().ok()?.canonicalize().ok()?;
        let folder = program.parent()?;
        let keeper = folder.join("ferrus-keeper");
        let text = std::fs::read(folder.parent()?.join("Resources/ferrus.sig")).ok()?;
        let signature = signature(&text)?;
        keeper.is_file().then_some(Self { keeper, signature })
    }

    /// `None` if the keeper does not serve this program. The Keychain can still be asked without it.
    fn ask(&self, action: u32, key: Option<&[u8; KEY_BYTES]>) -> Option<Answer> {
        let request = Request {
            action,
            signature: self.signature,
            key: key.copied().unwrap_or_default(),
        };
        let asked = only_one_at_a_time()
            .and_then(|_lock| Ok(keeper::ask(&self.keeper, &request)?))
            .context("The keeper of the key gave no answer");
        match asked {
            Ok(answer) if answer.status == REFUSED => {
                tracing::warn!("The keeper of the key does not know this build of Ferrus");
                None
            }
            Ok(answer) => Some(answer),
            Err(error) => {
                tracing::warn!(?error, "Asking the Keychain without the keeper");
                None
            }
        }
    }
}

/// Each open project has a process, and macOS would ask the user for every one that waits. The answer to the first
/// question is good for the others.
fn only_one_at_a_time() -> Result<File> {
    let folder = crate::project::global_dir()?;
    std::fs::create_dir_all(&folder)?;
    let lock = File::create(folder.join("keeper.lock"))?;
    lock.lock()?;
    Ok(lock)
}

fn signature(text: &[u8]) -> Option<[u8; SIGNATURE_BYTES]> {
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let (pairs, rest) = text.trim_ascii().as_chunks::<2>();
    let bytes = pairs
        .iter()
        .map(|[high, low]| u8::try_from(digit(*high)? * 16 + digit(*low)?).ok());
    let bytes: Option<Vec<u8>> = bytes.collect();
    bytes.filter(|_| rest.is_empty())?.try_into().ok()
}

fn problem(error: Error) -> anyhow::Error {
    let why = error
        .message()
        .unwrap_or_else(|| format!("error {}", error.code()));
    anyhow::anyhow!("The Keychain did not give Ferrus its key: {why}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_is_the_whole_file() {
        let text = "0aF1".repeat(SIGNATURE_BYTES / 2);
        let expected = [0x0a, 0xf1].repeat(SIGNATURE_BYTES / 2);
        assert_eq!(
            signature(format!("{text}\n").as_bytes()).unwrap()[..],
            expected
        );
        for wrong in ["", &text[2..], &text[1..], &text.replace('F', "g")] {
            assert!(signature(wrong.as_bytes()).is_none(), "{wrong}");
        }
        assert!(signature(format!("{text}00").as_bytes()).is_none());
    }

    #[test]
    fn a_build_without_the_keeper_asks_by_itself() {
        assert!(Release::of_this_process().is_none());
    }
}
