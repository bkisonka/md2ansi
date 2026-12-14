//! Декодер ввода: байты stdin → Key (клавиатура) и Mouse (отчёт мыши терминала).
//! UTF-8, CSI- и SS3-последовательности (оба семейства — arrows/F-клавиши
//! в разных режимах терминала), Ctrl-комбинации как байты < 0x20.
//! ESC-одиночка не используется ни для чего: выход — Ctrl+Q.
//!
//! Отчёт мыши приходит в двух форматах, и разбираются оба: терминалы поновее
//! пишут SGR (`ESC [ < кнопка ; x ; y M`), старые — X10 (`ESC [ M` и ровно
//! три байта, каждый на 32 больше значения; режим 1005 с координатами UTF-8
//! мы не включаем, и смешивать его с базовым X10 нельзя — клики правее
//! 95-й колонки терялись). Не разобранный X10-отчёт достался бы
//! клавиатурному декодеру по частям и попал бы в текст тремя символами.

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
    F3,
    F5,
    /// одиночный ESC: последовательность не дописалась за таймаут
    Esc,
    /// Ctrl+буква: 's', 'q' и т.д. (байт < 0x20 → буква = байт + 0x60)
    Ctrl(char),
}

/// Мышь: клетка (x, y) — колонка и строка с 1, как в отчёте терминала.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mouse {
    /// Нажали левую кнопку
    Click { x: usize, y: usize },
    /// Повернули колесо: `down` — к себе
    Wheel { x: usize, y: usize, down: bool },
}

/// Одно событие ввода.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Key(Key),
    Mouse(Mouse),
    /// Отчёт мыши без действия (отпущенная кнопка, прочие кнопки): событие
    /// всё равно съедается целиком, а не разбирается как клавиши
    Ignored,
}

/// Разобрать одно событие из начала буфера: отчёт мыши или клавишу. None —
/// событие не дописалось, ждать остаток.
pub fn decode_event(buf: &[u8]) -> Option<(Event, usize)> {
    if let Some(event) = decode_mouse(buf) {
        return Some(event);
    }
    if mouse_incomplete(buf) {
        return None;
    }
    decode(buf).map(|(key, eaten)| (Event::Key(key), eaten))
}

/// Отчёт мыши в начале буфера, иначе None. SGR — `ESC [ < кнопка ; x ; y M|m`;
/// X10 — `ESC [ M` и три знака со сдвигом на 32. Поле кнопки у обоих одно:
/// два младших бита — кнопка (в X10 число 3 — отпущена), бит 32 — движение,
/// 64 — колесо. Редактору нужны клик левой кнопкой и колесо вверх-вниз, прочее
/// съедается.
fn decode_mouse(buf: &[u8]) -> Option<(Event, usize)> {
    if buf.starts_with(b"\x1b[<") {
        let end = buf[3..].iter().position(|&b| (0x40..=0x7e).contains(&b))? + 3;
        if !matches!(buf[end], b'M' | b'm') {
            return None; // другой CSI — его съест клавиатурный декодер
        }
        let text = std::str::from_utf8(&buf[3..end]).ok()?;
        let mut nums = text.split(';').map(|p| p.parse::<u32>().ok());
        let (cb, x, y) = (nums.next()??, nums.next()??, nums.next()??);
        let event = if buf[end] == b'm' {
            Event::Ignored // отпустили кнопку
        } else {
            mouse_event(cb, x.max(1), y.max(1))
        };
        return Some((event, end + 1));
    }
    if buf.starts_with(b"\x1b[M") {
        // базовый X10: ровно шесть байтов, каждое поле — один байт со
        // сдвигом на 32. Режим 1005 (координаты UTF-8) мы не включаем —
        // его отчёты раскладывались по частям и теряли клики правее
        // 95-й колонки
        if buf.len() < 6 {
            return None; // недописанный отчёт ждёт всех байтов
        }
        let value = |v: u8| u32::from(v).checked_sub(32);
        let (cb, x, y) = (buf[3], buf[4], buf[5]);
        let event = match (value(cb), value(x), value(y)) {
            (Some(cb), Some(x), Some(y)) => mouse_event(cb, x.max(1), y.max(1)),
            _ => Event::Ignored, // битый отчёт
        };
        return Some((event, 6));
    }
    None
}

fn mouse_event(cb: u32, x: u32, y: u32) -> Event {
    let (x, y) = (x as usize, y as usize);
    if cb & 64 != 0 {
        match cb & 3 {
            0 => Event::Mouse(Mouse::Wheel { x, y, down: false }),
            1 => Event::Mouse(Mouse::Wheel { x, y, down: true }),
            _ => Event::Ignored, // колесо влево и вправо
        }
    } else if cb & (32 | 3) == 0 {
        Event::Mouse(Mouse::Click { x, y })
    } else {
        Event::Ignored
    }
}

/// Начало отчёта мыши, которому не хватает байтов. Для SGR хватило бы и
/// клавиатурного декодера (у CSI нет финального байта — он ждёт), а вот
/// `ESC [ M` без трёх знаков тот съел бы как неизвестный CSI.
fn mouse_incomplete(buf: &[u8]) -> bool {
    // X10-отчёт ждёт всех шести байтов — иначе хвост ушёл бы в текст
    buf.starts_with(b"\x1b[M") && buf.len() < 6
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
                b'R' => Key::F3,
                _ => return Some((Key::Ctrl(' '), 3)), // неизвестная SS3 — съесть
            };
            Some((k, 3))
        }
        // Alt+символ: ESC + символ. Не-ASCII съедается целиком вместе с ESC:
        // байтовый шаг оставлял половину многобайтового знака в буфере,
        // и она вставалась в текст замещающим символом
        _ => {
            if buf[1] >= 0x80 {
                let Some((_, eaten)) = decode_utf8(&buf[1..]) else {
                    return None; // недописанный UTF-8 — ждать добора
                };
                return Some((Key::Ctrl(' '), 1 + eaten));
            }
            Some((Key::Ctrl(' '), 2))
        }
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
        b"\x1b[13~" => Key::F3,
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
    fn f3_in_both_families() {
        // CSI-нумерация (kitty, gnome-terminal) и SS3 (xterm в режиме приложений)
        assert_eq!(decode(b"\x1b[13~"), Some((Key::F3, 5)));
        assert_eq!(decode(b"\x1bOR"), Some((Key::F3, 3)));
    }

    #[test]
    fn incomplete_escapes_wait() {
        assert_eq!(decode(b"\x1b"), None);
        assert_eq!(decode(b"\x1b["), None);
        assert_eq!(decode(b"\x1b[5"), None);
        assert_eq!(decode(b"\x1bO"), None);
    }

    /// T12: Alt+не-ASCII — многобайтовый знак съедается целиком вместе с ESC,
    /// хвост не остаётся в буфере замещающим символом
    #[test]
    fn alt_with_utf8_eats_the_whole_char() {
        assert_eq!(
            decode_event(b"\x1b\xd0\xb6"),
            Some((Event::Key(Key::Ctrl(' ')), 3))
        );
        assert_eq!(
            decode_event(b"\x1b\xf0\x9f\x98\x80"),
            Some((Event::Key(Key::Ctrl(' ')), 5))
        );
        // недописанный знак после ESC — ждать добора
        assert_eq!(decode_event(b"\x1b\xd0"), None);
        // за Alt-комбинацией — обычная клавиша
        let mut buf = b"\x1b\xd0\xb6".to_vec();
        buf.push(b'x');
        let (event, eaten) = decode_event(&buf).unwrap();
        assert_eq!((event, eaten), (Event::Key(Key::Ctrl(' ')), 3));
        assert_eq!(
            decode_event(&buf[eaten..]),
            Some((Event::Key(Key::Char('x')), 1))
        );
    }

    #[test]
    fn unknown_sequences_swallowed() {
        // '~' — финальный байт CSI: съедается последовательность, «x» — отдельный ключ
        assert_eq!(decode(b"\x1b[200~x"), Some((Key::Ctrl(' '), 6)));
        assert_eq!(decode(b"x"), Some((Key::Char('x'), 1)));
        // SS3-«R» — F3, прочие SS3-буквы съедаются
        assert_eq!(decode(b"\x1bOR"), Some((Key::F3, 3)));
        assert_eq!(decode(b"\x1bOS"), Some((Key::Ctrl(' '), 3)));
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

    #[test]
    fn mouse_sgr_click_and_wheel() {
        use crate::input::Mouse::{Click, Wheel};
        use Event::{Ignored, Mouse};
        assert_eq!(
            decode_event(b"\x1b[<0;12;5M"),
            Some((Mouse(Click { x: 12, y: 5 }), 10))
        );
        // с модификаторами — тот же клик (Shift терминал оставляет себе)
        assert_eq!(
            decode_event(b"\x1b[<28;7;9M"),
            Some((Mouse(Click { x: 7, y: 9 }), 10))
        );
        assert_eq!(
            decode_event(b"\x1b[<64;1;1M"),
            Some((
                Mouse(Wheel {
                    x: 1,
                    y: 1,
                    down: false
                }),
                10
            ))
        );
        assert_eq!(
            decode_event(b"\x1b[<65;200;80M"),
            Some((
                Mouse(Wheel {
                    x: 200,
                    y: 80,
                    down: true
                }),
                13
            ))
        );
        // отпущенная кнопка, прочие кнопки, движение, колесо вбок — съедаются
        assert_eq!(decode_event(b"\x1b[<0;12;5m"), Some((Ignored, 10)));
        assert_eq!(decode_event(b"\x1b[<1;3;3M"), Some((Ignored, 9)));
        assert_eq!(decode_event(b"\x1b[<2;3;3M"), Some((Ignored, 9)));
        assert_eq!(decode_event(b"\x1b[<32;5;5M"), Some((Ignored, 10)));
        assert_eq!(decode_event(b"\x1b[<66;5;5M"), Some((Ignored, 10)));
        // недописанный отчёт ждёт; клавиатура при этом не задета
        assert_eq!(decode_event(b"\x1b[<"), None);
        assert_eq!(decode_event(b"\x1b[<0;12"), None);
        assert_eq!(decode_event(b"\x1b[A"), Some((Event::Key(Key::Up), 3)));
        assert_eq!(decode_event(b"a"), Some((Event::Key(Key::Char('a')), 1)));
    }

    #[test]
    fn mouse_x10_reports() {
        use crate::input::Mouse::{Click, Wheel};
        use Event::{Ignored, Mouse};
        // ESC [ M, кнопка, x, y — каждый знак на 32 больше значения
        assert_eq!(
            decode_event(b"\x1b[M ,%"),
            Some((Mouse(Click { x: 12, y: 5 }), 6))
        );
        assert_eq!(
            decode_event(b"\x1b[M`,%"),
            Some((
                Mouse(Wheel {
                    x: 12,
                    y: 5,
                    down: false
                }),
                6
            ))
        );
        assert_eq!(
            decode_event(b"\x1b[Ma,%"),
            Some((
                Mouse(Wheel {
                    x: 12,
                    y: 5,
                    down: true
                }),
                6
            ))
        );
        assert_eq!(decode_event(b"\x1b[M#,%"), Some((Ignored, 6))); // отпустили
        assert_eq!(decode_event(b"\x1b[M!,(%"), Some((Ignored, 6))); // средняя кнопка

        // координата правее 95-й колонки — одним байтом: 132 + 32 = 164
        assert_eq!(
            decode_event(b"\x1b[M \xa4%"),
            Some((Mouse(Click { x: 132, y: 5 }), 6))
        );
        // недописанный отчёт ждёт всех шести байтов — иначе хвост ушёл бы в текст
        assert_eq!(decode_event(b"\x1b[M"), None);
        assert_eq!(decode_event(b"\x1b[M "), None);
        assert_eq!(decode_event(b"\x1b[M ,"), None);
        // битое поле — отчёт отбрасывается целиком
        assert_eq!(decode_event(b"\x1b[M\x01,%x"), Some((Ignored, 6)));
        // за отчётом в том же пакете — клавиша: она читается отдельно
        let mut buf = b"\x1b[M ,%".to_vec();
        buf.push(b'x');
        let (event, eaten) = decode_event(&buf).unwrap();
        assert_eq!((event, eaten), (Mouse(Click { x: 12, y: 5 }), 6));
        assert_eq!(
            decode_event(&buf[eaten..]),
            Some((Event::Key(Key::Char('x')), 1))
        );
    }
}
