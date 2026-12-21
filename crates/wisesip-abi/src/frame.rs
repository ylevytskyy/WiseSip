//! `WsFrame`: one decoded picture, I420, that `on_video` borrows and `ws_frame_retain` keeps.

use crate::types::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use wisesip_video::{ConvertError, Frame, PixelFormat, copy_frame};

pub struct WsFrame {
    source: Source,
}

enum Source {
    /// The picture of a callback, which lives until the callback returns.
    Borrowed(*const Frame),
    /// A copy the caller owns, counted: `ws_frame_release` frees it with the last reference.
    Owned { frame: Frame, refs: AtomicUsize },
}

impl WsFrame {
    /// A frame that points at `frame`; it must not be used once `frame` is gone.
    pub(crate) fn borrowed(frame: &Frame) -> WsFrame {
        WsFrame {
            source: Source::Borrowed(frame),
        }
    }

    fn picture(&self) -> &Frame {
        match &self.source {
            Source::Borrowed(frame) => unsafe { &**frame },
            Source::Owned { frame, .. } => frame,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_frame_retain(frame: *const WsFrame) -> *mut WsFrame {
    let Some(frame) = (unsafe { frame.as_ref() }) else {
        return std::ptr::null_mut();
    };
    match &frame.source {
        Source::Borrowed(_) => Box::into_raw(Box::new(WsFrame {
            source: Source::Owned {
                frame: frame.picture().clone(),
                refs: AtomicUsize::new(1),
            },
        })),
        Source::Owned { refs, .. } => {
            refs.fetch_add(1, Ordering::SeqCst);
            std::ptr::from_ref(frame).cast_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_frame_release(frame: *mut WsFrame) {
    let Some(reference) = (unsafe { frame.as_ref() }) else {
        return;
    };
    if let Source::Owned { refs, .. } = &reference.source
        && refs.fetch_sub(1, Ordering::SeqCst) == 1
    {
        drop(unsafe { Box::from_raw(frame) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_frame_width(frame: *const WsFrame) -> u32 {
    unsafe { frame.as_ref() }.map_or(0, |f| f.picture().width)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_frame_height(frame: *const WsFrame) -> u32 {
    unsafe { frame.as_ref() }.map_or(0, |f| f.picture().height)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_frame_plane(
    frame: *const WsFrame,
    plane: i32,
    stride: *mut usize,
) -> *const u8 {
    let Some(frame) = (unsafe { frame.as_ref() }) else {
        return std::ptr::null();
    };
    let picture = frame.picture();
    let (data, row) = match plane {
        0 => (&picture.y, picture.width as usize),
        1 => (&picture.u, picture.width as usize / 2),
        2 => (&picture.v, picture.width as usize / 2),
        _ => return std::ptr::null(),
    };
    if !stride.is_null() {
        unsafe { *stride = row };
    }
    data.as_ptr()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_frame_copy(
    frame: *const WsFrame,
    format: i32,
    dst: *mut u8,
    dst_size: usize,
    dst_stride: usize,
) -> WsStatus {
    let (Some(frame), false) = (unsafe { frame.as_ref() }, dst.is_null()) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    let format = match format {
        WS_PIXEL_I420 => PixelFormat::I420,
        WS_PIXEL_NV12 => PixelFormat::Nv12,
        WS_PIXEL_BGRA => PixelFormat::Bgra,
        WS_PIXEL_RGBA => PixelFormat::Rgba,
        _ => return WS_ERR_UNSUPPORTED,
    };
    let dst = unsafe { std::slice::from_raw_parts_mut(dst, dst_size) };
    match copy_frame(frame.picture(), format, dst, dst_stride) {
        Ok(()) => WS_OK,
        Err(ConvertError::BadSize | ConvertError::BadPlane | ConvertError::BadDestination) => {
            WS_ERR_INVALID_ARGUMENT
        }
    }
}
