//! A source map that is written to disk while the bundle is still being minified.
//!
//! Most of a map is the text of the sources, which is known long before the positions are. Written at the end it is megabytes for one thread while
//! the others have nothing to do, and until then it takes memory the program has not touched before. So it goes to a file beside the one asked
//! for, through a small buffer, and the positions are added at the end. The file asked for is only touched when the build has succeeded.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Where a map goes, and what is there of it.
pub struct MapFile {
    target: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The file beside the target. It is there as long as this says so.
    temp: Option<PathBuf>,
    file: Option<File>,
    len: u64,
    done: bool,
}

impl State {
    fn give_up(&mut self) {
        self.file = None;
        if let Some(temp) = self.temp.take() {
            let _ = std::fs::remove_file(temp);
        }
        (self.len, self.done) = (0, false);
    }
}

impl MapFile {
    pub fn new(target: PathBuf) -> MapFile {
        MapFile { target, state: Default::default() }
    }

    /// Makes the file beside the target. `false` when that cannot be done (there is no such folder yet, or it may not be written to), or when it
    /// was made before: then the map is made in memory.
    pub fn begin(&self) -> bool {
        let mut state = self.state.lock().expect("map file");
        if state.temp.is_some() || state.done {
            return false;
        }
        let Some(name) = self.target.file_name() else { return false };
        let mut beside = std::ffi::OsString::from(".");
        beside.push(name);
        beside.push(format!(".{}.tmp", std::process::id()));
        let temp = self.target.with_file_name(beside);
        let Ok(file) = File::options().write(true).create_new(true).open(&temp) else { return false };
        (state.temp, state.file) = (Some(temp), Some(file));
        true
    }

    /// Adds to the file. After an error there is no file any more.
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let mut state = self.state.lock().expect("map file");
        let result = match &mut state.file {
            Some(file) => file.write_all(bytes),
            None => Err(io::ErrorKind::NotFound.into()),
        };
        match &result {
            Ok(()) => state.len += bytes.len() as u64,
            Err(_) => state.give_up(),
        }
        result
    }

    /// Says that all of the map has been written.
    pub fn done(&self) {
        let mut state = self.state.lock().expect("map file");
        state.done = state.file.take().is_some();
    }

    /// Removes the file beside the target, if there is one. (Dropping does the same, but a program that ends with `exit` drops nothing.)
    pub fn discard(&self) {
        self.state.lock().expect("map file").give_up();
    }

    /// Puts the map where it was asked for, and says how long it is. `None` when it was not written here.
    pub fn keep(&self) -> io::Result<Option<u64>> {
        let mut state = self.state.lock().expect("map file");
        let (Some(temp), true) = (state.temp.clone(), state.done) else { return Ok(None) };
        if may_replace(&self.target, &temp) && std::fs::rename(&temp, &self.target).is_ok() {
            state.temp = None;
        } else {
            // As a file that is written has always been: through a link, with the owner and the permissions it has.
            io::copy(&mut File::open(&temp)?, &mut File::create(&self.target)?)?;
        }
        let len = state.len;
        state.give_up();
        Ok(Some(len))
    }
}

impl Drop for MapFile {
    fn drop(&mut self) {
        self.state.get_mut().unwrap_or_else(|e| e.into_inner()).give_up();
    }
}

/// Whether another file in the place of `target` is the same to everyone as `target` with another text.
fn may_replace(target: &Path, temp: &Path) -> bool {
    let Ok(old) = std::fs::symlink_metadata(target) else { return true };
    let Ok(new) = std::fs::metadata(temp) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        old.is_file() && old.nlink() == 1 && (old.uid(), old.gid(), old.mode()) == (new.uid(), new.gid(), new.mode())
    }
    #[cfg(not(unix))]
    {
        old.is_file() && old.permissions() == new.permissions()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rkp-mapfile-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn the_target_is_only_touched_when_the_map_is_kept() {
        let dir = folder("kept");
        let target = dir.join("out.js.map");
        std::fs::write(&target, "old").unwrap();
        let map = MapFile::new(target.clone());
        assert!(map.begin() && !map.begin());
        map.write(b"new ").unwrap();
        map.write(b"map").unwrap();
        assert_eq!(map.keep().unwrap(), None, "it is not done");
        map.done();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
        assert_eq!(map.keep().unwrap(), Some(7));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new map");
        drop(map);
        assert_eq!(names(&dir), ["out.js.map"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_build_that_fails_leaves_everything_as_it_was() {
        let dir = folder("failed");
        let target = dir.join("out.js.map");
        std::fs::write(&target, "old").unwrap();
        let map = MapFile::new(target.clone());
        assert!(map.begin());
        map.write(b"half").unwrap();
        map.discard();
        assert_eq!(names(&dir), ["out.js.map"]);
        assert!(map.write(b"more").is_err() && map.keep().unwrap().is_none());
        assert!(map.begin());
        drop(map);
        assert_eq!((names(&dir), std::fs::read_to_string(&target).unwrap()), (vec!["out.js.map".to_string()], "old".to_string()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn without_the_folder_there_is_no_file() {
        let dir = folder("none");
        let map = MapFile::new(dir.join("not/there/out.js.map"));
        assert!(!map.begin());
        assert!(map.write(b"x").is_err());
        map.done();
        assert_eq!(map.keep().unwrap(), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn links_and_permissions_stay() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("links");
        let write = |target: &Path, text: &str| {
            let map = MapFile::new(target.to_path_buf());
            assert!(map.begin());
            map.write(text.as_bytes()).unwrap();
            map.done();
            map.keep().unwrap();
        };
        let (real, soft, hard) = (dir.join("real"), dir.join("soft"), dir.join("hard"));
        std::fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &soft).unwrap();
        write(&soft, "through the link");
        assert!(std::fs::symlink_metadata(&soft).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "through the link");
        std::fs::hard_link(&real, &hard).unwrap();
        write(&hard, "both");
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "both");
        let private = dir.join("private");
        std::fs::write(&private, "a longer old text").unwrap();
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o600)).unwrap();
        write(&private, "new");
        assert_eq!(std::fs::read_to_string(&private).unwrap(), "new");
        assert_eq!(std::fs::metadata(&private).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(names(&dir), ["hard", "private", "real", "soft"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
