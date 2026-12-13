//! Terminal QR rendering for login flows.

use mogu::weixin_channels;

use crate::ui;

pub(super) fn print_qr_or_url(url: &str) {
    match render_terminal_qr(url) {
        Ok(art) => {
            println!();
            println!("{art}");
            println!();
        }
        Err(_) => {
            ui::note(format!("open this URL (or encode as QR): {url}"));
        }
    }
}

fn render_terminal_qr(url: &str) -> std::result::Result<String, ()> {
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
    match render_terminal_qr_image(session.qrcode_image()) {
        Ok(art) => {
            println!();
            println!("{art}");
            println!();
        }
        Err(_) => {
            ui::note(format!(
                "terminal cannot render the QR image; open: {}",
                session.qrcode_url()
            ));
        }
    }
}

fn render_terminal_qr_image(image: &[u8]) -> std::result::Result<String, ()> {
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
    fn rejects_non_qr_grid_dimensions() {
        let pixels = vec![0; 40 * 40];
        assert!(render_terminal_qr_luma(&pixels, 40, 40).is_err());
    }
}
