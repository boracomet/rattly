//! The smallest rattle-web application.
//!
//!     bazel run //examples/hello        # with the Rattle toolchain
//!     cargo run --example hello         # with the rustc harness
//!
//! Then try `curl localhost:8080/ping` and `curl localhost:8080/hello/Ada?greeting=Merhaba`.

use rattle_web::prelude::*;

fn main() {
    let mut app = Engine::default();

    app.get("/ping", |c: &mut Context| {
        c.json(200, json!({"message": "pong"}));
    });

    app.get("/hello/:name", |c: &mut Context| {
        let greeting = c.query_or("greeting", "Hello");
        let text = format!("{}, {}!", greeting, c.param("name"));
        c.string(200, text.as_str());
    });

    let address = std::env::var("ADDR").unwrap_or_else(|_| "127.0.0.1:8080".to_string());
    if let Err(error) = app.run(address.as_str()) {
        eprintln!("could not start: {}", error);
        std::process::exit(1);
    }
}
