//! Декодер клавиатуры: байты stdin → Key. UTF-8, CSI- и SS3-последовательности
//! (оба семейства — arrows/F-клавиши в разных режимах терминала), Ctrl-комбинации
//! как байты < 0x20. ESC-одиночка не используется ни для чего: выход — Ctrl+Q.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// печатаемый символ (в т.ч. юникодный, без управляющих)
    Char(char),
    Enter,
    Tab,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F5,
    /// Ctrl+буква: 's', 'q' и т.д. (байт < 0x20 → буква = байт + 0x60)
    Ctrl(char),
}

/// Разобрать один ключ из начала буфера; вернуть (Key, сколько байт съедено).
/// None — байт не распознан (съесть 1).
pub fn decode(buf: &[u8]) -> Option<(Key, usize)> {
    if buf.is_empty() {
        return None;
    }
    let b = buf[0];
    match b {
        0x1b => decode_escape(buf),
        b'\r' | b'\n' => Some((Key::Enter, 1)),
        b'\t' => Some((Key::Tab, 1)),
        0x7f | 0x08 => Some((Key::Backspace, 1)),
        0x00..=0x1a => {
            // Ctrl+A..Ctrl+Z (0x00 = Ctrl+@, пробел-тильда мимо)
            let ch = (b'a' + b - 1) as char;
            Some((Key::Ctrl(ch), 1))
        }
        // Ctrl+\, Ctrl+], Ctrl+^, Ctrl+_ — тоже управляющие, а не «битый UTF-8»
        0x1c..=0x1f => Some((Key::Ctrl(['\\', ']', '^', '_'][(b - 0x1c) as usize]), 1)),
        0x20..=0x7e => Some((Key::Char(b as char), 1)),
        _ => decode_utf8(buf),
    }
}

fn decode_utf8(buf: &[u8]) -> Option<(Key, usize)> {
    let b0 = buf[0];
    let len = if b0 >= 0xF0 {
        4
    } else if b0 >= 0xE0 {
        3
    } else if b0 >= 0xC0 {
        2
    } else {
        return Some((Key::Char('\u{FFFD}'), 1)); // мусор — замещающий символ
    };
    // второй байт — не продолжение: последовательность битая сразу,
    // иначе ввод зависнет в ожидании продолжения, которое не придёт
    if buf.len() > 1 && !(0x80..=0xBF).contains(&buf[1]) {
        return Some((Key::Char('\u{FFFD}'), 1));
    }
    if buf.len() < len {
        return None; // неполная последовательность — ждать добора
    }
    match std::str::from_utf8(&buf[..len]) {
        Ok(s) => s.chars().next().map(|c| (Key::Char(c), len)),
        Err(_) => Some((Key::Char('\u{FFFD}'), 1)),
    }
}

fn decode_escape(buf: &[u8]) -> Option<(Key, usize)> {
    if buf.len() < 2 {
        return None; // ждать добора (ESC-последовательность или одиночный ESC)
    }
    match buf[1] {
        b'[' => decode_csi(buf),
        b'O' => {
            if buf.len() < 3 {
                return None;
            }
            let k = match buf[2] {
                b'A' => Key::Up,
                b'B' => Key::Down,
                b'C' => Key::Right,
                b'D' => Key::Left,
                b'H' => Key::Home,
                b'F' => Key::End,
                _ => return Some((Key::Ctrl(' '), 3)), // неизвестная SS3 — съесть
            };
            Some((k, 3))
        }
        // Alt+символ: ESC + байт — съедаем как Ctrl-подобное (не используется)
        _ => Some((Key::Ctrl(' '), 2)),
    }
}

fn decode_csi(buf: &[u8]) -> Option<(Key, usize)> {
    // ищем финальный байт (0x40..=0x7E)
    let mut end = 2;
    while end < buf.len() && !(0x40..=0x7e).contains(&buf[end]) {
        end += 1;
    }
    if end >= buf.len() {
        return None; // последовательность не дописалась
    }
    let seq = &buf[..=end];
    let k = match seq {
        b"\x1b[A" => Key::Up,
        b"\x1b[B" => Key::Down,
        b"\x1b[C" => Key::Right,
        b"\x1b[D" => Key::Left,
        b"\x1b[H" => Key::Home,
        b"\x1b[F" => Key::End,
        b"\x1bOH" => Key::Home,
        b"\x1bOF" => Key::End,
        b"\x1b[1~" => Key::Home,
        b"\x1b[4~" => Key::End,
        b"\x1b[7~" => Key::Home,
        b"\x1b[8~" => Key::End,
        b"\x1b[3~" => Key::Delete,
        b"\x1b[5~" => Key::PageUp,
        b"\x1b[6~" => Key::PageDown,
        b"\x1b[15~" => Key::F5,
        _ => Key::Ctrl(' '), // неизвестный CSI — съесть целиком
    };
    Some((k, end + 1))
}

/// Дочитать байты из stdin — после того, как tty::wait_input сообщил, что ввод
/// есть (сам по себе read блокируется). false — stdin закрыт (EOF или ошибка):
/// редактор больше не получит ни одной клавиши.
pub fn read_more(buf: &mut Vec<u8>) -> bool {
    use std::io::Read;
    let mut chunk = [0u8; 4096];
    match std::io::stdin().read(&mut chunk) {
        Ok(0) => false,
        Ok(n) => {
            buf.extend_from_slice(&chunk[..n]);
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => true,
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_chars_and_ctrl() {
        assert_eq!(decode(b"a"), Some((Key::Char('a'), 1)));
        assert_eq!(decode(b"Z"), Some((Key::Char('Z'), 1)));
        assert_eq!(decode(b" "), Some((Key::Char(' '), 1)));
        assert_eq!(decode(b"\x12"), Some((Key::Ctrl('r'), 1)));
        assert_eq!(decode(b"\x13"), Some((Key::Ctrl('s'), 1)));
        assert_eq!(decode(b"\x11"), Some((Key::Ctrl('q'), 1)));
        assert_eq!(decode(b"\r"), Some((Key::Enter, 1)));
        assert_eq!(decode(b"\t"), Some((Key::Tab, 1)));
        assert_eq!(decode(b"\x7f"), Some((Key::Backspace, 1)));
        // Ctrl+\ ] ^ _ — управляющие комбинации, а не замещающий символ в тексте
        assert_eq!(decode(b"\x1c"), Some((Key::Ctrl('\\'), 1)));
        assert_eq!(decode(b"\x1d"), Some((Key::Ctrl(']'), 1)));
        assert_eq!(decode(b"\x1e"), Some((Key::Ctrl('^'), 1)));
        assert_eq!(decode(b"\x1f"), Some((Key::Ctrl('_'), 1)));
    }

    #[test]
    fn utf8_multibyte() {
        let ж = "ж".as_bytes();
        assert_eq!(decode(ж), Some((Key::Char('ж'), 2)));
        let emoji = "😀".as_bytes();
        assert_eq!(decode(emoji), Some((Key::Char('😀'), 4)));
        // неполная последовательность — ждать
        assert_eq!(decode(&emoji[..2]), None);
        // битая — замещающий символ
        assert_eq!(decode(&[0xE0, 0x00]), Some((Key::Char('\u{FFFD}'), 1)));
    }

    #[test]
    fn both_arrow_families() {
        assert_eq!(decode(b"\x1b[A"), Some((Key::Up, 3)));
        assert_eq!(decode(b"\x1bOB"), Some((Key::Down, 3)));
        assert_eq!(decode(b"\x1b[D"), Some((Key::Left, 3)));
        assert_eq!(decode(b"\x1bOC"), Some((Key::Right, 3)));
    }

    #[test]
    fn home_end_delete_paging() {
        assert_eq!(decode(b"\x1b[H"), Some((Key::Home, 3)));
        assert_eq!(decode(b"\x1b[1~"), Some((Key::Home, 4)));
        assert_eq!(decode(b"\x1b[4~"), Some((Key::End, 4)));
        assert_eq!(decode(b"\x1b[3~"), Some((Key::Delete, 4)));
        assert_eq!(decode(b"\x1b[5~"), Some((Key::PageUp, 4)));
        assert_eq!(decode(b"\x1b[6~"), Some((Key::PageDown, 4)));
        assert_eq!(decode(b"\x1b[15~"), Some((Key::F5, 5)));
    }

    #[test]
    fn incomplete_escapes_wait() {
        assert_eq!(decode(b"\x1b"), None);
        assert_eq!(decode(b"\x1b["), None);
        assert_eq!(decode(b"\x1b[5"), None);
        assert_eq!(decode(b"\x1bO"), None);
    }

    #[test]
    fn unknown_sequences_swallowed() {
        // '~' — финальный байт CSI: съедается последовательность, «x» — отдельный ключ
        assert_eq!(decode(b"\x1b[200~x"), Some((Key::Ctrl(' '), 6)));
        assert_eq!(decode(b"x"), Some((Key::Char('x'), 1)));
        assert_eq!(decode(b"\x1bOR"), Some((Key::Ctrl(' '), 3)));
    }

    #[test]
    fn decode_after_prefix() {
        // декодер вызывается с начала буфера; проверим позицию съеденного
        let mut buf = b"\x1b[A".to_vec();
        buf.extend_from_slice(b"x");
        let (k, eaten) = decode(&buf).unwrap();
        assert_eq!((k, eaten), (Key::Up, 3));
        assert_eq!(decode(&buf[eaten..]), Some((Key::Char('x'), 1)));
    }
}
