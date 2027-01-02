//! Asks a keeper, for `test.sh`. Signed as a release it stands for `ferrus`, and otherwise for any other program.
//!
//! - `ask KEEPER SIGNATURE read`
//! - `ask KEEPER SIGNATURE write KEY`
//! - `ask KEEPER SIGNATURE swap KEY PROGRAM` asks to write, and becomes the other program before the keeper can look
//!   who it was.

#[path = "../../../src/nano/vault/keeper.rs"]
mod keeper;
#[allow(dead_code)]
#[path = "../../../src/nano/vault/mach.rs"]
mod mach;

use mach::{KEY_BYTES, READ, Request, SIGNATURE_BYTES, WRITE};
use std::{
    error::Error,
    ffi::CString,
    io::{BufRead, BufReader},
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    thread::{sleep, spawn},
    time::Duration,
};

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let request = |action, signature, key| -> Result<Request, Box<dyn Error>> {
        let signature = from_hex::<SIGNATURE_BYTES>(signature)?;
        let key = from_hex::<KEY_BYTES>(key)?;
        Ok(Request {
            action,
            signature,
            key,
        })
    };
    let none = "00".repeat(KEY_BYTES);
    match arguments[..] {
        // The program that the last one becomes. It is still there when the keeper looks.
        [] => {
            sleep(Duration::from_millis(1500));
            Ok(())
        }
        [keeper, signature, "read"] => ask(keeper, &request(READ, signature, &none)?),
        [keeper, signature, "write", key] => ask(keeper, &request(WRITE, signature, key)?),
        [keeper, signature, "swap", key, program] => {
            swap(keeper, request(WRITE, signature, key)?, program)
        }
        _ => Err("unknown arguments".into()),
    }
}

fn ask(keeper: &str, request: &Request) -> Result<(), Box<dyn Error>> {
    let answer = keeper::ask(Path::new(keeper), request)?;
    let key: String = answer
        .key
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    println!("{} {key}", answer.status);
    Ok(())
}

fn swap(keeper: &str, request: Request, program: &str) -> Result<(), Box<dyn Error>> {
    let mut keeper = Command::new(keeper).stdout(Stdio::piped()).spawn()?;
    let output = keeper.stdout.take().ok_or("no output")?;
    let mut name = String::new();
    BufReader::new(output).read_line(&mut name)?;
    let name = CString::new(name.trim_end())?;

    // Any program of the user can hold the keeper up.
    let pid = keeper.id();
    let signal = |delay: &str, signal: &str| {
        let script = format!("sleep {delay}; kill -{signal} {pid}");
        Command::new("/bin/sh").args(["-c", &script]).spawn()
    };
    signal("0", "STOP")?.wait()?;
    signal("0.6", "CONT")?;
    spawn(move || mach::ask(&name, &request));
    sleep(Duration::from_millis(300));
    Err(Command::new(program).exec().into())
}

fn from_hex<const BYTES: usize>(text: &str) -> Result<[u8; BYTES], Box<dyn Error>> {
    let mut bytes = [0; BYTES];
    if text.len() != 2 * BYTES {
        return Err("a value with another length".into());
    }
    for (at, byte) in bytes.iter_mut().enumerate() {
        let digits = text.get(2 * at..2 * at + 2).ok_or("not hexadecimal")?;
        *byte = u8::from_str_radix(digits, 16)?;
    }
    Ok(bytes)
}
