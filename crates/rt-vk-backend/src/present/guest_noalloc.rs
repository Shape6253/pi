// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
//! Guest Vulkan no-allocator wrappers migrated from `engine/gfx/vk_android/vka_guest.c`.
//! Drops the guest's `VkAllocationCallbacks` to null before forwarding to the Android loader.

use core::ffi::{CStr, c_char, c_void};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, Ordering};

type CreateFn = unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void, *mut c_void) -> i32;
type DestroyFn = unsafe extern "C" fn(*mut c_void, u64, *const c_void);
type DestroySelfFn = unsafe extern "C" fn(*mut c_void, *const c_void);
type ResolveFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;

fn lookup_slot(slot: &AtomicPtr<c_void>, wrapper: *mut c_void) -> *mut c_void {
    if slot.load(Ordering::Acquire).is_null() {
        null_mut()
    } else {
        wrapper
    }
}

macro_rules! define_noalloc_inner {
    (
        create: [$($c_name:ident => $c_cstr:literal),* $(,)?],
        destroy: [$($d_name:ident => $d_cstr:literal),* $(,)?],
        destroy_self: [$($s_name:ident => $s_cstr:literal),* $(,)?],
    ) => {
        #[allow(non_upper_case_globals)]
        mod slots {
            use super::*;
            $(pub static $c_name: AtomicPtr<c_void> = AtomicPtr::new(null_mut());)*
            $(pub static $d_name: AtomicPtr<c_void> = AtomicPtr::new(null_mut());)*
            $(pub static $s_name: AtomicPtr<c_void> = AtomicPtr::new(null_mut());)*
        }

        #[allow(non_snake_case)]
        mod wrappers {
            use super::*;
            $(
                pub unsafe extern "C" fn $c_name(
                    d: *mut c_void,
                    ci: *const c_void,
                    _alloc: *const c_void,
                    out: *mut c_void,
                ) -> i32 {
                    let p = slots::$c_name.load(Ordering::Acquire);
                    // SAFETY: slot holds a valid driver function with `CreateFn` ABI when wrapped.
                    let f: CreateFn = unsafe { core::mem::transmute(p) };
                    unsafe { f(d, ci, core::ptr::null(), out) }
                }
            )*
            $(
                pub unsafe extern "C" fn $d_name(
                    d: *mut c_void,
                    handle: u64,
                    _alloc: *const c_void,
                ) {
                    let p = slots::$d_name.load(Ordering::Acquire);
                    // SAFETY: slot holds a valid driver function with `DestroyFn` ABI when wrapped.
                    let f: DestroyFn = unsafe { core::mem::transmute(p) };
                    unsafe { f(d, handle, core::ptr::null()) }
                }
            )*
            $(
                pub unsafe extern "C" fn $s_name(d: *mut c_void, _alloc: *const c_void) {
                    let p = slots::$s_name.load(Ordering::Acquire);
                    // SAFETY: slot holds a valid driver function with `DestroySelfFn` ABI when wrapped.
                    let f: DestroySelfFn = unsafe { core::mem::transmute(p) };
                    unsafe { f(d, core::ptr::null()) }
                }
            )*
        }

        pub(super) unsafe fn load_noalloc(loader: *mut c_void, resolve: ResolveFn) {
            // SAFETY: caller contract above.
            unsafe {
                $(slots::$c_name.store(resolve(loader, $c_cstr.as_ptr()), Ordering::Release);)*
                $(slots::$d_name.store(resolve(loader, $d_cstr.as_ptr()), Ordering::Release);)*
                $(slots::$s_name.store(resolve(loader, $s_cstr.as_ptr()), Ordering::Release);)*
            }
        }

        pub(super) unsafe fn lookup_noalloc(name: *const c_char) -> *mut c_void {
            if name.is_null() {
                return null_mut();
            }
            // SAFETY: per contract.
            let name = unsafe { CStr::from_ptr(name) };
            $(if name == $c_cstr { return lookup_slot(&slots::$c_name, wrappers::$c_name as *mut c_void); })*
            $(if name == $d_cstr { return lookup_slot(&slots::$d_name, wrappers::$d_name as *mut c_void); })*
            $(if name == $s_cstr { return lookup_slot(&slots::$s_name, wrappers::$s_name as *mut c_void); })*
            null_mut()
        }
    };
}

/// Loads all optional no-allocator target functions from `loader` via `resolve` (like `dlsym`).
///
/// # Safety
///
/// Loaded function pointers must remain valid for the process lifetime and match their Vulkan ABI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_guest_load_noalloc(
    loader: *mut c_void,
    resolve: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
) {
    // SAFETY: per contract.
    unsafe { load_noalloc(loader, resolve) };
}

/// Returns the host wrapper for a no-allocator Vulkan function name if it was loaded, else null.
///
/// # Safety
///
/// `name` must be null or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_guest_noalloc(name: *const c_char) -> *mut c_void {
    // SAFETY: per contract.
    unsafe { lookup_noalloc(name) }
}

define_noalloc_inner!(
    create: [
        vkAllocateMemory => c"vkAllocateMemory",
        vkCreateBuffer => c"vkCreateBuffer",
        vkCreateBufferView => c"vkCreateBufferView",
        vkCreateImage => c"vkCreateImage",
        vkCreateImageView => c"vkCreateImageView",
        vkCreateSampler => c"vkCreateSampler",
        vkCreateFence => c"vkCreateFence",
        vkCreateSemaphore => c"vkCreateSemaphore",
        vkCreateEvent => c"vkCreateEvent",
        vkCreateQueryPool => c"vkCreateQueryPool",
        vkCreateRenderPass => c"vkCreateRenderPass",
        vkCreateFramebuffer => c"vkCreateFramebuffer",
        vkCreatePipelineLayout => c"vkCreatePipelineLayout",
        vkCreateDescriptorSetLayout => c"vkCreateDescriptorSetLayout",
        vkCreateDescriptorPool => c"vkCreateDescriptorPool",
        vkCreateDescriptorUpdateTemplate => c"vkCreateDescriptorUpdateTemplate",
        vkCreateSamplerYcbcrConversion => c"vkCreateSamplerYcbcrConversion",
        vkCreateRenderPass2 => c"vkCreateRenderPass2",
    ],
    destroy: [
        vkFreeMemory => c"vkFreeMemory",
        vkDestroyBuffer => c"vkDestroyBuffer",
        vkDestroyBufferView => c"vkDestroyBufferView",
        vkDestroyImage => c"vkDestroyImage",
        vkDestroyImageView => c"vkDestroyImageView",
        vkDestroySampler => c"vkDestroySampler",
        vkDestroyFence => c"vkDestroyFence",
        vkDestroySemaphore => c"vkDestroySemaphore",
        vkDestroyEvent => c"vkDestroyEvent",
        vkDestroyQueryPool => c"vkDestroyQueryPool",
        vkDestroyRenderPass => c"vkDestroyRenderPass",
        vkDestroyFramebuffer => c"vkDestroyFramebuffer",
        vkDestroyPipelineLayout => c"vkDestroyPipelineLayout",
        vkDestroyDescriptorSetLayout => c"vkDestroyDescriptorSetLayout",
        vkDestroyDescriptorPool => c"vkDestroyDescriptorPool",
        vkDestroyDescriptorUpdateTemplate => c"vkDestroyDescriptorUpdateTemplate",
        vkDestroySamplerYcbcrConversion => c"vkDestroySamplerYcbcrConversion",
        vkDestroyPipeline => c"vkDestroyPipeline",
        vkDestroyShaderModule => c"vkDestroyShaderModule",
        vkDestroyPipelineCache => c"vkDestroyPipelineCache",
    ],
    destroy_self: [
        vkDestroyDevice => c"vkDestroyDevice",
        vkDestroyInstance => c"vkDestroyInstance",
    ],
);

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::AtomicUsize;

    static SAW_ALLOC: AtomicUsize = AtomicUsize::new(0);
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    static RESOLVED: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn fake_create(
        d: *mut c_void,
        ci: *const c_void,
        alloc: *const c_void,
        out: *mut c_void,
    ) -> i32 {
        SAW_ALLOC.store(alloc.addr(), Ordering::Relaxed);
        CALLS.fetch_add(1, Ordering::Relaxed);
        assert_eq!(d.addr(), 0x1111);
        assert_eq!(ci.addr(), 0x2222);
        assert_eq!(out.addr(), 0x3333);
        42
    }

    unsafe extern "C" fn fake_destroy(d: *mut c_void, h: u64, alloc: *const c_void) {
        SAW_ALLOC.store(alloc.addr(), Ordering::Relaxed);
        CALLS.fetch_add(1, Ordering::Relaxed);
        assert_eq!(d.addr(), 0x1111);
        assert_eq!(h, 0x4444);
    }

    unsafe extern "C" fn fake_destroy_self(d: *mut c_void, alloc: *const c_void) {
        SAW_ALLOC.store(alloc.addr(), Ordering::Relaxed);
        CALLS.fetch_add(1, Ordering::Relaxed);
        assert_eq!(d.addr(), 0x1111);
    }

    unsafe extern "C" fn fake_resolve(_loader: *mut c_void, name: *const c_char) -> *mut c_void {
        RESOLVED.fetch_add(1, Ordering::Relaxed);
        // SAFETY: test passes static CStr literals.
        match unsafe { CStr::from_ptr(name) }.to_bytes() {
            b"vkCreateBuffer" => fake_create as *mut c_void,
            b"vkDestroyBuffer" => fake_destroy as *mut c_void,
            b"vkDestroyDevice" => fake_destroy_self as *mut c_void,
            _ => null_mut(),
        }
    }

    #[test]
    fn wrappers_drop_guest_allocator_and_skip_missing() {
        let bogus_alloc = 0xdead_beefusize as *const c_void;
        unsafe {
            pn_vkb_guest_load_noalloc(null_mut(), fake_resolve);
            assert!(pn_vkb_guest_noalloc(core::ptr::null()).is_null());
            assert!(pn_vkb_guest_noalloc(c"vkUnknown".as_ptr()).is_null());
            // Unloaded optional entry returns null.
            assert!(pn_vkb_guest_noalloc(c"vkCreateRenderPass2".as_ptr()).is_null());

            let c_fn: CreateFn =
                core::mem::transmute(pn_vkb_guest_noalloc(c"vkCreateBuffer".as_ptr()));
            SAW_ALLOC.store(1, Ordering::Relaxed);
            assert_eq!(
                c_fn(
                    0x1111 as *mut c_void,
                    0x2222 as *const c_void,
                    bogus_alloc,
                    0x3333 as *mut c_void
                ),
                42
            );
            assert_eq!(SAW_ALLOC.load(Ordering::Relaxed), 0);

            let d_fn: DestroyFn =
                core::mem::transmute(pn_vkb_guest_noalloc(c"vkDestroyBuffer".as_ptr()));
            SAW_ALLOC.store(1, Ordering::Relaxed);
            d_fn(0x1111 as *mut c_void, 0x4444, bogus_alloc);
            assert_eq!(SAW_ALLOC.load(Ordering::Relaxed), 0);

            let s_fn: DestroySelfFn =
                core::mem::transmute(pn_vkb_guest_noalloc(c"vkDestroyDevice".as_ptr()));
            SAW_ALLOC.store(1, Ordering::Relaxed);
            s_fn(0x1111 as *mut c_void, bogus_alloc);
            assert_eq!(SAW_ALLOC.load(Ordering::Relaxed), 0);

            assert_eq!(RESOLVED.load(Ordering::Relaxed), 40);
            assert_eq!(CALLS.load(Ordering::Relaxed), 3);
        }
    }
}
