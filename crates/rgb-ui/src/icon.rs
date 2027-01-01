/// RGBA app icon: dark square with red, green, and blue bars.
pub fn rgba_icon_sized(size: i32) -> (i32, i32, Vec<u8>) {
    let mut data = vec![0u8; (size * size * 4) as usize];
    let margin = (size as f32 * 0.08).round() as i32;
    for y in 0..size {
        for x in 0..size {
            let idx = ((y * size + x) * 4) as usize;
            if x < margin || y < margin || x >= size - margin || y >= size - margin {
                continue;
            }
            let nx = x as f32 / size as f32;
            let ny = y as f32 / size as f32;
            let color = if (0.22..0.38).contains(&nx) && (0.22..0.78).contains(&ny) {
                [0xE0, 0x3A, 0x3A, 0xFF]
            } else if (0.42..0.58).contains(&nx) && (0.22..0.78).contains(&ny) {
                [0x3A, 0xC0, 0x5A, 0xFF]
            } else if (0.62..0.78).contains(&nx) && (0.22..0.78).contains(&ny) {
                [0x3A, 0x6A, 0xE0, 0xFF]
            } else {
                [0x16, 0x12, 0x22, 0xFF]
            };
            data[idx..idx + 4].copy_from_slice(&color);
        }
    }
    (size, size, data)
}

pub fn rgba_icon() -> (i32, i32, Vec<u8>) {
    rgba_icon_sized(32)
}

pub fn argb_icon() -> ksni::Icon {
    let (width, height, rgba) = rgba_icon();
    let mut data = Vec::with_capacity(rgba.len());
    for pixel in rgba.as_chunks::<4>().0 {
        data.push(pixel[3]);
        data.push(pixel[0]);
        data.push(pixel[1]);
        data.push(pixel[2]);
    }
    ksni::Icon {
        width,
        height,
        data,
    }
}
