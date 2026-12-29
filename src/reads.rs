//! `--depfile=FILE`: every file a build looked at, including the ones that were not there. A tool that decides whether a build can be
//! skipped needs both: a file that was read changing is a new build, and so is a file that was looked for and has appeared since (a
//! `.env.local`, an `a.ts` beside the `a.js` an import found, a `package.json` nearer than the one used).
//!
//! The list is kept only when asked for. The places that read project files go through [`read_to_string`], [`is_file`], [`is_dir`] and
//! [`note`], which cost one atomic load when nothing is recording. What a Node process does for plugins (the files a config or a plugin
//! imports, a PostCSS or Sass run) is not seen; the config file itself is.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::SystemTime;

static ON: AtomicBool = AtomicBool::new(false);
/// Each path with whether it was looked at as a folder (a path compares equal with and without a trailing slash, so the slash is not
/// enough to keep `a` the file and `a/` the folder apart), and whether it was there.
static SEEN: Mutex<BTreeMap<(PathBuf, bool), bool>> = Mutex::new(BTreeMap::new());

/// Starts keeping the list.
pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

/// Starts a new list (for the next build of a watching run).
pub fn reset() {
    SEEN.lock().unwrap().clear();
}

/// Notes that `path` was looked at, and whether it was there. A path seen both ways (a file made while the build ran) counts as read.
pub fn note(path: &Path, found: bool) {
    if !ON.load(Ordering::Relaxed) {
        return;
    }
    let folder = path.to_string_lossy().ends_with('/');
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    *SEEN.lock().unwrap().entry((path, folder)).or_insert(false) |= found;
}

pub fn read_to_string(path: &Path) -> std::io::Result<String> {
    String::from_utf8(read(path)?).map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "stream did not contain valid UTF-8"))
}

/// A watching run asks after a build whether a file is as the build read it. The clock that files are stamped with stands still for up to 16 ms
/// (see `watch::file_clock`), so for a file that was written shortly before the build its time does not say: it may have been written again.
/// The time in nanoseconds from which on files are kept in mind, or `u64::MAX` when nothing is watched.
static FROM: AtomicU64 = AtomicU64::new(u64::MAX);
/// The files read since then that were written since then.
static RECENT: Mutex<Option<HashMap<PathBuf, Seen>>> = Mutex::new(None);

/// A file as it was when it was read.
struct Seen {
    stamp: (SystemTime, u64),
    /// What was in it, if the clock had not moved on since it was written: only then can it have been written again and have the same time.
    hash: Option<u64>,
}

/// From here on, what is read of files written at `from` (by the files' clock) or later is kept in mind.
pub fn remember_from(from: SystemTime) {
    *RECENT.lock().unwrap() = None;
    FROM.store(nanos(from), Ordering::Relaxed);
}

fn nanos(time: SystemTime) -> u64 {
    time.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64)
}

/// Whether what was read of `path` is what is in it now that it has this time and size. `false` when that cannot be told.
pub fn is_as_read(path: &Path, stamp: (SystemTime, u64)) -> bool {
    let recent = RECENT.lock().unwrap();
    let Some(seen) = recent.as_ref().and_then(|files| files.get(path)) else { return false };
    seen.stamp == stamp && seen.hash.is_none_or(|hash| std::fs::read(path).is_ok_and(|bytes| hash_of(&bytes) == hash))
}

fn hash_of(bytes: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::hash::DefaultHasher::new();
    hasher.write(bytes);
    hasher.finish()
}

pub fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let result = read_whole(path);
    note(path, result.is_ok());
    result
}

/// The size in bytes from which the pages of a buffer are asked for before it is filled.
pub(crate) const BIG: usize = 64 << 10;

/// `std::fs::read`, with the pages of a big file asked for at once.
fn read_whole(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let from = FROM.load(Ordering::Relaxed);
    let clock = (from != u64::MAX).then(crate::watch::file_clock);
    let mut file = std::fs::File::open(path)?;
    let meta = file.metadata();
    let size = meta.as_ref().map_or(0, |m| m.len() as usize);
    let mut bytes = Vec::new();
    // One more, so that the end is found without growing.
    bytes.try_reserve_exact(size + 1)?;
    if size >= HUGE && read_in_parts(&file, &mut bytes, size) {
        // Only what was added since its size was asked for is left, if anything.
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(size as u64))?;
    } else if size >= BIG {
        ask_for_pages(&mut bytes, size);
    } else {
        touch_pages(&mut bytes);
    }
    file.read_to_end(&mut bytes)?;
    if let (Some(clock), Some(written)) = (clock, meta.ok().and_then(|m| m.modified().ok())) {
        if nanos(written) >= from {
            let seen = Seen { stamp: (written, bytes.len() as u64), hash: (written >= clock).then(|| hash_of(&bytes)) };
            RECENT.lock().unwrap().get_or_insert_default().insert(path.to_path_buf(), seen);
        }
    }
    Ok(bytes)
}

/// Writes to every page of the room in `bytes`. A fresh page gets its memory when it is first written to. When that happens inside `read`, Linux takes
/// the lock of the whole address space for it, which a thread that is being started holds too, and the reader sleeps until it is free; when the
/// program itself writes, the lock of that one piece of memory is mostly enough.
fn touch_pages(bytes: &mut Vec<u8>) {
    const PAGE: usize = 4096;
    let room = bytes.spare_capacity_mut();
    let last = room.len().saturating_sub(1);
    for at in (0..room.len()).step_by(PAGE).chain([last]) {
        if let Some(byte) = room.get_mut(at) {
            // SAFETY: the reference is to one byte that may be written to. Volatile, since nothing reads it before it is written again.
            unsafe { std::ptr::from_mut(byte).write_volatile(std::mem::MaybeUninit::new(0)) };
        }
    }
}

/// The size in bytes from which a file is read, and its text checked, on several threads, and how much each takes at a time.
const HUGE: usize = 2 << 20;
const PART: usize = 512 << 10;

/// Reads `size` bytes of `file` into the empty `bytes`, which has room for them. `false`, and nothing read, when it does not go smoothly.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn read_in_parts(file: &std::fs::File, bytes: &mut Vec<u8>, size: usize) -> bool {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn pread(fd: i32, to: *mut u8, count: usize, offset: i64) -> isize;
    }
    if crate::par::workers() < 2 {
        return false;
    }
    let fd = file.as_raw_fd();
    let parts: Vec<Mutex<&mut [std::mem::MaybeUninit<u8>]>> = bytes.spare_capacity_mut()[..size].chunks_mut(PART).map(Mutex::new).collect();
    let read = crate::par::map(parts.len(), |i| {
        let mut part = parts[i].lock().expect("part");
        ask_for_these_pages(&mut part);
        let mut done = 0;
        while done < part.len() {
            let rest = &mut part[done..];
            // SAFETY: `rest` is memory of this part alone, and the call writes no more than its length.
            let got = unsafe { pread(fd, rest.as_mut_ptr().cast(), rest.len(), (i * PART + done) as i64) };
            if got <= 0 {
                return false;
            }
            done += got as usize;
        }
        true
    });
    drop(parts);
    let all = read.into_iter().all(|read| read);
    if all {
        // SAFETY: every part was read to its end.
        unsafe { bytes.set_len(size) };
    }
    all
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
fn read_in_parts(_file: &std::fs::File, _bytes: &mut Vec<u8>, _size: usize) -> bool {
    false
}

/// `String::from_utf8`.
pub fn text_of(bytes: Vec<u8>) -> Result<String, std::string::FromUtf8Error> {
    if bytes.len() < HUGE || crate::par::workers() < 2 {
        return String::from_utf8(bytes);
    }
    // Where a part begins: at the first byte from there on that is not in the middle of a character.
    let cut = |i: usize| (i * PART..bytes.len()).find(|&at| bytes[at] & 0xc0 != 0x80).unwrap_or(bytes.len());
    let count = bytes.len().div_ceil(PART);
    if crate::par::map(count, |i| std::str::from_utf8(&bytes[cut(i)..cut(i + 1)]).is_ok()).into_iter().all(|ok| ok) {
        // SAFETY: each part is UTF-8, and so is one after the other.
        return Ok(unsafe { String::from_utf8_unchecked(bytes) });
    }
    // To say what is wrong with it.
    String::from_utf8(bytes)
}

/// Asks the system for the pages of the next `count` items of `list`, which has room for them and is about to get them. A new page is a trip into
/// the kernel when it is first touched, and while other threads start or map memory each trip waits for them: reading a file of 300 KB took
/// 0.5 ms for 0.1 ms of work. It is one trip this way.
pub(crate) fn ask_for_pages<T>(list: &mut Vec<T>, count: usize) {
    let room = list.spare_capacity_mut();
    let count = count.min(room.len());
    ask_for_these_pages(&mut room[..count]);
}

/// The same for memory that is about to be written.
pub(crate) fn ask_for_these_pages<T>(room: &mut [std::mem::MaybeUninit<T>]) {
    #[cfg(target_os = "linux")]
    {
        const PAGE: usize = 4096;
        const POPULATE_WRITE: i32 = 23;
        unsafe extern "C" {
            fn madvise(address: *mut u8, len: usize, advice: i32) -> i32;
        }
        let (start, bytes) = (room.as_mut_ptr() as usize, size_of_val(room));
        // Only whole pages of the room itself. With bigger pages than these, or a kernel before 5.14, the call is refused and nothing is lost.
        let (from, to) = (start.next_multiple_of(PAGE), (start + bytes) / PAGE * PAGE);
        if from < to {
            // SAFETY: memory the caller has for itself. The call makes its pages present and leaves what is in them.
            unsafe { madvise(from as *mut u8, to - from, POPULATE_WRITE) };
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = room;
}

pub fn is_file(path: &Path) -> bool {
    let found = path.is_file();
    note(path, found);
    found
}

pub fn is_dir(path: &Path) -> bool {
    let found = path.is_dir();
    note_dir(path, found);
    found
}

/// Notes that `path` was looked at as a folder, and whether it was there.
pub fn note_dir(path: &Path, found: bool) {
    if ON.load(Ordering::Relaxed) {
        // A folder is told from a file by the trailing slash.
        let mut folder = path.as_os_str().to_os_string();
        folder.push("/");
        note(Path::new(&folder), found);
    }
}

/// What was looked at: the files that were there, and the ones that were not (each as an absolute path, in order).
pub fn all() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let seen = SEEN.lock().unwrap();
    // A folder comes back with its trailing slash.
    let named = |(path, folder): &(PathBuf, bool)| {
        if *folder {
            let mut text = path.as_os_str().to_os_string();
            text.push("/");
            PathBuf::from(text)
        } else {
            path.clone()
        }
    };
    let read = seen.iter().filter(|(_, f)| **f).map(|(k, _)| named(k)).collect();
    let missing = seen.iter().filter(|(_, f)| !**f).map(|(k, _)| named(k)).collect();
    (read, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_huge_file_is_read_as_the_library_reads_it() {
        let path = std::env::temp_dir().join(format!("rk-huge-{}", std::process::id()));
        // Characters of one to four bytes, so that parts begin in the middle of some.
        for unit in ["x", "aé", "語", "a😀b語"] {
            for size in [HUGE - 1, HUGE, HUGE + 1, 5 * PART, 5 * PART + 7] {
                let text = unit.repeat(size / unit.len() + 1);
                std::fs::write(&path, &text).unwrap();
                assert_eq!(text_of(read(&path).unwrap()).unwrap(), text);
                let mut wrong = text.into_bytes();
                for at in [0, PART - 1, PART, wrong.len() - 1] {
                    let was = std::mem::replace(&mut wrong[at], 0xff);
                    assert_eq!(text_of(wrong.clone()).unwrap_err().utf8_error(), std::str::from_utf8(&wrong).unwrap_err());
                    wrong[at] = was;
                }
                // A character that is cut off at the end.
                wrong.extend([0xe8, 0xaa]);
                assert!(text_of(wrong).is_err());
            }
        }
        std::fs::remove_file(&path).unwrap();
    }
}
