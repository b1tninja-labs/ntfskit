//! Read one file out of a raw NTFS volume image.
//!
//!     cargo run --example read_file -- volume.img 0 '\Windows\System32\config\SYSTEM' > out.bin
//!
//! The image must be one NTFS volume (a partition, not a whole disk); the second argument is the byte offset of
//! the volume inside the file. The whole file is loaded into memory: this is an example, not a tool (see
//! the `ntfskit` program, feature `cli`, for one).

use ntfskit::path::{UpCase, read_file};
use ntfskit::volume::Volume;

/// Open the volume at `offset` in `image_path` and return the bytes of the unnamed data stream at `path`.
///
/// # Errors
///
/// A message when the image cannot be read, is not an NTFS volume, or has no such file.
pub fn run(image_path: &str, offset: usize, path: &str) -> Result<Vec<u8>, String> {
    let image = std::fs::read(image_path).map_err(|e| e.to_string())?;
    let volume = image
        .get(offset..)
        .ok_or("offset past the end of the image")?;
    let vol = Volume::open(volume).map_err(|e| e.to_string())?;
    // Case-insensitive names need the volume's `$UpCase` table; fall back to ASCII folding without it.
    let upcase = UpCase::load(&vol).unwrap_or_else(|_| UpCase::ascii());
    read_file(&vol, &upcase, path, 64 << 20)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "no such file".to_string())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, image, offset, path] = &args[..] else {
        eprintln!("usage: read_file <image> <offset> <path>");
        std::process::exit(1);
    };
    let offset = offset.parse().unwrap_or_else(|_| {
        eprintln!("offset must be a number of bytes");
        std::process::exit(1);
    });
    match run(image, offset, path) {
        Ok(bytes) => {
            use std::io::Write;
            std::io::stdout().write_all(&bytes).expect("write stdout");
        }
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    }
}
