//! High-performance CPU wallpaper decoder, viewport resampler/blur cache, and frame blitter.
//!
//! Supports PNG, JPEG, and WebP via `cpui::Bitmap` (`png`/`jpeg`/`webp` features), all 4
//! [`WallpaperFit`] modes (`Cover`, `Contain`, `Stretch`, `Tile`), and an `O(1)`-per-pixel
//! 3-pass separable sliding-window box blur.

use std::path::Path;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use cpui::{Bitmap, Color, Frame, Rect};
use lovely_config::{ColorRgb, WallpaperFit};

/// Thumbnail width (logical/physical 1x pixels) rendered in Settings wallpaper preview.
pub const WALLPAPER_THUMB_W: u32 = 120;

/// Thumbnail height (logical/physical 1x pixels) rendered in Settings wallpaper preview.
pub const WALLPAPER_THUMB_H: u32 = 68;

/// Maximum raw image file size accepted from disk (64 MiB).
const MAX_RAW_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Decoded source wallpaper in non-premultiplied 8-bit RGBA row-major order.
#[derive(Debug, Clone)]
pub struct WallpaperImage {
    pub rgba: Arc<[u8]>,
    pub width: u32,
    pub height: u32,
}

impl WallpaperImage {
    /// Construct from validated raw RGBA pixels (`width × height × 4` bytes).
    pub fn from_rgba(width: u32, height: u32, rgba: impl Into<Arc<[u8]>>) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let rgba = rgba.into();
        let expected = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        (rgba.len() == expected).then_some(Self {
            rgba,
            width,
            height,
        })
    }

    /// Decode a PNG, JPEG, or WebP wallpaper file from disk.
    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let meta = std::fs::metadata(path).map_err(|_| "图片文件不存在".to_string())?;
        if !meta.is_file() {
            return Err("图片文件不存在".to_string());
        }
        if meta.len() == 0 || meta.len() > MAX_RAW_FILE_BYTES {
            return Err("图片过大或无效".to_string());
        }
        let bytes = std::fs::read(path).map_err(|_| "图片读取失败".to_string())?;
        let ext = path.extension().and_then(|e| e.to_str());
        Self::load_from_bytes(&bytes, ext)
    }

    /// Decode PNG, JPEG, or WebP bytes using magic-byte sniffing with extension fallback.
    pub fn load_from_bytes(bytes: &[u8], ext_hint: Option<&str>) -> Result<Self, String> {
        if bytes.is_empty() {
            return Err("图片加载失败".to_string());
        }

        let detected = detect_format(bytes, ext_hint);
        let bitmap = match detected {
            Some(ImageFormat::Png) => Bitmap::from_png(bytes),
            Some(ImageFormat::Jpeg) => Bitmap::from_jpeg(bytes),
            Some(ImageFormat::Webp) => Bitmap::from_webp(bytes),
            None => return Err("不支持的图片格式".to_string()),
        }
        .map_err(|_| "图片加载失败".to_string())?;

        let (width, height) = bitmap.size();
        Self::from_rgba(width, height, Arc::<[u8]>::from(bitmap.rgba()))
            .ok_or_else(|| "图片加载失败".to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImageFormat {
    Png,
    Jpeg,
    Webp,
}

fn detect_format(bytes: &[u8], ext_hint: Option<&str>) -> Option<ImageFormat> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(ImageFormat::Png);
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(ImageFormat::Jpeg);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormat::Webp);
    }
    match ext_hint
        .map(|s| s.trim_start_matches('.').to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Some(ImageFormat::Png),
        Some("jpg" | "jpeg") => Some(ImageFormat::Jpeg),
        Some("webp") => Some(ImageFormat::Webp),
        _ => None,
    }
}

/// Pre-scaled and optionally blurred opaque RGBA wallpaper buffer for a physical viewport.
#[derive(Debug, Clone)]
pub struct RenderedWallpaper {
    pub rgba: Arc<[u8]>,
    pub width_px: u32,
    pub height_px: u32,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceKey {
    path: String,
    file_len: u64,
    modified_nanos: Option<u128>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RenderKey {
    source_id: u64,
    width_px: u32,
    height_px: u32,
    fit: WallpaperFit,
    blur_tenths: u16,
    base_bg: ColorRgb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TintedRenderKey {
    base: RenderKey,
    tint_rgba: [u8; 4],
}

/// Stateful wallpaper cache storing the decoded source image, 120×68 Settings thumbnail,
/// and viewport-keyed pre-rendered RGBA surfaces (untinted & pre-tinted opaque).
#[derive(Debug, Default)]
pub struct WallpaperCache {
    loaded_key: Option<SourceKey>,
    source_id: u64,
    source: Option<WallpaperImage>,
    file_name: Option<String>,
    thumbnail: Option<Bitmap>,
    error: Option<String>,
    render_key: Option<RenderKey>,
    rendered: Option<RenderedWallpaper>,
    tinted_render_key: Option<TintedRenderKey>,
    tinted_rendered: Option<RenderedWallpaper>,
    next_revision: u64,
}

impl WallpaperCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear all loaded wallpaper state and cached buffers.
    pub fn clear(&mut self) {
        self.loaded_key = None;
        self.source = None;
        self.file_name = None;
        self.thumbnail = None;
        self.error = None;
        self.render_key = None;
        self.rendered = None;
        self.tinted_render_key = None;
        self.tinted_rendered = None;
    }

    /// Ensure the wallpaper at `path` is decoded and cached (reloads if file size/mtime changed).
    pub fn ensure_loaded(&mut self, path: Option<&str>) {
        let Some(trimmed) = path.map(str::trim).filter(|s| !s.is_empty()) else {
            self.clear();
            return;
        };

        let p = Path::new(trimmed);
        let file_name = p
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| trimmed.to_string());

        let (file_len, modified_nanos) = match std::fs::metadata(p) {
            Ok(meta) => {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos());
                (meta.len(), mtime)
            }
            Err(_) => {
                self.loaded_key = None;
                self.source = None;
                self.thumbnail = None;
                self.render_key = None;
                self.rendered = None;
                self.tinted_render_key = None;
                self.tinted_rendered = None;
                self.file_name = Some(file_name);
                self.error = Some("图片文件不存在".to_string());
                return;
            }
        };

        let key = SourceKey {
            path: trimmed.to_string(),
            file_len,
            modified_nanos,
        };
        if self.loaded_key.as_ref() == Some(&key)
            && (self.source.is_some() || self.error.is_some())
        {
            return;
        }

        match WallpaperImage::load_from_path(p) {
            Ok(img) => {
                self.loaded_key = Some(key);
                self.install_source(file_name, img);
            }
            Err(err) => {
                self.loaded_key = Some(key);
                self.source = None;
                self.thumbnail = None;
                self.render_key = None;
                self.rendered = None;
                self.tinted_render_key = None;
                self.tinted_rendered = None;
                self.file_name = Some(file_name);
                self.error = Some(err);
            }
        }
    }

    /// Inject a decoded image directly (for deterministic headless `cpui-test` runs without disk I/O).
    pub fn set_image_direct(&mut self, name: impl Into<String>, image: WallpaperImage) {
        self.loaded_key = None;
        self.install_source(name.into(), image);
    }

    fn install_source(&mut self, file_name: String, image: WallpaperImage) {
        let thumb_rgba = render_fitted_rgba(
            &image,
            WALLPAPER_THUMB_W,
            WALLPAPER_THUMB_H,
            WallpaperFit::Cover,
            ColorRgb::new(24, 27, 34),
        );
        self.thumbnail = Bitmap::from_rgba(WALLPAPER_THUMB_W, WALLPAPER_THUMB_H, thumb_rgba);
        self.source_id = self.source_id.wrapping_add(1).max(1);
        self.source = Some(image);
        self.file_name = Some(file_name);
        self.error = None;
        self.render_key = None;
        self.rendered = None;
        self.tinted_render_key = None;
        self.tinted_rendered = None;
    }

    /// Cached 120×68 thumbnail bitmap for Settings preview.
    pub fn thumbnail(&self) -> Option<&Bitmap> {
        self.thumbnail.as_ref()
    }

    /// Concise display file name for the currently configured wallpaper.
    pub fn file_name(&self) -> Option<&str> {
        self.file_name.as_deref()
    }

    /// Concise Simplified Chinese load error, if the last load failed.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Returns `true` when a valid decoded source image is ready to render.
    pub fn has_image(&self) -> bool {
        self.source.is_some()
    }

    /// Return (or build & cache) an opaque RGBA buffer sized exactly to `width_px × height_px`.
    pub fn render_for_viewport(
        &mut self,
        width_px: u32,
        height_px: u32,
        fit: WallpaperFit,
        blur_px: f32,
        base_bg: ColorRgb,
    ) -> Option<&RenderedWallpaper> {
        if width_px == 0 || height_px == 0 {
            return None;
        }
        let source = self.source.as_ref()?;
        let clamped_blur = if blur_px.is_finite() {
            blur_px.clamp(0.0, 24.0)
        } else {
            0.0
        };
        let blur_tenths = (clamped_blur * 10.0).round() as u16;
        let key = RenderKey {
            source_id: self.source_id,
            width_px,
            height_px,
            fit,
            blur_tenths,
            base_bg,
        };

        if self.render_key == Some(key) && self.rendered.is_some() {
            return self.rendered.as_ref();
        }

        let mut rgba = render_fitted_rgba(source, width_px, height_px, fit, base_bg);
        if clamped_blur >= 0.5 {
            apply_fast_blur(&mut rgba, width_px, height_px, clamped_blur);
        }

        self.next_revision = self.next_revision.wrapping_add(1).max(1);
        self.rendered = Some(RenderedWallpaper {
            rgba: Arc::from(rgba),
            width_px,
            height_px,
            revision: self.next_revision,
        });
        self.render_key = Some(key);
        self.rendered.as_ref()
    }

    /// Return (or build & cache) a pre-composited **100% opaque (`a == 255`)** RGBA buffer with
    /// `tint` blended directly over the fitted & blurred wallpaper once, avoiding per-frame
    /// full-viewport alpha blending during rapid terminal scrolling.
    pub fn render_for_viewport_tinted(
        &mut self,
        width_px: u32,
        height_px: u32,
        fit: WallpaperFit,
        blur_px: f32,
        base_bg: ColorRgb,
        tint: Color,
    ) -> Option<&RenderedWallpaper> {
        if width_px == 0 || height_px == 0 || self.source.is_none() {
            return None;
        }
        let clamped_blur = if blur_px.is_finite() {
            blur_px.clamp(0.0, 24.0)
        } else {
            0.0
        };
        let blur_tenths = (clamped_blur * 10.0).round() as u16;
        let base_key = RenderKey {
            source_id: self.source_id,
            width_px,
            height_px,
            fit,
            blur_tenths,
            base_bg,
        };
        let tint_rgba = color_to_rgba8(tint);
        let key = TintedRenderKey {
            base: base_key,
            tint_rgba,
        };

        if self.tinted_render_key == Some(key) && self.tinted_rendered.is_some() {
            return self.tinted_rendered.as_ref();
        }

        let base_rgba = Arc::clone(
            &self
                .render_for_viewport(width_px, height_px, fit, clamped_blur, base_bg)?
                .rgba,
        );
        let tinted_rgba: Arc<[u8]> = if tint_rgba[3] == 0 {
            base_rgba
        } else if tint_rgba[3] == 255 {
            let mut solid = vec![0u8; base_rgba.len()];
            fill_opaque_rgb(&mut solid, ColorRgb::new(tint_rgba[0], tint_rgba[1], tint_rgba[2]));
            Arc::from(solid)
        } else {
            let alpha = u32::from(tint_rgba[3]);
            let inv = 255 - alpha;
            let tr_a = u32::from(tint_rgba[0]) * alpha + 127;
            let tg_a = u32::from(tint_rgba[1]) * alpha + 127;
            let tb_a = u32::from(tint_rgba[2]) * alpha + 127;
            let mut out = vec![0u8; base_rgba.len()];
            for (src_px, dst_px) in base_rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<4>().0.iter_mut())
            {
                dst_px[0] = ((u32::from(src_px[0]) * inv + tr_a) / 255) as u8;
                dst_px[1] = ((u32::from(src_px[1]) * inv + tg_a) / 255) as u8;
                dst_px[2] = ((u32::from(src_px[2]) * inv + tb_a) / 255) as u8;
                dst_px[3] = 255;
            }
            Arc::from(out)
        };

        self.next_revision = self.next_revision.wrapping_add(1).max(1);
        self.tinted_rendered = Some(RenderedWallpaper {
            rgba: tinted_rgba,
            width_px,
            height_px,
            revision: self.next_revision,
        });
        self.tinted_render_key = Some(key);
        self.tinted_rendered.as_ref()
    }
}

fn color_to_rgba8(c: Color) -> [u8; 4] {
    [
        (c.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.b.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.a.clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

/// Blit the aligned sub-rectangle of `wp` covering `rect` (relative to `origin_logical` at `scale`)
/// and composite `overlay_tint` on top for crisp foreground legibility.
pub fn paint_wallpaper_rect(
    frame: &mut Frame<'_>,
    rect: Rect,
    wp: &RenderedWallpaper,
    origin_logical: (f32, f32),
    scale: f32,
    overlay_tint: Color,
) {
    if rect.w <= 0.0 || rect.h <= 0.0 || wp.width_px == 0 || wp.height_px == 0 {
        return;
    }

    let safe_scale = if scale.is_finite() && scale > 0.05 {
        scale
    } else {
        frame.scale().max(1.0)
    };

    // Guard any 1px rounding sliver at window/pane edges with an opaque base fill before blitting.
    if overlay_tint.a > 0.0 {
        frame.rect(rect, overlay_tint.alpha(1.0));
    }

    if (frame.scale() - safe_scale).abs() < 0.01 {
        frame.pixels(origin_logical, wp.width_px, wp.height_px, &wp.rgba, rect);
    } else {
        let wp_rect = Rect::new(
            origin_logical.0,
            origin_logical.1,
            wp.width_px as f32 / safe_scale,
            wp.height_px as f32 / safe_scale,
        );
        frame.pixels_scaled(wp_rect, wp.width_px, wp.height_px, &wp.rgba, rect);
    }

    if overlay_tint.a > 0.001 {
        frame.rect(rect, overlay_tint);
    }
}

// ---------------------------------------------------------------------------
// Bilinear Fit Resampling (Cover / Contain / Stretch / Tile)
// ---------------------------------------------------------------------------

fn render_fitted_rgba(
    src: &WallpaperImage,
    dst_w: u32,
    dst_h: u32,
    fit: WallpaperFit,
    base_bg: ColorRgb,
) -> Vec<u8> {
    let pixel_count = (dst_w as usize).saturating_mul(dst_h as usize);
    let mut out = vec![0u8; pixel_count * 4];

    match fit {
        WallpaperFit::Cover => {
            let sw = src.width as f32;
            let sh = src.height as f32;
            let dw = dst_w as f32;
            let dh = dst_h as f32;
            let src_aspect = sw / sh;
            let dst_aspect = dw / dh;

            let (crop_x, crop_y, crop_w, crop_h) = if src_aspect > dst_aspect {
                let cw = sh * dst_aspect;
                ((sw - cw) * 0.5, 0.0, cw, sh)
            } else {
                let ch = sw / dst_aspect;
                (0.0, (sh - ch) * 0.5, sw, ch)
            };

            blit_bilinear_region(
                src,
                (crop_x, crop_y, crop_w, crop_h),
                &mut out,
                dst_w,
                (0, 0, dst_w, dst_h),
                base_bg,
            );
        }
        WallpaperFit::Stretch => {
            blit_bilinear_region(
                src,
                (0.0, 0.0, src.width as f32, src.height as f32),
                &mut out,
                dst_w,
                (0, 0, dst_w, dst_h),
                base_bg,
            );
        }
        WallpaperFit::Contain => {
            fill_opaque_rgb(&mut out, base_bg);
            let sw = src.width as f32;
            let sh = src.height as f32;
            let dw = dst_w as f32;
            let dh = dst_h as f32;
            let scale = (dw / sw).min(dh / sh);
            let fit_w = (sw * scale).round().clamp(1.0, dw) as u32;
            let fit_h = (sh * scale).round().clamp(1.0, dh) as u32;
            let off_x = (dst_w - fit_w) / 2;
            let off_y = (dst_h - fit_h) / 2;

            blit_bilinear_region(
                src,
                (0.0, 0.0, sw, sh),
                &mut out,
                dst_w,
                (off_x, off_y, fit_w, fit_h),
                base_bg,
            );
        }
        WallpaperFit::Tile => {
            let sw = src.width as usize;
            let sh = src.height as usize;
            let dw = dst_w as usize;
            let dh = dst_h as usize;
            for y in 0..dh {
                let sy = y % sh;
                let src_row = sy * sw * 4;
                let dst_row = y * dw * 4;
                for x in 0..dw {
                    let sx = x % sw;
                    let si = src_row + sx * 4;
                    let di = dst_row + x * 4;
                    let (r, g, b) = composite_over_bg(
                        src.rgba[si],
                        src.rgba[si + 1],
                        src.rgba[si + 2],
                        src.rgba[si + 3],
                        base_bg,
                    );
                    out[di] = r;
                    out[di + 1] = g;
                    out[di + 2] = b;
                    out[di + 3] = 255;
                }
            }
        }
    }

    out
}

fn fill_opaque_rgb(buf: &mut [u8], rgb: ColorRgb) {
    for px in buf.as_chunks_mut::<4>().0 {
        px[0] = rgb.r;
        px[1] = rgb.g;
        px[2] = rgb.b;
        px[3] = 255;
    }
}

#[inline]
fn composite_over_bg(r: u8, g: u8, b: u8, a: u8, bg: ColorRgb) -> (u8, u8, u8) {
    if a == 255 {
        return (r, g, b);
    }
    if a == 0 {
        return (bg.r, bg.g, bg.b);
    }
    let alpha = u32::from(a);
    let inv = 255 - alpha;
    let out_r = (u32::from(r) * alpha + u32::from(bg.r) * inv + 127) / 255;
    let out_g = (u32::from(g) * alpha + u32::from(bg.g) * inv + 127) / 255;
    let out_b = (u32::from(b) * alpha + u32::from(bg.b) * inv + 127) / 255;
    (out_r as u8, out_g as u8, out_b as u8)
}

fn blit_bilinear_region(
    src: &WallpaperImage,
    src_crop: (f32, f32, f32, f32),
    dst: &mut [u8],
    dst_stride_w: u32,
    dst_rect: (u32, u32, u32, u32),
    base_bg: ColorRgb,
) {
    let (crop_x, crop_y, crop_w, crop_h) = src_crop;
    let (off_x, off_y, out_w, out_h) = dst_rect;
    if out_w == 0 || out_h == 0 {
        return;
    }

    let sw = src.width as usize;
    let max_sx = (src.width - 1) as i32;
    let max_sy = (src.height - 1) as i32;
    let step_x = crop_w / out_w as f32;
    let step_y = crop_h / out_h as f32;

    // Precompute X lookup table so inner loop avoids per-pixel divisions/clamps.
    let mut x_lut = Vec::with_capacity(out_w as usize);
    for dx in 0..out_w {
        let sx = (crop_x + (dx as f32 + 0.5) * step_x - 0.5).clamp(0.0, max_sx as f32);
        let x0 = sx.floor() as i32;
        let x1 = (x0 + 1).min(max_sx);
        let fx = sx - x0 as f32;
        x_lut.push((x0 as usize, x1 as usize, fx));
    }

    let rgba = &src.rgba;
    for dy in 0..out_h {
        let sy = (crop_y + (dy as f32 + 0.5) * step_y - 0.5).clamp(0.0, max_sy as f32);
        let y0 = sy.floor() as i32;
        let y1 = (y0 + 1).min(max_sy);
        let fy = sy - y0 as f32;
        let inv_fy = 1.0 - fy;

        let row0 = (y0 as usize) * sw * 4;
        let row1 = (y1 as usize) * sw * 4;
        let dst_row = ((off_y + dy) as usize) * (dst_stride_w as usize) * 4;

        for (dx, &(x0, x1, fx)) in x_lut.iter().enumerate() {
            let inv_fx = 1.0 - fx;
            let w00 = inv_fx * inv_fy;
            let w10 = fx * inv_fy;
            let w01 = inv_fx * fy;
            let w11 = fx * fy;

            let i00 = row0 + x0 * 4;
            let i10 = row0 + x1 * 4;
            let i01 = row1 + x0 * 4;
            let i11 = row1 + x1 * 4;

            let r = (f32::from(rgba[i00]) * w00
                + f32::from(rgba[i10]) * w10
                + f32::from(rgba[i01]) * w01
                + f32::from(rgba[i11]) * w11)
                .round() as u8;
            let g = (f32::from(rgba[i00 + 1]) * w00
                + f32::from(rgba[i10 + 1]) * w10
                + f32::from(rgba[i01 + 1]) * w01
                + f32::from(rgba[i11 + 1]) * w11)
                .round() as u8;
            let b = (f32::from(rgba[i00 + 2]) * w00
                + f32::from(rgba[i10 + 2]) * w10
                + f32::from(rgba[i01 + 2]) * w01
                + f32::from(rgba[i11 + 2]) * w11)
                .round() as u8;
            let a = (f32::from(rgba[i00 + 3]) * w00
                + f32::from(rgba[i10 + 3]) * w10
                + f32::from(rgba[i01 + 3]) * w01
                + f32::from(rgba[i11 + 3]) * w11)
                .round() as u8;

            let (cr, cg, cb) = composite_over_bg(r, g, b, a, base_bg);
            let di = dst_row + ((off_x as usize) + dx) * 4;
            dst[di] = cr;
            dst[di + 1] = cg;
            dst[di + 2] = cb;
            dst[di + 3] = 255;
        }
    }
}

// ---------------------------------------------------------------------------
// Fast O(1)-Per-Pixel 3-Pass Separable Sliding-Window Box Blur
// ---------------------------------------------------------------------------

fn apply_fast_blur(rgba: &mut [u8], width: u32, height: u32, blur_px: f32) {
    if width < 2 || height < 2 || blur_px < 0.5 {
        return;
    }

    // For heavier blurs on medium/large surfaces, downscale 2× -> blur -> upscale for ultra-fast CPU speed.
    if blur_px >= 6.0 && width >= 120 && height >= 120 {
        let small_w = (width / 2).max(2);
        let small_h = (height / 2).max(2);
        let small_img = WallpaperImage {
            rgba: Arc::from(rgba.to_vec()),
            width,
            height,
        };
        let mut down = vec![0u8; (small_w as usize) * (small_h as usize) * 4];
        blit_bilinear_region(
            &small_img,
            (0.0, 0.0, width as f32, height as f32),
            &mut down,
            small_w,
            (0, 0, small_w, small_h),
            ColorRgb::new(0, 0, 0),
        );
        let radius = ((blur_px * 0.5).round() as usize).max(1);
        box_blur_3pass(&mut down, small_w as usize, small_h as usize, radius);

        let blurred_small = WallpaperImage {
            rgba: Arc::from(down),
            width: small_w,
            height: small_h,
        };
        blit_bilinear_region(
            &blurred_small,
            (0.0, 0.0, small_w as f32, small_h as f32),
            rgba,
            width,
            (0, 0, width, height),
            ColorRgb::new(0, 0, 0),
        );
        return;
    }

    let radius = (blur_px.round() as usize).max(1);
    box_blur_3pass(rgba, width as usize, height as usize, radius);
}

fn box_blur_3pass(rgba: &mut [u8], w: usize, h: usize, radius: usize) {
    let mut scratch = vec![0u8; rgba.len()];
    // Approximate Gaussian blur with 3 separable box passes (`r_each ≈ radius * 0.58`).
    let pass_r = ((radius as f32 * 0.58).round() as usize).max(1);
    for _ in 0..3 {
        box_blur_horizontal(rgba, &mut scratch, w, h, pass_r);
        box_blur_vertical(&scratch, rgba, w, h, pass_r);
    }
}

fn box_blur_horizontal(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let diam = (2 * r + 1) as u32;
    let half = diam / 2;
    let last_x = w - 1;

    for y in 0..h {
        let row = y * w * 4;
        let mut sum_r = u32::from(src[row]) * (r as u32 + 1);
        let mut sum_g = u32::from(src[row + 1]) * (r as u32 + 1);
        let mut sum_b = u32::from(src[row + 2]) * (r as u32 + 1);

        for k in 1..=r {
            let sx = k.min(last_x);
            let idx = row + sx * 4;
            sum_r += u32::from(src[idx]);
            sum_g += u32::from(src[idx + 1]);
            sum_b += u32::from(src[idx + 2]);
        }

        for x in 0..w {
            let out_i = row + x * 4;
            dst[out_i] = ((sum_r + half) / diam) as u8;
            dst[out_i + 1] = ((sum_g + half) / diam) as u8;
            dst[out_i + 2] = ((sum_b + half) / diam) as u8;
            dst[out_i + 3] = 255;

            let remove_x = x.saturating_sub(r);
            let add_x = (x + r + 1).min(last_x);
            let rem_i = row + remove_x * 4;
            let add_i = row + add_x * 4;

            sum_r = sum_r + u32::from(src[add_i]) - u32::from(src[rem_i]);
            sum_g = sum_g + u32::from(src[add_i + 1]) - u32::from(src[rem_i + 1]);
            sum_b = sum_b + u32::from(src[add_i + 2]) - u32::from(src[rem_i + 2]);
        }
    }
}

fn box_blur_vertical(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let diam = (2 * r + 1) as u32;
    let half = diam / 2;
    let last_y = h - 1;
    let stride = w * 4;

    for x in 0..w {
        let col = x * 4;
        let mut sum_r = u32::from(src[col]) * (r as u32 + 1);
        let mut sum_g = u32::from(src[col + 1]) * (r as u32 + 1);
        let mut sum_b = u32::from(src[col + 2]) * (r as u32 + 1);

        for k in 1..=r {
            let sy = k.min(last_y);
            let idx = sy * stride + col;
            sum_r += u32::from(src[idx]);
            sum_g += u32::from(src[idx + 1]);
            sum_b += u32::from(src[idx + 2]);
        }

        for y in 0..h {
            let out_i = y * stride + col;
            dst[out_i] = ((sum_r + half) / diam) as u8;
            dst[out_i + 1] = ((sum_g + half) / diam) as u8;
            dst[out_i + 2] = ((sum_b + half) / diam) as u8;
            dst[out_i + 3] = 255;

            let remove_y = y.saturating_sub(r);
            let add_y = (y + r + 1).min(last_y);
            let rem_i = remove_y * stride + col;
            let add_i = add_y * stride + col;

            sum_r = sum_r + u32::from(src[add_i]) - u32::from(src[rem_i]);
            sum_g = sum_g + u32::from(src[add_i + 1]) - u32::from(src[rem_i + 1]);
            sum_b = sum_b + u32::from(src[add_i + 2]) - u32::from(src[rem_i + 2]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_for_viewport_tinted_precomposites_opaque_and_caches_by_tint() {
        let mut rgba = Vec::with_capacity(4 * 4 * 4);
        for _ in 0..16 {
            rgba.extend_from_slice(&[200, 100, 50, 255]);
        }
        let img = WallpaperImage::from_rgba(4, 4, rgba).expect("valid test image");
        let mut cache = WallpaperCache::new();
        cache.set_image_direct("test.png", img);

        let base_bg = ColorRgb::new(20, 24, 30);
        let tint_a = Color {
            r: 20.0 / 255.0,
            g: 30.0 / 255.0,
            b: 40.0 / 255.0,
            a: 0.5,
        };

        let (rev1, ptr1, first_px) = {
            let wp = cache
                .render_for_viewport_tinted(8, 8, WallpaperFit::Cover, 0.0, base_bg, tint_a)
                .expect("tinted render");
            assert_eq!(wp.width_px, 8);
            assert_eq!(wp.height_px, 8);
            assert!(
                wp.rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255),
                "pre-tinted wallpaper pixels must be 100% opaque"
            );
            (
                wp.revision,
                wp.rgba.as_ptr(),
                [wp.rgba[0], wp.rgba[1], wp.rgba[2], wp.rgba[3]],
            )
        };
        // ~50% blend of (200,100,50) with (20,30,40) -> (~110, ~65, ~45, 255)
        assert!((i32::from(first_px[0]) - 110).abs() <= 1);
        assert!((i32::from(first_px[1]) - 65).abs() <= 1);
        assert!((i32::from(first_px[2]) - 45).abs() <= 1);
        assert_eq!(first_px[3], 255);

        // Cache hit: identical revision and underlying buffer pointer.
        {
            let wp_hit = cache
                .render_for_viewport_tinted(8, 8, WallpaperFit::Cover, 0.0, base_bg, tint_a)
                .expect("cached tinted render");
            assert_eq!(wp_hit.revision, rev1);
            assert_eq!(wp_hit.rgba.as_ptr(), ptr1);
        }

        // Changing tint invalidates tinted cache and bumps revision.
        let tint_b = Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.75,
        };
        let wp2 = cache
            .render_for_viewport_tinted(8, 8, WallpaperFit::Cover, 0.0, base_bg, tint_b)
            .expect("re-tinted render");
        assert!(wp2.revision > rev1);
        assert_eq!(wp2.rgba[3], 255);
        assert!(wp2.rgba[0] < first_px[0]);
    }
}
