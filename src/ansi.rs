//! ANSI-профили и стили (md2ansi): детекция возможностей терминала и
//! SGR-последовательности. Три цветовые ступени с деградацией:
//! truecolor → 256 → 16 (+bold-bright трюк не нужен: яркие 90–97),
//! ниже — Plain (без цвета) и Text (без ANSI вообще).
//! Значения палитры — константы, легко перенастроить.

/// Цветовой профиль терминала.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    /// без ANSI вообще: ни цвета, ни атрибутов. Для потребителей, которые
    /// показывают escape-последовательности как текст (встроенный
    /// просмотрщик mc), и для пайпов, где нужен чистый текст
    Text,
    /// без ANSI-цветов; атрибуты (жирный, курсив, подчёркивание) остаются
    Plain,
    /// базовые 16 цветов
    C16,
    /// 256-цветная палитра
    C256,
    /// 24-битный цвет
    TrueColor,
}

impl Profile {
    /// Текстовые профили: без цвета — цитаты «> », маркеры «- », рамки без SGR.
    pub fn is_plain(self) -> bool {
        matches!(self, Self::Text | Self::Plain)
    }
}

/// Режим из --color: auto детектирует по окружению.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorMode {
    Auto,
    Always,
    Never,
    Text,
    TrueColor,
    C256,
    C16,
}

impl ColorMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "always" => Some(Self::Always),
            "never" => Some(Self::Never),
            "text" => Some(Self::Text),
            "truecolor" | "24bit" => Some(Self::TrueColor),
            "256" => Some(Self::C256),
            "16" => Some(Self::C16),
            _ => None,
        }
    }

    /// Детекция профиля: NO_COLOR / CLICOLOR_FORCE / COLORTERM / TERM / tty.
    pub fn detect(self, stdout_is_tty: bool) -> Profile {
        match self {
            Self::Always => return Profile::TrueColor,
            Self::Never => return Profile::Plain,
            Self::Text => return Profile::Text,
            Self::TrueColor => return Profile::TrueColor,
            Self::C256 => return Profile::C256,
            Self::C16 => return Profile::C16,
            Self::Auto => {}
        }
        if std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
            return Profile::Plain;
        }
        let force = std::env::var_os("CLICOLOR_FORCE").is_some_and(|v| !v.is_empty() && v != "0");
        if !stdout_is_tty && !force {
            return Profile::Plain;
        }
        if std::env::var_os("TERM").is_some_and(|v| v == "dumb") {
            return Profile::Plain;
        }
        let colorterm = std::env::var("COLORTERM").unwrap_or_default();
        if colorterm.contains("truecolor") || colorterm.contains("24bit") {
            return Profile::TrueColor;
        }
        let term = std::env::var("TERM").unwrap_or_default();
        if term.contains("256color") {
            return Profile::C256;
        }
        if term.is_empty() {
            // неизвестный TERM, но tty живой — осторожная ступень
            return Profile::C16;
        }
        Profile::C16
    }
}

/// Готовый стиль: атрибуты + семантический цвет с тремя представлениями.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub dim: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Option<ColorSpec>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ColorSpec {
    /// 24-битный RGB
    pub rgb: (u8, u8, u8),
    /// индекс в 256-палитре
    pub c256: u8,
    /// код в 16-палитре (30–37 — обычные, 90–97 — яркие)
    pub c16: u8,
}

pub const RESET: &str = "\x1b[0m";

/// SGR-открыватель стиля под профиль (без RESET). В текстовом профиле —
/// всегда пусто: вывод не должен содержать ни одного escape-байта.
pub fn sgr_open(style: &Style, profile: Profile) -> String {
    if profile == Profile::Text {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::new();
    if style.bold {
        parts.push("1".into());
    }
    if style.dim && profile != Profile::Plain {
        parts.push("2".into());
    }
    if style.italic {
        parts.push("3".into());
    }
    if style.underline {
        parts.push("4".into());
    }
    if style.strike {
        parts.push("9".into());
    }
    if let Some(c) = style.color {
        match profile {
            Profile::TrueColor => parts.push(format!("38;2;{};{};{}", c.rgb.0, c.rgb.1, c.rgb.2)),
            Profile::C256 => parts.push(format!("38;5;{}", c.c256)),
            Profile::C16 => parts.push(c.c16.to_string()),
            Profile::Text | Profile::Plain => {}
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("\x1b[{}m", parts.join(";"))
    }
}

/// OSC 8-гиперссылки: эвристика по окружению (известные терминалы с
/// поддержкой гиперссылок). `--osc8` перекрывает; при пайпе авто-режим
/// остаётся выключенным — перенаправленный вывод не засоряется.
/// Чистая функция принимает доступ к окружению — тестируется без мутации env.
pub fn osc8_supported(env: &dyn Fn(&str) -> Option<String>) -> bool {
    let e = |k: &str| env(k).unwrap_or_default();
    if !e("KITTY_WINDOW_ID").is_empty() || !e("KITTY_PID").is_empty() {
        return true;
    }
    if !e("WEZTERM_EXECUTABLE").is_empty() || !e("GHOSTTY_RESOURCES_DIR").is_empty() {
        return true;
    }
    if !e("ITERM_PROFILE").is_empty() {
        return true; // iTerm2 3.12+
    }
    if let Ok(v) = e("VTE_VERSION").parse::<u32>() {
        if v >= 5800 {
            return true; // GNOME Terminal и семейство VTE 0.58+
        }
    }
    let term = e("TERM");
    for t in ["kitty", "wezterm", "ghostty", "contour", "foot"] {
        if term.contains(t) {
            return true;
        }
    }
    false
    // сознательно не заявляем: alacritty (гиперссылок нет), tmux (пропускание
    // OSC 8 зависит от настроек), SSH-сессии без признаков конкретного терминала
}

/// OSC 8: обёртка гиперссылки. URL вставляется как есть (символы вне
/// допустимых уже процент-кодированы парсером).
pub fn osc8_open(href: &str) -> String {
    format!("\x1b]8;;{href}\x1b\\")
}
pub const OSC8_CLOSE: &str = "\x1b]8;;\x1b\\";

/* ===== Палитра ролей (константы) ===== */

impl Style {
    fn colored(rgb: (u8, u8, u8), c256: u8, c16: u8) -> Self {
        Self {
            color: Some(ColorSpec { rgb, c256, c16 }),
            ..Default::default()
        }
    }

    pub fn with_bold(mut self) -> Self {
        self.bold = true;
        self
    }
    pub fn with_italic(mut self) -> Self {
        self.italic = true;
        self
    }
    pub fn with_underline(mut self) -> Self {
        self.underline = true;
        self
    }

    /// H1 — ярко-синий жирный
    pub fn h1() -> Self {
        Self::colored((96, 175, 255), 75, 94).with_bold()
    }
    /// H2 — ярко-циан жирный
    pub fn h2() -> Self {
        Self::colored((80, 220, 220), 80, 96).with_bold()
    }
    /// H3 — ярко-магента жирный
    pub fn h3() -> Self {
        Self::colored((200, 140, 255), 141, 95).with_bold()
    }
    /// H4–H6 — жирный без цвета
    pub fn h_low() -> Self {
        Self::default().with_bold()
    }
    /// инлайновый код — жёлтый
    pub fn code_span() -> Self {
        Self::colored((229, 192, 123), 179, 93)
    }
    /// текст блока кода — серый
    pub fn code_block() -> Self {
        Self::colored((140, 140, 140), 245, 90)
    }
    /// ключевые слова кода — магента жирная
    pub fn code_kw() -> Self {
        Self::colored((200, 140, 255), 141, 95).with_bold()
    }
    /// строки кода — зелёный
    pub fn code_str() -> Self {
        Self::colored((140, 220, 140), 114, 92)
    }
    /// комментарии кода — серый курсив
    pub fn code_comment() -> Self {
        Self::colored((120, 120, 120), 243, 90).with_italic()
    }
    /// числа кода — циан
    pub fn code_num() -> Self {
        Self::colored((110, 200, 220), 81, 96)
    }
    /// текст цитаты — серый курсивный
    pub fn quote() -> Self {
        Self::colored((150, 150, 150), 245, 90).with_italic()
    }
    /// маркеры списков — циан жирный
    pub fn marker() -> Self {
        Self::colored((80, 220, 220), 80, 96).with_bold()
    }
    /// текст ссылки — синий подчёркнутый
    pub fn link() -> Self {
        Self::colored((96, 175, 255), 75, 94).with_underline()
    }
    /// картинка — магента
    pub fn image() -> Self {
        Self::colored((200, 140, 255), 141, 95)
    }
    /// рамки таблиц/линии — серый тусклый
    pub fn border() -> Self {
        Self::default().with_dim()
    }

    pub fn with_dim(mut self) -> Self {
        self.dim = true;
        self
    }
}

#[cfg(test)]
mod osc8_tests {
    use super::*;
    use std::collections::HashMap;

    fn fake(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k: &str| m.get(k).cloned()
    }

    #[test]
    fn known_terminals() {
        assert!(osc8_supported(&fake(&[("KITTY_WINDOW_ID", "1")])));
        assert!(osc8_supported(&fake(&[(
            "WEZTERM_EXECUTABLE",
            "/x/wezterm"
        )])));
        assert!(osc8_supported(&fake(&[("GHOSTTY_RESOURCES_DIR", "/x")])));
        assert!(osc8_supported(&fake(&[("ITERM_PROFILE", "Default")])));
        assert!(osc8_supported(&fake(&[("VTE_VERSION", "6003")])));
        assert!(osc8_supported(&fake(&[("TERM", "xterm-kitty")])));
    }

    #[test]
    fn unknown_or_old() {
        assert!(!osc8_supported(&fake(&[])));
        assert!(!osc8_supported(&fake(&[("TERM", "xterm-256color")])));
        // alacritty гиперссылок не поддерживает — сознательно мимо
        assert!(!osc8_supported(&fake(&[("ALACRITTY_LOG", "x")])));
        // VTE старее 0.58
        assert!(!osc8_supported(&fake(&[("VTE_VERSION", "5602")])));
    }
}
