use std::path::PathBuf;

fn main() {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR missing"));
    let src_icon = PathBuf::from("icons/icon.ico");
    let dst_icon = out_dir.join("icon.ico");
    if src_icon.exists() {
        std::fs::copy(&src_icon, &dst_icon).expect("copy icon.ico to OUT_DIR");
    }

    let attrs = tauri_build::Attributes::new().windows_attributes(
        tauri_build::WindowsAttributes::new().window_icon_path(dst_icon),
    );
    tauri_build::try_build(attrs).expect("failed to run tauri-build");
}
