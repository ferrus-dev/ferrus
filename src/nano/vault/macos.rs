//! The Keychain. It gives the key to the program that made it, and asks the user before any other gets it.

use anyhow::Result;
use security_framework::passwords::{get_generic_password, set_generic_password};

pub(super) const NAME: &str = "the Keychain";
const SERVICE: &str = "Ferrus";
const ACCOUNT: &str = "Key of the project settings";
const NOT_FOUND: i32 = -25300;

pub(super) fn read() -> Result<Option<Vec<u8>>> {
    match get_generic_password(SERVICE, ACCOUNT) {
        Ok(key) => Ok(Some(key)),
        Err(error) if error.code() == NOT_FOUND => Ok(None),
        Err(error) => Err(problem(error)),
    }
}

pub(super) fn write(key: &[u8]) -> Result<()> {
    set_generic_password(SERVICE, ACCOUNT, key).map_err(problem)
}

fn problem(error: security_framework::base::Error) -> anyhow::Error {
    let why = error
        .message()
        .unwrap_or_else(|| format!("error {}", error.code()));
    anyhow::anyhow!("The Keychain did not give Ferrus its key: {why}")
}
