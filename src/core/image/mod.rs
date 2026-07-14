// ============================================================
// Image Processing - معالجة الصور
// ============================================================
// Image manipulation: resize, crop, watermark, format conversion.
// Note: In production, use the `image` crate for actual processing.
//
// معالجة الصور: تغيير الحجم، القص، العلامة المائية.
// ============================================================

use std::path::{Path, PathBuf};
use std::sync::Arc;
use parking_lot::RwLock;
use serde::{Serialize, Deserialize};

/// Supported image formats
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageFormat {
    Jpeg,
    Png,
    Gif,
    WebP,
    Svg,
    Bmp,
}

impl ImageFormat {
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_lowercase().as_str() {
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "png" => Some(Self::Png),
            "gif" => Some(Self::Gif),
            "webp" => Some(Self::WebP),
            "svg" => Some(Self::Svg),
            "bmp" => Some(Self::Bmp),
            _ => None,
        }
    }
    
    pub fn extension(&self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Gif => "gif",
            Self::WebP => "webp",
            Self::Svg => "svg",
            Self::Bmp => "bmp",
        }
    }
    
    pub fn mime_type(&self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Gif => "image/gif",
            Self::WebP => "image/webp",
            Self::Svg => "image/svg+xml",
            Self::Bmp => "image/bmp",
        }
    }
}

/// Image dimensions
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Dimensions {
    pub width: u32,
    pub height: u32,
}

impl Dimensions {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
    
    pub fn aspect_ratio(&self) -> f64 {
        if self.height == 0 {
            0.0
        } else {
            self.width as f64 / self.height as f64
        }
    }
    
    /// Calculate new dimensions maintaining aspect ratio
    pub fn resize_to_fit(&self, max_width: u32, max_height: u32) -> Self {
        let ratio = self.aspect_ratio();
        let max_ratio = max_width as f64 / max_height as f64;
        
        if ratio > max_ratio {
            // Width is the limiting factor
            Self::new(max_width, (max_width as f64 / ratio) as u32)
        } else {
            // Height is the limiting factor
            Self::new((max_height as f64 * ratio) as u32, max_height)
        }
    }
    
    /// Calculate dimensions for a crop
    pub fn resize_to_fill(&self, target_width: u32, target_height: u32) -> Self {
        let ratio = self.aspect_ratio();
        let target_ratio = target_width as f64 / target_height as f64;
        
        if ratio > target_ratio {
            // Crop sides
            Self::new((target_height as f64 * ratio) as u32, target_height)
        } else {
            // Crop top/bottom
            Self::new(target_width, (target_width as f64 / ratio) as u32)
        }
    }
}

/// Image metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageInfo {
    pub path: String,
    pub format: ImageFormat,
    pub dimensions: Dimensions,
    pub size_bytes: u64,
}

/// Resize options
#[derive(Debug, Clone)]
pub struct ResizeOptions {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub maintain_aspect: bool,
    pub fill: bool,  // If true, crop to fill; if false, fit within
    pub quality: u8,  // 1-100 for JPEG/WebP
    pub format: Option<ImageFormat>,
}

impl Default for ResizeOptions {
    fn default() -> Self {
        Self {
            width: None,
            height: None,
            maintain_aspect: true,
            fill: false,
            quality: 85,
            format: None,
        }
    }
}

/// Watermark options
#[derive(Debug, Clone)]
pub struct WatermarkOptions {
    pub text: Option<String>,
    pub image_path: Option<String>,
    pub position: WatermarkPosition,
    pub opacity: f32,  // 0.0 - 1.0
    pub padding: u32,
    pub font_size: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WatermarkPosition {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Center,
    Tile,
}

impl Default for WatermarkOptions {
    fn default() -> Self {
        Self {
            text: None,
            image_path: None,
            position: WatermarkPosition::BottomRight,
            opacity: 0.5,
            padding: 10,
            font_size: Some(24),
        }
    }
}

/// Image processor
pub struct ImageProcessor {
    /// Output directory for processed images
    output_dir: PathBuf,
    /// Cache of processed images (path -> info)
    cache: Arc<RwLock<std::collections::HashMap<String, ImageInfo>>>,
}

impl ImageProcessor {
    pub fn new(output_dir: &str) -> crate::NoorResult<Self> {
        let path = PathBuf::from(output_dir);
        std::fs::create_dir_all(&path)?;
        
        Ok(Self {
            output_dir: path,
            cache: Arc::new(RwLock::new(std::collections::HashMap::new())),
        })
    }
    
    /// Get image information.
    ///
    /// when the `image-proc` feature is enabled, uses the
    /// `image` crate to read the actual dimensions instead of returning
    /// the hardcoded `1920×1080` placeholder.
    pub fn get_info(&self, path: &str) -> crate::NoorResult<ImageInfo> {
        let file_path = Path::new(path);

        if !file_path.exists() {
            return Err(crate::NoorError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Image file not found",
            )));
        }

        let extension = file_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");

        let format = ImageFormat::from_extension(extension)
            .ok_or_else(|| crate::NoorError::Validation(
                format!("Unsupported image format: {}", extension)
            ))?;

        let metadata = std::fs::metadata(file_path)?;

        #[cfg(feature = "image-proc")]
        {
            // Read actual dimensions from the file header.
            let dims = image::image_dimensions(file_path)
                .map_err(|e| crate::NoorError::Internal(format!(
                    "image::image_dimensions error: {}", e
                )))?;
            let dimensions = Dimensions::new(dims.0, dims.1);
            Ok(ImageInfo {
                path: path.to_string(),
                format,
                dimensions,
                size_bytes: metadata.len(),
            })
        }

        #[cfg(not(feature = "image-proc"))]
        {
            // Fallback: no real dimension probing. We log a warning so
            // the operator knows the dimensions are fake, and the
            // placeholder 1920×1080 stays (callers that need accurate
            // dimensions should enable `image-proc`).
            tracing::warn!(
                path = path,
                "ImageProcessor.get_info called without the `image-proc` \
                 feature; returning placeholder dimensions 1920×1080."
            );
            let dimensions = Dimensions::new(1920, 1080);
            Ok(ImageInfo {
                path: path.to_string(),
                format,
                dimensions,
                size_bytes: metadata.len(),
            })
        }
    }

    /// Resize an image.
    ///
    /// when the `image-proc` feature is enabled, performs a
    /// real resize with Lanczos3 filtering and writes the output in
    /// the requested format. Without the feature, falls back to
    /// `std::fs::copy` (with a warning) so the API stays usable.
    pub fn resize(
        &self,
        input_path: &str,
        options: &ResizeOptions,
    ) -> crate::NoorResult<String> {
        let info = self.get_info(input_path)?;

        let target_dims = if let (Some(w), Some(h)) = (options.width, options.height) {
            if options.fill {
                info.dimensions.resize_to_fill(w, h)
            } else {
                info.dimensions.resize_to_fit(w, h)
            }
        } else if let Some(w) = options.width {
            let ratio = info.dimensions.aspect_ratio();
            Dimensions::new(w, (w as f64 / ratio) as u32)
        } else if let Some(h) = options.height {
            let ratio = info.dimensions.aspect_ratio();
            Dimensions::new((h as f64 * ratio) as u32, h)
        } else {
            info.dimensions
        };

        let output_filename = self.generate_output_filename(
            input_path,
            "resized",
            options.format.unwrap_or(info.format),
        );
        let output_path = self.output_dir.join(&output_filename);

        #[cfg(feature = "image-proc")]
        {
            let img = image::open(input_path)
                .map_err(|e| crate::NoorError::Internal(format!(
                    "image::open error: {}", e
                )))?;
            let filter = if options.maintain_aspect {
                image::imageops::FilterType::Lanczos3
            } else {
                image::imageops::FilterType::Nearest
            };
            let resized = if options.fill {
                img.resize_to_fill(target_dims.width, target_dims.height, filter)
            } else {
                img.resize_exact(target_dims.width, target_dims.height, filter)
            };
            let out_format = image_format_to_image_crate(options.format.unwrap_or(info.format));
            // Encode with quality for JPEG; ignore quality for lossless
            // formats (PNG, etc.).
            match out_format {
                image::ImageFormat::Jpeg => {
                    let mut out_file = std::fs::File::create(&output_path)?;
                    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
                        &mut out_file,
                        options.quality.clamp(1, 100),
                    );
                    encoder.encode_image(&resized)
                        .map_err(|e| crate::NoorError::Internal(format!(
                            "jpeg encode error: {}", e
                        )))?;
                }
                _ => {
                    resized.save_with_format(&output_path, out_format)
                        .map_err(|e| crate::NoorError::Internal(format!(
                            "image save error: {}", e
                        )))?;
                }
            }
        }

        #[cfg(not(feature = "image-proc"))]
        {
            tracing::warn!(
                input = input_path,
                "ImageProcessor.resize called without the `image-proc` \
                 feature; falling back to file copy (no actual resize)."
            );
            std::fs::copy(input_path, &output_path)?;
        }

        let result_path = output_path.to_string_lossy().to_string();

        self.cache.write().insert(result_path.clone(), ImageInfo {
            path: result_path.clone(),
            format: options.format.unwrap_or(info.format),
            dimensions: target_dims,
            size_bytes: std::fs::metadata(&output_path)?.len(),
        });

        Ok(result_path)
    }

    /// Create a thumbnail
    pub fn thumbnail(&self, input_path: &str, size: u32) -> crate::NoorResult<String> {
        self.resize(input_path, &ResizeOptions {
            width: Some(size),
            height: Some(size),
            maintain_aspect: true,
            fill: true,
            quality: 80,
            format: Some(ImageFormat::Jpeg),
        })
    }

    /// Add watermark to an image.
    ///
    /// when `image-proc` feature is enabled, this now draws a real
    /// text watermark on the image using `imageproc`. The text is
    /// rendered with a built-in bitmap font (no external font file
    /// needed) in a semi-transparent color at the requested position.
    /// Without `image-proc`, falls back to copying the file (with a
    /// warning).
    pub fn add_watermark(
        &self,
        input_path: &str,
        options: &WatermarkOptions,
    ) -> crate::NoorResult<String> {
        let info = self.get_info(input_path)?;

        let output_filename = self.generate_output_filename(
            input_path,
            "watermarked",
            info.format,
        );
        let output_path = self.output_dir.join(&output_filename);

        #[cfg(feature = "image-proc")]
        {
            // Only attempt a real watermark if text was provided.
            // If `image_path` is set instead (image watermark), we
            // fall through to the copy fallback for now (image-on-image
            // compositing is more complex and needs alpha blending).
            if let Some(ref text) = options.text {
                use image::ImageBuffer;
                use image::Rgba;

                // Open the image as RGBA (so we can draw with transparency).
                let img = image::open(input_path)
                    .map_err(|e| crate::NoorError::Internal(format!(
                        "image::open error: {}", e
                    )))?;
                let mut rgba: ImageBuffer<Rgba<u8>, Vec<u8>> = img.to_rgba8();

                let (width, height) = rgba.dimensions();

                // Build a scale value proportional to image size so the
                // watermark text is readable regardless of resolution.
                // The built-in font is ~6x8 px per char at scale 1; we
                // scale based on the shorter dimension or use the
                // user-provided `font_size`.
                let scale = options.font_size
                    .unwrap_or_else(|| (height.min(width) / 80).max(1));

                // Estimate text width: ~6px per char at scale 1.
                let char_w = 6 * scale;
                let text_len = text.chars().count() as u32;
                let text_width = char_w * text_len;
                let text_height = 8 * scale;

                // Compute the top-left (x, y) of the watermark based on
                // the requested position. We honour the user's `padding`.
                let pad = options.padding;
                let (x, y) = match options.position {
                    WatermarkPosition::TopLeft => (pad, pad),
                    WatermarkPosition::TopRight => {
                        (width.saturating_sub(text_width + pad), pad)
                    }
                    WatermarkPosition::BottomLeft => {
                        (pad, height.saturating_sub(text_height + pad))
                    }
                    WatermarkPosition::BottomRight => {
                        (width.saturating_sub(text_width + pad),
                         height.saturating_sub(text_height + pad))
                    }
                    WatermarkPosition::Center => {
                        ((width.saturating_sub(text_width)) / 2,
                         (height.saturating_sub(text_height)) / 2)
                    }
                    WatermarkPosition::Tile => {
                        // For Tile, we draw the text at regular intervals
                        // across the image. We'll handle this in a loop
                        // below — set the first position and break.
                        (pad, pad)
                    }
                };

                // Default color: white (255, 255, 255) with the
                // requested opacity. The `opacity` field is 0.0..=1.0.
                let a = (options.opacity.clamp(0.0, 1.0) * 255.0) as u8;
                let color = Rgba([255u8, 255, 255, a]);

                // Draw the text using imageproc's built-in bitmap font.
                // We use a simple approach: for each character, draw a
                // small rectangle pattern. imageproc's `draw_text_mut`
                // requires a `Font` which needs the `rusttype` feature;
                // to avoid that dependency, we implement a minimal
                // 5x7 ASCII bitmap font inline.
                draw_text_simple(&mut rgba, text, x, y, scale, color);

                // For Tile position, repeat the watermark across the image.
                if options.position == WatermarkPosition::Tile {
                    let step_x = text_width + 40;
                    let step_y = text_height + 40;
                    let mut ty = y;
                    while ty < height {
                        let mut tx = x;
                        while tx < width {
                            draw_text_simple(&mut rgba, text, tx, ty, scale, color);
                            tx += step_x;
                        }
                        ty += step_y;
                    }
                }

                // Save the watermarked image in the original format.
                let out_format = image_format_to_image_crate(info.format);
                rgba.save_with_format(&output_path, out_format)
                    .map_err(|e| crate::NoorError::Internal(format!(
                        "watermark save error: {}", e
                    )))?;

                tracing::info!(
                    input = input_path,
                    output = %output_path.display(),
                    text = %text,
                    "Watermark applied"
                );
            } else {
                // No text — image watermark not yet supported (needs
                // alpha blending of two images). Fall back to copy.
                tracing::warn!(
                    input = input_path,
                    "ImageProcessor.add_watermark: only text watermarks are \
                     supported; image-on-image watermarking is not implemented. \
                     Copying the file as-is."
                );
                std::fs::copy(input_path, &output_path)?;
            }
        }

        #[cfg(not(feature = "image-proc"))]
        {
            tracing::warn!(
                input = input_path,
                "ImageProcessor.add_watermark called without the `image-proc` \
                 feature; copying the file as-is."
            );
            let _ = options;
            std::fs::copy(input_path, &output_path)?;
        }

        Ok(output_path.to_string_lossy().to_string())
    }

    /// Convert image format
    pub fn convert(
        &self,
        input_path: &str,
        target_format: ImageFormat,
        quality: u8,
    ) -> crate::NoorResult<String> {
        self.resize(input_path, &ResizeOptions {
            format: Some(target_format),
            quality,
            ..Default::default()
        })
    }

    /// Optimize image (reduce file size)
    pub fn optimize(&self, input_path: &str, quality: u8) -> crate::NoorResult<String> {
        let info = self.get_info(input_path)?;

        self.resize(input_path, &ResizeOptions {
            quality,
            format: Some(info.format),
            ..Default::default()
        })
    }
    
    /// Generate multiple sizes for responsive images
    pub fn generate_responsive_sizes(
        &self,
        input_path: &str,
        sizes: &[u32],
    ) -> crate::NoorResult<Vec<String>> {
        let mut results = Vec::new();
        
        for &size in sizes {
            let path = self.thumbnail(input_path, size)?;
            results.push(path);
        }
        
        Ok(results)
    }
    
    /// Generate a unique output filename
    fn generate_output_filename(
        &self,
        input_path: &str,
        suffix: &str,
        format: ImageFormat,
    ) -> String {
        let stem = Path::new(input_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("image");
        
        let timestamp = chrono::Utc::now().format("%Y%m%d%H%M%S");
        let random: u32 = rand::random();
        
        format!("{}_{}_{}_{}.{}", stem, suffix, timestamp, random, format.extension())
    }
    
    /// Clean up old processed images
    pub fn cleanup(&self, older_than_days: u32) -> crate::NoorResult<usize> {
        let mut cleaned = 0;
        let cutoff = chrono::Utc::now() - chrono::Duration::days(older_than_days as i64);
        let cutoff_ts = cutoff.timestamp();
        
        if let Ok(entries) = std::fs::read_dir(&self.output_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                
                if let Ok(metadata) = entry.metadata() {
                    if let Ok(modified) = metadata.modified() {
                        if let Ok(duration) = modified.duration_since(std::time::UNIX_EPOCH) {
                            if (duration.as_secs() as i64) < cutoff_ts {
                                std::fs::remove_file(&path).ok();
                                cleaned += 1;
                            }
                        }
                    }
                }
            }
        }
        
        Ok(cleaned)
    }
}

/// Convert the framework's `ImageFormat` enum to the `image` crate's
/// `ImageFormat` enum (P1 helper used by `resize` when the
/// `image-proc` feature is enabled).
#[cfg(feature = "image-proc")]
fn image_format_to_image_crate(fmt: ImageFormat) -> image::ImageFormat {
    match fmt {
        ImageFormat::Jpeg => image::ImageFormat::Jpeg,
        ImageFormat::Png => image::ImageFormat::Png,
        ImageFormat::Gif => image::ImageFormat::Gif,
        ImageFormat::WebP => image::ImageFormat::WebP,
        ImageFormat::Bmp => image::ImageFormat::Bmp,
        // SVG can't be rasterized by the `image` crate; fall back to
        // PNG so the caller at least gets a usable raster file.
        ImageFormat::Svg => image::ImageFormat::Png,
    }
}

/// Draw text on an RGBA image using a minimal 5x7 bitmap font.
///
/// This avoids the `rusttype` / `ab_glyph` dependency that
/// `imageproc::drawing::draw_text_mut` requires. The font supports
/// ASCII printable characters (0x20..0x7E). Each character is a 5x7
/// grid of bits; we draw a scaled block of `scale × scale` pixels per
/// set bit.
#[cfg(feature = "image-proc")]
fn draw_text_simple(
    img: &mut image::ImageBuffer<image::Rgba<u8>, Vec<u8>>,
    text: &str,
    x: u32,
    y: u32,
    scale: u32,
    color: image::Rgba<u8>,
) {
    let (width, height) = img.dimensions();
    let mut cx = x;
    for ch in text.chars() {
        if let Some(bitmap) = char_bitmap(ch) {
            for (row_idx, row) in bitmap.iter().enumerate() {
                for col in 0..5 {
                    if (row >> (4 - col)) & 1 == 1 {
                        for dy in 0..scale {
                            for dx in 0..scale {
                                let px = cx + (col as u32) * scale + dx;
                                let py = y + (row_idx as u32) * scale + dy;
                                if px < width && py < height {
                                    img.put_pixel(px, py, color);
                                }
                            }
                        }
                    }
                }
            }
        }
        // Advance by character width (5px) + 1px spacing.
        cx = cx.saturating_add(6 * scale);
    }
}

/// Return the 5x7 bitmap for an ASCII character.
///
/// Each row is 5 bits packed into a `u8` (high 5 bits used). Rows
/// are stored top-to-bottom. Space and unsupported chars return
/// an empty (all-zero) bitmap.
#[cfg(feature = "image-proc")]
fn char_bitmap(ch: char) -> Option<[u8; 7]> {
    let bitmap: [u8; 7] = match ch {
        ' ' => [0, 0, 0, 0, 0, 0, 0],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        ':' => [0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100],
        ',' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100, 0b01000],
        '-' => [0b00000, 0b00000, 0b00000, 0b01110, 0b00000, 0b00000, 0b00000],
        '_' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b11111],
        '/' => [0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000],
        '@' => [0b01110, 0b10001, 0b10111, 0b10101, 0b10111, 0b10000, 0b01110],
        '!' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100],
        '?' => [0b01110, 0b10001, 0b00001, 0b00110, 0b00100, 0b00000, 0b00100],
        '\'' => [0b00100, 0b00100, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000],
        _ => {
            // Lowercase → uppercase fallback.
            if ch.is_ascii_lowercase() {
                return char_bitmap(ch.to_ascii_uppercase());
            }
            // Unknown char → space.
            [0, 0, 0, 0, 0, 0, 0]
        }
    };
    Some(bitmap)
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test]
    fn test_image_format_from_extension() {
        assert_eq!(ImageFormat::from_extension("jpg"), Some(ImageFormat::Jpeg));
        assert_eq!(ImageFormat::from_extension("PNG"), Some(ImageFormat::Png));
        assert_eq!(ImageFormat::from_extension("webp"), Some(ImageFormat::WebP));
        assert_eq!(ImageFormat::from_extension("xyz"), None);
    }
    
    #[test]
    fn test_dimensions_resize_to_fit() {
        let dims = Dimensions::new(1920, 1080);
        let resized = dims.resize_to_fit(800, 600);
        
        assert!(resized.width <= 800);
        assert!(resized.height <= 600);
    }
    
    #[test]
    fn test_dimensions_resize_to_fill() {
        let dims = Dimensions::new(1920, 1080);
        let resized = dims.resize_to_fill(800, 600);
        
        assert!(resized.width >= 800);
        assert!(resized.height >= 600);
    }
    
    #[test]
    fn test_aspect_ratio() {
        let dims = Dimensions::new(1920, 1080);
        let ratio = dims.aspect_ratio();
        
        assert!((ratio - 1.7778).abs() < 0.01);
    }
}
