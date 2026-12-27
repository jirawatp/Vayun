//! Rolling voice spend for an individual session or a shared JSONL file.
//! No audio, network, model, credential or user text enters this module.
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const HOUR: f64 = 3600.;
pub const BROKEN_USD: f64 = 1e9;
const BLOCKED: (f64, f64) = (BROKEN_USD, BROKEN_USD);
const COMPACT_AT: usize = 200;
// A malformed or unbounded ledger must never become an empty budget.
const MAX_BYTES: u64 = 4 << 20;
const MAX_ENTRIES: usize = 65_536;

#[derive(Clone, Copy)]
pub struct Clock {
    pub wall: f64,
    pub mono: f64,
}

impl Clock {
    fn valid(self) -> bool {
        self.wall.is_finite() && self.mono.is_finite() && self.mono >= 0.
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    at: f64,
    mono: f64,
    usd: f64,
}

impl Entry {
    fn new(now: Clock, usd: f64) -> Self {
        Self {
            at: now.wall,
            mono: now.mono,
            usd,
        }
    }

    fn recent(self, now: Clock) -> bool {
        let elapsed = if self.mono >= 0. && self.mono <= now.mono {
            now.mono - self.mono
        } else {
            // A different boot or a legacy negative tick. A clock moved
            // backwards does not expire any of these entries.
            (now.wall - self.at).max(0.)
        };
        elapsed <= HOUR
    }
}

// Match the compensated positive-cost summation used by the session.
// The last cost is for deciding whether a further turn can start.
fn totals<'a>(entries: impl Iterator<Item = &'a Entry>) -> (f64, f64) {
    let (mut sum, mut correction, mut last) = (0_f64, 0_f64, 0_f64);
    for entry in entries {
        let value = entry.usd;
        let next = sum + value;
        correction += if sum >= value {
            (sum - next) + value
        } else {
            (value - next) + sum
        };
        sum = next;
        last = value;
    }
    let amount = sum + correction;
    if amount.is_finite() {
        (amount, last)
    } else {
        BLOCKED
    }
}

pub struct Ledger {
    path: Option<PathBuf>,
    // No path means session-only. Otherwise retain charges we could not
    // persist. Do not silently drop them on a later successful file read.
    local: Vec<Entry>,
}

impl Ledger {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            local: Vec::new(),
        }
    }

    fn recent_local(&mut self, now: Clock) {
        self.local.retain(|e| e.recent(now));
    }

    pub fn snapshot(&mut self, now: Clock) -> (f64, f64) {
        if !now.valid() {
            return BLOCKED;
        }
        self.recent_local(now);
        let Some(path) = &self.path else {
            return totals(self.local.iter());
        };
        // A query alone never creates the ledger or its directory.
        let mut file = match locked(path, false) {
            Ok(file) => file,
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                return totals(self.local.iter());
            }
            Err(_) => return BLOCKED,
        };
        match read_entries(&mut file, now) {
            Ok(rows) => {
                let (total, mut last) = totals(rows.recent.iter().chain(&self.local));
                // A write failure can leave newer records on either side.
                // If ordering is uncertain, keep the larger estimate.
                if !self.local.is_empty() {
                    if let Some(saved) = rows.recent.last() {
                        last = last.max(saved.usd);
                    }
                }
                (total, last)
            }
            Err(Failure::Corrupt) => {
                // Recover only after a second, locked check. Another
                // instance may already have repaired the ledger.
                drop(file);
                if let Ok(mut writer) = locked(path, true) {
                    if matches!(read_entries(&mut writer, now), Err(Failure::Corrupt)) {
                        let _ = replace(&mut writer, &[Entry::new(now, BROKEN_USD)]);
                    }
                }
                BLOCKED
            }
            Err(Failure::Io) => BLOCKED,
        }
    }

    pub fn add(&mut self, now: Clock, usd: f64) {
        // Usage is already incurred. Invalid charges must never free credit.
        let usd = if usd.is_finite() && usd >= 0. && now.valid() {
            usd
        } else {
            BROKEN_USD
        };
        if !now.valid() {
            // Do not expire real records using a fabricated timestamp.
            self.remember(Entry {
                at: f64::MAX,
                mono: -1.,
                usd: BROKEN_USD,
            });
            return;
        }
        let entry = Entry::new(now, usd);
        self.recent_local(now);
        if let Some(path) = &self.path {
            if store(path, now, entry, &self.local, None) {
                return;
            }
        }
        self.remember(entry);
    }

    fn remember(&mut self, entry: Entry) {
        if self.local.len() >= MAX_ENTRIES {
            self.local.clear();
            self.local.push(Entry {
                usd: BROKEN_USD,
                ..entry
            });
        } else {
            self.local.push(entry);
        }
    }

    pub fn reserve(&mut self, now: Clock, usd: f64, cap: f64) -> bool {
        if !now.valid()
            || !usd.is_finite()
            || usd < 0.
            || !cap.is_finite()
            || !(0.0..BROKEN_USD).contains(&cap)
        {
            return false;
        }
        self.recent_local(now);
        let entry = Entry::new(now, usd);
        if let Some(path) = &self.path {
            return store(path, now, entry, &self.local, Some(cap));
        }
        if self.local.len() >= MAX_ENTRIES || totals(self.local.iter()).0 + usd > cap {
            return false;
        }
        self.local.push(entry);
        true
    }
}

// Use the ledger itself as the inter-process lock. Every operation opens
// a fresh handle. A failed or slow lock cannot grant a reservation.
fn locked(path: &Path, create: bool) -> io::Result<File> {
    if create {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(create)
        .create(create)
        .truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.is_symlink() {
        return Err(ErrorKind::InvalidInput.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(ErrorKind::InvalidInput.into());
        }
    }
    let deadline = Instant::now() + Duration::from_millis(100);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(TryLockError::WouldBlock) => return Err(ErrorKind::WouldBlock.into()),
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
}

struct Rows {
    recent: Vec<Entry>,
    count: usize,
    len: usize,
    needs_lf: bool,
}

enum Failure {
    Io,
    Corrupt,
}

fn read_entries(file: &mut File, now: Clock) -> Result<Rows, Failure> {
    let length = file.metadata().map_err(|_| Failure::Io)?.len();
    if length > MAX_BYTES {
        return Err(Failure::Io);
    }
    let mut bytes = Vec::with_capacity(length as usize);
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Io)?;
    if bytes.len() as u64 != length {
        return Err(Failure::Io);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| Failure::Corrupt)?;
    let mut rows = Rows {
        recent: vec![],
        count: 0,
        len: bytes.len(),
        needs_lf: !bytes.is_empty() && !text.ends_with('\n'),
    };
    for line in text.lines() {
        rows.count += 1;
        if rows.count > MAX_ENTRIES {
            return Err(Failure::Io);
        }
        // Serde also accepts positional arrays for structs. Only named
        // JSON fields are valid cost records.
        if !line.trim_start().starts_with('{') {
            return Err(Failure::Corrupt);
        }
        let entry: Entry = serde_json::from_str(line).map_err(|_| Failure::Corrupt)?;
        if entry.usd < 0.
            || !entry.usd.is_finite()
            || !entry.at.is_finite()
            || !entry.mono.is_finite()
        {
            return Err(Failure::Corrupt);
        }
        if entry.recent(now) {
            rows.recent.push(entry);
        }
    }
    Ok(rows)
}

// Keep the same file locked throughout compaction. Invalidate byte zero
// before overwriting so a short write cannot look like a valid lower sum.
// No temporary copy of the user's ledger is created.
fn replace(file: &mut File, entries: &[Entry]) -> io::Result<()> {
    let mut encoded = Vec::new();
    for entry in entries {
        serde_json::to_writer(&mut encoded, entry)?;
        encoded.push(b'\n');
        if encoded.len() as u64 > MAX_BYTES {
            return Err(ErrorKind::FileTooLarge.into());
        }
    }
    if encoded.first() != Some(&b'{') {
        return Err(ErrorKind::InvalidData.into());
    }
    file.rewind()?;
    file.write_all(b"!")?;
    file.write_all(&encoded[1..])?;
    file.set_len(encoded.len() as u64)?;
    file.rewind()?;
    file.write_all(b"{")
}

fn store(path: &Path, now: Clock, entry: Entry, local: &[Entry], cap: Option<f64>) -> bool {
    let Ok(mut file) = locked(path, true) else {
        return false;
    };
    let Ok(mut rows) = read_entries(&mut file, now) else {
        return false;
    };
    if let Some(limit) = cap {
        if totals(rows.recent.iter().chain(local.iter())).0 + entry.usd > limit {
            return false;
        }
    }
    if rows.recent.len() >= MAX_ENTRIES {
        return false;
    }
    if rows.count >= COMPACT_AT && rows.count > rows.recent.len() {
        rows.recent.push(entry);
        return replace(&mut file, &rows.recent).is_ok();
    }
    let mut encoded = Vec::with_capacity(96);
    if rows.needs_lf {
        encoded.push(b'\n');
    }
    if serde_json::to_writer(&mut encoded, &entry).is_err() {
        return false;
    }
    encoded.push(b'\n');
    (rows.len + encoded.len()) as u64 <= MAX_BYTES
        && file.seek(SeekFrom::End(0)).is_ok()
        && file.write_all(&encoded).is_ok()
}

#[cfg(test)]
mod tests;
