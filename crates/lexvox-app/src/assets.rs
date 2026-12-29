//! 品牌与图标资源单一入口（暂定分工：A 品牌形象、B 应用与托盘图标、C 聆听引导）。
//! 后续定稿替换只需更新此处引用路径，像素图统一使用 NEAREST 采样避免模糊。

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use std::io::Cursor;

const MASCOT_A_PNG: &[u8] = include_bytes!("../../../assets/design/logo/a-mascot-64.png");
const GUIDE_C_PNG: &[u8] = include_bytes!("../../../assets/design/logo/c-headset-64.png");
const TRAY_B_SMALL_PNG: &[u8] = include_bytes!("../../../assets/design/logo/b-small-24.png");

#[cfg(target_os = "macos")]
const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/design/logo/macos/icon-64.png");
#[cfg(not(target_os = "macos"))]
const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/design/logo/windows/icon-64.png");

pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub fn decode_png(bytes: &[u8]) -> RgbaImage {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .expect("内置美术 PNG 资产损坏，无法读取头信息");
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .expect("内置美术 PNG 资产损坏，无法解码帧数据");
    let raw = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => raw
            .chunks_exact(3)
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => raw
            .chunks_exact(2)
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => raw.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        png::ColorType::Indexed => unreachable!("EXPAND 变换后不会输出索引色"),
    };
    RgbaImage {
        width: info.width,
        height: info.height,
        rgba,
    }
}

pub fn app_window_icon() -> egui::IconData {
    let img = decode_png(APP_ICON_PNG);
    egui::IconData {
        rgba: img.rgba,
        width: img.width,
        height: img.height,
    }
}

pub fn tray_icon_rgba() -> RgbaImage {
    decode_png(TRAY_B_SMALL_PNG)
}

pub struct BrandTextures {
    pub mascot_a: TextureHandle,
    pub guide_c: TextureHandle,
}

impl BrandTextures {
    pub fn load(ctx: &egui::Context) -> Self {
        Self {
            mascot_a: load_nearest_texture(ctx, "lexvox-mascot-a", MASCOT_A_PNG),
            guide_c: load_nearest_texture(ctx, "lexvox-guide-c", GUIDE_C_PNG),
        }
    }
}

fn load_nearest_texture(ctx: &egui::Context, name: &str, bytes: &[u8]) -> TextureHandle {
    let img = decode_png(bytes);
    let color =
        ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.rgba);
    ctx.load_texture(name, color, TextureOptions::NEAREST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_png_assets_decode_with_expected_dimensions() {
        let a = decode_png(MASCOT_A_PNG);
        assert_eq!((a.width, a.height), (64, 64));
        assert_eq!(a.rgba.len(), 64 * 64 * 4);

        let c = decode_png(GUIDE_C_PNG);
        assert_eq!((c.width, c.height), (64, 64));
        assert_eq!(c.rgba.len(), 64 * 64 * 4);

        let tray = tray_icon_rgba();
        assert_eq!((tray.width, tray.height), (24, 24));
        assert_eq!(tray.rgba.len(), 24 * 24 * 4);

        let app = app_window_icon();
        assert_eq!((app.width, app.height), (64, 64));
        assert_eq!(app.rgba.len(), 64 * 64 * 4);
    }
}
