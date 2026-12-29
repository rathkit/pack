//! File-system events for watch mode.
//!
//! On Linux the kernel's inotify is used, called through the C library every program already links (the same way
//! `signal` is in `main.rs`; no crate is needed). It watches the folders that hold the files a build read, so an
//! editor that saves by writing a new file and renaming it over the old one is seen too. Everywhere else, and
//! whenever inotify cannot be used (no instance left, no watch left), `Notifier::new` and `watch` say so and the
//! caller keeps polling modification times, which is what watch mode did before.
//!
//! macOS (FSEvents, kqueue) and Windows (`ReadDirectoryChangesW`) are not used: each needs a runtime of its own
//! (a run loop and callbacks, or overlapped I/O) that cannot be had without a dependency or a lot of unsafe code
//! that cannot be tested here, so they poll.

use std::path::PathBuf;

/// Ends the wait of a `Notifier` that is in `wait` (or the next one), from a signal handler or another thread: the wait
/// returns `Wake::Timeout` at once, so a caller that waits long still sees its own flag. Safe to call from a signal handler.
pub fn interrupt() {
    imp::interrupt();
}

/// Asks the C library to keep the memory a build frees instead of giving it back to the system. A process that builds again and
/// again otherwise has every large buffer (a chunk's text, several megabytes) mapped anew each time and faulted in page by page, which
/// for a 7 MB output was most of the time of a rebuild. The peak stays what it was; what is held between builds is up to that.
/// Only glibc is told: other C libraries keep or return memory in ways of their own.
pub fn keep_freed_memory() {
    KEPT.store(true, std::sync::atomic::Ordering::Relaxed);
    tune(32 << 20, 128 << 20, 32 << 20);
}

/// The size of a file, in bytes, from which a watching build gives memory back (see `big_file`).
const BIG_FILE: usize = 1 << 20;

/// How a run holds memory: as `keep_freed_memory` says, the same until a big file is read, or giving back what is free, in the build that
/// read one and in those after it.
const KEEPS: u8 = 0;
const UNTIL_A_BIG_FILE: u8 = 1;
const READ_A_BIG_FILE: u8 = 2;
const GIVES_BACK: u8 = 3;
static HOLDS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(KEEPS);

/// From here on a big file makes the run give memory back: for one that writes files and builds again, and not for a server, which holds
/// little and whose start is what counts.
pub fn give_back_after_a_big_file() {
    HOLDS.store(UNTIL_A_BIG_FILE, std::sync::atomic::Ordering::Relaxed);
}

/// A file of `bytes` was read. The syntax tree and the text of a big one are a few buffers of many megabytes, which go back to the system
/// as soon as they are free: kept, they come to more than the build needs at any time.
pub fn big_file(bytes: usize) {
    use std::sync::atomic::Ordering;
    if bytes >= BIG_FILE && HOLDS.compare_exchange(UNTIL_A_BIG_FILE, READ_A_BIG_FILE, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        tune(128 << 10, 1 << 20, 1 << 20);
    }
}

/// After a build of a watching run. The one that read a big file took several times the memory of the next ones: what it freed goes back.
/// Those have their buffers from the heaps, for speed, but which thread has which differs from build to build, and a heap that kept what it
/// once had would keep as much as all of them need: each gives back all but the last few megabytes.
pub fn after_build() {
    use std::sync::atomic::Ordering;
    if HOLDS.compare_exchange(READ_A_BIG_FILE, GIVES_BACK, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        trim();
        tune(32 << 20, 4 << 20, 1 << 20);
    }
}

/// The size from which a block has pages of its own, how much may be free at the end of a heap, and the step a heap grows by.
fn tune(mmap: i32, trim: i32, pad: i32) {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        const TRIM_THRESHOLD: i32 = -1;
        const TOP_PAD: i32 = -2;
        const MMAP_THRESHOLD: i32 = -3;
        unsafe extern "C" {
            fn mallopt(param: i32, value: i32) -> i32;
        }
        // SAFETY: `mallopt` only sets tuning values of the allocator; it takes no pointers and may be called at any time.
        unsafe {
            mallopt(MMAP_THRESHOLD, mmap);
            mallopt(TRIM_THRESHOLD, trim);
            mallopt(TOP_PAD, pad);
        }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    let _ = (mmap, trim, pad);
}

/// Gives back what is free (glibc).
fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: it takes no pointers, touches only memory that is free, and may be called at any time and from any thread.
        unsafe {
            malloc_trim(0);
        }
    }
}

static KEPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Asks the C library to give back what was freed, unless `keep_freed_memory` was asked for and no big file was read in this build. Memory
/// that one thread allocates and another frees is otherwise held for the first, which may never want as much again. Takes some tenths of a
/// millisecond. Only glibc is told.
pub fn return_freed_memory() {
    use std::sync::atomic::Ordering;
    if !KEPT.load(Ordering::Relaxed) || HOLDS.load(Ordering::Relaxed) == READ_A_BIG_FILE {
        trim();
    }
}

/// As `std::fs::write`. A watching run writes a big output over what it wrote before: only from the first byte that is not the same on, so
/// that the write is short and someone who reads the file meanwhile (a browser, a server) is less likely to get half of it.
pub fn write(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    const BIG: usize = 64 << 10;
    if bytes.len() >= BIG && KEPT.load(std::sync::atomic::Ordering::Relaxed) && write_what_differs(path, bytes).is_ok() {
        return Ok(());
    }
    std::fs::write(path, bytes)
}

#[cfg(unix)]
fn read_at(file: &std::fs::File, to: &mut [u8], at: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, to, at)
}

/// On Windows this moves the position of the file too: it is set before the write.
#[cfg(windows)]
fn read_at(file: &std::fs::File, to: &mut [u8], at: u64) -> std::io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, to, at)
}

/// Not known how to here: the file is written as a whole.
#[cfg(not(any(unix, windows)))]
fn read_at(_file: &std::fs::File, _to: &mut [u8], _at: u64) -> std::io::Result<usize> {
    Err(std::io::ErrorKind::Unsupported.into())
}

fn write_what_differs(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    let mut file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    let length = bytes.len().min(usize::try_from(file.metadata()?.len()).unwrap_or(usize::MAX));
    // Parts are compared side by side. Those after the first that differs are not looked at, where that is known in time.
    const PART: usize = 1 << 20;
    let first = std::sync::atomic::AtomicUsize::new(length);
    let compared = crate::par::map(length.div_ceil(PART), |i| {
        let mut old = vec![0u8; length.min(256 << 10)];
        let mut at = i * PART;
        let end = length.min(at + PART);
        while at < end && at < first.load(std::sync::atomic::Ordering::Relaxed) {
            let room = old.len().min(end - at);
            let n = read_at(&file, &mut old[..room], at as u64)?;
            let new = &bytes[at..at + n];
            if n == 0 || old[..n] != *new {
                at += old[..n].iter().zip(new).take_while(|(a, b)| a == b).count();
                first.fetch_min(at, std::sync::atomic::Ordering::Relaxed);
                break;
            }
            at += n;
        }
        Ok(())
    });
    compared.into_iter().collect::<std::io::Result<()>>()?;
    let same = first.into_inner();
    // At least one byte is written: the time of the file says when it was built.
    let from = same.min(bytes.len().saturating_sub(1));
    file.seek(SeekFrom::Start(from as u64))?;
    file.write_all(&bytes[from..])?;
    if file.metadata()?.len() != bytes.len() as u64 {
        file.set_len(bytes.len() as u64)?;
    }
    Ok(())
}

/// What a wait ended with.
#[derive(Debug, PartialEq, Eq)]
pub enum Wake {
    /// Nothing happened before the time ran out.
    Timeout,
    /// Paths that something happened to (a file written, created, renamed, removed; a folder's contents changed).
    Paths(Vec<PathBuf>),
    /// The kernel dropped events: every file has to be looked at.
    Overflow,
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Wake;
    use std::collections::HashMap;
    use std::ffi::CString;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }

    unsafe extern "C" {
        fn inotify_init1(flags: i32) -> i32;
        fn inotify_add_watch(fd: i32, path: *const std::ffi::c_char, mask: u32) -> i32;
        fn read(fd: i32, buf: *mut std::ffi::c_void, count: usize) -> isize;
        fn poll(fds: *mut PollFd, nfds: std::ffi::c_ulong, timeout: i32) -> i32;
        fn close(fd: i32) -> i32;
    }

    unsafe extern "C" {
        fn pipe2(fds: *mut i32, flags: i32) -> i32;
        fn write(fd: i32, buf: *const std::ffi::c_void, count: usize) -> isize;
    }

    /// The write end of a pipe the wait also listens to (`interrupt`), or -1.
    static WAKE_WRITE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
    static WAKE_READ: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

    pub fn interrupt() {
        let fd = WAKE_WRITE.load(std::sync::atomic::Ordering::Relaxed);
        if fd >= 0 {
            // A full pipe already holds a wake-up.
            unsafe { write(fd, b"x".as_ptr().cast(), 1) };
        }
    }

    /// Makes the pipe the first time it is asked for.
    fn wake_pipe() -> i32 {
        use std::sync::atomic::Ordering::SeqCst;
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let mut fds = [-1i32; 2];
            if unsafe { pipe2(fds.as_mut_ptr(), IN_NONBLOCK | IN_CLOEXEC) } == 0 {
                WAKE_READ.store(fds[0], SeqCst);
                WAKE_WRITE.store(fds[1], SeqCst);
            }
        });
        WAKE_READ.load(SeqCst)
    }

    const IN_NONBLOCK: i32 = 0o4000;
    const IN_CLOEXEC: i32 = 0o2000000;
    const IN_MODIFY: u32 = 0x2;
    const IN_ATTRIB: u32 = 0x4;
    const IN_CLOSE_WRITE: u32 = 0x8;
    const IN_MOVED_FROM: u32 = 0x40;
    const IN_MOVED_TO: u32 = 0x80;
    const IN_CREATE: u32 = 0x100;
    const IN_DELETE: u32 = 0x200;
    const IN_DELETE_SELF: u32 = 0x400;
    const IN_MOVE_SELF: u32 = 0x800;
    const IN_ISDIR: u32 = 0x4000_0000;
    const IN_Q_OVERFLOW: u32 = 0x4000;
    const IN_IGNORED: u32 = 0x8000;
    const IN_ONLYDIR: u32 = 0x0100_0000;
    const MASK: u32 = IN_MODIFY | IN_ATTRIB | IN_CLOSE_WRITE | IN_MOVED_FROM | IN_MOVED_TO | IN_CREATE | IN_DELETE | IN_DELETE_SELF | IN_MOVE_SELF | IN_ONLYDIR;
    const POLLIN: i16 = 1;

    pub struct Notifier {
        fd: i32,
        /// The folder each watch descriptor stands for.
        dirs: HashMap<i32, PathBuf>,
        by_dir: HashMap<PathBuf, i32>,
        buf: Vec<u8>,
        /// Files that were written to and not yet closed (or renamed, or removed): an editor that is still saving.
        open: std::collections::HashSet<PathBuf>,
    }

    impl Notifier {
        pub fn new() -> Option<Notifier> {
            let fd = unsafe { inotify_init1(IN_NONBLOCK | IN_CLOEXEC) };
            (fd >= 0).then(|| Notifier { fd, dirs: HashMap::new(), by_dir: HashMap::new(), buf: vec![0; 64 * 1024], open: std::collections::HashSet::new() })
        }

        /// Watches the folder of each path (and the path itself when it is a folder). Returns how many folders are new, or
        /// `None` when a watch could not be made (the limit on watches, say): then events cannot be trusted to cover everything.
        pub fn watch<'a>(&mut self, paths: impl Iterator<Item = &'a PathBuf>) -> Option<usize> {
            let mut added = 0;
            for path in paths {
                let mut folders: Vec<&Path> = Vec::with_capacity(2);
                if path.is_dir() {
                    folders.push(path);
                }
                if let Some(parent) = path.parent() {
                    folders.push(parent);
                }
                for folder in folders {
                    if self.by_dir.contains_key(folder) {
                        continue;
                    }
                    let c = CString::new(folder.as_os_str().as_bytes()).ok()?;
                    let wd = unsafe { inotify_add_watch(self.fd, c.as_ptr(), MASK) };
                    if wd < 0 {
                        // A folder that is gone was not going to be a source of events; anything else (the limit) is not safe.
                        if folder.exists() {
                            return None;
                        }
                        continue;
                    }
                    // A folder that was moved and made again may get the number back; the newest name wins.
                    if let Some(old) = self.dirs.insert(wd, folder.to_path_buf()) {
                        self.by_dir.remove(&old);
                    }
                    self.by_dir.insert(folder.to_path_buf(), wd);
                    added += 1;
                }
            }
            Some(added)
        }

        /// Whether every file seen written to has been closed since: the writers are done, so there is nothing to wait for.
        pub fn settled(&self) -> bool {
            self.open.is_empty()
        }

        /// As `settled`, for the files `watched` says matter: a log or a swap file that something keeps open in the same folder
        /// does not hold anything up.
        pub fn settled_among(&self, watched: impl Fn(&Path) -> bool) -> bool {
            !self.open.iter().any(|p| watched(p))
        }

        /// Waits up to `timeout_ms` for something to happen.
        pub fn wait(&mut self, timeout_ms: i32) -> Wake {
            let wake_fd = wake_pipe();
            let mut fds = [PollFd { fd: self.fd, events: POLLIN, revents: 0 }, PollFd { fd: wake_fd, events: POLLIN, revents: 0 }];
            let ready = unsafe { poll(fds.as_mut_ptr(), if wake_fd >= 0 { 2 } else { 1 }, timeout_ms) };
            if wake_fd >= 0 && fds[1].revents != 0 {
                let mut sink = [0u8; 64];
                while unsafe { read(wake_fd, sink.as_mut_ptr().cast(), sink.len()) } > 0 {}
            }
            if ready <= 0 || fds[0].revents == 0 {
                // Timed out, or a signal (Ctrl-C) cut the wait short: the caller looks at its own flag.
                return Wake::Timeout;
            }
            let mut paths = Vec::new();
            loop {
                let n = unsafe { read(self.fd, self.buf.as_mut_ptr().cast(), self.buf.len()) };
                if n <= 0 {
                    break;
                }
                let mut at = 0usize;
                let n = n as usize;
                while at + 16 <= n {
                    let wd = i32::from_ne_bytes(self.buf[at..at + 4].try_into().unwrap());
                    let mask = u32::from_ne_bytes(self.buf[at + 4..at + 8].try_into().unwrap());
                    let len = u32::from_ne_bytes(self.buf[at + 12..at + 16].try_into().unwrap()) as usize;
                    let name_end = (at + 16 + len).min(n);
                    let raw = &self.buf[at + 16..name_end];
                    at = name_end;
                    if mask & IN_Q_OVERFLOW != 0 {
                        self.open.clear();
                        return Wake::Overflow;
                    }
                    let Some(dir) = self.dirs.get(&wd) else { continue };
                    if mask & IN_IGNORED != 0 {
                        // The folder is gone and so is the watch.
                        let dir = dir.clone();
                        self.dirs.remove(&wd);
                        self.by_dir.remove(&dir);
                        paths.push(dir);
                        continue;
                    }
                    let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
                    if end == 0 {
                        // The folder itself (moved or removed).
                        paths.push(dir.clone());
                    } else {
                        let path = dir.join(std::ffi::OsString::from_vec(raw[..end].to_vec()));
                        if mask & IN_ISDIR == 0 {
                            // A new file is written to next: a build that starts before that reads an empty one.
                            if mask & (IN_MODIFY | IN_CREATE) != 0 {
                                self.open.insert(path.clone());
                            } else if mask & (IN_CLOSE_WRITE | IN_MOVED_FROM | IN_MOVED_TO | IN_DELETE) != 0 {
                                self.open.remove(&path);
                            }
                        }
                        paths.push(path);
                    }
                }
            }
            if paths.is_empty() { Wake::Timeout } else { Wake::Paths(paths) }
        }
    }

    impl Drop for Notifier {
        fn drop(&mut self) {
            unsafe { close(self.fd) };
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::Wake;
    use std::path::PathBuf;

    pub struct Notifier;

    pub fn interrupt() {}

    impl Notifier {
        pub fn settled(&self) -> bool {
            true
        }
        pub fn settled_among(&self, _watched: impl Fn(&std::path::Path) -> bool) -> bool {
            true
        }
        pub fn new() -> Option<Notifier> {
            None
        }
        pub fn watch<'a>(&mut self, _paths: impl Iterator<Item = &'a PathBuf>) -> Option<usize> {
            None
        }
        pub fn wait(&mut self, _timeout_ms: i32) -> Wake {
            Wake::Timeout
        }
    }
}

pub use imp::Notifier;

/// The time now, by the clock that files are stamped with. Linux takes a file's time from a clock that moves on only every few milliseconds, and
/// Windows from one that does every 1 to 16, so what is written after a moment can have a time before it by the precise clock.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
pub fn file_clock() -> std::time::SystemTime {
    #[repr(C)]
    struct TimeSpec {
        seconds: i64,
        nanos: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: i32, to: *mut TimeSpec) -> i32;
    }
    const REALTIME_COARSE: i32 = 5;
    let mut now = TimeSpec { seconds: 0, nanos: 0 };
    // The call only fills in the two numbers.
    if unsafe { clock_gettime(REALTIME_COARSE, &mut now) } != 0 || now.seconds < 0 {
        return std::time::SystemTime::now();
    }
    std::time::UNIX_EPOCH + std::time::Duration::new(now.seconds as u64, now.nanos as u32)
}

#[cfg(windows)]
pub fn file_clock() -> std::time::SystemTime {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemTimeAsFileTime(to: *mut [u32; 2]);
    }
    let mut now = [0u32; 2];
    // The call only fills in the two halves, the low one first: steps of 100 ns since 1601.
    unsafe { GetSystemTimeAsFileTime(&mut now) };
    let steps = (u64::from(now[1]) << 32 | u64::from(now[0])).saturating_sub(116_444_736_000_000_000);
    std::time::UNIX_EPOCH + std::time::Duration::new(steps / 10_000_000, (steps % 10_000_000) as u32 * 100)
}

#[cfg(not(any(windows, all(target_os = "linux", target_pointer_width = "64"))))]
pub fn file_clock() -> std::time::SystemTime {
    std::time::SystemTime::now()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rkp-watch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn collect(n: &mut Notifier) -> Vec<PathBuf> {
        let mut all = Vec::new();
        while let Wake::Paths(p) = n.wait(300) {
            all.extend(p);
        }
        all
    }

    #[test]
    fn a_write_a_rename_and_a_delete_are_seen_without_waiting_for_a_tick() {
        let dir = temp("events");
        let a = dir.join("a.js");
        std::fs::write(&a, "1").unwrap();
        let mut n = Notifier::new().expect("inotify");
        assert_eq!(n.watch([a.clone()].iter()), Some(1));
        assert_eq!(n.wait(20), Wake::Timeout);

        let t = std::time::Instant::now();
        std::fs::write(&a, "22").unwrap();
        let Wake::Paths(p) = n.wait(2000) else { panic!("no event") };
        assert!(t.elapsed().as_millis() < 100, "took {:?}", t.elapsed());
        assert!(p.contains(&a));
        let _ = collect(&mut n);

        // An editor's save: a new file renamed over the old one.
        let tmp = dir.join("a.js.tmp");
        std::fs::write(&tmp, "333").unwrap();
        let _ = collect(&mut n);
        std::fs::rename(&tmp, &a).unwrap();
        assert!(collect(&mut n).contains(&a));

        std::fs::remove_file(&a).unwrap();
        assert!(collect(&mut n).contains(&a));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_that_is_watched_reports_new_names() {
        let dir = temp("glob");
        let mut n = Notifier::new().expect("inotify");
        n.watch([dir.clone()].iter()).unwrap();
        let _ = collect(&mut n);
        std::fs::write(dir.join("new.js"), "x").unwrap();
        assert!(collect(&mut n).contains(&dir.join("new.js")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watching_the_same_folder_twice_adds_it_once() {
        let dir = temp("twice");
        let (a, b) = (dir.join("a.js"), dir.join("b.js"));
        std::fs::write(&a, "").unwrap();
        std::fs::write(&b, "").unwrap();
        let mut n = Notifier::new().expect("inotify");
        assert_eq!(n.watch([a.clone(), b.clone()].iter()), Some(1));
        assert_eq!(n.watch([a, b].iter()), Some(0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_is_settled_when_its_writer_has_closed_it_and_not_before() {
        let dir = temp("settled");
        let a = dir.join("a.js");
        std::fs::write(&a, "1").unwrap();
        let mut n = Notifier::new().expect("inotify");
        n.watch([a.clone()].iter()).unwrap();
        let _ = collect(&mut n);
        assert!(n.settled());
        let mut file = std::fs::File::create(&a).unwrap();
        std::io::Write::write_all(&mut file, b"22").unwrap();
        let _ = n.wait(500);
        assert!(!n.settled(), "still open for writing");
        assert!(!n.settled_among(|p| p == a));
        assert!(n.settled_among(|p| p != a), "a file nobody asks about does not matter");
        drop(file);
        let _ = n.wait(500);
        assert!(n.settled());
        assert!(n.settled_among(|_| true));
        // A folder made is not a file that gets closed.
        std::fs::create_dir(dir.join("sub")).unwrap();
        let _ = collect(&mut n);
        assert!(n.settled());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_signal_handler_can_end_a_long_wait() {
        let mut n = Notifier::new().expect("inotify");
        let t = std::time::Instant::now();
        // The wake-up pipe is the process's, so another test's wait may take one byte: it is written until the wait is over.
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = done.clone();
        let writer = std::thread::spawn(move || {
            while !flag.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(20));
                interrupt();
            }
        });
        assert_eq!(n.wait(5000), Wake::Timeout);
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        writer.join().unwrap();
        assert!(t.elapsed().as_millis() < 1000, "took {:?}", t.elapsed());
    }
}

#[cfg(test)]
mod write_tests {
    use super::write_what_differs;

    #[test]
    fn what_is_written_over_another_text_is_all_there_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("rkp-write-over-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("out.js");
        assert!(write_what_differs(&file, b"a").is_err(), "no file to write over");
        let step = 256 << 10;
        let text = |len: usize| -> Vec<u8> { (0..len).map(|i| b'a' + (i % 23) as u8).collect() };
        for old in [0, 1, step - 1, step, step + 1, 2 * step + 7, 9 * step] {
            for new in [0, 1, step - 1, step, step + 1, 2 * step + 7, 9 * step + 1] {
                for change in [None, Some(0), Some(step - 1), Some(step), Some(5 * step + 3), Some(new.max(1) - 1)] {
                    std::fs::write(&file, text(old)).unwrap();
                    let mut wanted = text(new);
                    if let Some(byte) = change.and_then(|at| wanted.get_mut(at)) {
                        *byte = b'!';
                    }
                    write_what_differs(&file, &wanted).unwrap();
                    assert!(std::fs::read(&file).unwrap() == wanted, "{old} bytes, then {new}, changed at {change:?}");
                }
            }
        }
        // The same text again still changes the time of the file.
        let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000);
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(long_ago).unwrap();
        let same = std::fs::read(&file).unwrap();
        write_what_differs(&file, &same).unwrap();
        assert!(std::fs::metadata(&file).unwrap().modified().unwrap() > long_ago);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;

    #[test]
    fn a_file_is_never_stamped_before_the_files_clock() {
        let dir = std::env::temp_dir().join(format!("rkp-watch-clock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.js");
        for i in 0..200 {
            let before = file_clock();
            std::fs::write(&file, i.to_string()).unwrap();
            let stamped = std::fs::metadata(&file).unwrap().modified().unwrap();
            assert!(stamped >= before, "written after {before:?}, stamped {stamped:?}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
