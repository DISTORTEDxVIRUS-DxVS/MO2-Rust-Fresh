//! A complete origin snapshot is built before the caller sees any events.
use std::{
    ffi::OsString,
    fs, io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};

const REPARSE: u32 = 0x400;
pub const ENTER: u32 = 1;
pub const LEAVE: u32 = 2;
pub const FILE: u32 = 3;

#[repr(C)]
#[derive(Clone, Copy, Hash)]
pub struct Event {
    pub offset: u32,
    pub len: u32,
    pub kind: u32,
    pub reserved: u32,
    pub modified: u64,
    pub size: u64,
}

#[derive(Default)]
pub struct Snapshot {
    pub(crate) events: Vec<Event>,
    pub(crate) names: Vec<u16>,
}

impl Snapshot {
    fn push(&mut self, name: &OsString, meta: &fs::Metadata, kind: u32) -> io::Result<Event> {
        let offset = self.names.len();
        self.names.extend(name.encode_wide());
        if self.names.len() > u32::MAX as usize {
            return Err(io::Error::other("origin exceeds UTF-16 arena limit"));
        }
        let event = Event {
            offset: offset as u32,
            len: (self.names.len() - offset) as u32,
            kind,
            reserved: 0,
            modified: meta.last_write_time(),
            size: meta.file_size(),
        };
        self.events.push(event);
        Ok(event)
    }

    pub fn entries(&self) -> impl Iterator<Item = (Event, &[u16])> {
        self.events.iter().map(|e| {
            let start = e.offset as usize;
            (*e, &self.names[start..start + e.len as usize])
        })
    }

    pub fn read(root: &Path) -> io::Result<Self> {
        let mut snap = Self::default();
        snap.refill(root)?;
        Ok(snap)
    }

    pub(crate) fn refill(&mut self, root: &Path) -> io::Result<()> {
        self.events.clear();
        self.names.clear();
        let meta = fs::symlink_metadata(root)?;
        if meta.file_attributes() & REPARSE != 0 || !meta.is_dir() {
            return Err(io::Error::other(format!(
                "not a normal directory: {}",
                root.display()
            )));
        }

        let mut stack = vec![(fs::read_dir(root)?, None::<Event>)];
        while let Some((dir, _)) = stack.last_mut() {
            let Some(item) = dir.next() else {
                if let Some(event) = stack.pop().unwrap().1 {
                    self.events.push(Event {
                        kind: LEAVE,
                        ..event
                    });
                }
                continue;
            };
            let item = item?;
            let meta = item.metadata()?;
            if meta.file_attributes() & REPARSE != 0 {
                return Err(io::Error::other(format!(
                    "reparse point: {}",
                    item.path().display()
                )));
            }
            if meta.is_dir() {
                let event = self.push(&item.file_name(), &meta, ENTER)?;
                let sub = fs::read_dir(item.path()).map_err(|e| {
                    io::Error::new(e.kind(), format!("{}: {e}", item.path().display()))
                })?;
                stack.push((sub, Some(event)));
            } else {
                self.push(&item.file_name(), &meta, FILE)?;
            }
        }
        Ok(())
    }
}
