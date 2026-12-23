//! Pictures of the primary display. Replaces `takeMedia` in `app/main.js`,
//! which asked the bar's renderer for a frame. Flash's own windows
//! are left out of these pictures.

use base64::Engine;
use image::{DynamicImage, GenericImageView};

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

/// `sharp` is every pixel of a Retina screen. Otherwise it's one per point,
/// which is quicker and all a model gets to see.
fn grab(sharp: bool) -> Result<DynamicImage, String> {
    #[cfg(target_os = "macos")]
    let own = without_flash(sharp);
    #[cfg(not(target_os = "macos"))]
    let own = {
        let _ = sharp;
        None
    };
    let image = match own {
        Some(image) => image,
        None => primary()?.capture_image().map_err(|_| {
            "Flash couldn’t see the screen. Allow Screen Recording in System Settings.".to_string()
        })?,
    };
    if image.width() == 0 || image.height() == 0 {
        return Err("No screen image from the desktop.".into());
    }
    Ok(DynamicImage::ImageRgba8(image))
}

/// The screen as if Flash weren't there: every window on it except Flash's
/// own. Otherwise the bar covers what's under it, and the bar and the pointer
/// make a target look as if it changed.
#[cfg(target_os = "macos")]
fn without_flash(sharp: bool) -> Option<image::RgbaImage> {
    use core_foundation::array::CFArray;
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::number::CFNumber;
    use core_foundation::string::CFString;
    use core_graphics::display::CGDisplay;
    use core_graphics::window::*;

    let (owner, number) = unsafe {
        (
            CFString::wrap_under_get_rule(kCGWindowOwnerPID),
            CFString::wrap_under_get_rule(kCGWindowNumber),
        )
    };
    let own = i64::from(std::process::id());
    let windows = copy_window_info(kCGWindowListOptionOnScreenOnly, kCGNullWindowID)?;
    // Front to back, as the capture wants them. The array holds the numbers
    // themselves where pointers would be.
    let ids: Vec<usize> = windows
        .iter()
        .filter_map(|window| {
            let window: CFDictionary<CFString, CFType> =
                unsafe { CFDictionary::wrap_under_get_rule(*window as CFDictionaryRef) };
            let read = |key: &CFString| window.find(key)?.downcast::<CFNumber>()?.to_i64();
            if read(&owner)? == own {
                return None;
            }
            usize::try_from(read(&number)?).ok()
        })
        .collect();
    if ids.is_empty() {
        return None;
    }
    let image = create_image_from_array(
        CGDisplay::main().bounds(),
        CFArray::from_copyable(&ids).to_untyped(),
        if sharp {
            kCGWindowImageDefault
        } else {
            kCGWindowImageNominalResolution
        },
    )?;
    let (width, height, row) = (image.width(), image.height(), image.bytes_per_row());
    if width == 0 || height == 0 || image.bits_per_pixel() != 32 {
        return None;
    }
    let data = image.data();
    let mut pixels = Vec::with_capacity(width * height * 4);
    for line in data.bytes().chunks(row).take(height) {
        for p in line.get(..width * 4)?.chunks_exact(4) {
            pixels.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    image::RgbaImage::from_raw(width as u32, height as u32, pixels)
}

/// A frame for the model and the approval checks: JPEG, one pixel per
/// point of the screen and at most 1920. Text gets hard to read, and small
/// buttons hard to hit, in a smaller picture.
pub fn frame() -> Result<String, String> {
    let mut image = grab(false)?;
    let (w, h) = image.dimensions();
    if w.max(h) > 1920 {
        // Averages the pixels it merges. About four times as fast as a
        // filtered resize, and a click needs several pictures.
        image = image.thumbnail(1920, 1920);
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
    let image = grab(true)?;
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
