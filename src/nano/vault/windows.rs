//! The Credential Manager. Windows encrypts what it has with the password of the user, and gives it to any program
//! that the user runs.

use anyhow::Result;
use std::{io, ptr, slice};
use windows_sys::Win32::{
    Foundation::ERROR_NOT_FOUND,
    Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
    },
};

pub(super) const NAME: &str = "the Credential Manager";
const TARGET: &str = "Ferrus: key of the project settings";
const USER: &str = "Ferrus";

/// Whether this session has one. A service, and a sign-in over the network, may have none.
pub(super) fn is_there() -> bool {
    read().is_ok()
}

pub(super) fn read() -> Result<Option<Vec<u8>>> {
    let target = wide(TARGET);
    let mut found: *mut CREDENTIALW = ptr::null_mut();
    // SAFETY: the name ends with a zero, and `found` can take the pointer.
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) } == 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(code) if code == ERROR_NOT_FOUND as i32 => Ok(None),
            _ => Err(problem(error)),
        };
    }

    // SAFETY: the call succeeded, so `found` is a credential until it is freed, and its size is that of its data.
    let key = unsafe {
        let credential = &*found;
        let key = match credential.CredentialBlobSize {
            0 => Vec::new(),
            size => slice::from_raw_parts(credential.CredentialBlob, size as usize).to_vec(),
        };
        CredFree(found.cast());
        key
    };
    Ok(Some(key))
}

pub(super) fn write(key: &[u8]) -> Result<()> {
    let (mut target, mut user, mut key) = (wide(TARGET), wide(USER), key.to_vec());
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        UserName: user.as_mut_ptr(),
        CredentialBlobSize: u32::try_from(key.len())?,
        CredentialBlob: key.as_mut_ptr(),
        // On this computer only: it does not move with the profile of the user.
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // SAFETY: the texts end with a zero, and everything that the credential points to outlives the call.
    if unsafe { CredWriteW(&credential, 0) } == 0 {
        return Err(problem(io::Error::last_os_error()));
    }
    Ok(())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn problem(error: io::Error) -> anyhow::Error {
    anyhow::anyhow!("The Credential Manager did not give Ferrus its key: {error}")
}
