The web is two things:

1. A crazy distributed and decentralized system of enormous scale. Dealing with it means worrying about C10k, slow or malicious clients, slightly incompatible implementations, latency and caching, encryption and certificates, optimized newfangled binary protocols.
2. An okay high-level UI platform (with its own mostly disjoint sources of complexity).

Sometimes I want 2 without paying for 1.

This is a very simple HTTP/1.1 server library, loosely inspired by
the Rust Book's [web server example](https://doc.rust-lang.org/book/ch21-00-final-project-a-web-server.html).

It's not on crates.io. To use it, vendor `dev_server.rs` and tweak as needed.
