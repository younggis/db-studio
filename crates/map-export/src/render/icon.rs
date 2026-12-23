use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use image::imageops::FilterType;
use resvg::usvg::{self, fontdb};
use tiny_skia::{Pixmap, PremultipliedColorU8, Transform};

use crate::font::svg_fontdb;

pub struct IconCache {
    cache: HashMap<(String, u32), Option<Arc<Pixmap>>>,
    force_embedded_font: bool,
    fontdb: Option<Arc<fontdb::Database>>,
    pub warnings: Vec<String>,
}

impl IconCache {
    pub fn new(force_embedded_font: bool) -> Self {
        Self {
            cache: HashMap::new(),
            force_embedded_font,
            fontdb: None,
            warnings: Vec::new(),
        }
    }

    pub fn get_or_load(&mut self, icon_path: &str, target_size_px: u32) -> Option<Arc<Pixmap>> {
        let size = target_size_px.clamp(2, 2048);
        let key = (icon_path.to_string(), size);
        if let Some(entry) = self.cache.get(&key) {
            return entry.clone();
        }

        let loaded = match load_icon_pixmap(
            Path::new(icon_path),
            size,
            &mut self.fontdb,
            self.force_embedded_font,
        ) {
            Ok(pm) => Some(Arc::new(pm)),
            Err(msg) => {
                self.warnings.push(format!(
                    "自定义图标「{icon_path}」加载失败（已降级为内置圆点）：{msg}"
                ));
                None
            }
        };
        self.cache.insert(key, loaded.clone());
        loaded
    }
}

fn load_icon_pixmap(
    path: &Path,
    target_size: u32,
    fontdb_slot: &mut Option<Arc<fontdb::Database>>,
    force_embedded_font: bool,
) -> Result<Pixmap, String> {
    if !path.is_file() {
        return Err("文件不存在".to_string());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("读取失败: {e}"))?;
    let is_svg = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("svg"))
        .unwrap_or(false)
        || bytes
            .iter()
            .copied()
            .skip_while(|b| b.is_ascii_whitespace())
            .take(4)
            .collect::<Vec<u8>>()
            .eq_ignore_ascii_case(b"<svg");

    if is_svg {
        let db = if svg_contains_text_elements(&bytes) {
            fontdb_slot
                .get_or_insert_with(|| svg_fontdb(force_embedded_font))
                .clone()
        } else {
            Arc::new(fontdb::Database::new())
        };
        let mut opt = usvg::Options::default();
        opt.resources_dir = path.parent().map(Path::to_path_buf);
        opt.fontdb = db;
        let tree = usvg::Tree::from_data(&bytes, &opt)
            .map_err(|e| format!("SVG 解析失败: {e}"))?;
        let svg_size = tree.size();
        let sw = svg_size.width().max(1e-3);
        let sh = svg_size.height().max(1e-3);
        let scale = (target_size as f32) / sw.max(sh);
        let draw_w = sw * scale;
        let draw_h = sh * scale;
        let tx = ((target_size as f32) - draw_w) * 0.5;
        let ty = ((target_size as f32) - draw_h) * 0.5;

        let mut pixmap = Pixmap::new(target_size, target_size)
            .ok_or_else(|| "分配 SVG 图标 Pixmap 失败".to_string())?;
        let xform = Transform::from_scale(scale, scale).post_translate(tx, ty);
        resvg::render(&tree, xform, &mut pixmap.as_mut());
        Ok(pixmap)
    } else {
        let img = image::load_from_memory(&bytes)
            .map_err(|e| format!("PNG/位图解码失败: {e}"))?;
        let resized = img.resize(target_size, target_size, FilterType::Lanczos3);
        let rgba = resized.to_rgba8();
        let rw = rgba.width();
        let rh = rgba.height();

        let mut pixmap = Pixmap::new(target_size, target_size)
            .ok_or_else(|| "分配位图图标 Pixmap 失败".to_string())?;
        let ox = ((target_size.saturating_sub(rw)) / 2) as usize;
        let oy = ((target_size.saturating_sub(rh)) / 2) as usize;
        let stride = target_size as usize;
        let dst = pixmap.pixels_mut();
        for y in 0..(rh as usize) {
            for x in 0..(rw as usize) {
                let p = rgba.get_pixel(x as u32, y as u32).0;
                let a = p[3];
                let pm = if a == 255 {
                    PremultipliedColorU8::from_rgba(p[0], p[1], p[2], 255)
                } else if a == 0 {
                    Some(PremultipliedColorU8::TRANSPARENT)
                } else {
                    let af = a as f32 / 255.0;
                    let r = ((p[0] as f32 * af).round() as u8).min(a);
                    let g = ((p[1] as f32 * af).round() as u8).min(a);
                    let b = ((p[2] as f32 * af).round() as u8).min(a);
                    PremultipliedColorU8::from_rgba(r, g, b, a)
                };
                if let Some(c) = pm {
                    dst[(oy + y) * stride + (ox + x)] = c;
                }
            }
        }
        Ok(pixmap)
    }
}

fn svg_contains_text_elements(bytes: &[u8]) -> bool {
    bytes.windows(5).any(|w| w.eq_ignore_ascii_case(b"<text"))
        || bytes.windows(6).any(|w| w.eq_ignore_ascii_case(b"<tspan"))
}
