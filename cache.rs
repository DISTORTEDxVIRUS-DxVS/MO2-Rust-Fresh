//! Disk-backed sorted loose-file index. No cache entry supplies a filesystem path
//! to the scanner. The caller's freshly parsed profile is authoritative.
use crate::{rows, walk::Snapshot, Origin};
use std::{
    borrow::Cow,
    collections::{hash_map::DefaultHasher, HashMap},
    fs::{self, File, OpenOptions},
    hash::{Hash, Hasher},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

const MAGIC: &[u8; 8] = b"MO2IDX02";
const MAX: u64 = 512 * 1024 * 1024;

pub(crate) fn digest(bytes: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    h.write(bytes);
    h.finish()
}
fn signature(s: &Snapshot) -> u64 {
    let mut h = DefaultHasher::new();
    s.names.hash(&mut h);
    s.events.hash(&mut h);
    h.finish()
}

pub struct Store {
    path: PathBuf,
    _lock: File,
    bytes: Vec<u8>,
    pub recovered: bool,
}

#[derive(Debug)]
pub struct Record<'a> {
    pub directory: bool,
    pub key: Cow<'a, str>,
    pub relative: Cow<'a, str>,
    pub origin: usize,
    pub size: u64,
    pub modified: u64,
}

pub struct Catalog<'a> {
    pub records: Vec<Record<'a>>,
    pub rebuilt: Vec<usize>,
    pub removed: Vec<&'a str>,
    pub reordered: Vec<(usize, usize)>,
    pub published: bool,
    pub(crate) archive_path: PathBuf,
}
impl Catalog<'_> {
    pub fn lookup(&self, path: &str) -> &[Record<'_>] {
        let key = crate::key(path);
        let first = self
            .records
            .partition_point(|r| r.directory || r.key.as_ref() < key.as_str());
        let rest = &self.records[first..];
        &rest[..rest.partition_point(|r| r.key == key)]
    }
    pub fn groups(&self) -> impl Iterator<Item = &[Record<'_>]> {
        self.records
            .chunk_by(|a, b| a.directory == b.directory && a.key == b.key)
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid index cache")
}

pub(crate) struct Reader<'a>(pub(crate) &'a [u8]);
impl<'a> Reader<'a> {
    pub(crate) fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n).ok_or_else(invalid)?;
        self.0 = b;
        Ok(a)
    }
    pub(crate) fn word(&mut self) -> io::Result<usize> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()) as usize)
    }
    pub(crate) fn wide(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    pub(crate) fn text(&mut self) -> io::Result<&'a str> {
        let len = self.word()?;
        std::str::from_utf8(self.take(len)?).map_err(|_| invalid())
    }
}
#[derive(Default)]
struct Saved<'a> {
    roots: Vec<(&'a str, u64)>,
    records: Vec<Record<'a>>,
}

impl<'a> Saved<'a> {
    fn decode(bytes: &'a [u8]) -> io::Result<Self> {
        let mut r = Reader(bytes);
        if r.take(8)? != MAGIC || r.wide()? != digest(r.0) {
            return Err(invalid());
        }
        let n = r.word()?;
        if n == 0 || n > r.0.len() / 12 {
            return Err(invalid());
        }
        let mut roots = Vec::new();
        for _ in 0..n {
            roots.push((r.text()?, r.wide()?));
        }
        let count = r.word()?;
        if count > r.0.len() / 29 {
            return Err(invalid());
        }
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            let directory = match r.take(1)?[0] {
                0 => false,
                1 => true,
                _ => return Err(invalid()),
            };
            let origin = r.word()?;
            if origin >= n {
                return Err(invalid());
            }
            let size = r.wide()?;
            let modified = r.wide()?;
            let key = r.text()?.into();
            let relative = r.text()?.into();
            records.push(Record {
                directory,
                origin,
                size,
                modified,
                key,
                relative,
            });
        }
        if !r.0.is_empty() {
            return Err(invalid());
        }
        Ok(Self { roots, records })
    }
}
pub(crate) fn word(v: &mut Vec<u8>, n: usize) -> io::Result<()> {
    v.extend_from_slice(&u32::try_from(n).map_err(|_| invalid())?.to_le_bytes());
    Ok(())
}
pub(crate) fn text(v: &mut Vec<u8>, s: &str) -> io::Result<()> {
    word(v, s.len())?;
    v.extend_from_slice(s.as_bytes());
    Ok(())
}

fn publish(path: &Path, paths: &[&str], stamps: &[u64], records: &[Record<'_>]) -> io::Result<()> {
    let mut v = Vec::with_capacity(records.len().saturating_mul(100));
    v.extend_from_slice(MAGIC);
    v.extend_from_slice(&[0; 8]);
    word(&mut v, paths.len())?;
    for (s, sig) in paths.iter().zip(stamps) {
        text(&mut v, s)?;
        v.extend_from_slice(&sig.to_le_bytes());
    }
    word(&mut v, records.len())?;
    for r in records {
        v.push(u8::from(r.directory));
        word(&mut v, r.origin)?;
        v.extend_from_slice(&r.size.to_le_bytes());
        v.extend_from_slice(&r.modified.to_le_bytes());
        text(&mut v, &r.key)?;
        text(&mut v, &r.relative)?;
        if v.len() as u64 > MAX {
            return Err(io::Error::other("cache exceeds 512 MiB"));
        }
    }
    let sum = digest(&v[16..]);
    v[8..16].copy_from_slice(&sum.to_le_bytes());
    replace(path, &v)
}
pub(crate) fn replace(path: &Path, v: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let mut file = File::create_new(&tmp)?;
    let result = (|| {
        file.write_all(v)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn under(path: &Path, root: &Path) -> bool {
    Path::new(&path.to_string_lossy().to_lowercase())
        .starts_with(root.to_string_lossy().to_lowercase())
}

impl Store {
    /// Only use an existing, private cache folder outside both input trees.
    pub fn open(folder: &Path, instance: &Path, data: &Path) -> io::Result<Self> {
        Self::open_layout(folder, instance, data, &[])
    }
    pub(crate) fn open_layout(
        folder: &Path,
        instance: &Path,
        data: &Path,
        extra: &[&Path],
    ) -> io::Result<Self> {
        let folder = folder.canonicalize()?;
        for root in extra {
            if under(&folder, &root.canonicalize()?) {
                return Err(io::Error::other("cache overlaps a source directory"));
            }
        }
        let instance = instance.canonicalize()?;
        let data = data.canonicalize()?;
        if !folder.is_dir() || under(&folder, &instance) || under(&folder, &data) {
            return Err(io::Error::other(
                "choose an existing cache directory outside MO2 and game Data",
            ));
        }
        let namespace = digest(format!("{}\0{}", instance.display(), data.display()).as_bytes());
        let path = folder.join(format!("mo2-index-{namespace:016x}.bin"));
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        lock.try_lock()
            .map_err(|e| io::Error::other(format!("cache lock unavailable: {e}")))?;
        Ok(Self {
            path,
            _lock: lock,
            bytes: vec![],
            recovered: false,
        })
    }
    fn reload(&mut self) -> io::Result<()> {
        self.bytes.clear();
        self.recovered = false;
        match File::open(&self.path) {
            Ok(file) => {
                let len = file.metadata()?.len();
                if len > MAX {
                    self.recovered = true;
                } else {
                    self.bytes.reserve_exact(len as usize + 1);
                    file.take(MAX + 1).read_to_end(&mut self.bytes)?;
                    self.recovered = self.bytes.is_empty();
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Consume a single disk generation. Drop the store to release the writer lock.
    pub fn update<'a>(
        &'a mut self,
        origins: &[Origin],
        workers: usize,
        force: Option<usize>,
        reset: bool,
    ) -> io::Result<Catalog<'a>> {
        if origins.is_empty()
            || !(1..=64).contains(&workers)
            || force.is_some_and(|i| i >= origins.len())
        {
            return Err(io::Error::other("invalid cache arguments"));
        }
        if !reset {
            self.reload()?;
        } else {
            self.recovered = false;
        }
        let saved = if reset || self.bytes.is_empty() {
            Saved::default()
        } else {
            Saved::decode(&self.bytes).unwrap_or_else(|_| {
                self.recovered = true;
                Saved::default()
            })
        };
        let paths = origins
            .iter()
            .map(|o| o.root.to_str().ok_or_else(invalid))
            .collect::<io::Result<Vec<_>>>()?;
        let old: HashMap<_, _> = saved
            .roots
            .iter()
            .enumerate()
            .map(|(i, (p, _))| (*p, i))
            .collect();
        let mut translate = vec![None; saved.roots.len()];
        let mut stamps = vec![0; origins.len()];
        let mut rebuilt = Vec::new();
        let mut fresh = Vec::new();
        // Largest trees first so a late, deeply nested mod cannot stall all workers.
        let mut weights = vec![0usize; saved.roots.len()];
        for r in &saved.records {
            weights[r.origin] += if r.directory { 64 } else { 1 };
        }
        let mut jobs: Vec<_> = (0..origins.len()).collect();
        jobs.sort_by_key(|&i| {
            std::cmp::Reverse(old.get(paths[i]).map_or(usize::MAX, |&j| weights[j]))
        });
        let next = AtomicUsize::new(0);
        thread::scope(|scope| -> io::Result<()> {
            let mut handles = vec![];
            for _ in 0..workers.min(origins.len()) {
                handles.push(
                    thread::Builder::new().spawn_scoped(scope, || -> io::Result<_> {
                        let mut batch = Vec::new();
                        while let Some(&id) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                            let origin = &origins[id];
                            let snap = Snapshot::read(&origin.root).map_err(|e| {
                                io::Error::new(e.kind(), format!("{}: {e}", origin.root.display()))
                            })?;
                            let sig = signature(&snap);
                            let prior = old
                                .get(paths[id])
                                .copied()
                                .filter(|&i| saved.roots[i].1 == sig && force != Some(id));
                            let changed = if prior.is_none() {
                                Some(rows(id, &snap, origin)?)
                            } else {
                                None
                            };
                            batch.push((id, sig, prior, changed));
                        }
                        Ok(batch)
                    })?,
                );
            }
            for handle in handles {
                for (id, sig, prior, changed) in handle
                    .join()
                    .map_err(|_| io::Error::other("validation worker failed"))??
                {
                    stamps[id] = sig;
                    if let Some(old_id) = prior {
                        translate[old_id] = Some(id);
                    }
                    if let Some(rows) = changed {
                        rebuilt.push(id);
                        fresh.extend(rows.into_iter().map(|(directory, key, p)| Record {
                            directory,
                            key: key.into(),
                            origin: id,
                            relative: Cow::Owned(p.relative.into_string()),
                            modified: p.modified,
                            size: p.size,
                        }));
                    }
                }
            }
            Ok(())
        })?;
        let current: HashMap<_, _> = paths
            .iter()
            .copied()
            .enumerate()
            .map(|(i, p)| (p, i))
            .collect();
        if current.len() != paths.len() {
            return Err(io::Error::other("duplicate origin path"));
        }
        let mut removed = vec![];
        let mut reordered = vec![];
        for (before, (path, _)) in saved.roots.iter().enumerate() {
            match current.get(path) {
                None => removed.push(*path),
                Some(&after) if before != after => reordered.push((before, after)),
                _ => {}
            }
        }
        let published = !rebuilt.is_empty()
            || !removed.is_empty()
            || translate.iter().enumerate().any(|(i, &t)| t != Some(i));
        let mut records = saved.records;
        if published {
            records.retain_mut(|r| match translate[r.origin] {
                Some(id) => {
                    r.origin = id;
                    true
                }
                None => false,
            });
            records.extend(fresh);
            records.sort_unstable_by(|a, b| {
                b.directory
                    .cmp(&a.directory)
                    .then_with(|| a.key.cmp(&b.key))
                    .then_with(|| a.origin.cmp(&b.origin))
            });
            publish(&self.path, &paths, &stamps, &records)?;
        }
        rebuilt.sort_unstable();
        Ok(Catalog {
            records,
            rebuilt,
            removed,
            reordered,
            published,
            archive_path: self.path.with_extension("archives"),
        })
    }
}
