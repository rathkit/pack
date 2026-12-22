//! The server listens before its first build is done. A page asked for then is answered with the build, not with the sources.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_page_asked_for_during_the_first_build_waits_for_it() {
    let dir = std::env::temp_dir().join(format!("rkp-first-build-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    // Enough modules that the build is still going when the server says it is listening.
    let mut main = String::new();
    for i in 0..3000 {
        std::fs::write(dir.join(format!("src/m{i}.js")), format!("export const v{i} = {i};\nexport function g{i}() {{ return v{i}; }}\n")).unwrap();
        main.push_str(&format!("import './m{i}.js';\n"));
    }
    std::fs::write(dir.join("src/main.js"), main).unwrap();
    std::fs::write(dir.join("index.html"), "<!doctype html><script type=\"module\" src=\"/src/main.js\"></script>\n").unwrap();
    let mut server = Server(Command::new(env!("CARGO_BIN_EXE_rkp")).args(["serve", "src/main.js", "--port", "0", "--no-config", "--hmr"]).current_dir(&dir).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap());
    let mut line = String::new();
    BufReader::new(server.0.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let address = line.trim().split("http://").nth(1).expect("the address it serves at").trim_end_matches('/').to_string();
    let mut stream = std::net::TcpStream::connect(&address).unwrap();
    write!(stream, "GET / HTTP/1.1\r\nhost: {address}\r\nconnection: close\r\n\r\n").unwrap();
    let mut page = String::new();
    stream.read_to_string(&mut page).unwrap();
    assert!(page.contains("src=\"/bundle.js\""), "{page}");
    assert!(!page.contains("src=\"/src/main.js\""), "{page}");
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The first build answers the page before its source map is made; a request for the script, and then for the map, still gets the whole of both.
#[test]
fn the_script_and_its_map_asked_for_during_the_first_build_are_both_served_whole() {
    let dir = std::env::temp_dir().join(format!("rkp-first-map-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let mut main = String::new();
    for i in 0..3000 {
        std::fs::write(dir.join(format!("src/m{i}.js")), format!("export const v{i} = {i};\nexport function g{i}() {{ return v{i}; }}\n")).unwrap();
        main.push_str(&format!("import './m{i}.js';\n"));
    }
    std::fs::write(dir.join("src/main.js"), main).unwrap();
    std::fs::write(dir.join("index.html"), "<!doctype html><script type=\"module\" src=\"/src/main.js\"></script>\n").unwrap();
    let mut server = Server(Command::new(env!("CARGO_BIN_EXE_rkp")).args(["serve", "src/main.js", "--port", "0", "--no-config", "--hmr"]).current_dir(&dir).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap());
    let mut line = String::new();
    BufReader::new(server.0.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let address = line.trim().split("http://").nth(1).expect("the address it serves at").trim_end_matches('/').to_string();
    let get = |path: &str| {
        let mut stream = std::net::TcpStream::connect(&address).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nhost: {address}\r\nconnection: close\r\n\r\n").unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let page = get("/");
    assert!(page.contains("src=\"/bundle.js\""), "{page}");
    let script = get("/bundle.js");
    assert!(script.starts_with("HTTP/1.1 200"), "{}", &script[..script.len().min(200)]);
    assert!(script.contains("sourceMappingURL=bundle.js.map"), "the script names its map");
    let map = get("/bundle.js.map");
    assert!(map.starts_with("HTTP/1.1 200"), "{}", &map[..map.len().min(200)]);
    assert!(map.contains("\"mappings\""), "a whole map");
    assert!(map.contains("src/m2999.js"), "a map of every module");
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}
