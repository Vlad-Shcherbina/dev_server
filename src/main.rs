#![feature(maybe_uninit_uninit_array)]

mod dev_server;
mod logger;

use dev_server::Response;

fn main() {
    log::set_logger(&crate::logger::SimpleLogger).unwrap();
    log::set_max_level(log::LevelFilter::Info);

    let listener = std::net::TcpListener::bind("127.0.0.1:8080").unwrap();
    eprintln!("serving at http://127.0.0.1:8080 ...");
    dev_server::serve_forever(listener, |req| {
        if req.path == "/" {
            return Response::code("200 OK")
                .header("Content-Type", "text/html")
                .body("hello");
        }
        Response::code("404 Not Found").body("not found")
    });
}
