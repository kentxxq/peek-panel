use std::io::Cursor;
use std::path::PathBuf;

const DEV_BADGE_BG: [u8; 4] = [245, 158, 11, 255]; // #F59E0B
const DEV_BADGE_FG: [u8; 4] = [17, 24, 39, 255]; // #111827
const GLYPH_D: [u8; 5] = [0b110, 0b101, 0b101, 0b101, 0b110];
const GLYPH_E: [u8; 5] = [0b111, 0b100, 0b110, 0b100, 0b111];
const GLYPH_V: [u8; 5] = [0b101, 0b101, 0b101, 0b101, 0b010];
const GLYPHS: [[u8; 5]; 3] = [GLYPH_D, GLYPH_E, GLYPH_V];

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    // 仅在 Windows 目标平台编译并嵌入主应用图标资源（ID = 1，对应 MAKEINTRESOURCEW(1)）
    // 构建脚本运行在宿主平台，使用 Cargo 提供的目标平台环境变量判断，兼容跨平台编译
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let is_dev = std::env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some();
        let icon_path = if is_dev {
            let source = std::fs::read("assets/icon.ico")
                .unwrap_or_else(|err| panic!("读取 assets/icon.ico 失败: {err}"));
            let dev_icon = build_dev_icon(&source)
                .unwrap_or_else(|err| panic!("生成开发版 DEV 图标失败: {err}"));
            let out_dir = PathBuf::from(
                std::env::var("OUT_DIR").expect("未设置 OUT_DIR 构建环境变量"),
            );
            let path = out_dir.join("icon-dev.ico");
            std::fs::write(&path, &dev_icon)
                .unwrap_or_else(|err| panic!("写入开发版图标失败: {err}"));
            path
        } else {
            PathBuf::from("assets/icon.ico")
        };

        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id(&icon_path.to_string_lossy(), "1");
        if let Err(err) = res.compile() {
            panic!("编译 Windows 图标资源失败: {err}");
        }
    }
}

/// 为 ICO 内所有 PNG 帧绘制右下角橙色 DEV 像素角标并重新打包为标准 ICO
fn build_dev_icon(ico: &[u8]) -> Result<Vec<u8>, String> {
    if ico.len() < 6 {
        return Err("ICO 文件头长度不足".to_string());
    }
    let reserved = read_u16_le(ico, 0)?;
    let kind = read_u16_le(ico, 2)?;
    let count = read_u16_le(ico, 4)? as usize;
    if reserved != 0 || kind != 1 {
        return Err("ICO 文件头不是有效的图标类型".to_string());
    }
    let dir_len = 6 + count * 16;
    if ico.len() < dir_len {
        return Err("ICO 目录项长度不足".to_string());
    }

    let mut frames: Vec<(u32, u32, Vec<u8>)> = Vec::with_capacity(count);
    for index in 0..count {
        let entry = 6 + index * 16;
        let size = read_u32_le(ico, entry + 8)? as usize;
        let offset = read_u32_le(ico, entry + 12)? as usize;
        let end = offset
            .checked_add(size)
            .ok_or_else(|| "ICO 帧偏移溢出".to_string())?;
        if offset < dir_len || end > ico.len() {
            return Err("ICO 帧数据超出文件范围".to_string());
        }
        let (width, height, mut rgba) = decode_png_to_rgba(&ico[offset..end])?;
        draw_dev_badge(width, height, &mut rgba);
        let encoded = encode_rgba_png(width, height, &rgba)?;
        frames.push((width, height, encoded));
    }

    let mut output = Vec::new();
    output.extend_from_slice(&0_u16.to_le_bytes());
    output.extend_from_slice(&1_u16.to_le_bytes());
    output.extend_from_slice(&(frames.len() as u16).to_le_bytes());
    let mut data_offset = 6 + frames.len() * 16;
    for (width, height, payload) in &frames {
        let width_byte = if *width >= 256 { 0 } else { *width as u8 };
        let height_byte = if *height >= 256 { 0 } else { *height as u8 };
        output.push(width_byte);
        output.push(height_byte);
        output.push(0); // 调色板颜色数
        output.push(0); // 保留字节
        output.extend_from_slice(&1_u16.to_le_bytes()); // 色彩平面数
        output.extend_from_slice(&32_u16.to_le_bytes()); // 位深
        output.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        output.extend_from_slice(&(data_offset as u32).to_le_bytes());
        data_offset += payload.len();
    }
    for (_, _, payload) in &frames {
        output.extend_from_slice(payload);
    }
    Ok(output)
}

/// 解码 PNG 帧并统一转换为 RGBA8 像素数组
fn decode_png_to_rgba(data: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|err| format!("解析 PNG 头失败: {err}"))?;
    let buffer_size = reader
        .output_buffer_size()
        .ok_or_else(|| "PNG 输出缓冲区超出限制".to_string())?;
    let mut raw = vec![0_u8; buffer_size];
    let info = reader
        .next_frame(&mut raw)
        .map_err(|err| format!("解码 PNG 帧失败: {err}"))?;
    if info.bit_depth != png::BitDepth::Eight {
        return Err(format!("不支持的 PNG 位深: {:?}", info.bit_depth));
    }
    let bytes = &raw[..info.buffer_size()];
    let width = info.width;
    let height = info.height;
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| "PNG 尺寸溢出".to_string())?;
    let mut rgba = Vec::with_capacity(pixels * 4);

    match info.color_type {
        png::ColorType::Rgba => {
            if bytes.len() < pixels * 4 {
                return Err("RGBA 帧数据长度不足".to_string());
            }
            rgba.extend_from_slice(&bytes[..pixels * 4]);
        }
        png::ColorType::Rgb => {
            if bytes.len() < pixels * 3 {
                return Err("RGB 帧数据长度不足".to_string());
            }
            for chunk in bytes[..pixels * 3].as_chunks::<3>().0 {
                rgba.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
        }
        png::ColorType::Grayscale => {
            if bytes.len() < pixels {
                return Err("灰度帧数据长度不足".to_string());
            }
            for &gray in &bytes[..pixels] {
                rgba.extend_from_slice(&[gray, gray, gray, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            if bytes.len() < pixels * 2 {
                return Err("灰度透明帧数据长度不足".to_string());
            }
            for chunk in bytes[..pixels * 2].as_chunks::<2>().0 {
                let gray = chunk[0];
                rgba.extend_from_slice(&[gray, gray, gray, chunk[1]]);
            }
        }
        png::ColorType::Indexed => {
            return Err("PNG 索引色未成功展开为 RGBA".to_string());
        }
    }

    Ok((width, height, rgba))
}

/// 参照 KView `dev_icon` 算法在帧右下角绘制橙色 DEV 像素角标
fn draw_dev_badge(width: u32, height: u32, rgba: &mut [u8]) {
    let scale = (width.min(height) / 16).max(1);
    let badge_width = 13 * scale;
    let badge_height = 7 * scale;
    let left = width.saturating_sub(badge_width);
    let top = height.saturating_sub(badge_height);

    let row_stride = width as usize * 4;
    let mut set_pixel = |x: u32, y: u32, color: [u8; 4]| {
        if x >= width || y >= height {
            return;
        }
        let index = y as usize * row_stride + x as usize * 4;
        if index + 4 <= rgba.len() {
            rgba[index..index + 4].copy_from_slice(&color);
        }
    };

    for y in top..top + badge_height {
        for x in left..left + badge_width {
            set_pixel(x, y, DEV_BADGE_BG);
        }
    }

    for (letter, glyph) in GLYPHS.iter().enumerate() {
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..3_u32 {
                if (bits >> (2 - col)) & 1 == 0 {
                    continue;
                }
                let px_x = left + (1 + letter as u32 * 4 + col) * scale;
                let px_y = top + (1 + row as u32) * scale;
                for dy in 0..scale {
                    for dx in 0..scale {
                        set_pixel(px_x + dx, px_y + dy, DEV_BADGE_FG);
                    }
                }
            }
        }
    }
}

/// 将 RGBA8 像素重新编码为标准 PNG
fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut output, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|err| format!("写入 PNG 头失败: {err}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|err| format!("写入 PNG 像素数据失败: {err}"))?;
        writer
            .finish()
            .map_err(|err| format!("完成 PNG 编码失败: {err}"))?;
    }
    Ok(output)
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| "读取 ICO 字段偏移溢出".to_string())?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| "读取 ICO 字段越界".to_string())?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| "读取 ICO 字段偏移溢出".to_string())?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| "读取 ICO 字段越界".to_string())?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}
