//! Terminal QR rendering for login flows (URL, JPEG, and PNG payloads).

use mogu::{QrPayload, weixin_channels};

use crate::ui;

pub(super) fn print_qr_payload(payload: &QrPayload, fallback_url: Option<&str>) {
    let rendered = match payload {
        QrPayload::Url(url) => render_terminal_qr(url),
        QrPayload::Jpeg(bytes) => render_terminal_qr_jpeg(bytes),
        QrPayload::Png(bytes) => render_terminal_qr_png(bytes),
    };
    match rendered {
        Ok(art) => {
            println!();
            println!("{art}");
            println!();
        }
        Err(_) => {
            if let Some(url) = fallback_url.or(match payload {
                QrPayload::Url(url) => Some(url.as_str()),
                _ => None,
            }) {
                ui::note(format!("終端機無法繪製二維碼，請直接開啟連結：{url}"));
            } else {
                ui::note("終端機無法繪製二維碼圖片");
            }
        }
    }
}

pub(super) fn print_qr_or_url(url: &str) {
    print_qr_payload(&QrPayload::Url(url.to_owned()), Some(url));
}

pub(super) fn render_terminal_qr(url: &str) -> std::result::Result<String, ()> {
    use qrcode::QrCode;
    use qrcode::render::unicode::Dense1x2;

    let code = QrCode::new(url.as_bytes()).map_err(|_| ())?;
    Ok(code
        .render::<Dense1x2>()
        .dark_color(Dense1x2::Dark)
        .light_color(Dense1x2::Light)
        .build())
}

pub(super) fn print_yuanbao_qr(session: &weixin_channels::QrLoginSession) {
    print_qr_payload(
        &QrPayload::Jpeg(session.qrcode_image().to_vec()),
        Some(session.qrcode_url().as_str()),
    );
}

fn render_terminal_qr_jpeg(image: &[u8]) -> std::result::Result<String, ()> {
    use jpeg_decoder::{Decoder, PixelFormat};
    use std::io::Cursor;

    const MAX_QR_IMAGE_DIMENSION: usize = 4_096;

    let mut decoder = Decoder::new(Cursor::new(image));
    decoder.read_info().map_err(|_| ())?;
    let info = decoder.info().ok_or(())?;
    let width = usize::from(info.width);
    let height = usize::from(info.height);
    if width == 0
        || height == 0
        || width > MAX_QR_IMAGE_DIMENSION
        || height > MAX_QR_IMAGE_DIMENSION
    {
        return Err(());
    }
    let mut pixels = decoder.decode().map_err(|_| ())?;
    let luma = match info.pixel_format {
        PixelFormat::L8 => pixels,
        PixelFormat::RGB24 => {
            let pixel_count = width.checked_mul(height).ok_or(())?;
            if pixels.len() != pixel_count.checked_mul(3).ok_or(())? {
                return Err(());
            }
            for index in 0..pixel_count {
                let offset = index * 3;
                let value = u32::from(pixels[offset]) * 299
                    + u32::from(pixels[offset + 1]) * 587
                    + u32::from(pixels[offset + 2]) * 114;
                pixels[index] =
                    u8::try_from(value / 1000).expect("RGB-to-luma conversion stays within u8");
            }
            pixels.truncate(pixel_count);
            pixels
        }
        _ => return Err(()),
    };
    render_terminal_qr_luma(&luma, width, height)
}

fn render_terminal_qr_png(image: &[u8]) -> std::result::Result<String, ()> {
    use png::{ColorType, Decoder, Transformations};
    use std::io::Cursor;

    const MAX_QR_IMAGE_DIMENSION: usize = 4_096;

    let mut decoder = Decoder::new(Cursor::new(image));
    decoder.set_transformations(Transformations::EXPAND | Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|_| ())?;
    let info = reader.info();
    let width = usize::try_from(info.width).map_err(|_| ())?;
    let height = usize::try_from(info.height).map_err(|_| ())?;
    if width == 0
        || height == 0
        || width > MAX_QR_IMAGE_DIMENSION
        || height > MAX_QR_IMAGE_DIMENSION
    {
        return Err(());
    }
    let buffer_size = reader.output_buffer_size();
    if buffer_size > MAX_QR_IMAGE_DIMENSION * MAX_QR_IMAGE_DIMENSION * 4 {
        return Err(());
    }
    let mut buf = vec![0u8; buffer_size];
    let frame = reader.next_frame(&mut buf).map_err(|_| ())?;
    let bytes = &buf[..frame.buffer_size()];
    let pixel_count = width.checked_mul(height).ok_or(())?;

    let luma = match frame.color_type {
        ColorType::Grayscale => {
            if bytes.len() != pixel_count {
                return Err(());
            }
            bytes.to_vec()
        }
        ColorType::GrayscaleAlpha => {
            if bytes.len() != pixel_count.checked_mul(2).ok_or(())? {
                return Err(());
            }
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|px| alpha_blend_on_white(px[0], px[1]))
                .collect()
        }
        ColorType::Rgb => {
            if bytes.len() != pixel_count.checked_mul(3).ok_or(())? {
                return Err(());
            }
            bytes
                .as_chunks::<3>()
                .0
                .iter()
                .map(|px| rgb_to_luma(px[0], px[1], px[2]))
                .collect()
        }
        ColorType::Rgba => {
            if bytes.len() != pixel_count.checked_mul(4).ok_or(())? {
                return Err(());
            }
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|px| alpha_blend_on_white(rgb_to_luma(px[0], px[1], px[2]), px[3]))
                .collect()
        }
        ColorType::Indexed => return Err(()),
    };
    render_terminal_qr_luma(&luma, width, height)
}

fn rgb_to_luma(r: u8, g: u8, b: u8) -> u8 {
    let value = u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114;
    u8::try_from(value / 1000).expect("RGB-to-luma stays in u8")
}

fn alpha_blend_on_white(luma: u8, alpha: u8) -> u8 {
    let a = u32::from(alpha);
    let blended = (u32::from(luma) * a + 255 * (255 - a)) / 255;
    u8::try_from(blended).expect("alpha-blended luma stays in u8")
}

fn render_terminal_qr_luma(
    pixels: &[u8],
    width: usize,
    height: usize,
) -> std::result::Result<String, ()> {
    const DARK_THRESHOLD: u8 = 128;

    if width == 0 || width != height || pixels.len() != width.checked_mul(height).ok_or(())? {
        return Err(());
    }

    let mut min_x = width;
    let mut min_y = height;
    for (index, value) in pixels.iter().enumerate() {
        if *value < DARK_THRESHOLD {
            min_x = min_x.min(index % width);
            min_y = min_y.min(index / width);
        }
    }
    if min_x == width || min_y == height {
        return Err(());
    }

    let row = &pixels[min_y * width..(min_y + 1) * width];
    let mut runs = Vec::new();
    let mut current_dark = row[0] < DARK_THRESHOLD;
    let mut current_len = 1usize;
    for value in &row[1..] {
        let dark = *value < DARK_THRESHOLD;
        if dark == current_dark {
            current_len += 1;
        } else {
            runs.push(current_len);
            current_dark = dark;
            current_len = 1;
        }
    }
    runs.push(current_len);

    let module_size = runs
        .into_iter()
        .filter(|length| *length >= 2)
        .reduce(greatest_common_divisor)
        .filter(|size| *size >= 2 && width.is_multiple_of(*size))
        .ok_or(())?;
    let modules = width / module_size;
    let quiet_modules = (min_x / module_size).min(min_y / module_size);
    let code_modules = modules
        .checked_sub(quiet_modules.checked_mul(2).ok_or(())?)
        .ok_or(())?;
    if !(21..=177).contains(&code_modules) || (code_modules - 21) % 4 != 0 {
        return Err(());
    }

    let matrix_len = modules.checked_mul(modules).ok_or(())?;
    let mut matrix = vec![false; matrix_len];
    let cell_area = module_size.checked_mul(module_size).ok_or(())?;
    for cell_y in 0..modules {
        for cell_x in 0..modules {
            let mut dark_pixels = 0usize;
            for y in cell_y * module_size..(cell_y + 1) * module_size {
                for x in cell_x * module_size..(cell_x + 1) * module_size {
                    dark_pixels += usize::from(pixels[y * width + x] < DARK_THRESHOLD);
                }
            }
            matrix[cell_y * modules + cell_x] = dark_pixels * 2 >= cell_area;
        }
    }

    let mut art = String::with_capacity(matrix_len.saturating_mul(3).saturating_add(modules / 2));
    for y in (0..modules).step_by(2) {
        for x in 0..modules {
            let top = matrix[y * modules + x];
            let bottom = y + 1 < modules && matrix[(y + 1) * modules + x];
            art.push(match (top, bottom) {
                (false, false) => ' ',
                (true, false) => '▀',
                (false, true) => '▄',
                (true, true) => '█',
            });
        }
        if y + 2 < modules {
            art.push('\n');
        }
    }
    Ok(art)
}

fn greatest_common_divisor(mut left: usize, mut right: usize) -> usize {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_sampled_qr_grid() {
        let module_size = 2;
        let modules = 47;
        let width = module_size * modules;
        let mut pixels = vec![255; width * width];
        for module_y in 3..44 {
            for module_x in 3..44 {
                for y in module_y * module_size..(module_y + 1) * module_size {
                    for x in module_x * module_size..(module_x + 1) * module_size {
                        pixels[y * width + x] = 0;
                    }
                }
            }
        }

        let art = render_terminal_qr_luma(&pixels, width, width).unwrap();
        assert_eq!(art.lines().count(), 24);
        assert!(art.contains('█'));
    }

    #[test]
    fn renders_png_qr_image() {
        let module_size = 2u32;
        let modules = 29u32;
        let width = module_size * modules;
        let mut pixels = vec![255u8; (width * width) as usize];
        for my in 2..27 {
            for mx in 2..27 {
                for y in my * module_size..(my + 1) * module_size {
                    for x in mx * module_size..(mx + 1) * module_size {
                        pixels[(y * width + x) as usize] = 0;
                    }
                }
            }
        }
        let mut encoded = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut encoded, width, width);
            encoder.set_color(png::ColorType::Grayscale);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&pixels).unwrap();
        }
        let art = render_terminal_qr_png(&encoded).unwrap();
        assert!(art.contains('█'));
    }

    #[test]
    fn rejects_non_qr_grid_dimensions() {
        let pixels = vec![0; 40 * 40];
        assert!(render_terminal_qr_luma(&pixels, 40, 40).is_err());
    }
}
