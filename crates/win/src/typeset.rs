//! Text drawn by DirectWrite, Windows' own text engine, into an alpha mask the app shows.
//!
//! The app asks for a run of text at the screen's real pixel size, so at 125% scaling Windows lays
//! it out and hints it for that size, exactly as its own windows do. Direct2D draws it with
//! grayscale antialiasing into a bitmap in memory; the mask that comes back is one coverage byte
//! per pixel, which the app tints with any colour and places on whole pixels.

use std::io;

/// Longest text one call draws, in UTF-16 units; a page never shows more in one run.
pub const MAX_TEXT: usize = 32 * 1024;
/// Largest mask side in pixels; text beyond it is cut off, never allocated.
pub const MAX_SIDE: u32 = 8192;

/// A font as DirectWrite names it: an installed family, a size in pixels and a weight
/// (400 regular, 600 semibold, 700 bold).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font<'a> {
    pub family: &'a str,
    pub size_px: f32,
    pub weight: u16,
}

/// Coverage of a run of text: `alpha[y * width + x]`, 0 (none) to 255 (full).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mask {
    pub width: u32,
    pub height: u32,
    pub alpha: Vec<u8>,
}

/// A run of text drawn with ClearType onto a solid ground: `rgb[(y * width + x) * 3..][..3]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// How Windows smooths text, as set in Settings or the ClearType Text Tuner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Smoothing {
    /// Grey edges (also when smoothing is off: FusionPC never draws jagged text).
    Grayscale,
    /// ClearType: each pixel's red, green and blue parts smoothed apart.
    ClearType,
}

/// The smoothing Windows uses for its own text now. Grayscale when it cannot be read.
pub fn windows_smoothing() -> Smoothing {
    imp::windows_smoothing()
}

/// Whether `family` is installed (Segoe UI Variable and Segoe Fluent Icons are missing on
/// Windows 10, which has Segoe UI and Segoe MDL2 Assets instead).
pub fn has_family(drawer: &TextDrawer, family: &str) -> bool {
    drawer.inner.has_family(family)
}

/// Draws text with DirectWrite. Holds Windows' factories; make one per UI thread and keep it.
pub struct TextDrawer {
    inner: imp::Drawer,
}

impl TextDrawer {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            inner: imp::Drawer::new()?,
        })
    }

    /// Lays out `text` in `font`, wrapped at `wrap_px` pixels when given, and draws it. An empty
    /// text gives an empty mask. Line breaks in the text are kept.
    pub fn draw(&self, text: &str, font: &Font<'_>, wrap_px: Option<f32>) -> io::Result<Mask> {
        if text.is_empty() {
            return Ok(Mask::default());
        }
        let (width, height, pixels) = self.render(text, font, wrap_px, None)?;
        // Premultiplied white: the alpha byte is the coverage.
        let alpha = pixels.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
        Ok(Mask {
            width,
            height,
            alpha,
        })
    }

    /// Like [`Self::draw`], but with ClearType, as Windows draws its own title bars: each pixel's
    /// red, green and blue parts are smoothed apart, which needs the colour behind the text, so
    /// the run is drawn in `text_rgb` onto a solid `ground_rgb` and comes back as a picture.
    pub fn draw_cleartype(
        &self,
        text: &str,
        font: &Font<'_>,
        wrap_px: Option<f32>,
        text_rgb: [u8; 3],
        ground_rgb: [u8; 3],
    ) -> io::Result<Picture> {
        if text.is_empty() {
            return Ok(Picture::default());
        }
        let (width, height, pixels) =
            self.render(text, font, wrap_px, Some((text_rgb, ground_rgb)))?;
        // Blue, green, red, unused.
        let rgb = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[2], p[1], p[0]])
            .collect();
        Ok(Picture { width, height, rgb })
    }

    fn render(
        &self,
        text: &str,
        font: &Font<'_>,
        wrap_px: Option<f32>,
        cleartype: Option<([u8; 3], [u8; 3])>,
    ) -> io::Result<(u32, u32, Vec<u8>)> {
        let wide: Vec<u16> = text.encode_utf16().take(MAX_TEXT).collect();
        let size = if font.size_px.is_finite() {
            font.size_px.clamp(1.0, 512.0)
        } else {
            14.0
        };
        let wrap = wrap_px
            .filter(|w| w.is_finite() && *w > 0.0)
            .map(|w| w.min(MAX_SIDE as f32));
        let weight = font.weight.clamp(1, 999);
        self.inner
            .draw(&wide, font.family, size, weight, wrap, cleartype)
    }
}

#[cfg(windows)]
mod imp {
    use std::io;

    use windows::Win32::{
        CLSID_WICImagingFactory, CoCreateInstance, CoInitializeEx, D2D1_ALPHA_MODE_IGNORE,
        D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
        D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_PIXEL_FORMAT, D2D1_RENDER_TARGET_PROPERTIES,
        D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory,
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
        DWRITE_TEXT_METRICS, DWriteCreateFactory, GUID_WICPixelFormat32bppBGR,
        GUID_WICPixelFormat32bppPBGRA, ID2D1Factory, IDWriteFactory, IDWriteRenderingParams,
        IWICImagingFactory, WICBitmapCacheOnLoad,
    };
    use windows::core::Interface;

    use windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW;

    use super::{MAX_SIDE, Smoothing};

    pub fn windows_smoothing() -> Smoothing {
        const SPI_GETFONTSMOOTHING: u32 = 0x004A;
        const SPI_GETFONTSMOOTHINGTYPE: u32 = 0x200A;
        const FE_FONTSMOOTHINGCLEARTYPE: u32 = 2;
        let mut on: i32 = 0;
        let mut kind: u32 = 0;
        // SAFETY: each call writes one BOOL or UINT into the variable passed, as these two
        // queries document; no settings are changed.
        let read = unsafe {
            SystemParametersInfoW(SPI_GETFONTSMOOTHING, 0, (&raw mut on).cast(), 0) != 0
                && SystemParametersInfoW(SPI_GETFONTSMOOTHINGTYPE, 0, (&raw mut kind).cast(), 0)
                    != 0
        };
        if read && on != 0 && kind == FE_FONTSMOOTHINGCLEARTYPE {
            Smoothing::ClearType
        } else {
            Smoothing::Grayscale
        }
    }

    // COINIT_APARTMENTTHREADED, CLSCTX_INPROC_SERVER and DXGI_FORMAT_B8G8R8A8_UNORM (their
    // headers are not among the features this crate takes).
    const APARTMENT: u32 = 2;
    const IN_PROCESS: u32 = 1;
    const B8G8R8A8: u32 = 87;

    pub struct Drawer {
        d2d: ID2D1Factory,
        dw: IDWriteFactory,
        wic: IWICImagingFactory,
        /// The primary screen's text settings (ClearType level, contrast, red-green-blue or
        /// blue-green-red pixels), as the ClearType Text Tuner left them.
        screen: Option<IDWriteRenderingParams>,
    }

    fn color([r, g, b]: [u8; 3]) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: f32::from(r) / 255.0,
            g: f32::from(g) / 255.0,
            b: f32::from(b) / 255.0,
            a: 1.0,
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    impl Drawer {
        pub fn new() -> io::Result<Self> {
            // SAFETY: initializes COM for this thread; a second call on the same thread, or one in
            // another mode, only returns a status, which is not needed here.
            let _ = unsafe { CoInitializeEx(None, APARTMENT) };
            let mut raw = std::ptr::null_mut();
            // SAFETY: `raw` receives an ID2D1Factory for the IID passed; no options.
            unsafe {
                D2D1CreateFactory(
                    D2D1_FACTORY_TYPE_SINGLE_THREADED,
                    &ID2D1Factory::IID,
                    None,
                    &mut raw,
                )
            }
            .ok()
            .map_err(io::Error::other)?;
            // SAFETY: the call succeeded, so `raw` is an owned ID2D1Factory pointer.
            let d2d = unsafe { ID2D1Factory::from_raw(raw) };
            // SAFETY: the IID names the interface the factory is returned as.
            let dw: IDWriteFactory =
                unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED, &IDWriteFactory::IID) }
                    .and_then(|unknown| unknown.cast())
                    .map_err(io::Error::other)?;
            // SAFETY: the CLSID of WIC's imaging factory; no outer object.
            let wic: IWICImagingFactory =
                unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, IN_PROCESS) }
                    .map_err(io::Error::other)?;
            // SAFETY: reads the default monitor's settings; no inputs.
            let screen = unsafe { dw.CreateRenderingParams() }.ok();
            Ok(Self {
                d2d,
                dw,
                wic,
                screen,
            })
        }

        pub fn has_family(&self, family: &str) -> bool {
            let mut collection = None;
            // SAFETY: `collection` receives the system font collection; no update check.
            if unsafe { self.dw.GetSystemFontCollection(&mut collection, false) }.is_err() {
                return false;
            }
            let Some(collection) = collection else {
                return false;
            };
            let name = wide(family);
            let mut index = 0;
            let mut exists = windows::core::BOOL(0);
            // SAFETY: `name` is zero-terminated and outlives the call; both outputs are valid.
            let found =
                unsafe { collection.FindFamilyName(name.as_ptr(), &mut index, &mut exists) };
            found.is_ok() && exists.as_bool()
        }

        pub fn draw(
            &self,
            text: &[u16],
            family: &str,
            size: f32,
            weight: u16,
            wrap: Option<f32>,
            cleartype: Option<([u8; 3], [u8; 3])>,
        ) -> io::Result<(u32, u32, Vec<u8>)> {
            let family_w = wide(family);
            let locale = wide("");
            // SAFETY: both strings are zero-terminated and outlive the call; the system collection.
            let format = unsafe {
                self.dw.CreateTextFormat(
                    family_w.as_ptr(),
                    None,
                    i32::from(weight),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    locale.as_ptr(),
                )
            }
            .map_err(io::Error::other)?;
            let length = u32::try_from(text.len()).map_err(io::Error::other)?;
            let max_width = wrap.unwrap_or(MAX_SIDE as f32 * 4.0);
            // SAFETY: `text` holds `length` UTF-16 units and outlives the call.
            let layout = unsafe {
                self.dw.CreateTextLayout(
                    text.as_ptr(),
                    length,
                    &format,
                    max_width,
                    MAX_SIDE as f32 * 4.0,
                )
            }
            .map_err(io::Error::other)?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            // SAFETY: `metrics` is a valid output.
            unsafe { layout.GetMetrics(&mut metrics) }
                .ok()
                .map_err(io::Error::other)?;
            let side = |v: f32| -> u32 {
                if v.is_finite() {
                    (v.ceil().max(1.0) as u32).min(MAX_SIDE)
                } else {
                    1
                }
            };
            // One pixel more: antialiasing of the last glyph can spill past its advance.
            // A wrapped line's trailing spaces hang past the wrap width; they draw nothing.
            let ink = if wrap.is_some() {
                metrics.width
            } else {
                metrics.widthIncludingTrailingWhitespace
            };
            let width = side(ink).saturating_add(1).min(MAX_SIDE);
            let height = side(metrics.height);

            // SAFETY: the pixel format GUID is a static; the sizes are bounded above.
            let bitmap = unsafe {
                self.wic.CreateBitmap(
                    width,
                    height,
                    if cleartype.is_some() {
                        &GUID_WICPixelFormat32bppBGR
                    } else {
                        &GUID_WICPixelFormat32bppPBGRA
                    },
                    WICBitmapCacheOnLoad,
                )
            }
            .map_err(io::Error::other)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: B8G8R8A8 as _,
                    // ClearType needs an opaque target.
                    alphaMode: if cleartype.is_some() {
                        D2D1_ALPHA_MODE_IGNORE
                    } else {
                        D2D1_ALPHA_MODE_PREMULTIPLIED
                    },
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            // SAFETY: the bitmap was just made in a format Direct2D draws into; `props` is valid.
            let target = unsafe { self.d2d.CreateWicBitmapRenderTarget(&bitmap, &props) }
                .map_err(io::Error::other)?;
            let (ink, clear, mode) = match cleartype {
                Some((text, ground)) => (
                    color(text),
                    color(ground),
                    D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
                ),
                None => (
                    color([255; 3]),
                    D2D1_COLOR_F::default(),
                    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                ),
            };
            // SAFETY: the brush colour is valid; no brush properties.
            let brush =
                unsafe { target.CreateSolidColorBrush(&ink, None) }.map_err(io::Error::other)?;
            // SAFETY: one BeginDraw and EndDraw pair on this thread around the drawing; the layout
            // and brush belong to factories of this drawer.
            let drawn = unsafe {
                if let Some(screen) = &self.screen {
                    target.SetTextRenderingParams(screen);
                }
                target.SetTextAntialiasMode(mode);
                target.BeginDraw();
                target.Clear(Some(&clear));
                target.DrawTextLayout(
                    windows_numerics::Vector2 { x: 0.0, y: 0.0 },
                    &layout,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
                target.EndDraw(None, None)
            };
            drawn.ok().map_err(io::Error::other)?;

            let stride = width
                .checked_mul(4)
                .ok_or_else(|| io::Error::other("text too wide"))?;
            let bytes = stride
                .checked_mul(height)
                .ok_or_else(|| io::Error::other("text too large"))?;
            let mut pixels = vec![0u8; bytes as usize];
            // SAFETY: `pixels` holds `bytes` bytes, the whole bitmap at `stride` bytes a row.
            unsafe { bitmap.CopyPixels(None, stride, bytes, pixels.as_mut_ptr()) }
                .ok()
                .map_err(io::Error::other)?;
            Ok((width, height, pixels))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;

    use super::Smoothing;

    pub struct Drawer;

    pub fn windows_smoothing() -> Smoothing {
        Smoothing::Grayscale
    }

    impl Drawer {
        pub fn new() -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "DirectWrite is Windows-only",
            ))
        }

        pub fn has_family(&self, _: &str) -> bool {
            false
        }

        pub fn draw(
            &self,
            _: &[u16],
            _: &str,
            _: f32,
            _: u16,
            _: Option<f32>,
            _: Option<([u8; 3], [u8; 3])>,
        ) -> io::Result<(u32, u32, Vec<u8>)> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "DirectWrite is Windows-only",
            ))
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    const BODY: Font<'static> = Font {
        family: "Segoe UI",
        size_px: 18.0,
        weight: 400,
    };

    #[test]
    fn draws_text_with_coverage() {
        let drawer = TextDrawer::new().expect("factories");
        let mask = drawer.draw("Clean up", &BODY, None).expect("drawn");
        assert!(
            mask.width > 20 && mask.height > 10,
            "{}x{}",
            mask.width,
            mask.height
        );
        assert_eq!(mask.alpha.len(), (mask.width * mask.height) as usize);
        assert!(mask.alpha.contains(&255), "some pixel fully covered");
        assert!(
            mask.alpha.iter().any(|&a| a > 0 && a < 255),
            "antialiased edges"
        );
    }

    #[test]
    fn cleartype_colours_the_edges_apart() {
        let drawer = TextDrawer::new().expect("factories");
        let ground = [0xFB; 3];
        let picture = drawer
            .draw_cleartype("Clean up", &BODY, None, [0x1A; 3], ground)
            .expect("drawn");
        assert_eq!(
            picture.rgb.len(),
            (picture.width * picture.height * 3) as usize
        );
        let pixels: Vec<&[u8; 3]> = picture.rgb.as_chunks::<3>().0.iter().collect();
        assert!(
            pixels.iter().any(|p| **p == ground),
            "the ground shows around the text"
        );
        // Grey text on a grey ground: only ClearType makes a pixel's channels differ.
        assert!(
            pixels.iter().any(|p| p[0] != p[1] || p[1] != p[2]),
            "subpixel colour at the edges"
        );
    }

    #[test]
    fn reads_windows_smoothing() {
        // Either answer is fine; the call must not fail or crash on any setting.
        let _ = windows_smoothing();
    }

    #[test]
    fn empty_text_is_an_empty_mask() {
        let drawer = TextDrawer::new().expect("factories");
        assert_eq!(
            drawer.draw("", &BODY, None).expect("drawn"),
            Mask::default()
        );
    }

    #[test]
    fn wrapping_makes_more_lines() {
        let drawer = TextDrawer::new().expect("factories");
        let text = "Ignite will remove 6.7 GB of junk. You see the list first.";
        let one = drawer.draw(text, &BODY, None).expect("one line");
        let wrapped = drawer.draw(text, &BODY, Some(120.0)).expect("wrapped");
        assert!(
            wrapped.height >= one.height * 2,
            "{} vs {}",
            wrapped.height,
            one.height
        );
        assert!(wrapped.width <= 122);
    }

    #[test]
    fn hostile_sizes_are_bounded() {
        let drawer = TextDrawer::new().expect("factories");
        for size in [f32::NAN, f32::INFINITY, -5.0, 0.0, 1e9] {
            let font = Font {
                size_px: size,
                ..BODY
            };
            let mask = drawer.draw("x", &font, Some(f32::NAN)).expect("drawn");
            assert!(mask.width <= MAX_SIDE && mask.height <= MAX_SIDE);
        }
        let long = "W".repeat(MAX_TEXT * 2);
        let mask = drawer.draw(&long, &BODY, None).expect("drawn");
        assert!(mask.width <= MAX_SIDE);
    }

    #[test]
    fn finds_installed_families_only() {
        let drawer = TextDrawer::new().expect("factories");
        assert!(has_family(&drawer, "Segoe UI"));
        assert!(!has_family(&drawer, "No Such Family 12345"));
    }
}
