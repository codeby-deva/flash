//! Pictures of the primary display. Replaces `takeMedia` in `app/main.js`,
//! which asked the bar's renderer for a frame. Flash's own windows
//! are left out of these pictures.

use crate::platform::{self, ax};
use base64::Engine;
use flash_core::controls::Rect;
use flash_core::secrets::{self, Why};
use image::{DynamicImage, GenericImageView};
use std::sync::Mutex;
use std::time::Duration;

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

impl Bounds {
    pub fn rect(&self) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            w: self.width,
            h: self.height,
        }
    }
}

/// What may be in a picture.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    /// Only this app's windows. They're drawn whole, also behind other windows.
    pub only: Option<i32>,
    /// Bundle ids of apps that are always covered.
    pub private: Vec<String>,
}

/// A picture, and what was painted over in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    pub url: String,
    pub covered: Vec<(Rect, Why)>,
}

/// What was covered last. A picture that is only compared with an earlier one
/// on this Mac uses the same, so covering never looks like a change.
static COVERED: Mutex<Vec<(Rect, Why)>> = Mutex::new(Vec::new());

/// At most this many apps are looked through for secrets, front to back.
const APPS: usize = 5;
/// And no longer than this. They're looked through at the same time.
const SEARCH: Duration = Duration::from_millis(220);

/// Where passwords, card numbers and codes are, in the windows that show.
fn secrets_on_screen(
    look: &Look,
    screen: Rect,
    windows: &[platform::ScreenWindow],
) -> Vec<(Rect, Why)> {
    let mut apps: Vec<i32> = Vec::new();
    for (i, w) in windows.iter().enumerate() {
        let shows = look.only.map_or_else(
            || {
                // Behind one window that covers all of it, there's nothing to see.
                w.layer == 0
                    && w.rect.overlaps(&screen)
                    && !windows[..i].iter().any(|f| {
                        f.layer == 0
                            && f.rect.x <= w.rect.x
                            && f.rect.y <= w.rect.y
                            && f.rect.x + f.rect.w >= w.rect.x + w.rect.w
                            && f.rect.y + f.rect.h >= w.rect.y + w.rect.h
                    })
            },
            |pid| pid == w.pid,
        );
        if shows && !apps.contains(&w.pid) && apps.len() < APPS {
            apps.push(w.pid);
        }
    }
    std::thread::scope(|scope| {
        let looks: Vec<_> = apps
            .into_iter()
            .map(|pid| scope.spawn(move || ax::scan(pid, screen, ax::Want::Secrets, SEARCH)))
            .collect();
        looks
            .into_iter()
            .filter_map(|l| l.join().ok())
            .flat_map(|scan| scan.secrets)
            .collect()
    })
}

/// Bundle ids are read once for each app.
fn is_private(look: &Look, pid: i32) -> bool {
    !look.private.is_empty() && platform::app(pid).is_some_and(|app| look.private.contains(&app.id))
}

/// An app the person keeps private is what a click here would reach.
pub fn private_at(look: &Look, x: f64, y: f64) -> bool {
    platform::windows()
        .iter()
        .find(|w| w.layer == 0 && w.rect.contains(x, y))
        .is_some_and(|w| is_private(look, w.pid))
}

/// `sharp` is every pixel of a Retina screen. Otherwise it's one per point,
/// which is quicker and all a model gets to see.
fn grab(
    sharp: bool,
    look: &Look,
    windows: &[platform::ScreenWindow],
) -> Result<DynamicImage, String> {
    #[cfg(target_os = "macos")]
    let own = without_flash(sharp, look, windows);
    // The whole screen isn't a stand-in for one app.
    #[cfg(target_os = "macos")]
    if own.is_none() && look.only.is_some() {
        return Err(GONE.into());
    }
    #[cfg(not(target_os = "macos"))]
    let own = {
        let _ = (sharp, look, windows);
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
fn without_flash(
    sharp: bool,
    look: &Look,
    windows: &[platform::ScreenWindow],
) -> Option<image::RgbaImage> {
    use core_foundation::array::CFArray;
    use core_graphics::display::CGDisplay;
    use core_graphics::window::*;

    // Front to back, as the capture wants them. The array holds the numbers
    // themselves where pointers would be.
    let ids: Vec<usize> = windows
        .iter()
        .filter(|w| look.only.map_or(true, |pid| pid == w.pid))
        .map(|w| w.number as usize)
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

/// The app has no window to show any more.
pub const GONE: &str = "Paused · The app Flash was working in has no open window.";

/// A frame for the model and the approval checks: JPEG, one pixel per
/// point of the screen and at most 1920. Text gets hard to read, and small
/// buttons hard to hit, in a smaller picture.
///
/// `sending` is for a picture that may leave this Mac. Then Flash looks for
/// secrets again, while it takes the picture. Otherwise it covers the same
/// places as last time.
pub fn frame(look: &Look, sending: bool) -> Result<Shot, String> {
    let screen = bounds()?.rect();
    let windows = platform::windows();
    let (image, covered) = std::thread::scope(|scope| {
        let search = sending.then(|| scope.spawn(|| secrets_on_screen(look, screen, &windows)));
        let image = grab(false, look, &windows);
        let covered = match search {
            // Without an answer nothing may leave, so this is an error.
            Some(search) => search
                .join()
                .map_err(|_| "Flash couldn’t check the screen for passwords.".to_string()),
            None => Ok(COVERED.lock().unwrap().clone()),
        };
        (image, covered)
    });
    let (mut image, mut covered) = (image?, covered?);
    if sending {
        COVERED.lock().unwrap().clone_from(&covered);
    }
    let (w, h) = image.dimensions();
    if w.max(h) > 1920 {
        // Averages the pixels it merges. About four times as fast as a
        // filtered resize, and a click needs several pictures.
        image = image.thumbnail(1920, 1920);
    }
    let mut rgb = image.to_rgb8();
    for (area, _) in &covered {
        secrets::cover(&mut rgb, screen, *area);
    }
    if !look.private.is_empty() && look.only.is_none() {
        let list: Vec<secrets::Window> = windows
            .iter()
            .filter(|w| w.layer == 0)
            .map(|w| secrets::Window {
                rect: w.rect,
                hidden: is_private(look, w.pid),
            })
            .collect();
        secrets::cover_windows(&mut rgb, screen, &list);
        covered.extend(list.iter().filter(|w| w.hidden).map(|w| (w.rect, Why::App)));
    }
    let mut out = std::io::Cursor::new(Vec::new());
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 78);
    DynamicImage::ImageRgb8(rgb)
        .write_with_encoder(encoder)
        .map_err(|_| "Can't encode the screen image.".to_string())?;
    Ok(Shot {
        url: format!(
            "data:image/jpeg;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(out.into_inner())
        ),
        covered,
    })
}

/// The region of a step at full resolution, for the clipboard.
pub fn crop(x: f64, y: f64, w: f64, h: f64) -> Result<image::RgbaImage, String> {
    let image = grab(true, &Look::default(), &platform::windows())?;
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
