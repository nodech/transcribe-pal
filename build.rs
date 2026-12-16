use std::error::Error;

#[cfg(feature = "tray")]
#[path = "./build/tray.rs"]
mod tray;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");

    #[cfg(feature = "tray")]
    tray::generate_icons()?;

    Ok(())
}
