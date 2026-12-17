fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // The default dylib identity embeds the absolute build directory.
        println!(
            "cargo::rustc-link-arg-cdylib=-Wl,-install_name,@rpath/Insen.driver/Contents/MacOS/Insen"
        );
    }
}
