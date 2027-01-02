//! A question to the keeper of the key, and its answer, as Mach messages.
//!
//! The kernel stamps each message with the process that has sent it, and with what that process was running then. No
//! program can change the stamp, and one that has become another program since is not taken for it. A pipe or a
//! socket has no such proof: whoever holds the other end can pass it on.
//!
//! `desktop/keeper` has this file too. The keeper in a release stays the same for years, and so must all of this.

use std::{
    ffi::{CStr, c_char, c_int, c_void},
    io,
    mem::size_of,
};

pub const KEY_BYTES: usize = 32;
pub const SIGNATURE_BYTES: usize = 64;

/// What the kernel knows a program by: the hash of its code.
pub type Code = [u8; 20];

/// The signature of a release is over this, and the hash of its code after it.
pub const SIGNED: &[u8] = b"ferrus code 1\n";

pub const READ: u32 = 1;
pub const WRITE: u32 = 2;

/// Any other status is one of the Keychain.
pub const DONE: i32 = 0;
/// The program that asked is not one of a release.
pub const REFUSED: i32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Request {
    pub action: u32,
    /// That of the release, for the code of the program that asks.
    pub signature: [u8; SIGNATURE_BYTES],
    /// Only to write it.
    pub key: [u8; KEY_BYTES],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Answer {
    pub status: i32,
    pub key: [u8; KEY_BYTES],
}

/// Who has sent a message, as the kernel says.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Sender([u32; 8]);

/// What a message has after its header.
///
/// # Safety
///
/// Any bytes have to be a valid value, and there must be none between the fields or after them.
unsafe trait Body: Copy {
    const ID: i32;
    const EMPTY: Self;
}

// SAFETY: numbers of four bytes, and arrays of bytes with a length that four divides.
unsafe impl Body for Request {
    const ID: i32 = 0x4665_0001;
    const EMPTY: Self = Self {
        action: 0,
        signature: [0; SIGNATURE_BYTES],
        key: [0; KEY_BYTES],
    };
}

// SAFETY: as above.
unsafe impl Body for Answer {
    const ID: i32 = 0x4665_0002;
    const EMPTY: Self = Self {
        status: REFUSED,
        key: [0; KEY_BYTES],
    };
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Header {
    bits: u32,
    size: u32,
    remote: u32,
    local: u32,
    voucher: u32,
    id: i32,
}

#[repr(C)]
struct Message<T> {
    header: Header,
    body: T,
}

/// With what the kernel puts behind a message.
#[repr(C)]
struct Received<T> {
    message: Message<T>,
    kind: u32,
    size: u32,
    number: u32,
    user: [u32; 2],
    sender: Sender,
}

const SEND: c_int = 1;
/// To receive, with the stamp of the sender.
const RECEIVE: c_int = 2 | 3 << 24;
const MOVE_SEND_ONCE: u32 = 18;
const COPY_SEND: u32 = 19;
const MAKE_SEND_ONCE: u32 = 21;
const RIGHT_TO_RECEIVE: u32 = 1;
const CODE_STATUS: u32 = 0;
const CODE_HASH: u32 = 5;

unsafe extern "C" {
    static mach_task_self_: u32;
    static bootstrap_port: u32;
    fn mach_port_allocate(task: u32, right: u32, name: *mut u32) -> c_int;
    fn mach_port_mod_refs(task: u32, name: u32, right: u32, delta: c_int) -> c_int;
    fn mach_port_deallocate(task: u32, name: u32) -> c_int;
    fn mach_msg(
        message: *mut Header,
        option: c_int,
        send_size: u32,
        receive_limit: u32,
        receive_name: u32,
        timeout: u32,
        notify: u32,
    ) -> c_int;
    fn bootstrap_check_in(bootstrap: u32, name: *const c_char, port: *mut u32) -> c_int;
    fn bootstrap_look_up(bootstrap: u32, name: *const c_char, port: *mut u32) -> c_int;
    fn csops_audittoken(
        pid: c_int,
        operation: u32,
        data: *mut c_void,
        size: usize,
        sender: *const Sender,
    ) -> c_int;
}

/// A port of this process, which only it can read.
struct Inbox(u32);

impl Inbox {
    fn new() -> io::Result<Self> {
        let mut port = 0;
        // SAFETY: `port` can take the name.
        check(unsafe { mach_port_allocate(mach_task_self_, RIGHT_TO_RECEIVE, &mut port) })?;
        Ok(Self(port))
    }

    /// Have the system give this name to whoever looks it up.
    fn named(name: &CStr) -> io::Result<Self> {
        let mut port = 0;
        // SAFETY: the name ends with a zero, and `port` can take the port.
        check(unsafe { bootstrap_check_in(bootstrap_port, name.as_ptr(), &mut port) })?;
        Ok(Self(port))
    }

    /// Wait for a message. The number is the port for the answer to it.
    fn receive<T: Body>(&self) -> io::Result<(T, u32, Sender)> {
        let mut received = Received {
            message: Message {
                header: Header::default(),
                body: T::EMPTY,
            },
            kind: 0,
            size: 0,
            number: 0,
            user: [0; 2],
            sender: Sender([0; 8]),
        };
        let limit = size_of::<Received<T>>() as u32;
        let message = (&raw mut received).cast();
        // SAFETY: the kernel writes no more than `limit`, and any bytes are a valid `Received`.
        check(unsafe { mach_msg(message, RECEIVE, 0, limit, self.0, 0, 0) })?;
        let Header {
            bits,
            size,
            remote,
            id,
            ..
        } = received.message.header;
        // The highest bit says that there are ports or memory in it. The kernel itself sends another ID, when the
        // other side has ended without an answer.
        if id != T::ID || bits >> 31 != 0 || size as usize != size_of::<Message<T>>() {
            return Err(io::Error::other("the other side gave no answer"));
        }
        Ok((received.message.body, remote, received.sender))
    }
}

impl Drop for Inbox {
    fn drop(&mut self) {
        // SAFETY: this value is the only one that has the port.
        unsafe { mach_port_mod_refs(mach_task_self_, self.0, RIGHT_TO_RECEIVE, -1) };
    }
}

fn send<T: Body>(port: u32, right: u32, answer_to: Option<&Inbox>, body: &T) -> io::Result<()> {
    let size = size_of::<Message<T>>() as u32;
    let mut message = Message {
        header: Header {
            bits: right | answer_to.map_or(0, |_| MAKE_SEND_ONCE) << 8,
            size,
            remote: port,
            local: answer_to.map_or(0, |inbox| inbox.0),
            voucher: 0,
            id: T::ID,
        },
        body: *body,
    };
    // SAFETY: the message is `size` long, and the kernel only reads it.
    check(unsafe { mach_msg((&raw mut message).cast(), SEND, size, 0, 0, 0, 0) })
}

/// Ask whoever has this name.
pub fn ask(name: &CStr, request: &Request) -> io::Result<Answer> {
    let inbox = Inbox::new()?;
    let mut port = 0;
    // SAFETY: the name ends with a zero, and `port` can take the port.
    check(unsafe { bootstrap_look_up(bootstrap_port, name.as_ptr(), &mut port) })?;
    let sent = send(port, COPY_SEND, Some(&inbox), request);
    // SAFETY: the port is from the call above, and is not used again.
    unsafe { mach_port_deallocate(mach_task_self_, port) };
    sent?;
    inbox.receive().map(|(answer, _, _)| answer)
}

/// Where the questions arrive.
pub struct Desk(Inbox);

impl Desk {
    pub fn named(name: &CStr) -> io::Result<Self> {
        Inbox::named(name).map(Self)
    }

    pub fn next(&self) -> io::Result<(Request, Asker)> {
        let (request, answer_to, sender) = self.0.receive()?;
        Ok((request, Asker { answer_to, sender }))
    }
}

/// Who waits for an answer.
pub struct Asker {
    answer_to: u32,
    sender: Sender,
}

impl Asker {
    /// The hash of its code, if nobody can change what it does: macOS vouches for the code, lets no library or
    /// debugger in, and the program is still the one that has sent the message.
    pub fn code(&self) -> Option<Code> {
        const VALID: u32 = 0x1;
        const LETS_DEBUGGERS_IN: u32 = 0x4;
        const HARDENED: u32 = 0x1_0000;
        const WAS_DEBUGGED: u32 = 0x1000_0000;

        let mut status = [0; size_of::<u32>()];
        self.ask_kernel(CODE_STATUS, &mut status)?;
        let status = u32::from_ne_bytes(status);
        let asked = VALID | HARDENED | LETS_DEBUGGERS_IN | WAS_DEBUGGED;
        if status & asked != VALID | HARDENED {
            return None;
        }

        let mut code = Code::default();
        self.ask_kernel(CODE_HASH, &mut code)?;
        Some(code)
    }

    fn ask_kernel(&self, operation: u32, data: &mut [u8]) -> Option<()> {
        let pid = self.sender.0[5] as c_int;
        let (place, size) = (data.as_mut_ptr().cast(), data.len());
        // SAFETY: `data` can take `size` bytes, and the kernel only reads the stamp.
        let result = unsafe { csops_audittoken(pid, operation, place, size, &self.sender) };
        (result == 0).then_some(())
    }

    pub fn answer(self, answer: &Answer) -> io::Result<()> {
        send(self.answer_to, MOVE_SEND_ONCE, None, answer)
    }
}

fn check(result: c_int) -> io::Result<()> {
    match result {
        0 => Ok(()),
        code => Err(io::Error::other(format!("Mach error {code:#x}"))),
    }
}
