//! Controller boundary. No library discovery, process management or global state.
use crate::vfs::{Backend, Mount, Rules, Session};
use std::{
    ffi::{c_void, OsString},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::Path,
    slice,
};

#[repr(C)]
pub struct Wide {
    data: *const u16,
    len: usize,
}
impl Wide {
    unsafe fn decode(&self) -> io::Result<OsString> {
        if self.data.is_null() || self.len == 0 || self.len > 32767 {
            return Err(io::Error::other("invalid string"));
        }
        let s = unsafe { slice::from_raw_parts(self.data, self.len) };
        if s.contains(&0) {
            return Err(io::Error::other("embedded NUL"));
        }
        Ok(OsString::from_wide(s))
    }
}
#[repr(C)]
pub struct Row {
    source: Wide,
    target: Wide,
    flags: u32,
}
#[repr(C)]
pub struct ResultV4 {
    mode: u32,
    pub calls: usize,
    files: usize,
    dirs: usize,
}
type Apply = unsafe extern "C" fn(*mut c_void, u32, *const u16, *const u16, u32) -> i32;
type ApplyScan = unsafe extern "C" fn(
    *mut c_void,
    *const u16,
    *const u16,
    u32,
    *const crate::walk::Event,
    usize,
    *const u16,
    usize,
) -> i32;
struct Host {
    scanned: Option<ApplyScan>,
    context: *mut c_void,
    apply: Apply,
}
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}
fn checked(ok: i32) -> io::Result<()> {
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::other("controller operation failed"))
    }
}
impl Backend for Host {
    fn link_scanned(&mut self, m: &Mount, scan: Option<&crate::walk::Snapshot>) -> io::Result<()> {
        let (Some(callback), Some(view)) = (self.scanned, scan) else {
            return self.link(m);
        };
        let a = wide(&m.source);
        let b = wide(&m.target);
        let flags = 8 | if m.create { 4 } else { 0 };
        checked(unsafe {
            callback(
                self.context,
                a.as_ptr(),
                b.as_ptr(),
                flags,
                view.events.as_ptr(),
                view.events.len(),
                view.names.as_ptr(),
                view.names.len(),
            )
        })
    }
    fn clear(&mut self) -> io::Result<()> {
        checked(unsafe { (self.apply)(self.context, 0, std::ptr::null(), std::ptr::null(), 0) })
    }
    fn link(&mut self, m: &Mount) -> io::Result<()> {
        let a = wide(&m.source);
        let b = wide(&m.target);
        let (op, flags) = if m.directory {
            (1, 8 | if m.create { 4 } else { 0 })
        } else {
            (2, 0)
        };
        checked(unsafe { (self.apply)(self.context, op, a.as_ptr(), b.as_ptr(), flags) })
    }
}

#[no_mangle]
pub extern "C" fn mo2_vfs_new_v4() -> *mut Session {
    Box::into_raw(Box::default())
}
/// # Safety
/// Pass a live, exclusively owned handle, once only.
#[no_mangle]
pub unsafe extern "C" fn mo2_vfs_free_v4(p: *mut Session) {
    if !p.is_null() {
        drop(unsafe { Box::from_raw(p) })
    }
}
/// # Safety
/// Pass a live, exclusively owned session with no update in progress.
#[no_mangle]
pub unsafe extern "C" fn mo2_vfs_reset_v4(p: *mut Session) {
    if let Some(s) = unsafe { p.as_mut() } {
        s.invalidate();
    }
}
unsafe fn filters(p: *const Wide, n: usize) -> io::Result<Vec<String>> {
    if n == 0 {
        return Ok(vec![]);
    }
    if n > 4096 || p.is_null() {
        return Err(io::Error::other("invalid filter list"));
    }
    unsafe { slice::from_raw_parts(p, n) }
        .iter()
        .map(|s| Ok(unsafe { s.decode()? }.to_string_lossy().to_lowercase()))
        .collect()
}

/// # Safety
/// Use an exclusive handle, valid input arrays and writable output. The callback
/// must be synchronous, nonthrowing, non-reentrant and paired with this session.
/// Ops 0, 1, 2 mean clear, recursive directory, single file. Return nonzero on success.
#[no_mangle]
pub unsafe extern "C" fn mo2_vfs_apply_v4(
    p: *mut Session,
    rows: *const Row,
    n: usize,
    suffixes: *const Wide,
    ns: usize,
    dirs: *const Wide,
    nd: usize,
    workers: usize,
    ctx: *mut c_void,
    callback: Option<Apply>,
    out: *mut ResultV4,
) -> i32 {
    unsafe {
        mo2_vfs_apply_v8(
            p, rows, n, suffixes, ns, dirs, nd, workers, ctx, callback, None, out,
        )
    }
}

/// # Safety
/// Same contract as v4. The optional directory callback may only read the
/// event and UTF-16 arenas during the call. It must not retain any pointers.
#[no_mangle]
pub unsafe extern "C" fn mo2_vfs_apply_v8(
    p: *mut Session,
    rows: *const Row,
    n: usize,
    suffixes: *const Wide,
    ns: usize,
    dirs: *const Wide,
    nd: usize,
    workers: usize,
    ctx: *mut c_void,
    callback: Option<Apply>,
    scanned: Option<ApplyScan>,
    out: *mut ResultV4,
) -> i32 {
    if p.is_null() || rows.is_null() || n == 0 || n > 100000 || out.is_null() {
        return -1;
    }
    let Some(apply) = callback else { return -1 };
    let s = unsafe { &mut *p };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> io::Result<()> {
        let rules = Rules {
            suffixes: unsafe { filters(suffixes, ns)? },
            directories: unsafe { filters(dirs, nd)? },
        };
        let mounts = unsafe { slice::from_raw_parts(rows, n) }
            .iter()
            .map(|r| {
                if r.flags & !3 != 0 {
                    return Err(io::Error::other("invalid flags"));
                }
                Ok(Mount {
                    source: unsafe { r.source.decode()? }.into(),
                    target: unsafe { r.target.decode()? }.into(),
                    directory: r.flags & 1 != 0,
                    create: r.flags & 2 != 0,
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        let report = s.update(
            &mut Host {
                context: ctx,
                scanned,
                apply,
            },
            mounts,
            rules,
            workers,
        )?;
        unsafe {
            out.write(ResultV4 {
                mode: match report.mode {
                    "full" => 1,
                    "patch" => 2,
                    _ => 3,
                },
                calls: report.calls,
                files: report.files,
                dirs: report.directories,
            })
        };
        Ok(())
    }));
    match result {
        Ok(Ok(())) => 0,
        Ok(Err(_)) => {
            s.invalidate();
            1
        }
        Err(_) => {
            s.invalidate();
            -2
        }
    }
}
