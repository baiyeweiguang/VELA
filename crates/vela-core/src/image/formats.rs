//! Validate image containers without allocating or decompressing pixels.
use crate::{Error, Result};
type Dimensions = (u32, u32);

fn u32be(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}
fn u32le(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}
fn u16be(bytes: &[u8]) -> u16 {
    u16::from_be_bytes(bytes[..2].try_into().unwrap())
}
fn u16le(bytes: &[u8]) -> u16 {
    u16::from_le_bytes(bytes[..2].try_into().unwrap())
}
fn u24(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0])
}

fn png(mut data: &[u8]) -> Option<Dimensions> {
    let mut dimensions = None;
    let mut color = 0;
    let mut pixels = None;
    let (mut palette, mut idat) = (false, false);
    while data.len() >= 12 {
        let len = u32be(data) as usize;
        if len > data.len() - 12 {
            return None;
        }
        let kind = &data[4..8];
        let chunk = &data[8..8 + len];
        if crc32fast::hash(&data[4..8 + len]) != u32be(&data[8 + len..]) {
            return None;
        }
        if dimensions.is_none() {
            if kind != b"IHDR" || len != 13 {
                return None;
            }
            dimensions = Some((u32be(chunk), u32be(&chunk[4..])));
            color = chunk[9];
            let depths: &[u8] = match color {
                0 => &[1, 2, 4, 8, 16],
                2 | 4 | 6 => &[8, 16],
                3 => &[1, 2, 4, 8],
                _ => return None,
            };
            if !depths.contains(&chunk[8]) || chunk[10] != 0 || chunk[11] != 0 || chunk[12] > 1 {
                return None;
            }
        } else {
            match kind {
                b"PLTE" => {
                    if palette
                        || pixels.is_some()
                        || matches!(color, 0 | 4)
                        || !(1..=768).contains(&len)
                        || len % 3 != 0
                    {
                        return None;
                    }
                    palette = true;
                }
                b"IDAT" => {
                    if color == 3 && !palette || pixels.is_some() && !idat {
                        return None;
                    }
                    pixels = Some(pixels.unwrap_or(0usize) + len);
                }
                b"IEND" => {
                    return if pixels.unwrap_or(0) > 0 && len == 0 && data.len() == 12 {
                        dimensions
                    } else {
                        None
                    }
                }
                _ if !kind.iter().all(u8::is_ascii_alphabetic) || kind[0] & 32 == 0 => return None,
                _ => {}
            }
        }
        idat = kind == b"IDAT";
        data = &data[len + 12..];
    }
    None
}

fn jpeg(mut data: &[u8]) -> Option<Dimensions> {
    let mut dimensions = None;
    let mut scanned = false;
    while data.len() >= 2 && data[0] == 255 {
        while data.len() > 1 && data[1] == 255 {
            data = &data[1..];
        }
        let marker = *data.get(1)?;
        data = &data[2..];
        if marker == 0xd9 {
            return if scanned && data.is_empty() {
                dimensions
            } else {
                None
            };
        }
        if marker < 0xc0 || (0xd0..=0xd8).contains(&marker) || data.len() < 2 {
            return None;
        }
        let len = usize::from(u16be(data));
        if len < 2 || len > data.len() {
            return None;
        }
        if marker <= 0xcf && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            if dimensions.is_some() || len < 11 || len != 8 + 3 * usize::from(data[7]) {
                return None;
            }
            dimensions = Some((u16be(&data[5..]) as u32, u16be(&data[3..]) as u32));
        }
        if marker == 0xda {
            if dimensions.is_none() || len < 8 || len != 6 + 2 * usize::from(data[2]) {
                return None;
            }
            // FF 00 and restart markers can occur inside an entropy scan.
            let next = data[len..]
                .windows(2)
                .position(|p| p[0] == 255 && !matches!(p[1], 0 | 0xd0..=0xd7))?;
            if next == 0 {
                return None;
            }
            scanned = true;
            data = &data[len + next..];
        } else {
            data = &data[len..];
        }
    }
    None
}

fn webp(mut data: &[u8], frame: bool) -> Option<Dimensions> {
    let mut canvas = None;
    let mut dimensions = None;
    let (mut animated, mut anim_header) = (false, false);
    let mut first = true;
    while data.len() >= 8 {
        let kind = &data[..4];
        let len = u32le(&data[4..]) as usize;
        if len > data.len() - 8 || len + len % 2 > data.len() - 8 {
            return None;
        }
        let chunk = &data[8..8 + len];
        match kind {
            b"VP8X" => {
                if frame || !first || len != 10 {
                    return None;
                }
                canvas = Some((u24(&chunk[4..]) + 1, u24(&chunk[7..]) + 1));
                animated = chunk[0] & 2 != 0;
            }
            b"ANIM" => {
                if !animated || len != 6 {
                    return None;
                }
                anim_header = true;
            }
            b"ANMF" => {
                if !anim_header || len < 16 {
                    return None;
                }
                let (cw, ch) = canvas?;
                let (w, h) = (u24(&chunk[6..]) + 1, u24(&chunk[9..]) + 1);
                if u24(chunk) * 2 + w > cw
                    || u24(&chunk[3..]) * 2 + h > ch
                    || webp(&chunk[16..], true) != Some((w, h))
                {
                    return None;
                }
                dimensions = canvas;
            }
            b"VP8 " | b"VP8L" => {
                if animated || dimensions.is_some() {
                    return None;
                }
                if kind == b"VP8 " {
                    if len <= 10 || chunk[0] & 1 != 0 || &chunk[3..6] != b"\x9d\x01\x2a" {
                        return None;
                    }
                    dimensions = Some((
                        u16le(&chunk[6..]) as u32 & 0x3fff,
                        u16le(&chunk[8..]) as u32 & 0x3fff,
                    ));
                } else {
                    if len <= 5 || chunk[0] != 0x2f || chunk[4] & 0xe0 != 0 {
                        return None;
                    }
                    let bits = u32le(&chunk[1..]);
                    dimensions = Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1));
                }
            }
            _ => {}
        }
        first = false;
        data = &data[8 + len + len % 2..];
    }
    if data.is_empty() && (canvas.is_none() || dimensions == canvas) {
        dimensions
    } else {
        None
    }
}

pub fn identify(data: &[u8], at: usize) -> Result<(&'static str, u32, u32)> {
    let (kind, size) = if let Some(body) = data.strip_prefix(b"\x89PNG\r\n\x1a\n") {
        ("png", png(body))
    } else if let Some(body) = data.strip_prefix(b"\xff\xd8") {
        ("jpeg", jpeg(body))
    } else if data.len() >= 12
        && data.starts_with(b"RIFF")
        && &data[8..12] == b"WEBP"
        && u32le(&data[4..]) as usize == data.len() - 8
    {
        ("webp", webp(&data[12..], false))
    } else {
        return Err(Error::new(
            at,
            "E_IMAGE_FORMAT",
            "Expected a PNG, JPEG or WebP image",
        ));
    };
    let (w, h) = size.filter(|&(w, h)| w > 0 && h > 0).ok_or_else(|| {
        Error::new(
            at,
            "E_IMAGE_FORMAT",
            format!("Invalid or truncated {} image", kind.to_uppercase()),
        )
    })?;
    if u64::from(w) * u64::from(h) > 100_000_000 {
        return Err(Error::new(
            at,
            "E_IMAGE_FORMAT",
            "Image exceeds 100,000,000 pixels",
        ));
    }
    Ok((kind, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};

    #[test]
    fn reject_truncated_or_corrupt_containers() {
        let png=STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
        let webp = STANDARD
            .decode("UklGRhwAAABXRUJQVlA4TA8AAAAvAkAAAAcQVYn+ByKi/wEA")
            .unwrap();
        assert_eq!(identify(&png, 0).unwrap(), ("png", 1, 1));
        assert_eq!(identify(&webp, 0).unwrap(), ("webp", 3, 2));
        for data in [&png, &webp] {
            for cut in 0..data.len() {
                assert_eq!(
                    identify(&data[..cut], 2).unwrap_err().code,
                    "E_IMAGE_FORMAT"
                );
            }
        }
        let mut corrupt = png;
        corrupt[21] ^= 1;
        assert!(identify(&corrupt, 0).is_err());
        assert!(identify(b"\xff\xd8\xff\xd9", 0).is_err());
    }
}
