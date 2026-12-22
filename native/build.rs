//! Windows only: the exe's icon (packaging/windows/limusic-native.rc). Without it the window and the
//! taskbar show Windows' blank one.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=packaging/windows/limusic-native.rc");
        println!("cargo:rerun-if-changed=../src-tauri/icons/icon.ico");
        embed_resource::compile(
            "packaging/windows/limusic-native.rc",
            embed_resource::ParamsIncludeDirs(["../src-tauri/icons"]),
        )
        .manifest_optional()
        .unwrap();
    }
}
