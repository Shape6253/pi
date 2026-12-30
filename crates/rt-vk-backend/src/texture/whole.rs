// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
// Based on igawa6's C implementation in engine/gfx/vk_android/vka_capture.c.
//! Whole subresources out of an image and into one, for the frame capture and its replayer: work of its own outside the
//! submissions, waited for. One at a time.

use super::read::memory_type;
use super::vk::*;
use super::{Tex, lock, tex};
use crate::diag::PnVkbCapSub;
use rt_texture::image::PnTexImg;
use std::ffi::{CStr, c_int};
use std::ptr::{null, null_mut};
use std::sync::Mutex;

/// The command buffer and the fence of that work.
struct OneOff {
    pool: u64,
    cmd: Handle,
    fence: u64,
    open: bool,
}

impl OneOff {
    const NONE: OneOff = OneOff {
        pool: 0,
        cmd: null_mut(),
        fence: 0,
        open: false,
    };
}

// SAFETY: a command buffer is used by one thread at a time, not by a certain one.
unsafe impl Send for OneOff {}

static ONE_OFF: Mutex<OneOff> = Mutex::new(OneOff::NONE);

/// A buffer the CPU sees, mapped.
struct Staging {
    buffer: u64,
    memory: u64,
    map: *mut u8,
}

/// Every subresource begins at a multiple of 16 bytes: where each does, and where the next would.
fn offsets(subs: &[PnVkbCapSub]) -> (Vec<u64>, u64) {
    let mut end = 0u64;
    let mut place = |s: &PnVkbCapSub| {
        let from = end;
        end = end.wrapping_add(s.bytes.wrapping_add(15) & !15);
        from
    };
    (subs.iter().map(&mut place).collect(), end)
}

impl Tex {
    /// A full barrier; `DM_VK_GPUPROF`'s report names its site.
    fn whole_barrier(&self, cmd: Handle, line: u32) {
        // SAFETY: a command buffer being recorded, and a literal.
        unsafe { (self.host.barrier)(cmd, c"whole.rs".as_ptr(), line as c_int) }
    }

    fn one_off(&self) -> Result<OneOff, i32> {
        let device = self.device();
        let info = CommandPoolInfo {
            flags: POOL_RESET_COMMAND_BUFFER,
            family: self.dev.queue_family,
            ..Default::default()
        };
        let mut made = OneOff::NONE;
        made.pool = Vk::make(device, self.vk.create_command_pool, &info)?;
        let info = CommandBufferInfo {
            pool: made.pool,
            count: 1,
            ..Default::default()
        };
        // SAFETY: room for the one it makes.
        match unsafe { (self.vk.allocate_command_buffers)(device, &info, &mut made.cmd) } {
            0 => {}
            r => return Err(r),
        }
        made.fence = Vk::make(device, self.vk.create_fence, &FenceInfo::default())?;
        Ok(made)
    }

    fn staging(&self, bytes: u64) -> Option<Staging> {
        let mut s = Staging {
            buffer: 0,
            memory: 0,
            map: null_mut(),
        };
        let made = self.fill_staging(&mut s, bytes.max(16));
        if made.is_none() {
            self.drop_staging(s);
            return None;
        }
        Some(s)
    }

    fn fill_staging(&self, s: &mut Staging, size: u64) -> Option<()> {
        let device = self.device();
        let info = BufferInfo {
            size,
            usage: BUFFER_TRANSFER_SRC | BUFFER_TRANSFER_DST,
            ..Default::default()
        };
        s.buffer = Vk::make(device, self.vk.create_buffer, &info).ok()?;
        let mut need = MemoryRequirements::default();
        // SAFETY: a buffer of this device.
        unsafe { (self.vk.buffer_requirements)(device, s.buffer, &mut need) };
        let host = MEMORY_HOST_VISIBLE | MEMORY_HOST_COHERENT;
        let wants = [host | MEMORY_HOST_CACHED, host];
        let info = AllocateInfo {
            size: need.size,
            memory_type: memory_type(self, need.types, &wants).ok()?,
            ..Default::default()
        };
        s.memory = Vk::make(device, self.vk.allocate_memory, &info).ok()?;
        let mut map = null_mut();
        // SAFETY: both made just now, for each other; the memory is host visible and stays mapped.
        let done = unsafe {
            (self.vk.bind_buffer_memory)(device, s.buffer, s.memory, 0) == 0
                && (self.vk.map_memory)(device, s.memory, 0, WHOLE_SIZE, 0, &mut map) == 0
        };
        s.map = map.cast();
        done.then_some(())
    }

    fn drop_staging(&self, s: Staging) {
        // SAFETY: made by this device, and the GPU is done with them or never had them.
        unsafe {
            if s.buffer != 0 {
                (self.vk.destroy_buffer)(self.device(), s.buffer, null());
            }
            if s.memory != 0 {
                (self.vk.free_memory)(self.device(), s.memory, null());
            }
        }
    }

    /// Records the copies between an image, which is in GENERAL, and the buffer.
    fn copy_whole(
        &self,
        cmd: Handle,
        im: &PnTexImg,
        subs: &[PnVkbCapSub],
        from: &[u64],
        s: &Staging,
        into_image: bool,
    ) {
        let copy = |(sub, offset): (&PnVkbCapSub, &u64)| BufferImageCopy {
            buffer_offset: *offset,
            aspect: sub.aspect(im),
            level: sub.level,
            layer: sub.slice,
            layers: 1,
            extent: [sub.w, sub.h, sub.d],
            ..Default::default()
        };
        let copies: Vec<_> = subs.iter().zip(from).map(copy).collect();
        let (n, list, image) = (copies.len() as u32, copies.as_ptr(), im.img as u64);
        self.whole_barrier(cmd, line!());
        // SAFETY: the image is held, the buffer has room for every copy, and both live until the work is waited for.
        unsafe {
            if into_image {
                let to = LAYOUT_GENERAL;
                (self.vk.cmd_copy_buffer_to_image)(cmd, s.buffer, image, to, n, list);
            } else {
                let from = LAYOUT_GENERAL;
                (self.vk.cmd_copy_image_to_buffer)(cmd, image, from, s.buffer, n, list);
            }
        }
        self.whole_barrier(cmd, line!());
    }
}

/// The command buffer, recording, behind everything submitted before it; null: there is no device, or the work before is not
/// ended. [`end`] submits it.
pub(crate) fn begin() -> Handle {
    let Some(t) = tex() else { return null_mut() };
    let mut one = lock(&ONE_OFF);
    if one.open {
        return null_mut();
    }
    if one.cmd.is_null() {
        match t.one_off() {
            Ok(made) => *one = made,
            Err(_) => return null_mut(),
        }
    }
    let info = BeginInfo {
        flags: ONE_TIME_SUBMIT,
        ..Default::default()
    };
    // SAFETY: the work before was waited for.
    unsafe {
        (t.vk.reset_command_buffer)(one.cmd, 0);
        (t.vk.begin_command_buffer)(one.cmd, &info);
    }
    t.whole_barrier(one.cmd, line!());
    one.open = true;
    one.cmd
}

/// Submits what was recorded since [`begin`] and waits for it. `lost`: the GPU hangs, so nothing goes to it. False: it was
/// not done, and unless `lost`, what it uses is left alone, as the GPU may still get to it.
pub(crate) fn end(lost: bool) -> bool {
    let Some(t) = tex() else { return false };
    let mut one = lock(&ONE_OFF);
    if !one.open {
        return false;
    }
    let (cmd, fence) = (one.cmd, one.fence);
    t.whole_barrier(cmd, line!());
    let (all, host) = (STAGE_ALL, STAGE_HOST);
    t.barrier(cmd, all, host, ACCESS_MEMORY_WRITE, ACCESS_HOST_READ);
    // SAFETY: the command buffer `begin` started; its fence is not in use, as the work before was waited for.
    let done = unsafe {
        !lost
            && (t.vk.end_command_buffer)(cmd) == 0
            && (t.vk.reset_fences)(t.device(), 1, &fence) == 0
            && (t.host.submit_and_wait)(cmd, fence) != 0
    };
    if done || lost {
        one.open = false;
    } else {
        *one = OneOff::NONE;
    }
    if !done {
        t.log("[RED] vk: capture / replay copy: the GPU did not finish it".into());
    }
    done
}

/// Reads subresources of a held image into `out`, one after the other.
pub(crate) fn read(
    im: &PnTexImg,
    subs: &[PnVkbCapSub],
    out: &mut [u8],
    lost: bool,
) -> Result<(), &'static str> {
    const NO_BUFFER: &str = "no readback buffer for a texture";
    let t = tex().ok_or(NO_BUFFER)?;
    let (from, size) = offsets(subs);
    let staging = t.staging(size).ok_or(NO_BUFFER)?;
    let cmd = begin();
    if cmd.is_null() {
        t.drop_staging(staging);
        return Err("no command buffer for a texture readback");
    }
    t.copy_whole(cmd, im, subs, &from, &staging, false);
    if !end(lost) {
        if lost {
            t.drop_staging(staging);
        }
        return Err("a texture readback did not finish");
    }
    let mut out = out;
    for (sub, from) in subs.iter().zip(from) {
        let (to, rest) = std::mem::take(&mut out).split_at_mut(sub.bytes as usize);
        // SAFETY: the GPU wrote as many bytes there.
        unsafe {
            to.copy_from_slice(std::slice::from_raw_parts(
                staging.map.add(from as usize),
                to.len(),
            ))
        };
        out = rest;
    }
    t.drop_staging(staging);
    Ok(())
}

/// Records the copy of `pixels`, the subresources one after the other, into a held image, and ends the work [`begin`] started,
/// whatever comes of it.
pub(crate) fn write(
    cmd: Handle,
    im: &PnTexImg,
    subs: &[PnVkbCapSub],
    pixels: &[u8],
    lost: bool,
) -> Result<(), &'static CStr> {
    let (from, size) = offsets(subs);
    let staging = tex().and_then(|t| Some((t, t.staging(size)?)));
    let Some((t, staging)) = staging else {
        end(lost);
        return Err(c"no staging buffer");
    };
    let mut pixels = pixels;
    for (sub, to) in subs.iter().zip(&from) {
        let (bytes, rest) = pixels.split_at(sub.bytes as usize);
        // SAFETY: the buffer has room for every subresource at its place.
        unsafe {
            bytes
                .as_ptr()
                .copy_to_nonoverlapping(staging.map.add(*to as usize), bytes.len())
        };
        pixels = rest;
    }
    t.copy_whole(cmd, im, subs, &from, &staging, true);
    let done = end(lost);
    if done || lost {
        t.drop_staging(staging);
    }
    done.then_some(()).ok_or(c"the upload did not finish")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_subresource_is_padded() {
        let subs = [1, 16, 17, 0, 1 << 32, 1].map(|bytes| PnVkbCapSub {
            bytes,
            ..Default::default()
        });
        let end = (1 << 32) + 64;
        assert_eq!(offsets(&subs), (vec![0, 16, 32, 64, 64, end], end + 16));
        assert_eq!(offsets(&[]), (vec![], 0));
    }

    #[test]
    fn there_is_no_work_without_a_device() {
        assert!(begin().is_null() && !end(false));
    }
}
