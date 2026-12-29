// SPDX-License-Identifier: GPL-3.0-only
//! Online nn::friends (formerly pn_friends.c). A game can register players
//! before opening a session. Only Close clears the quick menu's list.
use rt_config::log::log;
use std::ffi::{c_char, c_void};
use std::sync::Mutex;

#[derive(Default)]
struct Session {
    open: bool,
    names: Vec<String>,
}
static SESSION: Mutex<Session> = Mutex::new(Session {
    open: false,
    names: Vec::new(),
});

// Each SDK entry logs its first three calls. Never include player names.
macro_rules! seen {
    ($what:expr) => {{
        use std::sync::atomic::{AtomicU32, Ordering};
        static CALLS: AtomicU32 = AtomicU32::new(0);
        if CALLS.fetch_add(1, Ordering::Relaxed) < 3 {
            rt_config::log::log(format_args!("online: friends {}", $what));
        }
    }};
}

// InAppScreenName has 64 name bytes followed by an unused language field.
// Keep only printable BMP characters accepted by the Java modified UTF-8 bridge.
fn clean_name(bytes: &[u8]) -> String {
    let mut name = String::new();
    for c in bytes.utf8_chunks().flat_map(|chunk| chunk.valid().chars()) {
        if c.is_control()
            || matches!(c as u32, 0x200b..=0x200f | 0x2028..=0x202e | 0x2066..=0x2069 | 0xfeff | 0x10000..)
        {
            continue;
        }
        if c == ' ' && (name.is_empty() || name.ends_with(' ')) {
            continue;
        }
        if name.len() + c.len_utf8() >= 64 {
            break;
        }
        name.push(c);
    }
    if name.ends_with(' ') {
        name.pop();
    }
    name
}

fn met(name: String) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static EMPTY: AtomicU32 = AtomicU32::new(0);
    static REPORT: AtomicU32 = AtomicU32::new(0);
    if name.is_empty() {
        if EMPTY.fetch_add(1, Ordering::Relaxed) < 6 {
            log(format_args!(
                "online: friends AddPlayHistory: no name left after cleaning"
            ));
        }
        return;
    }
    let mut session = SESSION.lock().unwrap();
    let names = &mut session.names;
    let seen = names.contains(&name);
    if !seen {
        if names.len() == 12 {
            names.remove(0);
        }
        names.push(name);
    }
    let n = names.len();
    drop(session);
    if REPORT.fetch_add(1, Ordering::Relaxed) < 6 {
        let what = if seen {
            "a name already listed"
        } else {
            "a name kept"
        };
        log(format_args!(
            "online: friends AddPlayHistory: {what}, {n} in the list"
        ));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn pn_online_session() -> i32 {
    i32::from(SESSION.lock().unwrap().open)
}

/// # Safety
/// For nonzero capacity, out must be writable for cap bytes, including the terminator.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_online_players(out: *mut c_char, cap: usize) -> usize {
    if cap == 0 {
        return 0;
    }
    let mut n = 0;
    for name in &SESSION.lock().unwrap().names {
        if n + usize::from(n != 0) + name.len() >= cap {
            break;
        }
        unsafe {
            if n != 0 {
                *out.add(n) = 10;
                n += 1;
            }
            out.add(n)
                .cast::<u8>()
                .copy_from_nonoverlapping(name.as_ptr(), name.len());
        }
        n += name.len();
    }
    unsafe {
        *out.add(n) = 0;
    }
    n
}

#[unsafe(no_mangle)]
pub extern "C" fn pn_hz_online_open(_user: *const c_void) -> u32 {
    seen!("DeclareOpenOnlinePlaySession");
    SESSION.lock().unwrap().open = true;
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn pn_hz_online_close(_user: *const c_void) -> u32 {
    seen!("DeclareCloseOnlinePlaySession");
    let mut session = SESSION.lock().unwrap();
    session.open = false;
    session.names.clear();
    0
}

/// # Safety
/// A non-null other supplies name bytes through the first NUL or all 64 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_hz_online_add(
    _key: *const c_void,
    other: *const c_void,
    _mine: *const c_void,
) -> u32 {
    seen!("AddPlayHistory");
    unsafe {
        record(other);
    }
    0
}
/// # Safety
/// Same screen name contract as pn_hz_online_add, with a leading user ID.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_hz_online_add_user(
    _user: *const c_void,
    _key: *const c_void,
    other: *const c_void,
    _mine: *const c_void,
) -> u32 {
    seen!("AddPlayHistory");
    unsafe {
        record(other);
    }
    0
}
unsafe fn record(other: *const c_void) {
    let name = if other.is_null() {
        String::new()
    } else {
        // Bytes after the terminator can be uninitialized.
        let ptr = other.cast::<u8>();
        let mut len = 0;
        while len < 64 && unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        clean_name(unsafe { std::slice::from_raw_parts(ptr, len) })
    };
    met(name);
}

pub(crate) const KEY:&std::ffi::CStr=c"_ZN2nn7friends29GetPlayHistoryRegistrationKeyEPNS0_26PlayHistoryRegistrationKeyERKNS_7account3UidEb";

/// # Safety
/// With local wireless, lookup returns the SDK-compatible history hook or null.
/// The hook takes a writable 64-byte key and a readable 16-byte user ID.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_hz_online_key(
    key: *mut c_void,
    uid: *const c_void,
    local: u32,
    has_node: bool,
    lookup: unsafe extern "C" fn(*const c_char) -> *mut c_void,
) -> u32 {
    if has_node {
        let up = unsafe { lookup(KEY.as_ptr()) };
        if !up.is_null() {
            seen!("GetPlayHistoryRegistrationKey (local wireless's)");
            type Hook = unsafe extern "C" fn(*mut c_void, *const c_void, i32) -> u32;
            return unsafe { std::mem::transmute::<*mut c_void, Hook>(up)(key, uid, local as i32) };
        }
    }
    // Online alone leaves the game's key untouched.
    seen!("GetPlayHistoryRegistrationKey");
    0
}

#[cfg(any(target_os = "android", test))]
pub(crate) mod replies {
    use std::ffi::c_void;
    type Ptr = *const c_void;
    pub(crate) unsafe extern "C" fn list(n: *mut i32, _: Ptr, _: i32, _: i32, _: Ptr) -> u32 {
        if !n.is_null() {
            unsafe {
                *n = 0;
            }
        }
        seen!("GetFriendList (none)");
        0
    }
    pub(crate) unsafe extern "C" fn list_user(
        n: *mut i32,
        _: Ptr,
        _: Ptr,
        _: i32,
        _: i32,
        _: Ptr,
    ) -> u32 {
        if !n.is_null() {
            unsafe {
                *n = 0;
            }
        }
        seen!("GetFriendList (none)");
        0
    }
    pub(crate) extern "C" fn initialize(_: Ptr, _: Ptr) -> u32 {
        seen!("UserPresence::Initialize");
        0
    }
    pub(crate) extern "C" fn describe(_: Ptr, _: Ptr) -> u32 {
        seen!("UserPresence::SetDescription");
        0
    }
    pub(crate) extern "C" fn commit(_: Ptr) -> u32 {
        seen!("UserPresence::Commit");
        0
    }

    #[test]
    fn online_replies() {
        let p = std::ptr::null();
        let mut n = 1;
        unsafe {
            assert_eq!(list(&mut n, p, 0, 0, p), 0);
            assert_eq!(n, 0);
            n = 1;
            assert_eq!(list_user(&mut n, p, p, 0, 0, p), 0);
            assert_eq!(n, 0);
            assert_eq!(list(std::ptr::null_mut(), p, 0, 0, p), 0);
        }
        assert_eq!(initialize(p, p), 0);
        assert_eq!(describe(p, p), 0);
        assert_eq!(commit(p), 0);
    }
}

#[test]
fn session_players() {
    let p = std::ptr::null();
    let name = b"David\0";
    let same = name.as_ptr().cast();
    let mut out = [0u8; 128];
    let read = |out: &mut [u8]| unsafe { pn_online_players(out.as_mut_ptr().cast(), out.len()) };
    assert_eq!(pn_online_session(), 0);
    unsafe {
        assert_eq!(pn_hz_online_add(p, same, same), 0);
        assert_eq!(pn_hz_online_add_user(p, p, same, same), 0);
    }
    assert_eq!(pn_hz_online_open(p), 0);
    assert_eq!(pn_online_session(), 1);
    assert_eq!(read(&mut []), 0);
    assert_eq!(read(&mut out[..5]), 0);
    assert_eq!(read(&mut out), 5);
    assert_eq!(&out[..6], b"David\0");
    for i in 0..14 {
        met(format!("P{i}"));
    }
    let n = read(&mut out);
    assert_eq!(
        &out[..n],
        b"P2\nP3\nP4\nP5\nP6\nP7\nP8\nP9\nP10\nP11\nP12\nP13"
    );
    assert_eq!(pn_hz_online_close(p), 0);
    assert_eq!(pn_online_session(), 0);
    assert_eq!(read(&mut out), 0);
    assert_eq!(out[0], 0);
    assert_eq!(
        clean_name(b"  A\x01  B\xff\xe2\x80\xae\xf0\x9f\x98\x80 "),
        "A B"
    );
    assert_eq!(clean_name(&[b'x'; 64]).len(), 63);
}

#[test]
fn history_key() {
    unsafe extern "C" fn hook(out: *mut c_void, _: *const c_void, flag: i32) -> u32 {
        unsafe {
            *out.cast::<u8>() = flag as u8;
        }
        42
    }
    unsafe extern "C" fn lookup(name: *const c_char) -> *mut c_void {
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(name) }, KEY);
        hook as *mut c_void
    }
    let mut buf = [0u8; 64];
    let uid = [1u8; 16];
    let out = buf.as_mut_ptr().cast();
    unsafe {
        assert_eq!(
            pn_hz_online_key(out, uid.as_ptr().cast(), 1, false, lookup),
            0
        );
        assert_eq!(buf, [0; 64]);
        assert_eq!(
            pn_hz_online_key(out, uid.as_ptr().cast(), 1, true, lookup),
            42
        );
        assert_eq!(buf[0], 1);
    }
}
