// SPDX-License-Identifier: GPL-3.0-only
//! Online overrides live in pnforce so offline SDK hooks remain the default.
use super::ForceEntry;
use crate::online_friends::*;
use std::ffi::{c_char, c_void};

// A build without the optional co-op module has no dm_coop_node.
// Store its weak address as a nullable function pointer, never a Rust fn at null.
core::arch::global_asm!(
    ".weak dm_coop_node",
    ".pushsection .data.rel.ro,\"aw\"",
    ".p2align 3",
    ".hidden pn_online_node",
    ".globl pn_online_node",
    "pn_online_node: .quad dm_coop_node",
    ".popsection"
);
unsafe extern "C" {
    static pn_online_node: Option<unsafe extern "C" fn() -> *mut c_void>;
    fn pn_upstream(name: *const c_char) -> *mut c_void;
}
unsafe extern "C" fn key(out: *mut c_void, uid: *const c_void, local: u32) -> u32 {
    let active = unsafe { pn_online_node.is_some_and(|node| !node().is_null()) };
    unsafe { pn_hz_online_key(out, uid, local, active, pn_upstream) }
}
use crate::online_friends::replies::*;

// PN_FORCE_BIG passes the Rust destination in x16 before switching stacks.
macro_rules! big {
    ($stub:ident, $target:path) => {
        core::arch::global_asm!(
            concat!(
                ".text\n.p2align 2\n.globl pn_online_fr_", stringify!($stub),
                "\n.hidden pn_online_fr_", stringify!($stub),
                "\npn_online_fr_", stringify!($stub), ":\n",
                "adrp x16, {target}\n",
                "add x16, x16, :lo12:{target}\n",
                "b dm_bigstack_enter"
            ),
            target = sym $target
        );
        unsafe extern "C" {
            #[link_name = concat!("pn_online_fr_", stringify!($stub))]
            fn $stub();
        }
    };
}

big!(pn_hz_online_open_bs, pn_hz_online_open);
big!(pn_hz_online_close_bs, pn_hz_online_close);
big!(key_bs, key);
big!(pn_hz_online_add_user_bs, pn_hz_online_add_user);
big!(pn_hz_online_add_bs, pn_hz_online_add);
big!(list_user_bs, list_user);
big!(list_bs, list);
big!(initialize_bs, initialize);
big!(describe_bs, describe);
big!(commit_bs, commit);
const WHY: &std::ffi::CStr = c"online (engine/peanuts/net): friends, succeeds and changes nothing";
#[unsafe(no_mangle)]
#[unsafe(link_section = "pnforce")]
static pn_online_friends_force: [ForceEntry; 10] = [
    ForceEntry {
        name: c"_ZN2nn7friends28DeclareOpenOnlinePlaySessionERKNS_7account3UidE".as_ptr(),
        function: pn_hz_online_open_bs as *const c_void,
        why: WHY.as_ptr(),
    },
    ForceEntry {
        name: c"_ZN2nn7friends29DeclareCloseOnlinePlaySessionERKNS_7account3UidE".as_ptr(),
        function: pn_hz_online_close_bs as *const c_void,
        why: WHY.as_ptr(),
    },
    ForceEntry {
        name: KEY.as_ptr(),
        function: key_bs as *const c_void,
        why: WHY.as_ptr(),
    },
    ForceEntry {
        name: c"_ZN2nn7friends14AddPlayHistoryERKNS_7account3UidERKNS0_26PlayHistoryRegistrationKeyERKNS0_15InAppScreenNameESA_".as_ptr(),
        function: pn_hz_online_add_user_bs as *const c_void,
        why: WHY.as_ptr(),
    },
    ForceEntry {
        name: c"_ZN2nn7friends14AddPlayHistoryERKNS0_26PlayHistoryRegistrationKeyERKNS0_15InAppScreenNameES6_".as_ptr(),
        function: pn_hz_online_add_bs as *const c_void,
        why: WHY.as_ptr(),
    },
    ForceEntry {
        name: c"_ZN2nn7friends13GetFriendListEPiPNS0_6FriendERKNS_7account3UidEiiRKNS0_12FriendFilterE".as_ptr(),
        function: list_user_bs as *const c_void,
        why: WHY.as_ptr(),
    },
    ForceEntry {
        name: c"_ZN2nn7friends13GetFriendListEPiPNS0_6FriendEiiRKNS0_12FriendFilterE".as_ptr(),
        function: list_bs as *const c_void,
        why: WHY.as_ptr(),
    },
    ForceEntry {
        name: c"_ZN2nn7friends12UserPresence10InitializeERKNS_7account3UidE".as_ptr(),
        function: initialize_bs as *const c_void,
        why: WHY.as_ptr(),
    },
    ForceEntry {
        name: c"_ZN2nn7friends12UserPresence14SetDescriptionEPKc".as_ptr(),
        function: describe_bs as *const c_void,
        why: WHY.as_ptr(),
    },
    ForceEntry {
        name: c"_ZN2nn7friends12UserPresence6CommitEv".as_ptr(),
        function: commit_bs as *const c_void,
        why: WHY.as_ptr(),
    },
];
