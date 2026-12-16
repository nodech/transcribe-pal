#![cfg(feature = "tray")]

use std::{error::Error, fs, io::BufReader, path::PathBuf};

const ICON_WIDTH: u32 = 48;
const ICON_HEIGHT: u32 = 48;

pub(crate) fn generate_icons() -> Result<(), Box<dyn Error>> {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR")?);

    for name in ["tray-on", "tray-off"] {
        let source = format!("logo/{name}.png");
        println!("cargo::rerun-if-changed={source}");

        let pixels = decode_png(&source)
            .map_err(|error| format!("could not decode {source}: {error}"))?;

        fs::write(out_dir.join(format!("{name}.icon")), pixels)?;
    }

    Ok(())
}

fn decode_png(path: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut decoder = png::Decoder::new(BufReader::new(fs::File::open(path)?));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;

    let buffer_size =
        reader.output_buffer_size().ok_or("PNG frame is too large")?;
    let mut data = vec![0; buffer_size];

    let info = reader.next_frame(&mut data)?;
    if (info.width, info.height) != (ICON_WIDTH, ICON_HEIGHT) {
        return Err(format!(
            "expected a {ICON_WIDTH}x{ICON_HEIGHT} image, got {}x{}",
            info.width, info.height
        )
        .into());
    }

    let data = &data[..info.buffer_size()];

    let pixels = match info.color_type {
        png::ColorType::Rgba => data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[3], pixel[0], pixel[1], pixel[2]])
            .collect(),
        png::ColorType::Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|pixel| [255, pixel[0], pixel[1], pixel[2]])
            .collect(),
        png::ColorType::GrayscaleAlpha => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[1], pixel[0], pixel[0], pixel[0]])
            .collect(),
        png::ColorType::Grayscale => {
            data.iter().flat_map(|&value| [255, value, value, value]).collect()
        }
        png::ColorType::Indexed => {
            return Err("PNG palette was not expanded".into());
        }
    };

    Ok(pixels)
}
