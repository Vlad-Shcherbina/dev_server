use std::collections::HashMap;
use std::io::Read;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::borrow::Cow;

pub struct Request<'a, 'h> {
    pub method: &'a str,
    pub path: &'a str,
    pub headers: &'a [(&'a str, &'a [u8])],
    pub query_args: &'h mut HashMap<&'a str, &'a str>,
    pub body: Box<[u8]>,
}

pub enum Response {
    PlainResponse(PlainResponse),
}

pub struct PlainResponse {
    status: String,
    data: Vec<u8>,
}

impl Response {
    pub fn code(s: &str) -> ResponseHeadersBuilder {
        let mut data: Vec<u8> = vec![];
        write!(data, "HTTP/1.1 {}\r\n", s).unwrap();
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
        write!(self.data, "{}: {}\r\n", name, value).unwrap();
        self
    }
    pub fn body(mut self, body: impl AsRef<[u8]>) -> Response {
        let body = body.as_ref();
        write!(self.data, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        self.data.extend_from_slice(body);
        Response::PlainResponse(PlainResponse {
            status: self.status,
            data: self.data,
        })
    }
}

pub fn serve_forever<H>(listener: TcpListener, handler: H) -> !
where
    H: FnMut(Request) -> Response,
    H: Copy,
    H: Send,
{
    std::thread::scope(|scope| {
        loop {
            let (stream, addr) = listener.accept().unwrap();
            scope.spawn(move || {
                log::info!("{} connected", addr);
                serve_connection(stream, handler);
                log::info!("{} disconnected", addr);
            });
        }
    })
}

pub fn serve_connection<H>(mut stream: TcpStream, mut handler: H)
where
    H: FnMut(Request) -> Response,
{
    let addr = stream.peer_addr().unwrap();
    loop {
        let mut query_buf: Vec<(Cow<str>, Cow<str>)> = vec![];
        let mut query_args: HashMap<&str, &str> = HashMap::new();
        let mut headers_buf: Vec<(&str, &[u8])> = vec![];

        let mut buf = vec![0u8; MAX_HEADER_SIZE];
        let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];

        let raw_req = match next_raw_request(&mut stream, &mut buf, &mut headers) {
            Ok(Some(req)) => req,
            Ok(None) => return,
            Err(e) => {
                log::warn!("{} error reading request: {}", addr, e);
                return;
            }
        };
        log::info!("{} {} {}", addr, raw_req.method, raw_req.path);
        let (path, query) = raw_req.path.split_once('?').unwrap_or((raw_req.path, ""));
        query_buf.clear();
        query_buf.extend(form_urlencoded::parse(query.as_bytes()));
        query_args.clear();
        for (k, v) in &query_buf {
            query_args.insert(k.as_ref(), v.as_ref());
        }
        headers_buf.clear();
        for h in raw_req.headers {
            headers_buf.push((h.name, h.value));
        }

        let req = Request {
            method: raw_req.method,
            path,
            headers: &headers_buf,
            query_args: &mut query_args,
            body: raw_req.body,
        };
        let resp = handler(req);

        if !query_args.is_empty() {
            log::warn!("{} query args not consumed: {:?}", addr, query_args);
        }

        match resp {
            Response::PlainResponse(resp) => {
                log::info!("{} {}", addr, resp.status);
                match stream.write_all(&resp.data) {
                    Ok(()) => {}
                    Err(e) => {
                        log::warn!("{} error sending response: {}", addr, e);
                        return;
                    }
                }
            }
        }
    }
}

struct RawRequest<'a> {
    method: &'a str,
    path: &'a str,
    headers: &'a [httparse::Header<'a>],
    body: Box<[u8]>,
}

const MAX_HEADER_SIZE: usize = 8000;
const MAX_HEADERS: usize = 50;

fn next_raw_request<'a>(
    stream: &mut TcpStream,
    buf: &'a mut [u8],
    headers_buf: &'a mut [httparse::Header<'a>; MAX_HEADERS],
) -> Result<Option<RawRequest<'a>>, std::io::Error> {
    let addr = stream.peer_addr().unwrap();
    let mut len = 0;
    let header_len = loop {
        let n = stream.read(&mut buf[len..])?;
        if n == 0 {
            if len != 0 {
                log::warn!("{} disconnected while sending a request", addr);
            }
            return Ok(None);
        }
        len += n;
        let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
        let mut req = httparse::Request::new(&mut headers);
        match req.parse(buf) {
            Ok(httparse::Status::Complete(k)) => break k,
            Ok(httparse::Status::Partial) => {}
            Err(e) => {
                log::warn!("{} malformed request: {}", addr, e);
                return Ok(None);
            }
        }
        if len == buf.len() {
            log::warn!("{} request too large", addr);
            return Ok(None);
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
    let mut body = vec![0u8; body_len].into_boxed_slice();
    body[..len - header_len].copy_from_slice(&buf[header_len..len]);
    stream.read_exact(&mut body[len - header_len..])?;

    Ok(Some(RawRequest {
        method: req.method.unwrap(),
        path: req.path.unwrap(),
        headers: req.headers,
        body,
    }))
}
