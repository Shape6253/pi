// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
// Based on igawa6's C implementation in engine/gfx/vk_android/vka_capture.c.
//! The capture in a host: the hooks `rt-nvn` calls at each submission and present, the file, the readback of images and the
//! presented picture, and what the capture asks the replay's tables for. The replayer (`vka_replay.c`) takes its copies, the
//! digest and the interface hashes from here too.
//!
//! Only a host holds it, as it calls back into C: the Android one, and with the feature `c-host` the desktop replay and the
//! comparison with the C it was (`tests/old_c/compare_capture.c`).

use super::{
    Capture, PnVkbCapHost, PnVkbCapPresent, PnVkbCapSub, PnVkbCapTexture, picture, pn_vkb_cap_addr,
    pn_vkb_cap_obj, subresources, with,
};
use crate::pipeline::cache;
use crate::pipeline::shaders::PnVkbProgramShaders;
use crate::texture::whole;
use rt_config::PnConfigStrId;
use rt_config::env_store::switches_in_environment;
use rt_config::log::log;
use rt_ir::IR_SCHEMA_VERSION;
use rt_ir::objects::{PnNvnProgram, PnNvnTexture};
use rt_pso::bind_walk::{PnVkaBind, PnVkaEntry};
use rt_texture::image::PnTexImg;
use rt_texture::sampler::PnTexSampler;
use std::ffi::{CStr, c_char, c_int, c_uint, c_ulong, c_void};
use std::io::Write;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// What [`pn_vkb_cap_iface`] hashes, by number: a capture of another one is not comparable (1 and 2 were the Mac's).
pub const PN_VKB_CAP_IFACE: u32 = 101;

/// `cap_ops` (`PnNvnCapOps`).
#[repr(C)]
struct Ops {
    addr: unsafe extern "C" fn(*mut c_void, *mut u64, u64, c_int) -> c_int,
    obj: unsafe extern "C" fn(*mut c_void, c_int, *mut u64, *mut u8, u32) -> c_int,
}

/// `cap_writer` (`PnNvnCapWriter`), all zero: no file.
#[repr(C)]
struct Writer {
    file: *mut c_void,
    raw: u64,
    failed: bool,
}

// SAFETY: a boxed file, used under the lock.
unsafe impl Send for Writer {}

/// cbindgen:ignore
#[allow(improper_ctypes, unused_doc_comments)] // PnTexImg holds Vulkan handles; the line above is for cbindgen
unsafe extern "C" {
    // rt-nvn capture.rs, which this crate does not depend on
    fn pn_nvn_cap_open(w: *mut Writer, path: *const c_char) -> bool;
    fn pn_nvn_cap_begin(w: *mut Writer, tag: u32, submit: u32, n: u64);
    fn pn_nvn_cap_bytes(w: *mut Writer, data: *const c_void, n: usize);
    fn pn_nvn_cap_close(w: *mut Writer) -> bool;
    fn pn_nvn_cap_layout() -> *const c_char;
    fn pn_nvn_cap_record(
        op: u32,
        p: *mut u8,
        size: u32,
        ops: *const Ops,
        ctx: *mut c_void,
    ) -> c_int;
    // rt-nvn host/pools.rs, host/desc_pools.rs, host/programs.rs
    fn nvn_host_readable(addr: u64, n: u64) -> c_int;
    fn nvn_dpool_base(pool: *const c_void, texture: c_int) -> c_int;
    fn prog_key(p: *const PnNvnProgram, stage: u32, key: *mut u8) -> c_int;
    // plat_android.c, hle_time.c, main.c, loader.c, hle_thread.c
    fn plat_sha256(p: *const c_void, n: usize, out: *mut u8);
    safe fn now_ns() -> u64;
    static g_t0_ns: u64;
    safe fn dm_module_dir() -> *const c_char;
    /// 0: every thread of the game stands still until `dm_guest_resume_all`.
    safe fn dm_guest_stop_all(timeout_ns: u64) -> c_int;
    safe fn dm_guest_resume_all();
    // zlib
    safe fn compressBound(n: c_ulong) -> c_ulong;
    fn compress2(to: *mut u8, room: *mut c_ulong, p: *const u8, n: c_ulong, level: c_int) -> c_int;
    fn crc32(crc: c_ulong, p: *const u8, n: c_uint) -> c_ulong;
    // vka_exec.c
    safe fn gpb_finish();
    safe fn gpb_sub_begin();
    safe fn gpb_sub_commit() -> u64;
    safe fn vka_frame() -> u64;
    safe fn vka_nvn2() -> c_int;
    safe fn vka_origin_ll() -> c_int;
    safe fn vka_queue_origin_ll() -> c_int;
    safe fn vka_present_origin_ll() -> c_int;
    safe fn vka_depth_zero() -> c_int;
    // vka_dev.c, vka_driver.c, vka_rt_config.c, vka_shader.c
    safe fn vka_hung() -> c_int;
    safe fn vka_driver_tag() -> *const c_char;
    safe fn vka_rt_str(id: PnConfigStrId) -> *const c_char;
    safe fn vka_shader_lib_path() -> *const c_char;
    fn vka_prog_shaders(p: *const PnNvnProgram, out: *mut PnVkbProgramShaders) -> c_int;
    // vka_mem.c, vka_shadow.c
    fn vka_pools(lo: *mut u64, size: *mut u64, max: c_int) -> c_int;
    fn vka_shadow_on() -> c_int;
    fn vka_shadow_cap_page(addr: usize, n: usize) -> *const u8;
    safe fn vka_shadow_cap_prepare();
    // vka_tex.c
    fn vka_tex_acquire(serial: u64) -> *mut PnTexImg;
    fn vka_tex_drop(image: *mut PnTexImg);
    fn vka_tex_live_refs(out: *mut *mut PnTexImg, max: c_int) -> c_int;
    fn vka_tex_own(image: *mut PnTexImg, cmd: *mut c_void);
    safe fn vka_cap_freeze_tex(on: c_int);
    fn vka_cap_cpuw(serial: u64) -> c_int;
    fn vka_cap_shared(t: *const PnNvnTexture) -> *mut PnTexImg;
    fn vka_cap_sreg(id: c_int, out: *mut PnTexSampler, n: *mut c_int) -> c_int;
    fn vka_cap_treg(
        index: c_int,
        t: *mut PnNvnTexture,
        view: *mut c_void,
        has_view: *mut u8,
        image: *mut u8,
        n: *mut c_int,
        id: *mut c_int,
    ) -> c_int;
    // vka_replay.c
    fn vka_cap_names(out: *mut PnVkbCapNames);
}

/// What this build and the game are called, each a C string (`vka_cap_names`, `vka_replay.c`).
#[repr(C)]
pub struct PnVkbCapNames {
    pub chain: *const c_char,
    pub vk_chain: *const c_char,
    /// The shader library's path in the pack.
    pub library: *const c_char,
    /// Of the pipeline cache's file (`VKA_PCACHE_GEN`).
    pub generation: *const c_char,
    pub title: *const c_char,
    pub build: *const c_char,
    pub device: *const c_char,
}

/// The bytes of a C string, `None` for null and "".
fn text<'a>(p: *const c_char) -> Option<&'a [u8]> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the host's strings end with a NUL and stay for the process.
    Some(unsafe { CStr::from_ptr(p) }.to_bytes()).filter(|t| !t.is_empty())
}

fn setting(id: PnConfigStrId) -> Option<&'static [u8]> {
    text(vka_rt_str(id))
}

fn hung() -> bool {
    vka_hung() != 0
}

/// A file's path, of a C string.
fn path_of(p: &CStr) -> Option<&Path> {
    p.to_str().ok().map(Path::new)
}

// ---------- The file ----------

static FILE: Mutex<Writer> = Mutex::new(Writer {
    file: null_mut(),
    raw: 0,
    failed: false,
});

fn file() -> MutexGuard<'static, Writer> {
    FILE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn begin(tag: u32, submit: u32, n: u64) {
    // SAFETY: a writer, with a file or without.
    unsafe { pn_nvn_cap_begin(&mut *file(), tag, submit, n) }
}

fn bytes(p: &[u8]) {
    // SAFETY: as above, and the slice's bytes.
    unsafe { pn_nvn_cap_bytes(&mut *file(), p.as_ptr().cast(), p.len()) }
}

fn put(tag: &[u8; 4], content: &[u8]) {
    begin(u32::from_le_bytes(*tag), 0, content.len() as u64);
    bytes(content);
}

/// Makes the file and writes what the capture is of.
fn start(path: &CStr, frame: c_int) -> bool {
    gpb_finish(); // the replay's state in the header is the last submission's
    if let Some(folder) = path_of(path).and_then(Path::parent) {
        _ = std::fs::create_dir_all(folder);
    }
    // SAFETY: a writer without a file, and a path.
    if !unsafe { pn_nvn_cap_open(&mut *file(), path.as_ptr()) } {
        let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        log(format_args!(
            "[RED] DM_NVN_CAPTURE: cannot write {} (errno {errno}): capture off",
            path.to_string_lossy()
        ));
        return false;
    }
    head(frame);
    true
}

/// The library the replay loads (`vka_shader.c` `lib_load`): the one loaded, which may be an older one of the same kind while
/// the update runs, else the setting's or the pack's.
fn library(names: &PnVkbCapNames) -> Vec<u8> {
    let loaded = text(vka_shader_lib_path()).or_else(|| setting(PnConfigStrId::Shlib));
    loaded.map(<[u8]>::to_vec).unwrap_or_else(|| {
        let folder = text(dm_module_dir()).unwrap_or(b".");
        let library = text(names.library).unwrap_or_default();
        [folder, b"/shaders/", library].concat()
    })
}

fn pipeline_cache(names: &PnVkbCapNames) -> Option<Vec<u8>> {
    if let Some(file) = setting(PnConfigStrId::Pcache) {
        return Some(file.to_vec());
    }
    let folder = String::from_utf8_lossy(setting(PnConfigStrId::Temp)?);
    let driver = vka_driver_tag();
    // SAFETY: a string of the host's.
    let driver = (!driver.is_null()).then(|| unsafe { CStr::from_ptr(driver) }.to_string_lossy());
    let generation = String::from_utf8_lossy(text(names.generation).unwrap_or_default());
    Some(cache::name(&folder, driver.as_deref(), &generation).into_bytes())
}

fn head(frame: c_int) {
    // SAFETY: a place for the pointers, which it sets.
    let names = unsafe {
        let mut names = std::mem::zeroed();
        vka_cap_names(&mut names);
        names
    };
    let mut h = Vec::new();
    let mut line = |key: &str, value: &[u8]| {
        h.extend_from_slice(key.as_bytes());
        h.push(b'\t');
        h.extend_from_slice(value);
        h.push(b'\n');
    };
    let number = |n: u64| n.to_string().into_bytes();
    line("format", b"1"); // PN_NVN_CAP_VERSION
    line("ir_schema", &number(IR_SCHEMA_VERSION.into()));
    line("backend", b"vulkan");
    line("iface", &number(PN_VKB_CAP_IFACE.into()));
    line("chain", text(names.chain).unwrap_or_default());
    line("vk_chain", text(names.vk_chain).unwrap_or_default());
    let commit = setting(PnConfigStrId::BuildCommit);
    line("commit", commit.unwrap_or(b"unknown"));
    line("title", text(names.title).unwrap_or_default());
    line("build", text(names.build).unwrap_or_default());
    line("frame", frame.to_string().as_bytes());
    line("frames", b"1");
    line("mtl_frame", &number(vka_frame()));
    line("vk_shlib", &library(&names));
    if let Some(file) = pipeline_cache(&names) {
        line("vk_pcache", &file);
    }
    line("device", text(names.device).unwrap_or_default());
    for (key, value) in switches_in_environment() {
        let key = key.as_encoded_bytes();
        if key != b"DM_NVN_CAPTURE" {
            line("env", &[key, b"=", value.as_encoded_bytes()].concat());
        }
    }
    put(b"HEAD", &h);
    // SAFETY: a string for the process.
    put(
        b"LAYT",
        unsafe { CStr::from_ptr(pn_nvn_cap_layout()) }.to_bytes(),
    );
    let state = format!(
        "tex_pool_n\t0\norigin_ll\t{}\nqueue_origin_ll\t{}\ndepth_zero\t{}\nnvn2\t{}\n",
        vka_origin_ll(),
        vka_queue_origin_ll(),
        vka_depth_zero(),
        vka_nvn2()
    );
    put(b"STAT", state.as_bytes());
}

fn close() -> (u64, bool) {
    let mut w = file();
    let raw = w.raw;
    // SAFETY: a writer, with a file or without.
    (raw, unsafe { pn_nvn_cap_close(&mut *w) })
}

// ---------- The game's threads ----------

/// [`stop`] ran, and the game's threads did stop: [`nvn_cap_submit_end`] undoes both.
static HELD: AtomicBool = AtomicBool::new(false);
static STOPPED: AtomicBool = AtomicBool::new(false);

fn stop() {
    static SAID: AtomicBool = AtomicBool::new(false);
    gpb_finish();
    HELD.store(true, Relaxed);
    let stopped = dm_guest_stop_all(200_000_000) == 0;
    STOPPED.store(stopped, Relaxed);
    if !stopped && !SAID.swap(true, Relaxed) {
        log(format_args!(
            "[RED] DM_NVN_CAPTURE: guest threads did not stop in 200 ms: continuing"
        ));
    }
    gpb_sub_begin();
    gpb_sub_commit();
    gpb_finish();
    vka_cap_freeze_tex(1);
    vka_shadow_cap_prepare();
}

// ---------- What the replay's tables hold ----------

fn record(op: u32, payload: *mut u8, size: u32, capture: *mut Capture) -> bool {
    static OPS: Ops = Ops {
        addr: pn_vkb_cap_addr,
        obj: pn_vkb_cap_obj,
    };
    // SAFETY: the caller's record; the two functions take the capture.
    unsafe { pn_nvn_cap_record(op, payload, size, &OPS, capture.cast()) != 0 }
}

fn texture(index: c_int, e: &mut PnVkbCapTexture) -> bool {
    let view = e.view.as_mut_ptr().cast();
    // SAFETY: a place for each of an entry's fields; `view` is a `view_t`.
    unsafe {
        vka_cap_treg(
            index,
            &mut e.texture,
            view,
            &mut e.has_view,
            &mut e.image,
            null_mut(),
            &mut e.id,
        ) != 0
    }
}

fn textures() -> c_int {
    let (mut n, none) = (0, null_mut());
    // SAFETY: no entry is asked for, only how many there are.
    unsafe { vka_cap_treg(-1, null_mut(), null_mut(), none, none, &mut n, null_mut()) };
    n
}

fn sampler(id: c_int, out: &mut PnTexSampler) -> bool {
    // SAFETY: a place for the entry.
    unsafe { vka_cap_sreg(id, out, null_mut()) != 0 }
}

fn samplers() -> c_int {
    let (mut n, mut unused) = (0, PnTexSampler::default());
    // SAFETY: as in `textures`.
    unsafe { vka_cap_sreg(-1, &mut unused, &mut n) };
    n
}

fn read(im: &PnTexImg, subs: &[PnVkbCapSub], out: &mut [u8]) -> Result<(), &'static str> {
    whole::read(im, subs, out, hung())
}

fn program(p: *const PnNvnProgram, key: &mut [[u8; 8]; 6], iface: &mut [u64; 6]) -> u8 {
    // SAFETY: the caller's program object.
    let stages = unsafe { (*p).nstage };
    let mut ok = 0;
    for (s, key) in key.iter_mut().enumerate().take(stages as usize) {
        // SAFETY: as above, and room for a key.
        if unsafe { prog_key(p, s as u32, key.as_mut_ptr()) } != 0 {
            ok |= 1 << s;
        }
    }
    // SAFETY: as above.
    unsafe { pn_vkb_cap_iface(p, iface) };
    ok
}

// ---------- Pictures ----------

/// A PNG (8-bit RGBA) of an image's rows, packed. False: a format it cannot show, or no file.
fn png(path: &CStr, px: &[u8], [w, h]: [u32; 2], format: i32, flip: bool) -> bool {
    let Some(rows) = picture(px, w, h, format, flip) else {
        return false;
    };
    let mut size = compressBound(rows.len() as c_ulong);
    let mut packed = vec![0; size as usize];
    let Some(mut file) = path_of(path).and_then(|p| std::fs::File::create(p).ok()) else {
        return false;
    };
    // SAFETY: the rows, and as much room as it asks for.
    let r = unsafe {
        let (to, from) = (packed.as_mut_ptr(), rows.as_ptr());
        compress2(to, &mut size, from, rows.len() as c_ulong, 1)
    };
    if r != 0 {
        return false;
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |name: &[u8; 4], content: &[u8]| {
        out.extend_from_slice(&(content.len() as u32).to_be_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(content);
        // SAFETY: the slices' bytes.
        let crc = unsafe {
            let crc = crc32(0, name.as_ptr(), 4);
            match content.len() {
                0 => crc,
                n => crc32(crc, content.as_ptr(), n as c_uint),
            }
        };
        out.extend_from_slice(&(crc as u32).to_be_bytes());
    };
    let [a, b] = [w, h].map(u32::to_be_bytes);
    chunk(b"IHDR", &[&a[..], &b, &[8, 6, 0, 0, 0]].concat());
    chunk(b"IDAT", &packed[..size as usize]);
    chunk(b"IEND", &[]);
    file.write_all(&out).is_ok()
}

/// Level 0, layer 0 of an image's colour or depth, rows packed; `None`: it cannot be read back.
fn level0(im: &PnTexImg) -> Option<Vec<u8>> {
    let first = *subresources(im).first().filter(|_| im.inited != 0)?;
    let mut out = vec![0; first.bytes as usize];
    read(im, &[first], &mut out).ok()?;
    Some(out)
}

/// The presented texture's level 0 with its digest and size; `path`: a picture of it goes there.
fn shown(
    t: *const PnNvnTexture,
    path: Option<&CStr>,
    flip: bool,
    out: &mut PnVkbCapPresent,
) -> Option<Vec<u8>> {
    gpb_finish();
    // SAFETY: null or a texture object; its image is held until the drop.
    let image = unsafe {
        let serial = t.as_ref().map(|t| t.serial).filter(|s| *s != 0)?;
        vka_tex_acquire(serial)
    };
    // SAFETY: as above.
    let im = unsafe { image.as_ref() }?;
    let px = level0(im);
    if let Some(px) = &px {
        // SAFETY: the pixels, and room for a digest.
        unsafe { plat_sha256(px.as_ptr().cast(), px.len(), out.sha256.as_mut_ptr()) };
        out.bytes = px.len() as u64;
        (out.width, out.height, out.pixfmt) = (im.w, im.h, im.f.vk as u32);
        if let Some(path) = path.filter(|p| !p.is_empty())
            && !png(path, px, [im.w, im.h], im.f.vk, flip)
        {
            let (path, format) = (path.to_string_lossy(), im.f.vk);
            log(format_args!("[vk] {path}: no picture of VkFormat {format}"));
        }
    }
    // SAFETY: held above, and not used any more.
    unsafe { vka_tex_drop(image) };
    px
}

fn presented(t: *const PnNvnTexture, path: &CStr, out: &mut PnVkbCapPresent) -> Option<Vec<u8>> {
    let px = shown(t, Some(path), vka_present_origin_ll() != 0, out);
    vka_shadow_cap_prepare();
    px
}

// ---------- The hooks ----------

static HOST: PnVkbCapHost = PnVkbCapHost {
    setting: || vka_rt_str(PnConfigStrId::NvnCapture),
    // SAFETY: set before the game runs.
    now: || now_ns().wrapping_sub(unsafe { g_t0_ns }),
    start,
    begin,
    bytes,
    close,
    stop,
    record,
    shadow_on: vka_shadow_on,
    page: vka_shadow_cap_page,
    readable: nvn_host_readable,
    pools: vka_pools,
    texture,
    textures,
    sampler,
    samplers,
    cpu_written: vka_cap_cpuw,
    image: vka_tex_acquire,
    shared: vka_cap_shared,
    live: vka_tex_live_refs,
    release: vka_tex_drop,
    read,
    program,
    desc_base: nvn_dpool_base,
    presented,
};

/// `nvnQueueSubmitCommands`, under the submissions' lock and before the submission is replayed: its `n` command handles.
///
/// # Safety
///
/// `handles` is null or has `n` handles whose segments the caller could replay.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nvn_cap_submit(n: c_int, handles: *const u64) {
    let n = if handles.is_null() { 0 } else { n.max(0) };
    let handles = match n {
        0 => &[],
        // SAFETY: as documented.
        n => unsafe { std::slice::from_raw_parts(handles, n as usize) },
    };
    with(&HOST, |c| c.submission(handles));
}

/// After it: the threads [`stop`] stopped run again.
#[unsafe(no_mangle)]
pub extern "C" fn nvn_cap_submit_end() {
    if !HELD.swap(false, Relaxed) {
        return;
    }
    gpb_finish();
    vka_cap_freeze_tex(0);
    if STOPPED.swap(false, Relaxed) {
        dm_guest_resume_all();
    }
}

/// `nvnQueuePresentTexture`, before the present is queued.
///
/// # Safety
///
/// `t` is null or the texture, `crop` null or its rectangle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nvn_cap_present(t: *const PnNvnTexture, crop: *const [i32; 4]) {
    // SAFETY: as documented.
    with(&HOST, |c| c.present(t, unsafe { crop.as_ref() }));
}

// ---------- The replayer's ----------

/// C's own memory with these bytes, which `free` takes back.
fn for_c(bytes: Option<Vec<u8>>, n: *mut usize) -> *mut u8 {
    let Some(bytes) = bytes else {
        return null_mut();
    };
    // SAFETY: room for them; the callers document `n`.
    unsafe {
        let p = libc::malloc(bytes.len().max(1)).cast::<u8>();
        if !p.is_null() {
            p.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
            *n = bytes.len();
        }
        p
    }
}

/// Starts work outside the submissions: a `VkCommandBuffer` that comes after everything submitted. Null: none.
/// [`pn_vkb_cap_run`] or [`pn_vkb_cap_fill`] ends it.
#[unsafe(no_mangle)]
pub extern "C" fn pn_vkb_cap_begin() -> *mut c_void {
    whole::begin()
}

/// Submits that work and waits for it. False: the GPU did not finish it.
#[unsafe(no_mangle)]
pub extern "C" fn pn_vkb_cap_run() -> bool {
    whole::end(hung())
}

/// Copies a capture's subresources, `n` in `captured` with their bytes one after the other in the `size` at `pixels`, into an
/// image and ends the work `cmd` is of. Null = done, else what went wrong.
///
/// # Safety
///
/// `cmd` is from [`pn_vkb_cap_begin`], `image` is held; `captured` and `pixels` have as much, at any alignment.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_cap_fill(
    cmd: *mut c_void,
    image: *mut PnTexImg,
    captured: *const PnVkbCapSub,
    n: u32,
    pixels: *const u8,
    size: usize,
) -> *const c_char {
    // SAFETY: as documented.
    let subs = subresources(unsafe { &*image });
    let same = subs.len() == n as usize
        && (0..subs.len())
            // SAFETY: as documented.
            .all(|i| subs[i].bytes == unsafe { captured.add(i).read_unaligned() }.bytes);
    if !same || subs.iter().map(|s| s.bytes).sum::<u64>() > size as u64 {
        whole::end(hung());
        return c"its subresources differ from the capture's".as_ptr();
    }
    // SAFETY: as documented. A zero-shared image gets memory of its own first.
    let (im, pixels) = unsafe {
        vka_tex_own(image, cmd);
        (&*image, std::slice::from_raw_parts(pixels, size))
    };
    whole::write(cmd, im, &subs, pixels, hung()).map_or_else(CStr::as_ptr, |()| null())
}

/// Level 0, layer 0 of an image's colour or depth, rows packed, for `free`; `n` gets its size. Null: it cannot be read back.
///
/// # Safety
///
/// `image` is held, `n` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_cap_level0(image: *const PnTexImg, n: *mut usize) -> *mut u8 {
    // SAFETY: as documented.
    for_c(level0(unsafe { &*image }), n)
}

/// A PNG at `path` of `n` bytes of rows, packed, in a `VkFormat`; `flip`: the bottom row first. False: a format it cannot show, or no
/// file.
///
/// # Safety
///
/// `path` is a C string, `pixels` has `n` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_cap_png(
    path: *const c_char,
    pixels: *const u8,
    n: usize,
    width: u32,
    height: u32,
    format: i32,
    flip: bool,
) -> bool {
    // SAFETY: as documented.
    let (path, pixels) = unsafe { (CStr::from_ptr(path), std::slice::from_raw_parts(pixels, n)) };
    png(path, pixels, [width, height], format, flip)
}

/// The presented texture as a capture has it: `out` gets the digest and size of its level 0, whose pixels are returned for
/// `free`. `path`: a picture of it goes there, "" = none. Null: it cannot be read back.
///
/// # Safety
///
/// `t` is null or a texture, `path` a C string; `out` and `n` are writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_cap_digest(
    t: *const PnNvnTexture,
    path: *const c_char,
    flip: bool,
    out: *mut PnVkbCapPresent,
    n: *mut usize,
) -> *mut u8 {
    // SAFETY: as documented.
    let px = unsafe { shown(t, Some(CStr::from_ptr(path)), flip, &mut *out) };
    for_c(px, n)
}

/// Per NVN stage of a program, a hash of the binding records of the library entry it resolves to, 0 = none: a replay whose
/// library gives another refuses the capture.
///
/// # Safety
///
/// `p` is null or a program, `out` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_cap_iface(p: *const PnNvnProgram, out: *mut [u64; 6]) {
    // SAFETY: as documented; the shaders live as long as the process, their entries and records with them.
    unsafe {
        let out = &mut *out;
        *out = [0; 6];
        let mut found = std::mem::zeroed::<PnVkbProgramShaders>();
        if p.is_null() || vka_prog_shaders(p, &mut found) == 0 {
            return;
        }
        for (out, shader) in out.iter_mut().zip(found.shaders) {
            let Some(shader) = shader.as_ref().map(|s| &s.drawn.shader) else {
                continue;
            };
            let Some(e) = shader.entry.cast::<PnVkaEntry>().as_ref() else {
                continue;
            };
            let first = [shader.key, e.bind_count.into(), e.vin_types];
            let mut hashed = first.map(u64::to_ne_bytes).concat();
            hashed.extend(e.vin_mask.to_ne_bytes());
            if !shader.binds.is_null() {
                let n = usize::from(e.bind_count) * size_of::<PnVkaBind>();
                hashed.extend(std::slice::from_raw_parts(shader.binds.cast::<u8>(), n));
            }
            let mut digest = [0; 32];
            plat_sha256(hashed.as_ptr().cast(), hashed.len(), digest.as_mut_ptr());
            let [a, b, c, d, e, f, g, h, ..] = digest;
            *out = u64::from_ne_bytes([a, b, c, d, e, f, g, h]) | 1;
        }
    }
}
