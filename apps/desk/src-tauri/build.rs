fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let path = "../../driver/Info.plist";
        println!("cargo:rerun-if-changed={path}");
        let version = std::process::Command::new("/usr/bin/plutil")
            .args(["-extract", "CFBundleShortVersionString", "raw", path])
            .output()
            .expect("读取麦克风版本");
        assert!(version.status.success());
        println!(
            "cargo:rustc-env=INSEN_DRIVER_VERSION={}",
            String::from_utf8_lossy(&version.stdout).trim()
        );
    }
    tauri_build::build()
}
