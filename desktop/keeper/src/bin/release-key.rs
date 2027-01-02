//! Signs a release, so that the keeper knows it.
//!
//! - `release-key new FILE` makes a key. The new file gets the private half, and the public one is printed.
//! - `release-key sign HASH PUBLIC` prints the signature for the code with this hash, as `codesign -dvvv` says it. The
//!   private half is in `FERRUS_RELEASE_KEY`, and has to belong to the public one.

#[allow(dead_code)]
#[path = "../../../../src/nano/vault/mach.rs"]
mod mach;

use mach::{Code, SIGNED};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use std::{fs::OpenOptions, io::Write, os::unix::fs::OpenOptionsExt, process::ExitCode};

const PRIVATE_KEY: &str = "FERRUS_RELEASE_KEY";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let result = match arguments[..] {
        ["new", file] => new(file),
        ["sign", hash, public] => sign(hash, public),
        _ => Err("release-key new FILE | release-key sign HASH PUBLIC".into()),
    };
    match result {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}

fn new(file: &str) -> Result<String, String> {
    let private = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
        .map_err(|_| "Cannot make a key".to_owned())?;
    let public = public_half(private.as_ref())?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)
        .and_then(|mut file| writeln!(file, "{}", hex(private.as_ref())))
        .map_err(|error| format!("Cannot write {file}: {error}"))?;
    Ok(public)
}

fn sign(hash: &str, public: &str) -> Result<String, String> {
    let code = from_hex(hash).and_then(|bytes| Code::try_from(bytes).ok());
    let code = code.ok_or("This is not the hash of a program")?;
    let private = std::env::var(PRIVATE_KEY).map_err(|_| format!("{PRIVATE_KEY} is not set"))?;
    let private = from_hex(private.trim()).ok_or(format!("{PRIVATE_KEY} is not a key"))?;
    // The keeper would refuse the release, and nobody would know before the users do.
    if public_half(&private)? != public {
        return Err(format!("{PRIVATE_KEY} does not belong to {public}"));
    }
    Ok(hex(pair(&private)?
        .sign(&[SIGNED, &code].concat())
        .as_ref()))
}

fn public_half(private: &[u8]) -> Result<String, String> {
    Ok(hex(pair(private)?.public_key().as_ref()))
}

fn pair(private: &[u8]) -> Result<Ed25519KeyPair, String> {
    Ed25519KeyPair::from_pkcs8(private).map_err(|_| "This is not a key to sign with".into())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    let bytes = pairs
        .iter()
        .map(|[high, low]| u8::try_from(digit(*high)? * 16 + digit(*low)?).ok());
    bytes.collect::<Option<_>>().filter(|_| rest.is_empty())
}
