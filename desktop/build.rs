//! Puts the icon into the program for Windows. The manifest comes from GPUI.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=assets/icon.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    embed_resource::compile("assets/icon.rc", embed_resource::NONE).manifest_required()?;
    Ok(())
}
