#![allow(dead_code)]
use std::io::Read;
use std::io::Write;
use std::net::SocketAddr;
use std::net::{TcpListener, TcpStream};
use std::sync::{Condvar, Mutex};

pub use httparse::Header;

pub struct Request<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub headers: &'a [Header<'a>],
    pub body: Box<[u8]>,
}

// To let a handler take over the connection (websocket, streaming), make this an enum.
pub struct Response {
    status: String,
    data: Vec<u8>,
}

impl Response {
    pub fn code(s: &str) -> ResponseHeadersBuilder {
        let mut data: Vec<u8> = vec![];
        write!(data, "HTTP/1.1 {s}\r\n").unwrap();
        ResponseHeadersBuilder { data, status: s.to_owned() }
        .header("Cache-Control", "no-store")
        // No need to save traffic on a local server.
        // And nice not to worry about stale content.
    }
}

pub struct ResponseHeadersBuilder {
    status: String,
    data: Vec<u8>,
}

impl ResponseHeadersBuilder {
    pub fn header(mut self, name: &str, value: impl std::fmt::Display) -> Self {
        write!(self.data, "{name}: {value}\r\n").unwrap();
        self
    }
    pub fn body(mut self, body: impl AsRef<[u8]>) -> Response {
        let body = body.as_ref();
        write!(self.data, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        self.data.extend_from_slice(body);
        Response {
            status: self.status,
            data: self.data,
        }
    }
}

pub fn serve_forever<H>(listener: TcpListener, handler: H) -> !
where
    H: Fn(Request) -> Response + Sync,
{
    // Dynamically growing thread pool: idle workers all block in accept(),
    // and when the last one gets a connection, the main thread spawns another.
    // There is no shrinking (both for simplicity and to get accurate CPU time reporting).
    let idle = Mutex::new(0usize);
    let idle_changed = Condvar::new();
    let worker = || loop {
        let (stream, addr) = listener.accept().unwrap();
        *idle.lock().unwrap() -= 1;
        idle_changed.notify_one();
        log::info!("{addr} connected");
        serve_connection(stream, &handler);
        log::info!("{addr} disconnected");
        *idle.lock().unwrap() += 1;
    };
    std::thread::scope(|scope| loop {
        let mut n = idle_changed.wait_while(idle.lock().unwrap(), |n| *n > 0).unwrap();
        *n += 1;
        drop(n);
        scope.spawn(worker);
    })
}

pub fn serve_connection<H>(mut stream: TcpStream, mut handler: H)
where
    H: FnMut(Request) -> Response,
{
    let addr = stream.peer_addr().unwrap();
    loop {
        let mut buf = vec![0u8; MAX_HEADER_SIZE];
        let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];

        let Some(req) = next_request(addr, &mut stream, &mut buf, &mut headers) else {
            return;
        };
        log::info!("{addr} {} {}", req.method, req.path);
        let resp = handler(req);

        log::info!("{addr} {}", resp.status);
        match stream.write_all(&resp.data) {
            Ok(()) => {}
            Err(e) => {
                log::warn!("{addr} error sending response: {e}");
                return;
            }
        }
    }
}

const MAX_HEADER_SIZE: usize = 8000;
const MAX_HEADERS: usize = 50;

fn next_request<'a>(
    addr: SocketAddr,
    stream: &mut TcpStream,
    buf: &'a mut [u8],
    headers_buf: &'a mut [Header<'a>; MAX_HEADERS],
) -> Option<Request<'a>> {
    let mut len = 0;
    let header_len = loop {
        let n = match stream.read(&mut buf[len..]) {
            Ok(n) => n,
            Err(e) => {
                log::warn!("{addr} error reading request header: {e}");
                return None;
            }
        };
        if n == 0 {
            if len != 0 {
                log::warn!("{addr} disconnected while sending a request");
            }
            return None;
        }
        len += n;
        let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
        let mut req = httparse::Request::new(&mut headers);
        match req.parse(&buf[..len]) {
            Ok(httparse::Status::Complete(k)) => break k,
            Ok(httparse::Status::Partial) => {}
            Err(e) => {
                log::warn!("{addr} malformed request: {e}");
                return None;
            }
        }
        if len == buf.len() {
            log::warn!("{addr} request too large");
            return None;
        }
    };

    let mut req = httparse::Request::new(headers_buf);
    let k = req.parse(&buf[..header_len]).unwrap().unwrap();
    assert_eq!(k, header_len);

    // TODO: Transfer-Encoding is not supported, only Content-Length
    // (https://tools.ietf.org/html/rfc7230#section-3.3)

    let mut body_len = 0usize;
    for h in req.headers.iter() {
        if h.name.eq_ignore_ascii_case("Content-Length") {
            body_len = std::str::from_utf8(h.value).unwrap().parse().unwrap();
            break;
        }
    }

    if len - header_len > body_len {
        log::warn!("{addr} request body is larger ({}) than specified ({body_len})", len - header_len);
        log::warn!("header: {:?}", String::from_utf8_lossy(&buf[..header_len]));
        log::warn!("body: {:?}", String::from_utf8_lossy(&buf[header_len..len]));
        return None;
    }

    let mut body = vec![0u8; body_len].into_boxed_slice();
    body[..len - header_len].copy_from_slice(&buf[header_len..len]);
    if let Err(e) = stream.read_exact(&mut body[len - header_len..]) {
        log::warn!("{addr} error reading request body: {e}");
        return None;
    }

    Some(Request {
        method: req.method.unwrap(),
        path: req.path.unwrap(),
        headers: req.headers,
        body,
    })
}
