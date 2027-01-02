// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
//! Guest Vulkan wrapper dispatch, `vkGetInstanceProcAddr` / `vkGetDeviceProcAddr`
//! lookup, and direct import resolution migrated from `vka_guest.c`.

use super::guest_noalloc::pn_vkb_guest_noalloc;
use crate::guest_commands::pn_vkb_guest_command;
use crate::guest_imports::{lookup, pn_vkb_guest_direct};
use std::collections::HashSet;
use std::ffi::{CStr, c_char, c_void};
use std::ptr::null_mut;
use std::sync::{Mutex, PoisonError};

const MAX_LOGGED_LOOKUPS: usize = 512;

/// Host trampoline pointers registered once by `vka_guest.c` when its loader opens.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PnVkbGuestWrapped {
    pub create_instance: *mut c_void,
    pub enumerate_instance_ext: *mut c_void,
    pub create_vi_surface: *mut c_void,
    pub create_graphics_pipelines: *mut c_void,
    pub queue_present: *mut c_void,
    pub create_swapchain: *mut c_void,
    pub destroy_swapchain: *mut c_void,
    pub destroy_surface: *mut c_void,
    pub acquire_next_image: *mut c_void,
    pub surface_support: *mut c_void,
    pub surface_caps: *mut c_void,
    pub surface_formats: *mut c_void,
    pub surface_present_modes: *mut c_void,
    pub get_swapchain_images: *mut c_void,
    pub get_device_queue: *mut c_void,
    pub create_shader_module: *mut c_void,
    pub create_compute_pipelines: *mut c_void,
    pub device_wait_idle: *mut c_void,
    pub wait_for_fences: *mut c_void,
    pub enumerate_physical_devices: *mut c_void,
    pub create_pipeline_cache: *mut c_void,
    pub create_device: *mut c_void,
    pub queue_submit: *mut c_void,
    pub queue_wait_idle: *mut c_void,
    pub gipa: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void>,
    pub real_gdpa: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void>,
    pub open_loader: Option<unsafe extern "C" fn()>,
    pub loader_sym: Option<unsafe extern "C" fn(*const c_char) -> *mut c_void>,
}

type DriverLookupFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type OpenLoaderFn = unsafe extern "C" fn();
type LoaderSymFn = unsafe extern "C" fn(*const c_char) -> *mut c_void;

#[derive(Clone, Copy, Default)]
struct ProcTable {
    create_instance: usize,
    enumerate_instance_ext: usize,
    create_vi_surface: usize,
    create_graphics_pipelines: usize,
    queue_present: usize,
    create_swapchain: usize,
    destroy_swapchain: usize,
    destroy_surface: usize,
    acquire_next_image: usize,
    surface_support: usize,
    surface_caps: usize,
    surface_formats: usize,
    surface_present_modes: usize,
    get_swapchain_images: usize,
    get_device_queue: usize,
    create_shader_module: usize,
    create_compute_pipelines: usize,
    device_wait_idle: usize,
    wait_for_fences: usize,
    enumerate_physical_devices: usize,
    create_pipeline_cache: usize,
    create_device: usize,
    queue_submit: usize,
    queue_wait_idle: usize,
    gipa: Option<DriverLookupFn>,
    real_gdpa: Option<DriverLookupFn>,
    open_loader: Option<OpenLoaderFn>,
    loader_sym: Option<LoaderSymFn>,
}

impl ProcTable {
    fn from_raw(raw: &PnVkbGuestWrapped) -> Self {
        Self {
            create_instance: raw.create_instance as usize,
            enumerate_instance_ext: raw.enumerate_instance_ext as usize,
            create_vi_surface: raw.create_vi_surface as usize,
            create_graphics_pipelines: raw.create_graphics_pipelines as usize,
            queue_present: raw.queue_present as usize,
            create_swapchain: raw.create_swapchain as usize,
            destroy_swapchain: raw.destroy_swapchain as usize,
            destroy_surface: raw.destroy_surface as usize,
            acquire_next_image: raw.acquire_next_image as usize,
            surface_support: raw.surface_support as usize,
            surface_caps: raw.surface_caps as usize,
            surface_formats: raw.surface_formats as usize,
            surface_present_modes: raw.surface_present_modes as usize,
            get_swapchain_images: raw.get_swapchain_images as usize,
            get_device_queue: raw.get_device_queue as usize,
            create_shader_module: raw.create_shader_module as usize,
            create_compute_pipelines: raw.create_compute_pipelines as usize,
            device_wait_idle: raw.device_wait_idle as usize,
            wait_for_fences: raw.wait_for_fences as usize,
            enumerate_physical_devices: raw.enumerate_physical_devices as usize,
            create_pipeline_cache: raw.create_pipeline_cache as usize,
            create_device: raw.create_device as usize,
            queue_submit: raw.queue_submit as usize,
            queue_wait_idle: raw.queue_wait_idle as usize,
            gipa: raw.gipa,
            real_gdpa: raw.real_gdpa,
            open_loader: raw.open_loader,
            loader_sym: raw.loader_sym,
        }
    }

    fn wrapped_ptr(&self, name: &CStr) -> *mut c_void {
        let addr = match name.to_bytes() {
            b"vkCreateInstance" => self.create_instance,
            b"vkEnumerateInstanceExtensionProperties" => self.enumerate_instance_ext,
            b"vkCreateViSurfaceNN" => self.create_vi_surface,
            b"vkCreateGraphicsPipelines" => self.create_graphics_pipelines,
            b"vkGetInstanceProcAddr" => pn_vkb_guest_get_instance_proc_addr as *const () as usize,
            b"vkGetDeviceProcAddr" => pn_vkb_guest_get_device_proc_addr as *const () as usize,
            b"vkQueuePresentKHR" => self.queue_present,
            b"vkCreateSwapchainKHR" => self.create_swapchain,
            b"vkDestroySwapchainKHR" => self.destroy_swapchain,
            b"vkDestroySurfaceKHR" => self.destroy_surface,
            b"vkAcquireNextImageKHR" => self.acquire_next_image,
            b"vkGetPhysicalDeviceSurfaceSupportKHR" => self.surface_support,
            b"vkGetPhysicalDeviceSurfaceCapabilitiesKHR" => self.surface_caps,
            b"vkGetPhysicalDeviceSurfaceFormatsKHR" => self.surface_formats,
            b"vkGetPhysicalDeviceSurfacePresentModesKHR" => self.surface_present_modes,
            b"vkGetSwapchainImagesKHR" => self.get_swapchain_images,
            b"vkGetDeviceQueue" => self.get_device_queue,
            b"vkCreateShaderModule" => self.create_shader_module,
            b"vkCreateComputePipelines" => self.create_compute_pipelines,
            b"vkDeviceWaitIdle" => self.device_wait_idle,
            b"vkWaitForFences" => self.wait_for_fences,
            b"vkEnumeratePhysicalDevices" => self.enumerate_physical_devices,
            b"vkCreatePipelineCache" => self.create_pipeline_cache,
            b"vkCreateDevice" => self.create_device,
            b"vkQueueSubmit" => self.queue_submit,
            b"vkQueueWaitIdle" => self.queue_wait_idle,
            _ => {
                // SAFETY: `name` is a valid NUL-terminated C string.
                let cmd = unsafe { pn_vkb_guest_command(name.as_ptr()) };
                if !cmd.is_null() {
                    return cmd;
                }
                // SAFETY: `name` is a valid NUL-terminated C string.
                return unsafe { pn_vkb_guest_noalloc(name.as_ptr()) };
            }
        };
        addr as *mut c_void
    }
}

struct GuestProcState {
    table: ProcTable,
    logged: HashSet<(String, String)>,
}

impl GuestProcState {
    fn new() -> Self {
        Self {
            table: ProcTable::default(),
            logged: HashSet::new(),
        }
    }

    fn should_log_once(&mut self, kind: &str, name: &str) -> bool {
        if name.len() >= 160 || self.logged.len() >= MAX_LOGGED_LOOKUPS {
            return false;
        }
        self.logged.insert((kind.to_owned(), name.to_owned()))
    }
}

static STATE: Mutex<Option<GuestProcState>> = Mutex::new(None);

fn state_lock() -> std::sync::MutexGuard<'static, Option<GuestProcState>> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn current_table() -> ProcTable {
    state_lock().as_ref().map(|s| s.table).unwrap_or_default()
}

fn should_log_lookup(kind: &str, name: &str) -> bool {
    let mut g = state_lock();
    let st = g.get_or_insert_with(GuestProcState::new);
    st.should_log_once(kind, name)
}

fn proc_lookup_with(
    table: &ProcTable,
    kind: &str,
    name: &CStr,
    handle: *mut c_void,
    device: bool,
) -> (*mut c_void, &'static str) {
    let driver = if device { table.real_gdpa } else { table.gipa };
    let res = lookup(
        name,
        |n| table.wrapped_ptr(n),
        |n| match driver {
            // SAFETY: caller provides the valid Vulkan handle and `n` lives through the call.
            Some(f) => unsafe { f(handle, n.as_ptr()) },
            None => null_mut(),
        },
    );
    let source = if res.address.is_null() {
        "NULL"
    } else if res.source.is_null() {
        "driver"
    } else {
        // SAFETY: `lookup` always sets `source` to a static C string literal.
        unsafe { CStr::from_ptr(res.source) }
            .to_str()
            .unwrap_or("driver")
    };
    let _ = kind;
    (res.address, source)
}

/// Registers the host's wrapped entry points and loader callbacks.
///
/// # Safety
///
/// When non-null, `table` must point to a valid `PnVkbGuestWrapped`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_guest_proc_init(table: *const PnVkbGuestWrapped) {
    if table.is_null() {
        return;
    }
    // SAFETY: caller supplies a valid table pointer.
    let raw = unsafe { &*table };
    let mut g = state_lock();
    let st = g.get_or_insert_with(GuestProcState::new);
    st.table = ProcTable::from_raw(raw);
}

/// Resolves a guest Vulkan entry via `vkGetInstanceProcAddr` (logging once per lookup kind).
///
/// # Safety
///
/// When non-null, `name` must be a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_guest_get_instance_proc_addr(
    instance: *mut c_void,
    name: *const c_char,
) -> *mut c_void {
    if name.is_null() {
        return null_mut();
    }
    // SAFETY: caller supplies a valid NUL-terminated C string.
    let c_name = unsafe { CStr::from_ptr(name) };
    let table = current_table();
    let (addr, source) = proc_lookup_with(&table, "vkGetInstanceProcAddr", c_name, instance, false);
    if let Some(text) = c_name
        .to_str()
        .ok()
        .filter(|text| should_log_lookup("vkGetInstanceProcAddr", text))
    {
        let suffix = if addr.is_null() {
            " (the game gets no function)"
        } else {
            ""
        };
        rt_config::log::log(format_args!(
            "[vk] guest vkGetInstanceProcAddr {text} -> {source}{suffix}"
        ));
    }
    addr
}

/// Resolves a guest Vulkan entry via `vkGetDeviceProcAddr` (logging once per lookup kind).
///
/// # Safety
///
/// When non-null, `name` must be a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_guest_get_device_proc_addr(
    device: *mut c_void,
    name: *const c_char,
) -> *mut c_void {
    if name.is_null() {
        return null_mut();
    }
    // SAFETY: caller supplies a valid NUL-terminated C string.
    let c_name = unsafe { CStr::from_ptr(name) };
    let table = current_table();
    let (addr, source) = proc_lookup_with(&table, "vkGetDeviceProcAddr", c_name, device, true);
    if let Some(text) = c_name
        .to_str()
        .ok()
        .filter(|text| should_log_lookup("vkGetDeviceProcAddr", text))
    {
        let suffix = if addr.is_null() {
            " (the game gets no function)"
        } else {
            ""
        };
        rt_config::log::log(format_args!(
            "[vk] guest vkGetDeviceProcAddr {text} -> {source}{suffix}"
        ));
    }
    addr
}

/// Resolves a direct ARM64 Vulkan import for the guest loader.
///
/// # Safety
///
/// When non-null, `name` must be a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_guest_import_resolve(
    name: *const c_char,
    enabled: bool,
) -> *mut c_void {
    if name.is_null() || !enabled {
        return null_mut();
    }
    // SAFETY: caller supplies a valid NUL-terminated C string.
    let c_name = unsafe { CStr::from_ptr(name) };
    if !c_name.to_bytes().starts_with(b"vk") {
        return null_mut();
    }
    if let Some(open) = current_table().open_loader {
        // SAFETY: registered once by `vka_guest.c`.
        unsafe { open() };
    }
    let table = current_table();
    let wrapped = table.wrapped_ptr(c_name);
    if !wrapped.is_null() {
        return wrapped;
    }
    // SAFETY: `c_name` is a valid NUL-terminated C string.
    if !unsafe { pn_vkb_guest_direct(c_name.as_ptr()) } {
        if let Ok(text) = c_name.to_str() {
            rt_config::log::log(format_args!(
                "[vk] guest Vulkan import {text}: not on the list (named stub)"
            ));
        }
        return null_mut();
    }
    let Some(sym) = table.loader_sym else {
        return null_mut();
    };
    // SAFETY: `c_name` is a valid NUL-terminated C string.
    let ptr = unsafe { sym(c_name.as_ptr()) };
    if let Some(text) = c_name.to_str().ok().filter(|_| ptr.is_null()) {
        rt_config::log::log(format_args!(
            "[RED] vk: guest Vulkan: the selected Android loader does not export {text} (named stub)"
        ));
    }
    ptr
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    static GIPA_CALLS: AtomicUsize = AtomicUsize::new(0);
    static GDPA_CALLS: AtomicUsize = AtomicUsize::new(0);
    static OPEN_CALLS: AtomicUsize = AtomicUsize::new(0);
    static SYM_CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn mock_gipa(handle: *mut c_void, name: *const c_char) -> *mut c_void {
        GIPA_CALLS.fetch_add(1, Relaxed);
        let n = unsafe { CStr::from_ptr(name) };
        if n == c"vkCoreOnly" && handle as usize == 0x1111 {
            return 0xA001 as *mut c_void;
        }
        if n == c"vkInstOnly" && handle as usize == 0x1111 {
            return 0xA002 as *mut c_void;
        }
        null_mut()
    }

    unsafe extern "C" fn mock_gdpa(handle: *mut c_void, name: *const c_char) -> *mut c_void {
        GDPA_CALLS.fetch_add(1, Relaxed);
        let n = unsafe { CStr::from_ptr(name) };
        if n == c"vkDevOnly" && handle as usize == 0x2222 {
            return 0xB001 as *mut c_void;
        }
        null_mut()
    }

    unsafe extern "C" fn mock_open() {
        OPEN_CALLS.fetch_add(1, Relaxed);
    }

    unsafe extern "C" fn mock_sym(name: *const c_char) -> *mut c_void {
        SYM_CALLS.fetch_add(1, Relaxed);
        let n = unsafe { CStr::from_ptr(name) };
        if n == c"vkCmdDraw" {
            return 0xC001 as *mut c_void;
        }
        null_mut()
    }

    fn test_table(with_gdpa: bool) -> ProcTable {
        ProcTable {
            create_instance: 0xD001,
            queue_present: 0xD002,
            queue_submit: 0xD003,
            gipa: Some(mock_gipa),
            real_gdpa: if with_gdpa { Some(mock_gdpa) } else { None },
            open_loader: Some(mock_open),
            loader_sym: Some(mock_sym),
            ..Default::default()
        }
    }

    #[test]
    fn wrapped_entries_and_self_proc_addr_precedence() {
        let t = test_table(true);
        assert_eq!(t.wrapped_ptr(c"vkCreateInstance") as usize, 0xD001);
        assert_eq!(t.wrapped_ptr(c"vkQueuePresentKHR") as usize, 0xD002);
        assert_eq!(t.wrapped_ptr(c"vkQueueSubmit") as usize, 0xD003);
        assert_eq!(
            t.wrapped_ptr(c"vkGetInstanceProcAddr") as usize,
            pn_vkb_guest_get_instance_proc_addr as *const () as usize
        );
        assert_eq!(
            t.wrapped_ptr(c"vkGetDeviceProcAddr") as usize,
            pn_vkb_guest_get_device_proc_addr as *const () as usize
        );
        assert!(t.wrapped_ptr(c"vkTotallyUnknown").is_null());
    }

    #[test]
    fn proc_lookup_handles_instance_device_khr_retry_and_missing_gdpa() {
        GIPA_CALLS.store(0, Relaxed);
        GDPA_CALLS.store(0, Relaxed);
        let t = test_table(true);
        let inst = 0x1111 as *mut c_void;
        let dev = 0x2222 as *mut c_void;

        let (p, src) = proc_lookup_with(
            &t,
            "vkGetInstanceProcAddr",
            c"vkQueuePresentKHR",
            inst,
            false,
        );
        assert_eq!((p as usize, src), (0xD002, "wrapped"));

        let (p, src) = proc_lookup_with(&t, "vkGetInstanceProcAddr", c"vkInstOnly", inst, false);
        assert_eq!((p as usize, src), (0xA002, "driver"));

        let (p, src) = proc_lookup_with(&t, "vkGetInstanceProcAddr", c"vkCoreOnlyKHR", inst, false);
        assert_eq!((p as usize, src), (0xA001, "driver core"));

        let (p, src) = proc_lookup_with(&t, "vkGetDeviceProcAddr", c"vkDevOnly", dev, true);
        assert_eq!((p as usize, src), (0xB001, "driver"));

        let (p, src) = proc_lookup_with(&t, "vkGetDeviceProcAddr", c"vkUnknown", dev, true);
        assert_eq!((p, src), (null_mut(), "NULL"));

        let no_gdpa = test_table(false);
        let (p, src) = proc_lookup_with(&no_gdpa, "vkGetDeviceProcAddr", c"vkDevOnly", dev, true);
        assert_eq!((p, src), (null_mut(), "NULL"));

        assert!(GIPA_CALLS.load(Relaxed) >= 3);
        assert!(GDPA_CALLS.load(Relaxed) >= 2);
    }

    #[test]
    fn log_once_per_kind_and_name_respects_length_limit() {
        let mut st = GuestProcState::new();
        assert!(st.should_log_once("vkGetInstanceProcAddr", "vkFoo"));
        assert!(!st.should_log_once("vkGetInstanceProcAddr", "vkFoo"));
        assert!(st.should_log_once("vkGetDeviceProcAddr", "vkFoo"));
        assert!(!st.should_log_once("vkGetDeviceProcAddr", "vkFoo"));
        let long_name = "v".repeat(160);
        assert!(!st.should_log_once("vkGetInstanceProcAddr", &long_name));
    }

    #[test]
    fn null_disabled_non_vk_and_import_resolution() {
        OPEN_CALLS.store(0, Relaxed);
        SYM_CALLS.store(0, Relaxed);
        let raw = PnVkbGuestWrapped {
            create_instance: 0xD001 as *mut c_void,
            enumerate_instance_ext: null_mut(),
            create_vi_surface: null_mut(),
            create_graphics_pipelines: null_mut(),
            queue_present: 0xD002 as *mut c_void,
            create_swapchain: null_mut(),
            destroy_swapchain: null_mut(),
            destroy_surface: null_mut(),
            acquire_next_image: null_mut(),
            surface_support: null_mut(),
            surface_caps: null_mut(),
            surface_formats: null_mut(),
            surface_present_modes: null_mut(),
            get_swapchain_images: null_mut(),
            get_device_queue: null_mut(),
            create_shader_module: null_mut(),
            create_compute_pipelines: null_mut(),
            device_wait_idle: null_mut(),
            wait_for_fences: null_mut(),
            enumerate_physical_devices: null_mut(),
            create_pipeline_cache: null_mut(),
            create_device: null_mut(),
            queue_submit: null_mut(),
            queue_wait_idle: null_mut(),
            gipa: Some(mock_gipa),
            real_gdpa: Some(mock_gdpa),
            open_loader: Some(mock_open),
            loader_sym: Some(mock_sym),
        };
        unsafe {
            pn_vkb_guest_proc_init(&raw);
            assert!(pn_vkb_guest_get_instance_proc_addr(null_mut(), core::ptr::null()).is_null());
            assert!(pn_vkb_guest_get_device_proc_addr(null_mut(), core::ptr::null()).is_null());
            assert!(pn_vkb_guest_import_resolve(core::ptr::null(), true).is_null());
            assert!(pn_vkb_guest_import_resolve(c"glDrawArrays".as_ptr(), true).is_null());
            assert!(pn_vkb_guest_import_resolve(c"vkCmdDraw".as_ptr(), false).is_null());
            assert_eq!(OPEN_CALLS.load(Relaxed), 0);

            assert_eq!(
                pn_vkb_guest_import_resolve(c"vkCreateInstance".as_ptr(), true) as usize,
                0xD001
            );
            assert_eq!(
                pn_vkb_guest_import_resolve(c"vkCmdDraw".as_ptr(), true) as usize,
                0xC001
            );
            assert!(pn_vkb_guest_import_resolve(c"vkQueueBindSparse".as_ptr(), true).is_null());
            assert_eq!(OPEN_CALLS.load(Relaxed), 3);
            assert_eq!(SYM_CALLS.load(Relaxed), 1);
        }
    }
}
