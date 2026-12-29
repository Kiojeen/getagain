fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // The icon of both programs. Other systems do not keep one inside the program.
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        embed_resource::compile("assets/icon.rc", embed_resource::NONE).manifest_optional().expect("the icon could not be added");
    }
    #[cfg(feature = "gui")]
    slint_build::compile("src/gui/app.slint").expect("the window's description is wrong");
}
