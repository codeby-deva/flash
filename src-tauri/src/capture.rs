//! Pictures of the primary display. Replaces `takeMedia` in `app/main.js`,
//! which asked the bar's renderer for a frame. Flash's own windows set
//! content protection, so macOS leaves them out of these pictures.

use base64::Engine;
use image::{imageops::FilterType, DynamicImage, GenericImageView};

/// The primary display in points: where 0–1000 positions land.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

fn primary() -> Result<xcap::Monitor, String> {
    let monitors =
        xcap::Monitor::all().map_err(|_| "Flash couldn’t see the screen.".to_string())?;
    monitors
        .iter()
        .find(|m| m.is_primary().unwrap_or(false))
        .or_else(|| monitors.first())
        .cloned()
        .ok_or_else(|| "Flash couldn’t see the screen.".to_string())
}

pub fn bounds() -> Result<Bounds, String> {
    let m = primary()?;
    let read =
        |r: Result<f64, xcap::XCapError>| r.map_err(|_| "Can't read the display size.".to_string());
    Ok(Bounds {
        x: read(m.x().map(f64::from))?,
        y: read(m.y().map(f64::from))?,
        width: read(m.width().map(f64::from))?,
        height: read(m.height().map(f64::from))?,
    })
}

fn grab() -> Result<DynamicImage, String> {
    let image = primary()?.capture_image().map_err(|_| {
        "Flash couldn’t see the screen. Allow Screen Recording in System Settings.".to_string()
    })?;
    if image.width() == 0 || image.height() == 0 {
        return Err("No screen image from the desktop.".into());
    }
    Ok(DynamicImage::ImageRgba8(image))
}

/// A frame for the model and the approval checks: JPEG, at most 1440 px.
pub fn frame() -> Result<String, String> {
    let mut image = grab()?;
    let (w, h) = image.dimensions();
    if w.max(h) > 1440 {
        image = if w >= h {
            image.resize(1440, u32::MAX, FilterType::Triangle)
        } else {
            image.resize(u32::MAX, 1440, FilterType::Triangle)
        };
    }
    let rgb = DynamicImage::ImageRgb8(image.to_rgb8());
    let mut out = std::io::Cursor::new(Vec::new());
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 78);
    rgb.write_with_encoder(encoder)
        .map_err(|_| "Can't encode the screen image.".to_string())?;
    Ok(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(out.into_inner())
    ))
}

/// The region of a step at full resolution, for the clipboard.
pub fn crop(x: f64, y: f64, w: f64, h: f64) -> Result<image::RgbaImage, String> {
    let image = grab()?;
    let (width, height) = image.dimensions();
    let cx = ((width as f64 * x) / 1000.0).floor() as u32;
    let cy = ((height as f64 * y) / 1000.0).floor() as u32;
    let cw = (((width as f64 * w) / 1000.0).floor() as u32)
        .max(1)
        .min(width - cx.min(width - 1));
    let ch = (((height as f64 * h) / 1000.0).floor() as u32)
        .max(1)
        .min(height - cy.min(height - 1));
    Ok(image
        .crop_imm(cx.min(width - 1), cy.min(height - 1), cw, ch)
        .to_rgba8())
}
