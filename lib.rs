pub mod archive;
pub mod cache;
pub mod ffi;
pub mod overlay;
pub mod walk;

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    },
    thread,
};
use walk::{Snapshot, ENTER, LEAVE};

#[derive(Clone, Debug)]
pub struct Origin {
    pub name: String,
    pub root: PathBuf,
}

fn component(s: &str) -> bool {
    !s.is_empty()
        && !s.contains(['\\', '/', ':', '\0', '\t', '\n', '\r'])
        && !s.ends_with(['.', ' '])
}

pub fn profile(instance: &Path, name: &str, data: &Path) -> io::Result<Vec<Origin>> {
    profile_at(
        &instance.join("profiles"),
        &instance.join("mods"),
        &instance.join("overwrite"),
        name,
        data,
    )
}

// The desktop UI resolves each setting independently, including custom roots.
fn profile_at(
    profiles: &Path,
    mods_dir: &Path,
    overwrite: &Path,
    name: &str,
    data: &Path,
) -> io::Result<Vec<Origin>> {
    if !component(name) {
        return Err(io::Error::other("invalid profile name"));
    }
    let list = fs::read_to_string(profiles.join(name).join("modlist.txt"))?;
    let mut origins = vec![Origin {
        name: "Data".into(),
        root: data.to_owned(),
    }];
    let mut mods = vec![];
    let mut seen = HashSet::new();
    for line in list.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let name = line.strip_prefix(['+', '-', '*']).unwrap_or(line).trim();
        if name.is_empty()
            || !seen.insert(name.to_lowercase())
            || line.starts_with('-')
            || name.eq_ignore_ascii_case("overwrite")
        {
            continue;
        }
        if !component(name) {
            return Err(io::Error::other(format!("invalid mod name: {name:?}")));
        }
        mods.push(Origin {
            name: name.into(),
            root: mods_dir.join(name),
        });
    }
    origins.extend(mods.into_iter().rev());
    origins.push(Origin {
        name: "Overwrite".into(),
        root: overwrite.to_owned(),
    });
    Ok(origins)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provider {
    pub origin: usize,
    pub modified: u64,
    pub size: u64,
    pub relative: Box<str>,
}

pub type Map = HashMap<Arc<str>, Vec<Provider>>;

#[derive(Default)]
pub struct Index {
    origins: Vec<Origin>,
    // Each map's chains are ordered by ascending priority. Last provider wins.
    files: Map,
    dirs: Map,
    reverse: Vec<Vec<(bool, Arc<str>)>>,
}

pub fn key(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

type Rows = Vec<(bool, String, Provider)>;

fn scan(id: usize, origin: &Origin) -> io::Result<Rows> {
    let snap = Snapshot::read(&origin.root)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", origin.root.display())))?;
    rows(id, &snap, origin)
}

fn rows(id: usize, snap: &Snapshot, origin: &Origin) -> io::Result<Rows> {
    let mut rows = Vec::with_capacity(snap.events.len());
    let mut prefix = String::new();
    let mut stack = Vec::new();
    let mut skip = false;
    for (event, wide) in snap.entries() {
        if event.kind == LEAVE {
            prefix.truncate(stack.pop().unwrap());
            if stack.is_empty() {
                skip = false;
            }
            continue;
        }
        let name = String::from_utf16(wide)
            .map_err(|_| io::Error::other(format!("invalid UTF-16 under {}", origin.name)))?;
        let dir = event.kind == ENTER;
        if stack.is_empty() {
            if dir && name.eq_ignore_ascii_case("fomod") {
                skip = true;
            }
            if !dir
                && (name.eq_ignore_ascii_case("meta.ini")
                    || name.eq_ignore_ascii_case("readme.txt"))
            {
                continue;
            }
        }
        let old = prefix.len();
        prefix.push_str(&name);
        if !skip {
            rows.push((
                dir,
                prefix.to_lowercase(),
                Provider {
                    origin: id,
                    relative: prefix.as_str().into(),
                    modified: event.modified,
                    size: event.size,
                },
            ));
        }
        if dir {
            stack.push(old);
            prefix.push('\\');
        } else {
            prefix.truncate(old);
        }
    }
    Ok(rows)
}

impl Index {
    pub fn origins(&self) -> &[Origin] {
        &self.origins
    }
    pub fn files(&self) -> &Map {
        &self.files
    }
    pub fn dirs(&self) -> &Map {
        &self.dirs
    }
    pub fn lookup(&self, path: &str) -> Option<&[Provider]> {
        self.files.get(key(path).as_str()).map(Vec::as_slice)
    }

    fn merge(&mut self, id: usize, rows: Rows) {
        self.reverse[id].reserve(rows.len());
        for (dir, path, provider) in rows {
            let map = if dir { &mut self.dirs } else { &mut self.files };
            let path: Arc<str> = path.into();
            let chain = map.entry(path.clone()).or_default();
            let pos = chain.partition_point(|p| p.origin < id);
            chain.insert(pos, provider);
            self.reverse[id].push((dir, path));
        }
    }

    /// A failed scan leaves the previous origin and its conflicts intact.
    pub fn refresh(&mut self, id: usize) -> io::Result<()> {
        let origin = self
            .origins
            .get(id)
            .ok_or_else(|| io::Error::other("invalid origin"))?;
        let rows = scan(id, origin)?;
        for (dir, path) in self.reverse[id].drain(..) {
            let map = if dir { &mut self.dirs } else { &mut self.files };
            if let Some(chain) = map.get_mut(&path) {
                chain.retain(|p| p.origin != id);
                if chain.is_empty() {
                    map.remove(&path);
                }
            }
        }
        self.merge(id, rows);
        Ok(())
    }

    pub fn build(origins: Vec<Origin>, workers: usize) -> io::Result<Self> {
        if !(1..=64).contains(&workers) || origins.is_empty() {
            return Err(io::Error::other("expected origins and 1..64 workers"));
        }
        let mut index = Self {
            reverse: vec![vec![]; origins.len()],
            ..Self::default()
        };
        let next = AtomicUsize::new(0);
        // Bounded queue: readers enumerate in parallel, one owner updates the maps.
        let (tx, rx) = mpsc::sync_channel(workers);
        thread::scope(|s| -> io::Result<()> {
            for _ in 0..workers.min(origins.len()) {
                let (tx, next, roots) = (tx.clone(), &next, &origins);
                thread::Builder::new().spawn_scoped(s, move || loop {
                    let id = next.fetch_add(1, Ordering::Relaxed);
                    let Some(root) = roots.get(id) else {
                        break;
                    };
                    if tx.send((id, scan(id, root))).is_err() {
                        break;
                    }
                })?;
            }
            drop(tx);
            for (id, rows) in rx {
                index.merge(id, rows?);
            }
            Ok(())
        })?;
        index.origins = origins;
        Ok(index)
    }
}
pub mod catalog_ffi;
pub mod lookup;
pub mod vfs;
pub mod vfs_ffi;
