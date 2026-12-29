//! Persistent, sorted provider chains. Archive ranks precede all loose ranks.
//! Only the live profile and Catalog identify containers to open.
use crate::{
    archive,
    cache::{digest, replace, text, word, Catalog, Reader},
    Origin,
};
use std::{
    collections::{hash_map::DefaultHasher, HashMap, HashSet},
    fs,
    hash::{Hash, Hasher},
    io::{self, Read},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
const MAGIC: &[u8; 8] = b"MO2ARC03";
const MAX: usize = 512 * 1024 * 1024;
const LOOSE: u32 = 1 << 31;
const UNKNOWN: usize = u32::MAX as usize;
fn invalid() -> io::Error {
    io::Error::other("inconsistent archive cache")
}
#[derive(Debug, PartialEq, Eq)]
pub struct Container {
    pub path: PathBuf,
    pub origin: usize,
    pub order: usize,
    pub size: u64,
    pub modified: u64,
}
impl Container {
    pub fn name(&self) -> &str {
        self.path.file_name().and_then(|s| s.to_str()).unwrap_or("")
    }
    pub fn plugin(&self) -> Option<usize> {
        (self.order != UNKNOWN).then_some(self.order)
    }
}
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Entry {
    pub key: Box<str>,
    rank: u32,
}
impl Entry {
    pub fn archive(&self) -> Option<usize> {
        (self.rank < LOOSE).then_some(self.rank as usize)
    }
    pub fn origin(&self, table: &[Container]) -> usize {
        self.archive()
            .map_or((self.rank & !LOOSE) as usize, |i| table[i].origin)
    }
}

#[derive(Default)]
pub struct Overlay {
    pub containers: Vec<Container>,
    pub entries: Vec<Entry>,
    pub parsed: Vec<usize>,
    pub published: bool,
    pub recovered: bool,
    loose: u64,
}
fn lines(path: &Path) -> io::Result<Vec<String>> {
    let raw = fs::read_to_string(path)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
    Ok(raw
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
        .map(str::to_lowercase)
        .collect())
}
fn select(
    loose: &Catalog<'_>,
    roots: &[Origin],
    profile: &Path,
    all: bool,
) -> io::Result<Vec<Container>> {
    let order = lines(&profile.join("loadorder.txt"))?;
    let stems: Vec<_> = order
        .iter()
        .filter_map(|s| s.rsplit_once('.').map(|(stem, _)| stem))
        .collect();
    let mut available = HashMap::new();
    for chain in loose.groups() {
        let r = chain.last().unwrap();
        if !r.directory
            && !r.key.contains('\\')
            && (r.key.ends_with(".bsa") || r.key.ends_with(".ba2"))
        {
            available.insert(r.key.to_string(), r);
        }
    }
    let requested = if all {
        let mut names = available.keys().cloned().collect::<Vec<_>>();
        names.sort();
        names
    } else {
        lines(&profile.join("archives.txt"))?
    };
    let mut selected = vec![];
    let mut seen = HashSet::new();
    for name in requested {
        if !seen.insert(name.clone()) {
            continue;
        }
        let r = available
            .get(&name)
            .ok_or_else(|| io::Error::other(format!("listed archive unavailable: {name}")))?;
        if !crate::component(&r.relative)
            || crate::key(&r.relative) != name
            || r.origin >= roots.len()
        {
            return Err(invalid());
        }
        let order = stems
            .iter()
            .rposition(|stem| {
                name.strip_prefix(stem)
                    .is_some_and(|rest| rest.starts_with(" - ") || rest.starts_with('.'))
            })
            .unwrap_or(UNKNOWN);
        selected.push(Container {
            path: roots[r.origin].root.join(r.relative.as_ref()),
            origin: r.origin,
            order,
            size: r.size,
            modified: r.modified,
        });
    }
    // Stable sort retains archives.txt order for ties (alphabetic in all mode).
    selected.sort_by_key(|a| a.order);
    Ok(selected)
}
fn loose_id(c: &Catalog<'_>, roots: &[Origin]) -> u64 {
    let mut h = DefaultHasher::new();
    for o in roots {
        o.root.hash(&mut h);
    }
    for r in &c.records {
        if !r.directory {
            r.key.hash(&mut h);
            r.origin.hash(&mut h);
        }
    }
    h.finish()
}

impl Overlay {
    pub fn groups(&self) -> impl Iterator<Item = &[Entry]> {
        self.entries.chunk_by(|a, b| a.key == b.key)
    }
    pub fn lookup(&self, query: &str) -> &[Entry] {
        let key = crate::key(query);
        let start = self
            .entries
            .partition_point(|e| e.key.as_ref() < key.as_str());
        let tail = &self.entries[start..];
        &tail[..tail.partition_point(|e| e.key.as_ref() == key)]
    }
    fn load(path: &Path) -> io::Result<Self> {
        let file = fs::File::open(path)?;
        let len = file.metadata()?.len();
        if len > MAX as u64 {
            return Err(invalid());
        }
        let mut bytes = Vec::with_capacity(len as usize + 1);
        file.take(MAX as u64 + 1).read_to_end(&mut bytes)?;
        let mut r = Reader(&bytes);
        if r.take(8)? != MAGIC || r.wide()? != digest(r.0) {
            return Err(invalid());
        }
        let loose = r.wide()?;
        let count = r.word()?;
        if count > r.0.len() / 28 {
            return Err(invalid());
        }
        let mut containers = vec![];
        for _ in 0..count {
            containers.push(Container {
                path: r.text()?.into(),
                origin: r.word()?,
                order: r.word()?,
                size: r.wide()?,
                modified: r.wide()?,
            });
        }
        let n = r.word()?;
        if n > r.0.len() / 9 || n > 8_000_000 {
            return Err(invalid());
        }
        let mut entries = Vec::with_capacity(n);
        for _ in 0..n {
            let rank = r.word()? as u32;
            if rank < LOOSE && rank as usize >= count {
                return Err(invalid());
            }
            entries.push(Entry {
                rank,
                key: r.text()?.into(),
            });
        }
        if !r.0.is_empty() || !entries.is_sorted() {
            return Err(invalid());
        }
        Ok(Self {
            loose,
            containers,
            entries,
            ..Self::default()
        })
    }
    fn save(&self, path: &Path) -> io::Result<()> {
        let mut b = Vec::with_capacity(self.entries.len() * 64);
        b.extend_from_slice(MAGIC);
        b.extend_from_slice(&[0; 8]);
        b.extend_from_slice(&self.loose.to_le_bytes());
        word(&mut b, self.containers.len())?;
        for c in &self.containers {
            text(&mut b, c.path.to_str().ok_or_else(invalid)?)?;
            word(&mut b, c.origin)?;
            word(&mut b, c.order)?;
            b.extend_from_slice(&c.size.to_le_bytes());
            b.extend_from_slice(&c.modified.to_le_bytes());
        }
        word(&mut b, self.entries.len())?;
        for e in &self.entries {
            word(&mut b, e.rank as usize)?;
            text(&mut b, &e.key)?;
            if b.len() > MAX {
                return Err(io::Error::other("archive cache exceeds 512 MiB"));
            }
        }
        let sum = digest(&b[16..]);
        b[8..16].copy_from_slice(&sum.to_le_bytes());
        replace(path, &b)
    }
    /// Call under the same Store lock as the loose index. A failed parse never
    /// replaces the last good archive generation. A later run rechecks both inputs.
    pub fn update(
        c: &Catalog<'_>,
        roots: &[Origin],
        profile: &Path,
        all: bool,
        reset: bool,
    ) -> io::Result<Self> {
        let current = select(c, roots, profile, all)?;
        let fingerprint = loose_id(c, roots);
        let mut result = if reset {
            Self::default()
        } else {
            match Self::load(&c.archive_path) {
                Ok(saved) => saved,
                Err(e) if e.kind() == io::ErrorKind::NotFound => Self::default(),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::UnexpectedEof
                            | io::ErrorKind::InvalidData
                            | io::ErrorKind::Other
                    ) =>
                {
                    Self {
                        recovered: true,
                        ..Self::default()
                    }
                }
                Err(e) => return Err(e),
            }
        };
        if result.containers == current
            && result.loose == fingerprint
            && result
                .entries
                .iter()
                .all(|r| r.rank < LOOSE || (r.rank & !LOOSE) < roots.len() as u32)
        {
            return Ok(result);
        }
        let old: HashMap<_, _> = result
            .containers
            .iter()
            .enumerate()
            .map(|(i, a)| (&a.path, i))
            .collect();
        let mut ids = vec![None; result.containers.len()];
        for (i, a) in current.iter().enumerate() {
            if let Some(&j) = old.get(&a.path) {
                let prev = &result.containers[j];
                if prev.modified == a.modified && prev.size == a.size {
                    ids[j] = Some(i as u32);
                    continue;
                }
            }
            result.parsed.push(i);
        }
        result.entries.retain_mut(|e| {
            if let Some(i) = e.archive().and_then(|j| ids[j]) {
                e.rank = i;
                true
            } else {
                false
            }
        });
        for &i in &result.parsed {
            let a = &current[i];
            let names = archive::read(&a.path)
                .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", a.path.display())))?;
            let meta = fs::symlink_metadata(&a.path)?;
            if meta.file_size() != a.size
                || meta.last_write_time() != a.modified
                || meta.file_attributes() & 0x400 != 0
            {
                return Err(io::Error::other(format!(
                    "archive changed during scan: {}",
                    a.path.display()
                )));
            }
            if result.entries.len() + names.len() > 8_000_000 {
                return Err(io::Error::other("archive entry limit"));
            }
            result.entries.extend(names.into_iter().map(|s| Entry {
                key: s.into(),
                rank: i as u32,
            }));
        }
        result
            .entries
            .extend(c.records.iter().filter(|r| !r.directory).map(|r| Entry {
                key: r.key.as_ref().into(),
                rank: LOOSE | r.origin as u32,
            }));
        if result.entries.len() > 8_000_000 {
            return Err(io::Error::other("combined entry limit"));
        }
        result.entries.sort_unstable();
        result.entries.dedup();
        result.containers = current;
        result.loose = fingerprint;
        result.save(&c.archive_path)?;
        result.published = true;
        Ok(result)
    }
}
