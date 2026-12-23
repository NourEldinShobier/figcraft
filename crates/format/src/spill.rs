//! Private temporary spill files for large packed version snapshots.
//!
//! A real document can carry dozens of saved versions of tens of MB each. Keeping them all in RAM
//! costs gigabytes, so members of at least [`SPILL_MIN`] bytes are queued to one background thread
//! that writes them to an unnamed temporary file, checks it and swaps it in for the RAM copy. They
//! are read back only when a version is opened, copied into a save or compared; until the swap,
//! reads are served from RAM, and a failed write leaves the member in RAM. The file
//! vanishes when the last clone drops, and after a crash too (delete-on-close on Windows, unlinked
//! right after opening on Unix). The browser build keeps everything in RAM.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Deref;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use crate::{FormatError, io_err};

/// Packed members at least this long go to a spill file.
pub(crate) const SPILL_MIN: usize = 256 * 1024;

/// Packed snapshot bytes. A large member starts in RAM and a background thread moves it to a spill
/// file; clones share one handle, so they all see the move.
#[derive(Clone, Debug)]
pub(crate) struct Packed {
    shared: Arc<Shared>,
}

#[derive(Debug)]
struct Shared {
    len: u64,
    state: Mutex<State>,
}

#[derive(Clone, Debug)]
enum State {
    Ram(Arc<Vec<u8>>),
    Spilled(Arc<SpillFile>),
}

/// Bytes of a [`Packed`] member, owned by the caller whichever side they came from.
pub(crate) enum Bytes {
    Ram(Arc<Vec<u8>>),
    Read(Vec<u8>),
}

impl Deref for Bytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Self::Ram(v) => v.as_slice(),
            Self::Read(v) => v.as_slice(),
        }
    }
}

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl Packed {
    /// Keep `bytes` in RAM and, when large, queue them for the spill thread. Any failure to spill
    /// (no thread, disk full, no temp dir) leaves them in RAM.
    pub(crate) fn new(bytes: Vec<u8>) -> Self {
        let large = bytes.len() >= SPILL_MIN;
        let packed = Self::in_ram(bytes);
        if large {
            enqueue(Arc::downgrade(&packed.shared));
        }
        packed
    }

    fn in_ram(bytes: Vec<u8>) -> Self {
        Self { shared: Arc::new(Shared { len: bytes.len() as u64, state: Mutex::new(State::Ram(Arc::new(bytes))) }) }
    }

    pub(crate) fn len(&self) -> u64 {
        self.shared.len
    }

    /// The bytes; a spilled member is read back and verified, so a damaged file is `Corrupt`.
    pub(crate) fn bytes(&self) -> Result<Bytes, FormatError> {
        match self.shared.snapshot() {
            State::Ram(v) => Ok(Bytes::Ram(v)),
            State::Spilled(s) => s.read().map(Bytes::Read),
        }
    }

    pub(crate) fn same_bytes(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.shared, &other.shared) {
            return true;
        }
        if self.shared.len != other.shared.len {
            return false;
        }
        match (self.shared.snapshot(), other.shared.snapshot()) {
            (State::Spilled(a), State::Spilled(b)) if Arc::ptr_eq(&a, &b) => true,
            (State::Spilled(a), State::Spilled(b)) if a.digest != b.digest => false,
            _ => matches!((self.bytes(), other.bytes()), (Ok(a), Ok(b)) if *a == *b),
        }
    }
}

impl Shared {
    /// The current state, taken under the lock for an instant only.
    fn snapshot(&self) -> State {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// How one queued member ended up.
#[derive(Debug, PartialEq, Eq)]
enum Spilled {
    Moved,
    Dropped,
    Kept,
}

/// Write the member to a spill file, check it, then swap it in. No lock is held while writing.
fn spill_one(weak: &Weak<Shared>) -> Spilled {
    let Some(shared) = weak.upgrade() else { return Spilled::Dropped };
    let State::Ram(bytes) = shared.snapshot() else { return Spilled::Kept };
    let Ok(file) = SpillFile::create(&bytes) else { return Spilled::Kept };
    if !matches!(file.read(), Ok(back) if back == *bytes) {
        return Spilled::Kept;
    }
    *shared.state.lock().unwrap_or_else(PoisonError::into_inner) = State::Spilled(Arc::new(file));
    Spilled::Moved
}

#[cfg(any(windows, unix))]
fn enqueue(weak: Weak<Shared>) {
    use std::sync::OnceLock;
    use std::sync::mpsc::{Sender, channel};
    static WORKER: OnceLock<Option<Sender<Weak<Shared>>>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (tx, rx) = channel::<Weak<Shared>>();
        let started = std::thread::Builder::new().name("figcraft-spill".to_string()).spawn(move || {
            for weak in rx {
                spill_one(&weak);
            }
        });
        started.ok().map(|_| tx)
    });
    if let Some(tx) = worker {
        let _ = tx.send(weak);
    }
}

#[cfg(not(any(windows, unix)))]
fn enqueue(_weak: Weak<Shared>) {}

/// An unnamed temporary file holding one packed member, with its length and CRC-32.
#[derive(Debug)]
pub(crate) struct SpillFile {
    file: Mutex<File>,
    len: u64,
    digest: u32,
    #[cfg(test)]
    path: std::path::PathBuf,
}

/// CRC-32 (fast: gigabytes of saved versions are summed at open and on every save). It catches a
/// damaged file; equality of two members is still settled by comparing their bytes.
fn digest_of(bytes: &[u8]) -> u32 {
    crc32fast::hash(bytes)
}

impl SpillFile {
    fn create(bytes: &[u8]) -> std::io::Result<Self> {
        let (mut file, _path) = open_private()?;
        file.write_all(bytes)?;
        file.flush()?;
        Ok(Self {
            file: Mutex::new(file),
            len: bytes.len() as u64,
            digest: digest_of(bytes),
            #[cfg(test)]
            path: _path,
        })
    }

    fn read(&self) -> Result<Vec<u8>, FormatError> {
        let len = usize::try_from(self.len).map_err(|_| FormatError::Corrupt("spilled version is too large".to_string()))?;
        let mut out = vec![0u8; len];
        {
            let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
            file.seek(SeekFrom::Start(0)).map_err(io_err)?;
            file.read_exact(&mut out).map_err(io_err)?;
        }
        if digest_of(&out) != self.digest {
            return Err(FormatError::Corrupt("a saved version's temporary copy changed on disk; reopen the file and save again".to_string()));
        }
        Ok(out)
    }
}

#[cfg(any(windows, unix))]
fn open_private() -> std::io::Result<(File, std::path::PathBuf)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let name = format!("figcraft-spill-{}-{}-{nanos}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let path = std::env::temp_dir().join(name);
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // GENERIC_READ | GENERIC_WRITE | DELETE; readers only, no other writer or deleter.
        opts.access_mode(0xC001_0000).share_mode(0x1).custom_flags(0x0400_0000); // FILE_FLAG_DELETE_ON_CLOSE
    }
    let file = opts.open(&path)?;
    #[cfg(unix)]
    std::fs::remove_file(&path)?;
    Ok((file, path))
}

#[cfg(not(any(windows, unix)))]
fn open_private() -> std::io::Result<(File, std::path::PathBuf)> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "no temporary files on this platform"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn noise(n: usize) -> Vec<u8> {
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    fn temp_dir_writable() -> bool {
        let probe = std::env::temp_dir().join(format!("figcraft-spill-probe-{}", std::process::id()));
        let ok = std::fs::write(&probe, b"x").is_ok();
        let _ = std::fs::remove_file(&probe);
        ok
    }

    fn spilled(p: &Packed) -> Option<Arc<SpillFile>> {
        match p.shared.snapshot() {
            State::Spilled(s) => Some(s),
            State::Ram(_) => None,
        }
    }

    /// Wait for the background swap; `None` when the temp folder is unusable and the member stays in RAM.
    fn wait_spilled(p: &Packed) -> Option<Arc<SpillFile>> {
        let end = Instant::now() + Duration::from_secs(60);
        while Instant::now() < end {
            if let Some(s) = spilled(p) {
                return Some(s);
            }
            std::thread::yield_now();
        }
        assert!(!temp_dir_writable(), "the temp folder is writable, so the member must spill (Windows and Unix)");
        None
    }

    #[test]
    fn small_stays_in_ram_large_spills_in_background() {
        let small = Packed::new(vec![1; SPILL_MIN - 1]);
        assert!(spilled(&small).is_none());
        let big = noise(SPILL_MIN + 10);
        let p = Packed::new(big.clone());
        assert_eq!(&*p.bytes().unwrap(), &big[..]);
        if wait_spilled(&p).is_none() {
            return;
        }
        assert_eq!(p.len(), big.len() as u64);
        assert_eq!(&*p.bytes().unwrap(), &big[..]);
    }

    #[test]
    fn reads_during_the_swap_always_match() {
        let big = noise(SPILL_MIN * 4);
        let p = Packed::new(big.clone());
        let end = Instant::now() + Duration::from_secs(60);
        let mut reads = 0;
        while Instant::now() < end {
            assert_eq!(&*p.bytes().unwrap(), &big[..]);
            reads += 1;
            if spilled(&p).is_some() {
                break;
            }
        }
        assert!(reads > 0);
        assert_eq!(&*p.bytes().unwrap(), &big[..]);
    }

    #[test]
    fn clones_see_the_swap() {
        let big = noise(SPILL_MIN * 2);
        let p = Packed::new(big.clone());
        let copy = p.clone();
        assert!(copy.same_bytes(&p));
        if wait_spilled(&p).is_none() {
            return;
        }
        assert!(spilled(&copy).is_some());
        assert_eq!(&*copy.bytes().unwrap(), &big[..]);
        assert!(copy.same_bytes(&p));
    }

    #[test]
    fn dropped_before_the_swap_is_skipped() {
        let p = Packed::in_ram(noise(SPILL_MIN));
        let weak = Arc::downgrade(&p.shared);
        drop(p);
        assert_eq!(spill_one(&weak), Spilled::Dropped);
    }

    #[test]
    fn clone_outlives_original_and_file_goes_with_last_drop() {
        let p = Packed::in_ram(noise(SPILL_MIN * 2));
        let weak = Arc::downgrade(&p.shared);
        let moved = spill_one(&weak);
        let Some(s) = spilled(&p) else {
            assert!(!temp_dir_writable(), "the temp folder is writable, so the member must spill");
            return;
        };
        assert_eq!(moved, Spilled::Moved);
        let path = s.path.clone();
        drop(s);
        let copy = p.clone();
        let want = p.bytes().unwrap().to_vec();
        drop(p);
        assert_eq!(&*copy.bytes().unwrap(), &want[..]);
        drop(copy);
        assert!(!path.exists());
    }

    #[test]
    fn changed_spill_is_corrupt() {
        let p = Packed::in_ram(noise(SPILL_MIN));
        spill_one(&Arc::downgrade(&p.shared));
        let Some(s) = spilled(&p) else {
            assert!(!temp_dir_writable(), "the temp folder is writable, so the member must spill");
            return;
        };
        {
            let mut f = s.file.lock().unwrap();
            f.seek(SeekFrom::Start(5)).unwrap();
            f.write_all(&[0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        }
        assert!(matches!(s.read(), Err(FormatError::Corrupt(_))));
    }
}
