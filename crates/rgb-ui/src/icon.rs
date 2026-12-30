/// 32x32 RGBA tray/window icon: dark square with a purple LED.
pub fn rgba_icon() -> (i32, i32, Vec<u8>) {
    let width = 32i32;
    let height = 32i32;
    let mut data = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let idx = ((y * width + x) * 4) as usize;
            let dx = x as f32 - 15.5;
            let dy = y as f32 - 15.5;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist < 10.0 {
                data[idx] = 0xC0;
                data[idx + 1] = 0x60;
                data[idx + 2] = 0xE0;
                data[idx + 3] = 0xFF;
            } else if dist < 13.0 {
                data[idx] = 0x5A;
                data[idx + 1] = 0x23;
                data[idx + 2] = 0x78;
                data[idx + 3] = 0xFF;
            } else {
                data[idx] = 0x1A;
                data[idx + 1] = 0x12;
                data[idx + 2] = 0x24;
                data[idx + 3] = 0xFF;
            }
        }
    }
    (width, height, data)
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
