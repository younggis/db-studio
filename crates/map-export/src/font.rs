use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont};
use flate2::read::ZlibDecoder;
use resvg::usvg::fontdb;
use tiny_skia::{Mask, Pixmap, PremultipliedColorU8};

use crate::{MapExportError, PrintFontPolicy};

static EMBEDDED_FONT_ZLIB: &[u8] = include_bytes!("../assets/fonts/NotoSansSC-Fallback.ttf.zlib");
static EMBEDDED_FONT_CACHE: OnceLock<Arc<FontVec>> = OnceLock::new();
static SYSTEM_FONT_DB: OnceLock<Arc<fontdb::Database>> = OnceLock::new();
static SYSTEM_CJK_FONT: OnceLock<Option<Arc<FontVec>>> = OnceLock::new();

#[derive(Debug, Clone, Copy)]
pub struct TextMetrics {
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
    pub height: f32,
}

pub struct FontManager {
    force_embedded: bool,
    system_db: Option<Arc<fontdb::Database>>,
    family_cache: HashMap<String, Option<Arc<FontVec>>>,
    embedded: OnceLock<Arc<FontVec>>,
}

impl FontManager {
    pub fn new(policy: PrintFontPolicy) -> Self {
        let env_force = std::env::var("DBSTUDIO_MAP_FORCE_EMBEDDED_FONT")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let force_embedded = policy == PrintFontPolicy::EmbeddedOnly || env_force;

        if force_embedded {
            let emb = get_or_init_embedded().ok();
            let cell = OnceLock::new();
            if let Some(f) = emb {
                let _ = cell.set(f);
            }
            return Self {
                force_embedded: true,
                system_db: None,
                family_cache: HashMap::new(),
                embedded: cell,
            };
        }

        Self {
            force_embedded: false,
            system_db: None,
            family_cache: HashMap::new(),
            embedded: OnceLock::new(),
        }
    }

    pub fn is_embedded_only(&self) -> bool {
        self.force_embedded
    }

    pub fn fontdb_for_svg(&self) -> Arc<fontdb::Database> {
        svg_fontdb(self.force_embedded)
    }

    fn embedded_font(&self) -> Option<&Arc<FontVec>> {
        if let Some(f) = self.embedded.get() {
            return Some(f);
        }
        if let Ok(f) = get_or_init_embedded() {
            let _ = self.embedded.set(f);
        }
        self.embedded.get()
    }

    fn lookup_family(&mut self, family: &str) -> Option<Arc<FontVec>> {
        if self.force_embedded {
            return None;
        }
        let key = family.trim().to_string();
        if key.is_empty() {
            return None;
        }
        if let Some(cached) = self.family_cache.get(&key) {
            return cached.clone();
        }
        if self.system_db.is_none() {
            self.system_db = Some(get_or_init_system_db());
        }
        let loaded = self
            .system_db
            .as_ref()
            .and_then(|db| load_font_by_family(db, &key));
        self.family_cache.insert(key, loaded.clone());
        loaded
    }

    pub fn ensure_family_loaded(&mut self, preferred_family: Option<&str>) {
        if let Some(fam) = preferred_family {
            let _ = self.lookup_family(fam);
        }
    }

    /// Resolves `(font, glyph_id)` for a single character following:
    /// 1) `EmbeddedOnly` -> embedded NotoSansSC-Fallback
    /// 2) user `preferred_family` (if non-empty and contains glyph)
    /// 3) system CJK fallback fonts (if contains glyph)
    /// 4) embedded NotoSansSC-Fallback
    pub fn resolve_glyph(&self, preferred_family: Option<&str>, ch: char) -> Option<(&FontVec, GlyphId)> {
        if self.force_embedded {
            let emb = self.embedded_font()?;
            let gid = emb.glyph_id(ch);
            return Some((emb.as_ref(), gid));
        }

        if let Some(fam) = preferred_family.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(Some(font)) = self.family_cache.get(fam) {
                let gid = font.glyph_id(ch);
                if gid.0 != 0 {
                    return Some((font.as_ref(), gid));
                }
            }
        }

        if let Some(font) = SYSTEM_CJK_FONT.get_or_init(discover_first_system_cjk_font).as_ref() {
            let gid = font.glyph_id(ch);
            if gid.0 != 0 {
                return Some((font.as_ref(), gid));
            }
        }

        if let Some(emb) = self.embedded_font() {
            let gid = emb.glyph_id(ch);
            if gid.0 != 0 {
                return Some((emb.as_ref(), gid));
            }
            return Some((emb.as_ref(), gid));
        }

        None
    }

    pub fn measure_text(&mut self, preferred_family: Option<&str>, text: &str, size_px: f32) -> TextMetrics {
        self.ensure_family_loaded(preferred_family);
        let scale = PxScale::from(size_px.max(1.0));
        let mut total_w = 0.0f32;
        let mut max_ascent = size_px * 0.8;
        let mut min_descent = -size_px * 0.2;
        let mut prev: Option<(usize, GlyphId)> = None;
        let mut saw_metrics = false;

        for ch in text.chars() {
            let Some((font, gid)) = self.resolve_glyph(preferred_family, ch) else {
                total_w += size_px * 0.5;
                continue;
            };
            let font_ptr = font as *const FontVec as usize;
            let scaled = font.as_scaled(scale);
            if !saw_metrics {
                max_ascent = scaled.ascent();
                min_descent = scaled.descent();
                saw_metrics = true;
            } else {
                max_ascent = max_ascent.max(scaled.ascent());
                min_descent = min_descent.min(scaled.descent());
            }
            if let Some((prev_ptr, prev_gid)) = prev {
                if prev_ptr == font_ptr {
                    total_w += scaled.kern(prev_gid, gid);
                }
            }
            total_w += scaled.h_advance(gid);
            prev = Some((font_ptr, gid));
        }

        let height = (max_ascent - min_descent).max(size_px);
        TextMetrics {
            width: total_w.max(0.0),
            ascent: max_ascent,
            descent: min_descent,
            height,
        }
    }

    /// Draws `text` with its top-left bounding box anchored at `(left_x, top_y)`
    /// (so baseline is `top_y + metrics.ascent`), optionally drawing a circular Halo
    /// of radius `halo_width_px` behind the foreground text.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_top_left(
        &mut self,
        pixmap: &mut Pixmap,
        clip_mask: Option<&Mask>,
        preferred_family: Option<&str>,
        text: &str,
        left_x: f32,
        top_y: f32,
        size_px: f32,
        color: [u8; 4],
        halo_color: [u8; 4],
        halo_width_px: f32,
    ) {
        if text.is_empty() || size_px <= 0.5 {
            return;
        }
        let metrics = self.measure_text(preferred_family, text, size_px);
        let baseline_y = top_y + metrics.ascent;
        let pad = halo_width_px.ceil().max(0.0) as i32 + 2;

        let local_x0 = (left_x.floor() as i32) - pad;
        let local_y0 = (top_y.floor() as i32) - pad;
        let local_x1 = ((left_x + metrics.width).ceil() as i32) + pad + 2;
        let local_y1 = ((top_y + metrics.height).ceil() as i32) + pad + 2;

        let pix_w = pixmap.width() as i32;
        let pix_h = pixmap.height() as i32;
        if local_x1 <= 0 || local_x0 >= pix_w || local_y1 <= 0 || local_y0 >= pix_h {
            return;
        }

        let lw = (local_x1 - local_x0).max(1) as usize;
        let lh = (local_y1 - local_y0).max(1) as usize;
        // Guard against absurdly huge allocations if a giant font size is configured
        if lw.saturating_mul(lh) > 8_000_000 {
            return;
        }

        let mut text_alpha = vec![0.0f32; lw * lh];
        let scale = PxScale::from(size_px.max(1.0));
        let mut cursor_x = left_x;
        let mut prev: Option<(usize, GlyphId)> = None;

        for ch in text.chars() {
            let Some((font, gid)) = self.resolve_glyph(preferred_family, ch) else {
                cursor_x += size_px * 0.5;
                continue;
            };
            let font_ptr = font as *const FontVec as usize;
            let scaled = font.as_scaled(scale);
            if let Some((prev_ptr, prev_gid)) = prev {
                if prev_ptr == font_ptr {
                    cursor_x += scaled.kern(prev_gid, gid);
                }
            }
            let glyph = gid.with_scale_and_position(scale, ab_glyph::point(cursor_x, baseline_y));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                let gx0 = bounds.min.x.floor() as i32;
                let gy0 = bounds.min.y.floor() as i32;
                outlined.draw(|dx, dy, cov| {
                    let gx = gx0 + dx as i32;
                    let gy = gy0 + dy as i32;
                    let lx = gx - local_x0;
                    let ly = gy - local_y0;
                    if lx >= 0 && lx < lw as i32 && ly >= 0 && ly < lh as i32 {
                        let idx = (ly as usize) * lw + (lx as usize);
                        let c = cov.clamp(0.0, 1.0);
                        if c > text_alpha[idx] {
                            text_alpha[idx] = c;
                        }
                    }
                });
            }
            cursor_x += scaled.h_advance(gid);
            prev = Some((font_ptr, gid));
        }

        let mask_data = clip_mask.map(|m| m.data());
        let mask_w = clip_mask.map(|m| m.width() as i32).unwrap_or(pix_w);
        let pixels = pixmap.pixels_mut();

        // 1. Halo pass (circular dilation of text_alpha)
        let halo_r = halo_width_px.max(0.0);
        if halo_r > 0.05 && halo_color[3] > 0 {
            let ri = halo_r.ceil() as i32;
            let r_sq = halo_r * halo_r;
            let mut offsets = Vec::new();
            for oy in -ri..=ri {
                for ox in -ri..=ri {
                    if ((ox * ox + oy * oy) as f32) <= r_sq + 0.25 {
                        offsets.push((ox, oy));
                    }
                }
            }
            let ha_base = halo_color[3] as f32 / 255.0;
            for ly in 0..lh as i32 {
                let py = local_y0 + ly;
                if py < 0 || py >= pix_h {
                    continue;
                }
                for lx in 0..lw as i32 {
                    let px = local_x0 + lx;
                    if px < 0 || px >= pix_w {
                        continue;
                    }
                    let mut max_cov = 0.0f32;
                    for &(ox, oy) in &offsets {
                        let sx = lx + ox;
                        let sy = ly + oy;
                        if sx >= 0 && sx < lw as i32 && sy >= 0 && sy < lh as i32 {
                            let v = text_alpha[(sy as usize) * lw + (sx as usize)];
                            if v > max_cov {
                                max_cov = v;
                                if max_cov >= 0.999 {
                                    break;
                                }
                            }
                        }
                    }
                    if max_cov <= 0.002 {
                        continue;
                    }
                    let clip_cov = mask_data
                        .map(|md| md[(py * mask_w + px) as usize] as f32 / 255.0)
                        .unwrap_or(1.0);
                    let src_a = max_cov * ha_base * clip_cov;
                    if src_a > 0.002 {
                        blend_pixel(&mut pixels[(py * pix_w + px) as usize], halo_color, src_a);
                    }
                }
            }
        }

        // 2. Foreground text pass
        if color[3] > 0 {
            let fg_base = color[3] as f32 / 255.0;
            for ly in 0..lh as i32 {
                let py = local_y0 + ly;
                if py < 0 || py >= pix_h {
                    continue;
                }
                let row_off = (ly as usize) * lw;
                for lx in 0..lw as i32 {
                    let cov = text_alpha[row_off + (lx as usize)];
                    if cov <= 0.002 {
                        continue;
                    }
                    let px = local_x0 + lx;
                    if px < 0 || px >= pix_w {
                        continue;
                    }
                    let clip_cov = mask_data
                        .map(|md| md[(py * mask_w + px) as usize] as f32 / 255.0)
                        .unwrap_or(1.0);
                    let src_a = cov * fg_base * clip_cov;
                    if src_a > 0.002 {
                        blend_pixel(&mut pixels[(py * pix_w + px) as usize], color, src_a);
                    }
                }
            }
        }
    }
}

#[inline]
fn blend_pixel(dst: &mut PremultipliedColorU8, src_rgb: [u8; 4], src_a: f32) {
    let inv_a = 1.0 - src_a;
    let out_a = (src_a + (dst.alpha() as f32 / 255.0) * inv_a).clamp(0.0, 1.0);
    let a_u8 = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    let out_r = ((src_rgb[0] as f32) * src_a + (dst.red() as f32) * inv_a)
        .round()
        .clamp(0.0, 255.0) as u8;
    let out_g = ((src_rgb[1] as f32) * src_a + (dst.green() as f32) * inv_a)
        .round()
        .clamp(0.0, 255.0) as u8;
    let out_b = ((src_rgb[2] as f32) * src_a + (dst.blue() as f32) * inv_a)
        .round()
        .clamp(0.0, 255.0) as u8;
    if let Some(pm) = PremultipliedColorU8::from_rgba(
        out_r.min(a_u8),
        out_g.min(a_u8),
        out_b.min(a_u8),
        a_u8,
    ) {
        *dst = pm;
    }
}

fn get_or_init_embedded() -> Result<Arc<FontVec>, MapExportError> {
    if let Some(cached) = EMBEDDED_FONT_CACHE.get() {
        return Ok(cached.clone());
    }

    let font_vec = if let Ok(path_str) = std::env::var("DBSTUDIO_FONT_FALLBACK_PATH") {
        let trimmed = path_str.trim();
        if !trimmed.is_empty() && Path::new(trimmed).is_file() {
            let raw = std::fs::read(trimmed)?;
            let _ = ttf_parser::Face::parse(&raw, 0).map_err(|e| {
                MapExportError::Render(format!("Invalid DBSTUDIO_FONT_FALLBACK_PATH font: {e}"))
            })?;
            FontVec::try_from_vec_and_index(raw, 0).map_err(|_| {
                MapExportError::Render("Failed to parse fallback font into ab_glyph".to_string())
            })?
        } else {
            decompress_embedded_font()?
        }
    } else {
        decompress_embedded_font()?
    };

    let arc = Arc::new(font_vec);
    let _ = EMBEDDED_FONT_CACHE.set(arc.clone());
    Ok(arc)
}

pub fn svg_fontdb(force_embedded: bool) -> Arc<fontdb::Database> {
    if force_embedded {
        let mut db = fontdb::Database::new();
        if let Ok(raw) = decompress_embedded_bytes() {
            db.load_font_data(raw);
        }
        return Arc::new(db);
    }
    get_or_init_system_db()
}

fn decompress_embedded_bytes() -> Result<Vec<u8>, MapExportError> {
    let mut decoder = ZlibDecoder::new(EMBEDDED_FONT_ZLIB);
    let mut raw = Vec::with_capacity(7_500_000);
    decoder
        .read_to_end(&mut raw)
        .map_err(|e| MapExportError::Render(format!("Failed to decompress embedded CJK font: {e}")))?;
    Ok(raw)
}

fn decompress_embedded_font() -> Result<FontVec, MapExportError> {
    let raw = decompress_embedded_bytes()?;
    let _ = ttf_parser::Face::parse(&raw, 0).map_err(|e| {
        MapExportError::Render(format!("Embedded font ttf-parser verification failed: {e}"))
    })?;
    FontVec::try_from_vec_and_index(raw, 0)
        .map_err(|_| MapExportError::Render("Failed to parse embedded CJK font".to_string()))
}

fn get_or_init_system_db() -> Arc<fontdb::Database> {
    SYSTEM_FONT_DB
        .get_or_init(|| {
            let mut db = fontdb::Database::new();
            for dir in system_font_dirs() {
                if !dir.is_dir() {
                    continue;
                }
                load_fonts_from_dir_into_db(&dir, &mut db, 0);
            }
            Arc::new(db)
        })
        .clone()
}

fn system_font_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        if let Ok(windir) = std::env::var("WINDIR") {
            dirs.push(Path::new(&windir).join("Fonts"));
        } else {
            dirs.push(std::path::PathBuf::from(r"C:\Windows\Fonts"));
        }
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            dirs.push(Path::new(&local_app).join("Microsoft").join("Windows").join("Fonts"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(std::path::PathBuf::from("/System/Library/Fonts"));
        dirs.push(std::path::PathBuf::from("/Library/Fonts"));
        if let Ok(home) = std::env::var("HOME") {
            dirs.push(Path::new(&home).join("Library").join("Fonts"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        dirs.push(std::path::PathBuf::from("/usr/share/fonts"));
        dirs.push(std::path::PathBuf::from("/usr/local/share/fonts"));
        if let Ok(home) = std::env::var("HOME") {
            dirs.push(Path::new(&home).join(".local").join("share").join("fonts"));
        }
    }
    dirs
}

fn load_fonts_from_dir_into_db(dir: &Path, db: &mut fontdb::Database, depth: u8) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            load_fonts_from_dir_into_db(&p, db, depth + 1);
        } else if p.is_file() {
            let is_font = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| matches!(e.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc" | "otc"))
                .unwrap_or(false);
            if is_font {
                let _ = db.load_font_file(&p);
            }
        }
    }
}

fn load_font_by_family(db: &fontdb::Database, family: &str) -> Option<Arc<FontVec>> {
    let query = fontdb::Query {
        families: &[fontdb::Family::Name(family)],
        ..fontdb::Query::default()
    };
    let id = db.query(&query)?;
    db.with_face_data(id, |data, face_idx| {
        FontVec::try_from_vec_and_index(data.to_vec(), face_idx).ok()
    })
    .flatten()
    .map(Arc::new)
}

fn discover_first_system_cjk_font() -> Option<Arc<FontVec>> {
    let candidates = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
        r"C:\Windows\Fonts\NotoSansSC-VF.ttf",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "/Library/Fonts/Arial Unicode.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    ];
    for path in candidates {
        if Path::new(path).is_file() {
            if let Ok(bytes) = std::fs::read(path) {
                if let Ok(font) = FontVec::try_from_vec_and_index(bytes, 0) {
                    return Some(Arc::new(font));
                }
            }
        }
    }
    None
}
