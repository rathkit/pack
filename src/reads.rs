//! `--depfile=FILE`: every file a build looked at, including the ones that were not there. A tool that decides whether a build can be
//! skipped needs both: a file that was read changing is a new build, and so is a file that was looked for and has appeared since (a
//! `.env.local`, an `a.ts` beside the `a.js` an import found, a `package.json` nearer than the one used).
//!
//! The list is kept only when asked for. The places that read project files go through [`read_to_string`], [`is_file`], [`is_dir`] and
//! [`note`], which cost one atomic load when nothing is recording. What a Node process does for plugins (the files a config or a plugin
//! imports, a PostCSS or Sass run) is not seen; the config file itself is.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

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
    let result = std::fs::read_to_string(path);
    note(path, result.is_ok());
    result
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
    let mut file = std::fs::File::open(path)?;
    let size = file.metadata().map_or(0, |m| m.len() as usize);
    let mut bytes = Vec::new();
    // One more, so that the end is found without growing.
    bytes.try_reserve_exact(size + 1)?;
    if size >= BIG {
        ask_for_pages(&mut bytes, size);
    }
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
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
