//! Makes sure `web/dist` exists so `rust-embed` compiles without a UI build.
use std::path::PathBuf;

fn main() {
    let dist = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../web/dist");
    println!("cargo:rerun-if-changed=../../web/dist");
    if !dist.join("index.html").exists() {
        let _ = std::fs::create_dir_all(&dist);
        let _ = std::fs::write(
            dist.join("index.html"),
            "<!doctype html><html><head><meta charset=\"utf-8\"><title>MecoFax</title></head>\
             <body><h1>MecoFax</h1><p>The web UI has not been built. Run <code>npm run build</code> in <code>web/</code>.</p>\
             <p>The API is available at <a href=\"/api/v1/auth/state\">/api/v1</a>.</p></body></html>\n",
        );
    }
}
