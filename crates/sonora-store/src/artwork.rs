use std::io::Cursor;
use std::time::Duration;

use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat};
use moka::future::Cache;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT_LANGUAGE, REFERER, USER_AGENT};
use sonora_shared::{ColorPalette, SonoraError};

use crate::cache::{CacheManager, CoverSize};

const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

pub fn normalize_cover_url(url: &str) -> String {
    let trimmed = url.trim();
    if let Some(rest) = trimmed.strip_prefix("//") {
        format!("https://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        trimmed.to_string()
    }
}

pub fn cover_hash(url: &str) -> String {
    let norm = normalize_cover_url(url);
    format!("{:x}", md5::compute(norm.as_bytes()))
}

#[derive(Clone)]
pub struct ArtworkService {
    http: reqwest::Client,
    cache: CacheManager,
    hot: Cache<String, Vec<u8>>,
    downloads: Cache<String, std::sync::Arc<tokio::sync::Mutex<()>>>,
}

impl ArtworkService {
    pub fn new(cache: CacheManager) -> Result<Self, SonoraError> {
        let mut headers = HeaderMap::new();
        headers.insert(USER_AGENT, HeaderValue::from_static(CHROME_UA));
        headers.insert(
            REFERER,
            HeaderValue::from_static("https://www.bilibili.com/"),
        );
        headers.insert(
            ACCEPT_LANGUAGE,
            HeaderValue::from_static("zh-CN,zh;q=0.9,en;q=0.8"),
        );

        let http = reqwest::Client::builder()
            .default_headers(headers)
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| {
                SonoraError::Network(format!(
                    "failed to build artwork client: {}",
                    e.without_url()
                ))
            })?;

        let hot = Cache::builder()
            .max_capacity(256)
            .time_to_live(Duration::from_secs(600))
            .build();

        let downloads = Cache::builder().max_capacity(512).build();
        Ok(Self {
            http,
            cache,
            hot,
            downloads,
        })
    }

    pub fn read_cached_cover_sync(&self, hash: &str, size: CoverSize) -> Option<Vec<u8>> {
        let path = self.cache.cover_path(hash, size);
        std::fs::read(path).ok()
    }

    /// Stores a user-uploaded custom cover image (PNG/JPEG/WebP/GIF) as 256px & 800px WebP
    /// in the non-evicted custom covers directory, returning `("c_<md5>", palette)` (L07).
    pub async fn store_custom_cover_bytes(
        &self,
        raw: Vec<u8>,
    ) -> Result<(String, ColorPalette), SonoraError> {
        const MAX_COVER_BYTES: usize = 12 * 1024 * 1024;
        if raw.is_empty() {
            return Err(SonoraError::InvalidInput("封面图片内容为空".into()));
        }
        if raw.len() > MAX_COVER_BYTES {
            return Err(SonoraError::InvalidInput(
                "自定义封面文件不能超过 12 MB".into(),
            ));
        }

        let hash = format!("c_{:x}", md5::compute(&raw));
        let cache = self.cache.clone();
        let hash_clone = hash.clone();

        let (b256, b800, palette) = tokio::task::spawn_blocking(
            move || -> Result<(Vec<u8>, Vec<u8>, ColorPalette), SonoraError> {
                let img = image::load_from_memory(&raw)
                    .map_err(|e| SonoraError::InvalidInput(format!("无法识别图片格式: {e}")))?;
                let palette = extract_palette_oklch(&img);
                let b256 = encode_webp_thumb(&img, CoverSize::Thumb256.max_px())?;
                let b800 = encode_webp_thumb(&img, CoverSize::Large800.max_px())?;

                write_atomic(&cache.cover_path(&hash_clone, CoverSize::Thumb256), &b256)?;
                write_atomic(&cache.cover_path(&hash_clone, CoverSize::Large800), &b800)?;
                Ok((b256, b800, palette))
            },
        )
        .await
        .map_err(|e| SonoraError::Internal(format!("custom cover worker failed: {e}")))??;

        self.hot.insert(format!("{hash}_256"), b256).await;
        self.hot.insert(format!("{hash}_800"), b800).await;
        Ok((hash, palette))
    }

    /// Downloads cover with Bilibili Referer, caches both 256px and 800px WebP thumbnails,
    /// and returns `(hash, webp_bytes, optional_oklch_palette)`.
    pub async fn fetch_or_get_cover(
        &self,
        url: &str,
        size: CoverSize,
    ) -> Result<(String, Vec<u8>, Option<ColorPalette>), SonoraError> {
        let norm = normalize_cover_url(url);
        let hash = cover_hash(&norm);
        let mem_key = format!("{hash}_{}", size.suffix());

        if let Some(bytes) = self.hot.get(&mem_key).await {
            return Ok((hash, bytes, None));
        }

        // A single fetch writes both thumbnail sizes. Concurrent windows and
        // SMTC requests for this hash wait for that write and reuse the result.
        let lock = self
            .downloads
            .get_with(hash.clone(), async { Default::default() })
            .await;
        let _guard = lock.lock().await;
        if let Some(bytes) = self.hot.get(&mem_key).await {
            return Ok((hash, bytes, None));
        }
        let target_path = self.cache.cover_path(&hash, size);
        if let Ok(bytes) = tokio::fs::read(&target_path).await {
            self.hot.insert(mem_key, bytes.clone()).await;
            return Ok((hash, bytes, None));
        }

        let resp = self.http.get(&norm).send().await.map_err(|e| {
            SonoraError::Network(format!("cover download failed: {}", e.without_url()))
        })?;
        if !resp.status().is_success() {
            return Err(SonoraError::Network(format!(
                "cover download returned HTTP {}",
                resp.status()
            )));
        }
        let raw = resp.bytes().await.map_err(|e| {
            SonoraError::Network(format!("cover body read failed: {}", e.without_url()))
        })?;
        sonora_shared::record_net_rx_bytes(raw.len() as u64);

        let cache = self.cache.clone();
        let hash_clone = hash.clone();
        let (thumb_256, large_800, palette) = tokio::task::spawn_blocking(
            move || -> Result<(Vec<u8>, Vec<u8>, ColorPalette), SonoraError> {
                let img = image::load_from_memory(&raw)
                    .map_err(|e| SonoraError::Cache(format!("cover decode failed: {e}")))?;
                let palette = extract_palette_oklch(&img);
                let b256 = encode_webp_thumb(&img, CoverSize::Thumb256.max_px())?;
                let b800 = encode_webp_thumb(&img, CoverSize::Large800.max_px())?;

                write_atomic(&cache.cover_path(&hash_clone, CoverSize::Thumb256), &b256)?;
                write_atomic(&cache.cover_path(&hash_clone, CoverSize::Large800), &b800)?;
                cache.track_file(cache.cover_path(&hash_clone, CoverSize::Thumb256));
                cache.track_file(cache.cover_path(&hash_clone, CoverSize::Large800));
                Ok((b256, b800, palette))
            },
        )
        .await
        .map_err(|e| SonoraError::Internal(format!("artwork worker failed: {e}")))??;

        let chosen = match size {
            CoverSize::Thumb256 => {
                self.hot.insert(format!("{hash}_800"), large_800).await;
                thumb_256
            }
            CoverSize::Large800 => {
                self.hot.insert(format!("{hash}_256"), thumb_256).await;
                large_800
            }
        };
        self.hot.insert(mem_key, chosen.clone()).await;

        Ok((hash, chosen, Some(palette)))
    }
}

fn encode_webp_thumb(img: &DynamicImage, max_px: u32) -> Result<Vec<u8>, SonoraError> {
    let resized = if img.width() > max_px || img.height() > max_px {
        img.resize(max_px, max_px, FilterType::Triangle)
    } else {
        img.clone()
    };
    let mut out = Cursor::new(Vec::new());
    resized
        .write_to(&mut out, ImageFormat::WebP)
        .map_err(|e| SonoraError::Cache(format!("webp encode failed: {e}")))?;
    Ok(out.into_inner())
}

fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), SonoraError> {
    let tmp = path.with_extension("webp.tmp");
    std::fs::write(&tmp, bytes)
        .map_err(|e| SonoraError::Cache(format!("failed to write temp cover: {e}")))?;
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    std::fs::rename(&tmp, path)
        .map_err(|e| SonoraError::Cache(format!("failed to rename cover file: {e}")))?;
    Ok(())
}

/// Fast (<5ms) perceptual 5-color palette extractor operating in Oklab/OKLCH space.
pub fn extract_palette_oklch(img: &DynamicImage) -> ColorPalette {
    let small = img.resize_exact(48, 48, FilterType::Triangle).to_rgb8();
    let mut colorful: Vec<[f32; 3]> = Vec::with_capacity(48 * 48);
    let mut fallback: Vec<[f32; 3]> = Vec::with_capacity(48 * 48);

    for px in small.pixels() {
        let lab = srgb_to_oklab(px[0], px[1], px[2]);
        let chroma = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
        if lab[0] >= 0.14 && lab[0] <= 0.92 {
            fallback.push(lab);
            if chroma >= 0.03 {
                colorful.push(lab);
            }
        }
    }

    let samples = if colorful.len() >= 24 {
        &colorful
    } else if !fallback.is_empty() {
        &fallback
    } else {
        return default_palette();
    };

    const K: usize = 5;
    let mut centroids: [[f32; 3]; K] = [[0.0; 3]; K];
    let step = (samples.len() / K).max(1);
    for (i, c) in centroids.iter_mut().enumerate() {
        *c = samples[(i * step).min(samples.len() - 1)];
    }

    let mut counts = [0usize; K];
    for _ in 0..10 {
        let mut sums = [[0.0f32; 3]; K];
        counts = [0usize; K];
        for s in samples {
            let mut best = 0;
            let mut best_d = f32::INFINITY;
            for (i, c) in centroids.iter().enumerate() {
                let dl = s[0] - c[0];
                let da = s[1] - c[1];
                let db = s[2] - c[2];
                let d = dl * dl + da * da + db * db;
                if d < best_d {
                    best_d = d;
                    best = i;
                }
            }
            sums[best][0] += s[0];
            sums[best][1] += s[1];
            sums[best][2] += s[2];
            counts[best] += 1;
        }
        for i in 0..K {
            if counts[i] > 0 {
                let n = counts[i] as f32;
                centroids[i] = [sums[i][0] / n, sums[i][1] / n, sums[i][2] / n];
            }
        }
    }

    let total = samples.len().max(1) as f32;
    let mut ranked: Vec<([f32; 3], f32)> = centroids
        .into_iter()
        .zip(counts)
        .map(|(lab, count)| {
            let weight = count as f32 / total;
            let chroma = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
            let score = weight * (0.4 + chroma * 2.0);
            (lab, score)
        })
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));

    let mut hexes = Vec::with_capacity(K);
    let mut primary_l = 0.5f32;
    for (idx, (lab, _)) in ranked.iter().enumerate() {
        let (l, c, h) = oklab_to_oklch(*lab);
        let tuned_l = l.clamp(0.28, 0.72);
        let tuned_c = c.clamp(0.02, 0.22);
        if idx == 0 {
            primary_l = l;
        }
        hexes.push(oklch_to_hex(tuned_l, tuned_c, h));
    }

    let mesh = [
        hexes[0].clone(),
        hexes[1].clone(),
        hexes[2].clone(),
        hexes[3].clone(),
        hexes[4].clone(),
    ];

    ColorPalette {
        primary: mesh[0].clone(),
        secondary: mesh[1].clone(),
        mesh,
        is_light: primary_l > 0.72,
    }
}

fn default_palette() -> ColorPalette {
    ColorPalette {
        primary: "#4B6BFF".into(),
        secondary: "#2C3357".into(),
        mesh: [
            "#4B6BFF".into(),
            "#2C3357".into(),
            "#1B2038".into(),
            "#6F52E6".into(),
            "#284A73".into(),
        ],
        is_light: false,
    }
}

fn srgb_to_linear(u: f32) -> f32 {
    if u <= 0.04045 {
        u / 12.92
    } else {
        ((u + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(u: f32) -> f32 {
    let clamped = u.clamp(0.0, 1.0);
    if clamped <= 0.003_130_8 {
        12.92 * clamped
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    }
}

fn srgb_to_oklab(r: u8, g: u8, b: u8) -> [f32; 3] {
    let rl = srgb_to_linear(r as f32 / 255.0);
    let gl = srgb_to_linear(g as f32 / 255.0);
    let bl = srgb_to_linear(b as f32 / 255.0);

    let l = 0.412_221_46 * rl + 0.536_332_55 * gl + 0.051_445_995 * bl;
    let m = 0.211_903_5 * rl + 0.680_699_5 * gl + 0.107_396_96 * bl;
    let s = 0.088_302_46 * rl + 0.281_718_85 * gl + 0.629_978_7 * bl;

    let l_ = l.cbrt();
    let m_ = m.cbrt();
    let s_ = s.cbrt();

    [
        0.210_454_26 * l_ + 0.793_617_8 * m_ - 0.004_072_047 * s_,
        1.977_998_5 * l_ - 2.428_592_2 * m_ + 0.450_593_7 * s_,
        0.025_904_037 * l_ + 0.782_771_77 * m_ - 0.808_675_77 * s_,
    ]
}

fn oklab_to_oklch(lab: [f32; 3]) -> (f32, f32, f32) {
    let c = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
    let h = lab[2].atan2(lab[1]);
    (lab[0], c, h)
}

fn oklch_to_hex(l: f32, c: f32, h: f32) -> String {
    let a = c * h.cos();
    let b = c * h.sin();

    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    let rl = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3;
    let gl = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3;
    let bl = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;

    let r = (linear_to_srgb(rl) * 255.0).round() as u8;
    let g = (linear_to_srgb(gl) * 255.0).round() as u8;
    let b = (linear_to_srgb(bl) * 255.0).round() as u8;
    format!("#{r:02X}{g:02X}{b:02X}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};
    use std::time::Instant;

    fn is_valid_hex(s: &str) -> bool {
        s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
    }

    #[test]
    fn oklch_palette_extracts_five_colors_quickly() {
        let mut img = RgbImage::new(128, 128);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = match (x < 64, y < 64) {
                (true, true) => Rgb([230, 60, 80]),
                (false, true) => Rgb([50, 130, 245]),
                (true, false) => Rgb([45, 200, 140]),
                (false, false) => Rgb([240, 180, 50]),
            };
        }
        let dyn_img = DynamicImage::ImageRgb8(img);
        let start = Instant::now();
        let palette = extract_palette_oklch(&dyn_img);
        let elapsed = start.elapsed();

        assert!(is_valid_hex(&palette.primary));
        assert!(is_valid_hex(&palette.secondary));
        for c in &palette.mesh {
            assert!(is_valid_hex(c), "invalid hex color: {c}");
        }
        assert!(elapsed.as_millis() < 200, "took too long: {elapsed:?}");
    }

    #[test]
    fn oklch_palette_handles_monochrome_image() {
        let img = RgbImage::from_pixel(64, 64, Rgb([120, 120, 120]));
        let palette = extract_palette_oklch(&DynamicImage::ImageRgb8(img));
        assert!(palette.mesh.iter().all(|c| is_valid_hex(c)));
    }
}
