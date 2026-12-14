//! Минимальный PNG без крейтов.
//!
//! Терминалы с протоколом inline-картинок принимают картинки файлами
//! (PNG, JPEG…), а не сырые пиксели. IDAT — zlib-поток энкодера `deflate`
//! (LZ77 + фиксированный Хаффман): тот же, что картинки graphics protocol
//! посылают с `o=z`.

use crate::deflate::zlib;

/// PNG из пикселей RGBA, построчно: фильтр каждой строки — без фильтрации
pub(crate) fn encode(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut out = Vec::with_capacity(rgba.len() + 64);
    out.extend_from_slice(&SIGNATURE);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    // глубина 8, RGBA, сжатие и фильтры — по умолчанию, без чередования
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    // IDAT: zlib-поток поверх строк с байтом фильтра
    let mut raw = Vec::with_capacity(h as usize * (1 + w as usize * 4));
    let stride = w as usize * 4;
    for y in 0..h as usize {
        raw.push(0);
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }
    chunk(&mut out, b"IDAT", &zlib(&raw));
    chunk(&mut out, b"IEND", &[]);
    out
}

/// блок PNG: длина, тип, данные, контрольная сумма
fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = crc32_init();
    crc = crc32_update(crc, kind);
    crc = crc32_update(crc, data);
    out.extend_from_slice(&crc32_finish(crc).to_be_bytes());
}

fn crc32_init() -> u32 {
    0xffff_ffff
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *slot = c;
        }
        t
    });
    for &b in data {
        crc = t[((crc ^ u32::from(b)) & 0xff) as usize] ^ (crc >> 8);
    }
    crc
}

fn crc32_finish(crc: u32) -> u32 {
    crc ^ 0xffff_ffff
}

/// base64 без крейтов
pub(crate) fn base64(data: &[u8]) -> String {
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).map_or(0, |&v| u32::from(v));
        let b2 = chunk.get(2).map_or(0, |&v| u32::from(v));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod base64_tests {
    use super::base64;

    /// известные векторы и хвосты неполных троек
    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deflate::adler32;

    /// контрольные суммы по известным векторам
    #[test]
    fn checksums_match_known_vectors() {
        let crc = crc32_finish(crc32_update(crc32_init(), b"123456789"));
        assert_eq!(crc, 0xcbf4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    }

    /// структура файла: подпись, чанки с правильными суммами, размеры в IHDR
    #[test]
    fn png_structure_is_valid() {
        // 2×2 пикселя: полупрозрачный белый и прозрачный
        let rgba = [
            255u8, 255, 255, 128, 0, 0, 0, 0, 0, 0, 0, 0, 10, 20, 30, 255,
        ];
        let png = encode(2, 2, &rgba);
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        // IHDR: ширина и высота
        assert_eq!(&png[16..20], &2u32.to_be_bytes());
        assert_eq!(&png[20..24], &2u32.to_be_bytes());
        // IDAT: 4 байта длины и 4 типа уже пропущены срезом, 4 байта CRC
        // чанка и 12 байт IEND — отрезаны с конца — дальше сам zlib
        let idat = &png[8 + 25 + 8..png.len() - 16];
        assert_eq!(&idat[..2], &[0x78, 0x01]);
        // сырые строки: фильтр 0 + пиксели
        let raw: Vec<u8> = rgba
            .chunks(8)
            .flat_map(|row| std::iter::once(0u8).chain(row.iter().copied()))
            .collect();
        // адлер в конце потока соответствует данным (содержимое потока
        // проверяется разложением у эталонного zlib — тест в `deflate`)
        let adler = u32::from_be_bytes(idat[idat.len() - 4..].try_into().unwrap());
        assert_eq!(adler32(&raw), adler);
    }

    /// пустая картинка даёт корректный (пустой) файл
    #[test]
    fn empty_png_is_well_formed() {
        let png = encode(1, 1, &[0, 0, 0, 0]);
        assert!(png.len() > 50);
        assert_eq!(u32::from_be_bytes(png[8..12].try_into().unwrap()), 13); // IHDR
    }
}
