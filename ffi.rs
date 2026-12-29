//! Windows x64 C interface. No foreign callbacks or cross-runtime deallocation.
use crate::walk::{Event, Snapshot};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::Path, ptr, slice};

#[repr(C)]
pub struct View {
    owner: *mut Snapshot,
    events: *const Event,
    count: usize,
    names: *const u16,
    units: usize,
}

/// # Safety
/// The caller supplies a readable UTF-16 path of len code units and a writable,
/// unowned View. Release a successful result exactly once with mo2_free_v1.
#[no_mangle]
pub unsafe extern "C" fn mo2_scan_v1(path: *const u16, len: usize, out: *mut View) -> i32 {
    if out.is_null() {
        return -1;
    }
    unsafe { ptr::write_bytes(out, 0, 1) };
    if path.is_null() || len == 0 || len > 32767 {
        return -1;
    }
    std::panic::catch_unwind(|| {
        let wide = unsafe { slice::from_raw_parts(path, len) };
        if wide.contains(&0) {
            return -1;
        }
        let path = OsString::from_wide(wide);
        let Ok(snap) = Snapshot::read(Path::new(&path)) else {
            return 1;
        };
        let snap = Box::new(snap);
        let view = View {
            events: snap.events.as_ptr(),
            count: snap.events.len(),
            names: snap.names.as_ptr(),
            units: snap.names.len(),
            owner: Box::into_raw(snap),
        };
        unsafe { out.write(view) };
        0
    })
    .unwrap_or(-2)
}

/// # Safety
/// Accepts only the original, unchanged View returned by mo2_scan_v1.
/// Pointers into its buffers expire immediately.
#[no_mangle]
pub unsafe extern "C" fn mo2_free_v1(view: *mut View) {
    if let Some(v) = unsafe { view.as_mut() } {
        if !v.owner.is_null() {
            drop(unsafe { Box::from_raw(v.owner) });
            unsafe { ptr::write_bytes(v, 0, 1) };
        }
    }
}
