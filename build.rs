fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").map(|o| o == "windows").unwrap_or(false) {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/scribble.ico");
        res.set("ProductName", "Scribble");
        res.set("FileDescription", "Scribble hum recorder");
        res.compile().expect("resource compile failed");
    }
    println!("cargo:rerun-if-changed=assets/scribble.ico");
}
