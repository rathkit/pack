//! What a client may count on from the dev server's connections: they stay open for the next request, each answer ends where it says, and what is
//! not certain to end closes the connection instead of being taken for the next request.

use rathkit_pack::serve::ServeState;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;

struct Client(BufReader<TcpStream>);

impl Client {
    fn new(port: u16) -> Client {
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        Client(BufReader::new(stream))
    }
    fn send(&mut self, text: &str) {
        self.0.get_mut().write_all(text.as_bytes()).unwrap();
    }
    /// The status, the headers and, if `body`, as many bytes as the headers say.
    fn read(&mut self, body: bool) -> (u16, String, String) {
        let (mut head, mut length) = (String::new(), 0);
        loop {
            let mut line = String::new();
            assert_ne!(self.0.read_line(&mut line).unwrap(), 0, "closed after {head:?}");
            if line == "\r\n" {
                break;
            }
            if let Some(n) = line.strip_prefix("content-length: ") {
                length = n.trim().parse().unwrap();
            }
            head.push_str(&line);
        }
        let mut bytes = vec![0; if body { length } else { 0 }];
        self.0.read_exact(&mut bytes).unwrap();
        (head.split(' ').nth(1).unwrap().parse().unwrap(), head, String::from_utf8(bytes).unwrap())
    }
    /// Nothing more comes. (A connection closed with something unread in it may end in an error.)
    fn is_closed(&mut self) -> bool {
        let mut rest = Vec::new();
        match self.0.read_to_end(&mut rest) {
            Ok(_) => rest.is_empty(),
            Err(e) => rest.is_empty() && e.kind() == std::io::ErrorKind::ConnectionReset,
        }
    }
}

fn project(name: &str) -> (std::path::PathBuf, std::sync::Arc<ServeState>, u16) {
    let dir = std::env::temp_dir().join(format!("rkp-connections-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("public")).unwrap();
    std::fs::write(dir.join("public/a.txt"), "first").unwrap();
    std::fs::write(dir.join("public/large.txt"), "x".repeat(300_000)).unwrap();
    let state = ServeState::new(dir.clone(), None, Vec::new());
    let port = rathkit_pack::serve::start(state.clone(), "127.0.0.1", 0).unwrap();
    (dir, state, port)
}

#[test]
fn many_requests_use_one_connection() {
    let (dir, state, port) = project("many");
    let mut client = Client::new(port);
    for _ in 0..3 {
        client.send("GET /a.txt HTTP/1.1\r\nhost: localhost\r\n\r\n");
        let (status, head, body) = client.read(true);
        assert_eq!((status, body.as_str()), (200, "first"), "{head}");
        assert!(head.contains("connection: keep-alive"), "{head}");
    }
    client.send("GET /large.txt HTTP/1.1\r\nhost: localhost\r\n\r\n");
    assert_eq!(client.read(true).2.len(), 300_000);
    // Only the headers of what a GET would give.
    client.send("HEAD /a.txt HTTP/1.1\r\nhost: localhost\r\n\r\n");
    let (status, head, _) = client.read(false);
    assert!(status == 200 && head.contains("content-length: 5"), "{head}");
    // A body that nothing reads is not the next request.
    client.send("POST /nothing HTTP/1.1\r\nhost: localhost\r\ncontent-length: 27\r\n\r\nGET /a.txt HTTP/1.1\r\nx: y\r\n");
    assert_eq!(client.read(true).0, 404);
    // Two requests sent at once are answered in order.
    client.send("GET /none.txt HTTP/1.1\r\nhost: localhost\r\n\r\nGET /a.txt HTTP/1.1\r\nhost: localhost\r\n\r\n");
    assert_eq!(client.read(true).0, 404);
    assert_eq!(client.read(true).2, "first");
    client.send("POST /__rathkit/send HTTP/1.1\r\nhost: localhost\r\ncontent-length: 2\r\n\r\n{}");
    let (status, head, _) = client.read(false);
    assert!(status == 204 && !head.contains("content-length"), "{head}");
    client.send("GET /a.txt HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n");
    let (_, head, body) = client.read(true);
    assert!(body == "first" && head.contains("connection: close"), "{head}");
    assert!(client.is_closed());
    state.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_request_whose_end_is_not_certain_is_the_last() {
    let (dir, state, port) = project("uncertain");
    let next = "GET /a.txt HTTP/1.1\r\nhost: localhost\r\n\r\n";
    for first in [
        "POST /x HTTP/1.1\r\nhost: localhost\r\ntransfer-encoding: chunked\r\n\r\n",
        "POST /x HTTP/1.1\r\nhost: localhost\r\ncontent-length: 0\r\ncontent-length: 40\r\n\r\n",
        "POST /x HTTP/1.1\r\nhost: localhost\r\ncontent-length: +0\r\n\r\n",
        "POST /x HTTP/1.1\r\nhost: localhost\r\ncontent-length : 40\r\ncontent-length: 0\r\n\r\n",
        "GET /x HTTP/1.1\r\nhost: localhost\r\nnot a header\r\n\r\n",
        "GET /x HTTP/1.0\r\nhost: localhost\r\n\r\n",
        "GET /x HTTP/1.1\r\nhost: evil.example\r\n\r\n",
        "GET /x HTTP/1.1\r\nhost: localhost\r\norigin: http://evil.example\r\n\r\n",
    ] {
        let mut client = Client::new(port);
        client.send(&format!("{first}{next}"));
        // An answer may be lost when a connection is closed with something unread in it: what must not come is a second one.
        let mut all = Vec::new();
        let _ = client.0.read_to_end(&mut all);
        let all = String::from_utf8(all).unwrap();
        assert!(!all.contains("first"), "{first:?} was followed by another answer: {all}");
        assert!(all.is_empty() || all.contains("connection: close"), "{first:?}: {all}");
    }
    state.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_stopped_server_leaves_its_address_to_the_next() {
    let (dir, state, port) = project("stopped");
    let mut idle = Client::new(port);
    idle.send("GET /a.txt HTTP/1.1\r\nhost: localhost\r\n\r\n");
    assert_eq!(idle.read(true).2, "first");
    let mut page = Client::new(port);
    page.send("GET /__rathkit/events HTTP/1.1\r\nhost: localhost\r\n\r\n");
    page.read(false);
    let mut line = String::new();
    page.0.read_line(&mut line).unwrap();
    page.0.read_line(&mut line).unwrap();
    assert!(line.contains("connected"), "{line}");
    state.stop();
    assert!(idle.is_closed(), "an open connection is closed");
    assert!(page.is_closed(), "and a page that listens is told so");
    // Who asks before the next server is there gets its answer.
    let mut client = Client::new(port);
    client.send("GET /a.txt HTTP/1.1\r\nhost: localhost\r\n\r\n");
    std::thread::sleep(std::time::Duration::from_millis(50));
    std::fs::write(dir.join("public/a.txt"), "second").unwrap();
    let again = ServeState::new(dir.clone(), None, Vec::new());
    assert_eq!(rathkit_pack::serve::start(again.clone(), "127.0.0.1", port).unwrap(), port);
    // A server that is running is not taken over.
    assert!(rathkit_pack::serve::start(ServeState::new(dir.clone(), None, Vec::new()), "127.0.0.1", port).is_err());
    assert_eq!(client.read(true).2, "second");
    again.stop();
    let _ = std::fs::remove_dir_all(&dir);
}
