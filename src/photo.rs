//! Loading photos from disk into egui textures.

use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader};

/// A decoded photo uploaded to the GPU.
pub struct Photo {
    pub path: PathBuf,
    pub texture: egui::TextureHandle,
}

impl Photo {
    /// Decodes the file at `path` and uploads it as a texture.
    ///
    /// Images larger than `max_texture_side` in either dimension are scaled down
    /// to fit, since the GPU cannot hold them in a single texture.
    pub fn load(
        ctx: &egui::Context,
        path: &Path,
        max_texture_side: u32,
    ) -> Result<Self, image::ImageError> {
        let image = decode(path, max_texture_side)?;
        let texture = ctx.load_texture(
            path.to_string_lossy(),
            image,
            egui::TextureOptions::LINEAR,
        );
        Ok(Self {
            path: path.to_path_buf(),
            texture,
        })
    }

    /// Size of the photo in pixels.
    pub fn size_in_pixels(&self) -> egui::Vec2 {
        self.texture.size_vec2()
    }
}

fn decode(path: &Path, max_side: u32) -> Result<egui::ColorImage, image::ImageError> {
    // Detect the format from the file contents, not the extension, so
    // mislabeled files (e.g. a PNG named .jpg) still open.
    let mut decoder = ImageReader::open(path)?
        .with_guessed_format()?
        .into_decoder()?;

    // Cameras store rotation in EXIF instead of rotating the pixels.
    // Missing or unreadable metadata just means no rotation.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);

    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);

    if image.width() > max_side || image.height() > max_side {
        image = image.resize(max_side, max_side, FilterType::Triangle);
    }

    let rgba = image.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}
