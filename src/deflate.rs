//! Deflate без крейтов: LZ77 + фиксированный Хаффман (RFC 1951) в обёртке
//! zlib (RFC 1950).
//!
//! Сырые пиксели картинок по graphics protocol — мегабайты base64 на схему;
//! протокол принимает их сжатыми (`o=z`), а PNG (OSC 1337) несёт тот же
//! поток внутри IDAT. Сжатие честное: жадный LZ77 по хеш-цепочкам и коды
//! фиксированного Хаффмана — таблицы кодов не передаются, поток короче и
//! без блоков метаданных. Канва картинки — сплошные повторы фона, поэтому
//! даже жадного сопоставления хватает на порядок.

/// окно LZ77 по спецификации: расстояние не дальше 32768
const WINDOW: usize = 32768;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
/// предельная длина цепочки: качество против скорости
const MAX_CHAIN: usize = 64;
/// совпадение длинее этого — не ищется лучше: на сплошном фоне цепочки
/// одинаковых хешей иначе сжирают минуты отладочной сборки
const NICE_LEN: usize = 128;
const HASH_BITS: usize = 15;
const HASH_SIZE: usize = 1 << HASH_BITS;
/// пустая ячейка таблицы хешей
const EMPTY: u32 = u32::MAX;

/// zlib-поток: заголовок, deflate и контрольная сумма Адлера
pub(crate) fn zlib(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 8 + 64);
    // CMF=0x78 (deflate, окно 32К), FLG=0x01: сумма (CMF*256+FLG) % 31 == 0
    out.extend_from_slice(&[0x78, 0x01]);
    out.extend_from_slice(&deflate(data));
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// deflate-поток: один блок фиксированного Хаффмана на все данные
pub(crate) fn deflate(data: &[u8]) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.push(1, 1); // BFINAL — блок один
    bits.push(1, 2); // BTYPE=01 — фиксированные коды
    let n = data.len();
    let mut head = vec![EMPTY; HASH_SIZE];
    let mut prev = vec![0u32; WINDOW];
    let mut i = 0usize;
    while i < n {
        let (best_len, best_dist) = longest_match(data, i, &head, &prev);
        if best_len >= MIN_MATCH {
            emit_match(&mut bits, best_len, best_dist);
            let end = i + best_len;
            while i < end {
                put_hash(data, i, &mut head, &mut prev);
                i += 1;
            }
        } else {
            let (code, len) = literal_code(data[i]);
            bits.code(code, len);
            put_hash(data, i, &mut head, &mut prev);
            i += 1;
        }
    }
    bits.code(256, 7); // конец блока
    bits.finish()
}

/// длиннейшее совпадение с окном, жадно по хеш-цепочке
fn longest_match(data: &[u8], i: usize, head: &[u32], prev: &[u32]) -> (usize, usize) {
    let n = data.len();
    if i + MIN_MATCH > n {
        return (0, 0);
    }
    let mut best_len = 0usize;
    let mut best_dist = 0usize;
    let max_len = (n - i).min(MAX_MATCH);
    let limit = i.saturating_sub(WINDOW);
    let mut cand = head[hash3(data, i)];
    let mut chain = MAX_CHAIN;
    while cand != EMPTY && chain > 0 {
        let c = cand as usize;
        if c < limit {
            break;
        }
        // быстрый отсев по байту за нынешним лучшим хвостом
        if data[c + best_len] == data[i + best_len] {
            let mut l = 0;
            // по словам: восемь байтов за раз — 258-байтовое сравнение
            // повтора не разорится на пословном равенстве
            while l + 8 <= max_len && data[c + l..c + l + 8] == data[i + l..i + l + 8] {
                l += 8;
            }
            while l < max_len && data[c + l] == data[i + l] {
                l += 1;
            }
            if l > best_len {
                best_len = l;
                best_dist = i - c;
                // дальше не ищем: дошли до конца данных или совпадение
                // уже отличное — цепочка длинных хешей на сплошном фоне
                // иначе сжирает минуты отладочной сборки
                if l >= NICE_LEN || l == max_len {
                    break;
                }
            }
        }
        cand = prev[c & (WINDOW - 1)];
        chain -= 1;
    }
    (best_len, best_dist)
}

/// позиция в хеш-таблицу: голова цепочки переносится в окно
fn put_hash(data: &[u8], p: usize, head: &mut [u32], prev: &mut [u32]) {
    if p + MIN_MATCH <= data.len() {
        let h = hash3(data, p);
        prev[p & (WINDOW - 1)] = head[h];
        head[h] = p as u32;
    }
}

/// хеш трёх байтов: умножение и старшие биты — дёшево и равномерно
fn hash3(data: &[u8], p: usize) -> usize {
    let v = (u32::from(data[p]) | u32::from(data[p + 1]) << 8 | u32::from(data[p + 2]) << 16)
        .wrapping_mul(0x9e37_79b1);
    (v >> (32 - HASH_BITS)) as usize
}

/// литерал: код фиксированного Хаффмана и его длина
fn literal_code(lit: u8) -> (u32, u32) {
    match lit {
        0..=143 => (0x30 + u32::from(lit), 8),
        _ => (0x190 + u32::from(lit - 144), 9),
    }
}

/// длина и расстояние совпадения: коды и добавочные биты
fn emit_match(bits: &mut Bits, len: usize, dist: usize) {
    let li = LEN_BASE
        .iter()
        .rposition(|&b| usize::from(b) <= len)
        .expect("длина внутри таблицы");
    let lc = 257 + li as u32;
    // коды фиксированного Хаффмана нумеруются от 256: значение 7-битного
    // кода — `символ − 256`, а не `− 257`; смещение даёт длину на 1 меньше
    match lc {
        257..=279 => bits.code(lc - 256, 7),
        _ => bits.code(0xc0 + (lc - 280), 8),
    }
    bits.push(len - usize::from(LEN_BASE[li]), u32::from(LEN_EXTRA[li]));
    let di = DIST_BASE
        .iter()
        .rposition(|&b| usize::from(b) <= dist)
        .expect("расстояние внутри таблицы");
    bits.code(di as u32, 5);
    bits.push(dist - usize::from(DIST_BASE[di]), u32::from(DIST_EXTRA[di]));
}

/// длины совпадений по кодам 257–285
const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
/// расстояния по кодам 0–29
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// побитовый писатель deflate: биты идут младшими вперёд, коды Хаффмана —
/// от старшего бита кода
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    cur: u32,
    n: u32,
}

impl Bits {
    /// добавочные биты (LEN, DIST и прочие): значение младшими вперёд
    fn push(&mut self, value: usize, len: u32) {
        if len == 0 {
            return;
        }
        self.cur |= ((value as u32) & ((1u32 << len) - 1)) << self.n;
        self.n += len;
        while self.n >= 8 {
            self.out.push((self.cur & 0xff) as u8);
            self.cur >>= 8;
            self.n -= 8;
        }
    }

    /// код Хаффмана: от старшего бита к младшему
    fn code(&mut self, code: u32, len: u32) {
        for i in (0..len).rev() {
            self.push((code >> i & 1) as usize, 1);
        }
    }

    /// досыпать неполный байт нулями
    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.out.push((self.cur & 0xff) as u8);
        }
        self.out
    }
}

pub(crate) fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    /// контрольные суммы по известным векторам
    #[test]
    fn adler_matches_known_vectors() {
        assert_eq!(adler32(b""), 1);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
        assert_eq!(adler32(b"123456789"), 0x091e_01de);
    }

    /// повтор сжимается в разы: канва картинки — сплошные повторы фона
    #[test]
    fn runs_shrink_orders_of_magnitude() {
        let mut data = Vec::with_capacity(400_000);
        for _ in 0..100_000 {
            data.extend_from_slice(&[24, 24, 24, 255]);
        }
        let packed = zlib(&data);
        assert!(
            packed.len() * 20 < data.len(),
            "повтор не сжался: {} из {}",
            packed.len(),
            data.len()
        );
    }

    /// псевдослучайные данные (xorshift) — всё равно корректный поток;
    /// проверка у эталонного zlib: декомпрессия должна вернуть байты в байт
    #[test]
    fn zlib_roundtrip_matches_python_zlib() {
        let mut xor = 0x1234_5678u32;
        let mut next = move || {
            xor ^= xor << 13;
            xor ^= xor >> 17;
            xor ^= xor << 5;
            xor
        };
        let random: Vec<u8> = (0..64 * 1024).map(|_| next() as u8).collect();
        let doubled = {
            let mut v = random[..1024].to_vec();
            let half = v.clone();
            v.extend_from_slice(&half);
            v.extend_from_slice(&half);
            v
        };
        let cases: Vec<Vec<u8>> = vec![
            vec![],
            b"a".to_vec(),
            b"abcabcabcabc".to_vec(),
            b"\x00\x00\x00\x01".to_vec(),
            random,
            doubled,
        ];
        for (k, data) in cases.iter().enumerate() {
            let packed = zlib(data);
            let unpacked = inflate_via_python(&packed);
            assert_eq!(&unpacked, data, "поток не совпал с исходником (случай {k})");
        }
    }

    /// у эталонного zlib: данные внутрь, декомпрессия обратно
    fn inflate_via_python(packed: &[u8]) -> Vec<u8> {
        let mut child = Command::new("python3")
            .arg("-I")
            .arg("-c")
            .arg("import sys, zlib; sys.stdout.buffer.write(zlib.decompress(sys.stdin.buffer.read()))")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("python3 недоступен — распаковка потока не проверяется");
        // stdin закрывается сразу после записи: python читает до конца потока,
        // и без EOF декомпрессия не начнётся никогда
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(packed).expect("данные ушли в python3");
        drop(stdin);
        let mut out = Vec::new();
        child
            .stdout
            .as_mut()
            .expect("stdout")
            .read_to_end(&mut out)
            .expect("данные вернулись из python3");
        let status = child.wait().expect("python3 завершился");
        assert!(status.success(), "zlib отклонил поток");
        out
    }
}
