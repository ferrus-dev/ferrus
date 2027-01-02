//! Keeps the key of the project settings in the Keychain, and gives it to the `ferrus` of a release only.
//!
//! macOS knows a program without a certificate of Apple by the hash of its code, and asks the user before another one
//! may read an item. Each release of Ferrus is another program to it. This one is the same file in each release, so
//! the user answers once. In return it has to find out by itself who asks: a release has the signature of Ferrus over
//! the hash of its code, and the kernel says which code has sent the question.
//!
//! A change here makes another program of it, and the user is asked again. So it does nothing else.

// The other half of it is for the one that asks.
#[allow(dead_code)]
#[path = "../../../src/nano/vault/mach.rs"]
mod mach;

use mach::{Answer, Asker, DONE, Desk, KEY_BYTES, READ, REFUSED, Request, SIGNED, WRITE};
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::{ED25519, UnparsedPublicKey},
};
use security_framework::{
    base::Error,
    passwords::{get_generic_password, set_generic_password},
};
use std::{
    ffi::CString,
    io::{self, Write},
    process::ExitCode,
};

const SERVICE: &str = "Ferrus";
const ACCOUNT: &str = "Key of the project settings";
/// What the Keychain says of an item that is not there, of one that is, and of a key with another length.
const NOT_FOUND: i32 = -25300;
const IS_THERE: i32 = -25299;
const NOT_A_KEY: i32 = -26275;

/// The public half of the key that signs the releases.
const RELEASE_KEY: [u8; 32] = from_hex(env!(
    "FERRUS_RELEASE_PUBLIC_KEY",
    "build the keeper with desktop/keeper/build.sh"
));

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Answer one question.
fn run() -> io::Result<()> {
    let mut number = [0; 8];
    SystemRandom::new()
        .fill(&mut number)
        .map_err(|_| io::Error::other("no random number"))?;
    let name = format!("dev.ferrus.keeper.{:016x}", u64::from_ne_bytes(number));
    let desk = Desk::named(&CString::new(name.as_str())?)?;
    writeln!(io::stdout(), "{name}")?;

    // Whoever has started this may have ended since.
    end_in(10);
    let (request, asker) = desk.next()?;
    // The user may take longer than that.
    end_in(0);
    let answer = match is_release(&asker, &request) {
        true => serve(&request),
        false => of(REFUSED),
    };
    asker.answer(&answer)
}

fn is_release(asker: &Asker, request: &Request) -> bool {
    asker.code().is_some_and(|code| {
        UnparsedPublicKey::new(&ED25519, RELEASE_KEY)
            .verify(&[SIGNED, &code].concat(), &request.signature)
            .is_ok()
    })
}

fn serve(request: &Request) -> Answer {
    match request.action {
        READ => read(),
        // Files are sealed with the key that is there. Without it they are lost.
        WRITE => match read().status {
            NOT_FOUND => match set_generic_password(SERVICE, ACCOUNT, &request.key) {
                Ok(()) => read(),
                Err(error) => of(error.code()),
            },
            DONE => of(IS_THERE),
            status => of(status),
        },
        _ => of(REFUSED),
    }
}

fn read() -> Answer {
    let key = get_generic_password(SERVICE, ACCOUNT).map(<[u8; KEY_BYTES]>::try_from);
    match key {
        Ok(Ok(key)) => Answer { status: DONE, key },
        Ok(Err(_)) => of(NOT_A_KEY),
        Err(error) => of(code(error)),
    }
}

/// Zero would say that there is a key.
fn code(error: Error) -> i32 {
    match error.code() {
        DONE => NOT_A_KEY,
        code => code,
    }
}

fn of(status: i32) -> Answer {
    let key = [0; KEY_BYTES];
    Answer { status, key }
}

/// Have macOS end this process after so many seconds, or never.
fn end_in(seconds: u32) {
    unsafe extern "C" {
        fn alarm(seconds: u32) -> u32;
    }
    // SAFETY: the call takes and keeps nothing of ours.
    unsafe { alarm(seconds) };
}

/// Done by the compiler, which refuses a key that is not one.
const fn from_hex(text: &str) -> [u8; 32] {
    const fn digit(byte: u8) -> u8 {
        match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            _ => u8::MAX,
        }
    }

    let text = text.as_bytes();
    assert!(text.len() == 64, "the key has another length");
    let mut bytes = [0; 32];
    let mut at = 0;
    while at < bytes.len() {
        bytes[at] = digit(text[2 * at]) * 16 + digit(text[2 * at + 1]);
        at += 1;
    }
    bytes
}
