#![windows_subsystem = "windows"]
use std::{env, io, process::Command};
fn start() -> io::Result<()> {
    let exe = env::current_exe()?;
    let dir = exe
        .parent()
        .ok_or_else(|| io::Error::other("Missing program folder"))?;
    Command::new(dir.join("ModOrganizer.exe"))
        .current_dir(dir)
        .arg("--pick")
        .spawn()?;
    Ok(())
}
fn main() {
    if let Err(err) = start() {
        #[link(name = "user32")]
        extern "system" {
            fn MessageBoxW(hwnd: usize, message: *const u16, title: *const u16, flags: u32) -> i32;
        }
        let message: Vec<_> =
            format!("Cannot open ModOrganizer.exe. Keep the full folder together.\n{err}\0")
                .encode_utf16()
                .collect();
        let title: Vec<_> = "MO2 Rust Fresh\0".encode_utf16().collect();
        // Both arguments remain nul-terminated and alive until the modal dialog returns.
        unsafe {
            MessageBoxW(0, message.as_ptr(), title.as_ptr(), 0x10);
        }
        std::process::exit(1);
    }
}
