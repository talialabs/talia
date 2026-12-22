//! Rich Text Format: a byte stream of groups and control words. Fonts and the
//! document name the code pages of the bytes; hidden, deleted and ignorable
//! destinations are left out.

mod fields;

use std::collections::{HashMap, HashSet};

use encoding_rs::Encoding;
use regex::bytes::Regex;

use crate::MAX_OUTPUT;
use crate::js;
use crate::output::Writer;
use crate::stop::{Cancel, Flow, Stop};
use crate::walk::Part;
use crate::word;
use crate::xml::tree::Script;

const MAX_DEPTH: usize = 128;
/// Character styles, and fonts with a code page or a Symbol face.
const MAX_DEFINED: usize = 100_000;

/// The upper halves of IBM437 and IBM850, which `TextDecoder` has no label for.
const DOS_US: &str = concat!(
    "ÇüéâäàåçêëèïîìÄÅ",
    "ÉæÆôöòûùÿÖÜ¢£¥₧ƒ",
    "áíóúñÑªº¿⌐¬½¼¡«»",
    "░▒▓│┤╡╢╖╕╣║╗╝╜╛┐",
    "└┴┬├─┼╞╟╚╔╩╦╠═╬╧",
    "╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀",
    "αßΓπΣσµτΦΘΩδ∞φε∩",
    "≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}",
);
const DOS_MULTILINGUAL: &str = concat!(
    "ÇüéâäàåçêëèïîìÄÅ",
    "ÉæÆôöòûùÿÖÜø£Ø×ƒ",
    "áíóúñÑªº¿®¬½¼¡«»",
    "░▒▓│┤ÁÂÀ©╣║╗╝¢¥┐",
    "└┴┬├─┼ãÃ╚╔╩╦╠═╬¤",
    "ðÐÊËÈıÍÎÏ┘┌█▄¦Ì▀",
    "ÓßÔÒõÕµþÞÚÛÙýÝ¯´",
    "\u{ad}±‗¾¶§÷¸°¨·¹³²■\u{a0}",
);

#[derive(Clone, Copy)]
enum Decoder {
    Whatwg(&'static Encoding),
    Dos(&'static str),
    /// Microsoft's CP10007 differs from the Mac OS 9 table in three places.
    MacCyrillic,
}

impl Decoder {
    fn of_label(label: &str) -> Option<Self> {
        if label == "x-mac-cyrillic" {
            return Some(Self::MacCyrillic);
        }
        Encoding::for_label(label.as_bytes()).map(Self::Whatwg)
    }

    fn of_code_page(page: f64) -> Option<Self> {
        if page == 437.0 {
            return Some(Self::Dos(DOS_US));
        }
        if page == 850.0 {
            return Some(Self::Dos(DOS_MULTILINGUAL));
        }
        // Control words carry whole numbers.
        let label = match page as i64 {
            0 => "windows-1252",
            866 => "ibm866",
            874 => "windows-874",
            932 => "shift_jis",
            936 => "gbk",
            949 => "euc-kr",
            950 => "big5",
            10000 => "macintosh",
            10007 => "x-mac-cyrillic",
            20866 => "koi8-r",
            21866 => "koi8-u",
            28591 => "iso-8859-1",
            28592 => "iso-8859-2",
            28593 => "iso-8859-3",
            28594 => "iso-8859-4",
            28595 => "iso-8859-5",
            28596 => "iso-8859-6",
            28597 => "iso-8859-7",
            28598 => "iso-8859-8",
            28599 => "iso-8859-9",
            28603 => "iso-8859-13",
            28605 => "iso-8859-15",
            54936 => "gb18030",
            65001 => "utf-8",
            page @ 1250..=1258 => return Self::of_label(&format!("windows-{page}")),
            _ => return None,
        };
        if page.is_nan() {
            return None;
        }
        Self::of_label(label)
    }

    /// The code page of a font's `\fcharset`.
    fn of_charset(charset: f64) -> Option<Self> {
        if charset.is_nan() {
            return None;
        }
        Self::of_label(match charset as i64 {
            0 => "windows-1252",
            77 => "macintosh",
            89 => "x-mac-cyrillic",
            128 => "shift_jis",
            129 => "euc-kr",
            134 => "gbk",
            136 => "big5",
            161 => "windows-1253",
            162 => "windows-1254",
            163 => "windows-1258",
            177 => "windows-1255",
            178 => "windows-1256",
            186 => "windows-1257",
            204 => "windows-1251",
            222 => "windows-874",
            238 => "windows-1250",
            255 => "ibm866",
            _ => return None,
        })
    }

    fn decode(self, bytes: &[u8]) -> String {
        match self {
            Self::Whatwg(encoding) => encoding.decode_without_bom_handling(bytes).0.into_owned(),
            Self::Dos(high) => {
                let high: Vec<char> = high.chars().collect();
                bytes
                    .iter()
                    .map(|&byte| match byte.checked_sub(0x80) {
                        None => char::from(byte),
                        Some(at) => high.get(usize::from(at)).copied().unwrap_or('\u{fffd}'),
                    })
                    .collect()
            }
            Self::MacCyrillic => Self::of_label("x-mac-ukrainian")
                .map(|it| it.decode(bytes))
                .unwrap_or_default()
                .replace('Ґ', "¢")
                .replace('ґ', "∂")
                .replace('€', "¤"),
        }
    }
}

/// A control word's number as a key; `NaN` equals itself as in a `Map`.
fn key(value: f64) -> u64 {
    if value.is_nan() {
        u64::MAX
    } else if value == 0.0 {
        0
    } else {
        value.to_bits()
    }
}

/// `Number.isSafeInteger`.
fn safe(value: f64) -> bool {
    value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0
}

#[derive(Default, Clone, Copy)]
struct CharacterStyle {
    based_on: Option<u64>,
    /// `Some(None)` is a chain with no setting, once looked up.
    hidden: Option<Option<bool>>,
    deleted: Option<Option<bool>>,
}

#[derive(Default)]
struct StyleSheet {
    styles: Vec<CharacterStyle>,
    ids: HashMap<u64, usize>,
}

impl StyleSheet {
    fn flag(
        &mut self,
        id: u64,
        flag: impl Fn(&mut CharacterStyle) -> &mut Option<Option<bool>>,
    ) -> Option<bool> {
        let mut at = *self.ids.get(&id)?;
        if let Some(value) = *flag(&mut self.styles[at]) {
            return value;
        }
        let mut visited = Vec::new();
        let mut seen = HashSet::new();
        let mut value = None;
        loop {
            if let Some(found) = *flag(&mut self.styles[at]) {
                value = found;
                break;
            }
            if !seen.insert(at) {
                break;
            }
            visited.push(at);
            match self.styles[at]
                .based_on
                .and_then(|base| self.ids.get(&base))
            {
                Some(&base) => at = base,
                None => break,
            }
        }
        for at in visited {
            *flag(&mut self.styles[at]) = Some(value);
        }
        value
    }
}

#[derive(Clone, Copy)]
struct State {
    skip: bool,
    deleted: Option<bool>,
    hidden_text: Option<bool>,
    style_hidden: bool,
    style_deleted: bool,
    inherited_hidden: bool,
    inherited_deleted: bool,
    in_table: bool,
    uc: u64,
    font: u64,
    font_table: bool,
    font_file: bool,
    list_text: bool,
    stylesheet: bool,
    defined_style: Option<usize>,
    decoder: Decoder,
    script: Option<Script>,
}

impl State {
    fn hidden(&self) -> bool {
        self.skip
            || self.deleted.unwrap_or(self.style_deleted)
            || self.hidden_text.unwrap_or(self.style_hidden)
    }
}

/// What the reader says, on its way to the writer (`rtf`).
struct Emitter<'o> {
    out: &'o mut Writer,
    /// The last character, to space the text after a nested cell.
    last: Option<char>,
    after_nested_cell: bool,
    /// A `\u` half of a surrogate pair waiting for the other.
    high: Option<u16>,
}

/// `[\S\uFEFF]`
fn inked(c: char) -> bool {
    !js::space(c) || c == '\u{feff}'
}

impl Emitter<'_> {
    fn text(&mut self, text: &str) -> Flow {
        if !text.is_empty() && self.high.take().is_some() {
            self.write("\u{fffd}")?;
        }
        self.write(text)
    }

    fn write(&mut self, text: &str) -> Flow {
        let text = if text.contains('\0') {
            std::borrow::Cow::Owned(text.replace('\0', ""))
        } else {
            std::borrow::Cow::Borrowed(text)
        };
        if let Some(first) = text.chars().next() {
            if self.after_nested_cell && self.last.is_some_and(inked) && inked(first) {
                self.out.push(Part::text(" "))?;
            }
            self.after_nested_cell = false;
            self.last = text.chars().next_back();
        }
        self.out.push(Part::text(&text))
    }

    /// One UTF-16 unit, as `String.fromCharCode` writes it.
    fn unit(&mut self, unit: u16) -> Flow {
        if (0xd800..0xdc00).contains(&unit) {
            if self.high.replace(unit).is_some() {
                self.write("\u{fffd}")?;
            }
            return Ok(());
        }
        let text: String = match self.high.take() {
            Some(high) => char::decode_utf16([high, unit])
                .map(|it| it.unwrap_or('\u{fffd}'))
                .collect(),
            None => char::decode_utf16([unit])
                .map(|it| it.unwrap_or('\u{fffd}'))
                .collect(),
        };
        self.write(&text)
    }

    fn column(&mut self) -> Flow {
        self.after_nested_cell = false;
        self.last = Some('\t');
        self.out.push(Part::ColumnGap(1))
    }
}

/// `\r\n` before what a sticky pattern looks for.
fn newlines(source: &[u8], mut at: usize) -> usize {
    while matches!(source.get(at), Some(b'\r' | b'\n')) {
        at += 1;
    }
    at
}

/// The offset after `word` at `at`, if no letter or number continues it.
fn control_word(source: &[u8], at: usize, word: &[u8]) -> Option<usize> {
    let rest = source.get(at..)?.strip_prefix(word)?;
    let number = matches!(rest, [b'0'..=b'9', ..] | [b'-', b'0'..=b'9', ..]);
    if rest.first().is_some_and(u8::is_ascii_alphabetic) || number {
        return None;
    }
    let after = at + word.len();
    Some(after + usize::from(source.get(after) == Some(&b' ')))
}

/// The end of the group that starts at `start`, not counting escaped braces or
/// braces in binary data.
fn group_end(source: &[u8], start: usize, outer: usize) -> Option<usize> {
    let mut depth = outer + 1;
    let mut at = start;
    while depth <= MAX_DEPTH {
        match source.get(at)? {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == outer {
                    return Some(at + 1);
                }
            }
            b'\\' => {
                let rest = &source[at + 1..];
                if rest.len() >= 3
                    && rest[..3].eq_ignore_ascii_case(b"bin")
                    && !rest.get(3).is_some_and(u8::is_ascii_alphabetic)
                {
                    let mut end = at + 4;
                    let digits_start = end;
                    end += usize::from(source.get(end) == Some(&b'-'));
                    let first = end;
                    while source.get(end).is_some_and(u8::is_ascii_digit) {
                        end += 1;
                    }
                    // No length, or a negative one, ends the search.
                    if end == first || first != digits_start {
                        return None;
                    }
                    let size: usize = std::str::from_utf8(&source[first..end])
                        .ok()?
                        .parse()
                        .ok()?;
                    end += usize::from(source.get(end) == Some(&b' '));
                    at = end.checked_add(size)?;
                    continue;
                }
                if matches!(rest.first(), Some(b'\\' | b'{' | b'}')) {
                    at += 2;
                    continue;
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// The body and end of the Unicode half of a `\upr` group.
fn unicode_destination(
    source: &[u8],
    start: usize,
    outer: usize,
    verified: usize,
    cancel: &Cancel,
) -> Flow<Option<(usize, usize)>> {
    let ansi = newlines(source, start);
    if source.get(ansi) != Some(&b'{') {
        return Ok(None);
    }
    // A search passes over binary data of any size, again for each group.
    cancel.check()?;
    let Some(ansi_end) = group_end(source, ansi + 1, outer) else {
        return Ok(None);
    };
    let mut at = newlines(source, ansi_end);
    for expected in [&b"{"[..], b"\\*"] {
        if !source.get(at..).is_some_and(|it| it.starts_with(expected)) {
            return Ok(None);
        }
        at = newlines(source, at + expected.len());
    }
    let Some(body) = control_word(source, at, b"\\ud") else {
        return Ok(None);
    };
    // An enclosing group checked for balance proves its nested groups close.
    let end = if body < verified {
        Some(verified)
    } else {
        cancel.check()?;
        group_end(source, body, outer)
    };
    Ok(end.map(|end| (body, end)))
}

/// Whether a raised or lowered run holds only a number.
fn script_number_run(run: &[u8], uc: u64) -> bool {
    let mut uc = i64::try_from(uc).unwrap_or(i64::MAX);
    let mut text = String::new();
    let mut fallback = 0_i64;
    let mut at = 0;
    let number = |digits: &[u8]| {
        std::str::from_utf8(digits).map_or(f64::NAN, |it| it.parse::<f64>().unwrap_or(f64::NAN))
    };
    let whole = |text: &str| word::numberish(js::trim(text));
    while let Some(&byte) = run.get(at) {
        let mut control = None;
        let mut hex = None;
        let next = match byte {
            b'{' | b'}' => break,
            b'\\' => {
                let letters = run[at + 1..]
                    .iter()
                    .take_while(|it| it.is_ascii_lowercase())
                    .count();
                if letters > 0 {
                    let name_end = at + 1 + letters;
                    let mut end = name_end;
                    end += usize::from(run.get(end) == Some(&b'-'));
                    let digits = run[end..]
                        .iter()
                        .take_while(|it| it.is_ascii_digit())
                        .count();
                    let value_end = if digits > 0 { end + digits } else { name_end };
                    control = Some((&run[at + 1..name_end], &run[name_end..value_end]));
                    value_end + usize::from(run.get(value_end) == Some(&b' '))
                } else {
                    match run.get(at + 1..at + 4) {
                        Some([b'\'', a, b]) if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => {
                            hex = std::str::from_utf8(&run[at + 2..at + 4])
                                .ok()
                                .and_then(|it| u8::from_str_radix(it, 16).ok());
                            at + 4
                        }
                        _ => break,
                    }
                }
            }
            _ => at + 1,
        };
        at = next;
        if matches!(byte, b'\r' | b'\n') {
            continue;
        }
        if fallback != 0 {
            fallback -= 1;
            continue;
        }
        match control {
            Some((name, value)) => {
                if name == b"u" {
                    let code = number(value);
                    let code = if code < 0.0 { code + 65536.0 } else { code };
                    // `fromCharCode` keeps the low 16 bits.
                    let unit = if code.is_finite() {
                        code.rem_euclid(65536.0) as u16
                    } else {
                        0
                    };
                    text.push(char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}'));
                    fallback = uc;
                } else if name == b"uc" {
                    let value = number(value);
                    uc = if value.is_nan() { 0 } else { value as i64 };
                } else if matches!(
                    (name, value),
                    (b"nosupersub" | b"plain", b"") | (b"up" | b"dn", b"0")
                ) {
                    return whole(&text);
                } else if !text.is_empty() && (text_control(name) || symbol(name).is_some()) {
                    return false;
                }
            }
            None => text.push(char::from(hex.unwrap_or(byte))),
        }
    }
    run.get(at) == Some(&b'}') && whole(&text)
}

fn text_control(name: &[u8]) -> bool {
    matches!(
        name,
        b"par" | b"line" | b"sect" | b"page" | b"column" | b"tab" | b"row" | b"cell" | b"nestcell"
    )
}

fn symbol(name: &[u8]) -> Option<&'static str> {
    Some(match name {
        b"endash" => "–",
        b"emdash" => "—",
        b"enspace" => "\u{2002}",
        b"emspace" => "\u{2003}",
        b"qmspace" => "\u{2005}",
        b"lquote" => "‘",
        b"rquote" => "’",
        b"ldblquote" => "“",
        b"rdblquote" => "”",
        b"bullet" => "•",
        b"zwbo" => "\u{200b}",
        b"zwnbo" => "\u{2060}",
        b"zwj" => "\u{200d}",
        b"zwnj" => "\u{200c}",
        b"ltrmark" => "\u{200e}",
        b"rtlmark" => "\u{200f}",
        b"~" => "\u{a0}",
        b"_" => "\u{2011}",
        b"-" => "",
        _ => return None,
    })
}

/// Word's Symbol and Wingdings list bullets.
fn list_bullet(code: u32) -> Option<char> {
    match code {
        0xf0b7 => Some('\u{2022}'),
        0xf0a7 => Some('\u{25aa}'),
        _ => None,
    }
}

struct Reader<'s, 'o> {
    source: &'s [u8],
    cancel: &'s Cancel,
    emit: Emitter<'o>,
    state: State,
    stack: Vec<State>,
    font_charsets: HashMap<u64, Decoder>,
    font_code_pages: HashMap<u64, Decoder>,
    symbol_fonts: HashSet<u64>,
    symbol_charset_fonts: HashSet<u64>,
    default_font: u64,
    /// Bytes of one font waiting to be decoded together.
    encoded: Vec<u8>,
    capacity: usize,
    fallback: u64,
    verified_through: usize,
    styles: StyleSheet,
    footnote_depth: Option<usize>,
    drop_downs: fields::DropDowns<'s>,
    shown_entry: Option<usize>,
    macro_button: Regex,
    font_entry: Regex,
    font_entry_markup: Regex,
}

impl Reader<'_, '_> {
    fn open_group(&mut self) -> Flow {
        self.stack.push(self.state);
        self.state.defined_style = None;
        self.state.inherited_hidden = self.state.style_hidden;
        self.state.inherited_deleted = self.state.style_deleted;
        if self.stack.len() > MAX_DEPTH {
            return Err(Stop::Truncated);
        }
        Ok(())
    }

    fn decoder(&self) -> Decoder {
        let font = &self.state.font;
        self.font_code_pages
            .get(font)
            .or_else(|| self.font_charsets.get(font))
            .copied()
            .unwrap_or(self.state.decoder)
    }

    fn flush(&mut self) -> Flow {
        if self.encoded.is_empty() {
            return Ok(());
        }
        let text = self.decoder().decode(&self.encoded);
        self.encoded.clear();
        self.emit.text(&text)
    }

    /// A character of the text. Only `\cell` separates columns in a table.
    fn character(&mut self, code: u16) -> Flow {
        let code = if self.state.in_table && code == 9 {
            u16::from(b' ')
        } else {
            code
        };
        match self.state.script {
            Some(script) => match char::from_u32(u32::from(code)) {
                Some(c) => {
                    let mut buffer = [0; 4];
                    let shown = word::script_number(c.encode_utf8(&mut buffer), script);
                    self.emit.text(&shown)
                }
                None => self.emit.unit(code),
            },
            None => self.emit.unit(code),
        }
    }

    fn byte(&mut self, byte: u8) -> Flow {
        let bullet = (self.state.list_text
            && self.symbol_charset_fonts.contains(&self.state.font)
            && !self.font_code_pages.contains_key(&self.state.font))
        .then(|| list_bullet(0xf000 + u32::from(byte)))
        .flatten();
        // No multibyte code page here uses bytes below 0x30 as trail bytes.
        if bullet.is_some()
            || (self.encoded.is_empty() && byte < 128)
            || (!self.encoded.is_empty() && byte < 0x30)
        {
            self.flush()?;
            return match bullet {
                Some(bullet) => {
                    let mut buffer = [0; 4];
                    self.emit.text(bullet.encode_utf8(&mut buffer))
                }
                None => self.character(u16::from(byte)),
            };
        }
        if self.encoded.len() == self.capacity {
            self.flush()?;
        }
        self.encoded.push(byte);
        Ok(())
    }

    /// The offset after `MACROBUTTON name ` when its text closes the field.
    fn macro_button(&self, from: usize) -> Option<usize> {
        let window = &self.source[from.min(self.source.len())..];
        let window = &window[..window.len().min(4096)];
        let found = self.macro_button.find(window)?.end();
        let mut at = found;
        loop {
            match window.get(at) {
                Some(b'\\') if at + 1 < window.len() => at += 2,
                Some(b'{' | b'}' | b'\\') | None => break,
                Some(_) => at += 1,
            }
        }
        window.get(at..)?.starts_with(b"}}").then_some(found)
    }

    fn font_entry(&mut self, value: u64, from: usize) {
        self.font_charsets.remove(&value);
        self.font_code_pages.remove(&value);
        self.symbol_charset_fonts.remove(&value);
        let window = &self.source[from.min(self.source.len())..];
        let window = &window[..window.len().min(399)];
        // The name is the entry's own text before `;`, outside groups.
        let entry = self
            .font_entry
            .find(window)
            .map_or(&b""[..], |it| it.as_bytes());
        let name = self.font_entry_markup.replace_all(entry, &b""[..]);
        let name: String = name.iter().map(|&byte| char::from(byte)).collect();
        if js::trim(&name).eq_ignore_ascii_case("symbol;") {
            self.symbol_fonts.insert(value);
        } else {
            self.symbol_fonts.remove(&value);
        }
    }

    /// A control word. `at` is its last byte; the answer is where reading
    /// goes on from.
    fn control(&mut self, name: &[u8], value: f64, mut at: usize) -> Flow<usize> {
        if name == b"upr" {
            let found = unicode_destination(
                self.source,
                at + 1,
                self.stack.len(),
                self.verified_through,
                self.cancel,
            )?;
            if let Some((body, end)) = found {
                self.open_group()?;
                self.verified_through = end;
                at = body - 1;
            }
            return Ok(at);
        }
        if matches!(
            name,
            b"fonttbl"
                | b"colortbl"
                | b"stylesheet"
                | b"info"
                | b"pict"
                | b"object"
                | b"fldinst"
                // Shape properties, and the drawing that repeats a shape.
                | b"sp"
                | b"shprslt"
                | b"header"
                | b"headerf"
                | b"headerl"
                | b"headerr"
                | b"footer"
                | b"footerf"
                | b"footerl"
                | b"footerr"
        ) {
            self.state.skip = true;
        }
        if name == b"fldinst" {
            // A placeholder saved as a MACROBUTTON field has no result; its
            // text is what shows.
            let button = self.macro_button(at + 1);
            let shown = self.stack.last().is_some_and(|field| !field.hidden());
            match button {
                Some(length) if shown => {
                    self.state.skip = false;
                    at += length;
                }
                _ if shown => self.shown_entry = self.drop_downs.choice(at + 1),
                _ => {}
            }
        }
        // A drop-down with no cached result shows the entry it picks.
        if name == b"ffl" && Some(at + 1) == self.shown_entry {
            self.state.skip = false;
        }
        if name == b"stylesheet" {
            self.state.stylesheet = true;
        } else if name == b"cs" && safe(value) {
            let id = key(value);
            if self.state.stylesheet {
                if self.styles.styles.len() >= MAX_DEFINED {
                    return Err(Stop::Truncated);
                }
                self.styles.styles.push(CharacterStyle::default());
                let style = self.styles.styles.len() - 1;
                self.styles.ids.insert(id, style);
                self.state.defined_style = Some(style);
            } else {
                self.state.style_hidden = self
                    .styles
                    .flag(id, |it| &mut it.hidden)
                    .unwrap_or(self.state.inherited_hidden);
                self.state.style_deleted = self
                    .styles
                    .flag(id, |it| &mut it.deleted)
                    .unwrap_or(self.state.inherited_deleted);
            }
        } else if let Some(style) = self.state.defined_style
            && name == b"sbasedon"
            && safe(value)
        {
            self.styles.styles[style].based_on = Some(key(value));
        }
        match name {
            b"fonttbl" => self.state.font_table = true,
            b"fontfile" => self.state.font_file = true,
            b"deff" => {
                self.default_font = key(value);
                self.state.font = self.default_font;
            }
            b"f" => {
                self.state.font = key(value);
                if self.state.font_table {
                    self.font_entry(key(value), at + 1);
                }
            }
            b"fcharset" if self.state.font_table => {
                if value == 1.0 {
                    self.font_charsets.remove(&self.state.font);
                } else if let Some(decoder) = Decoder::of_charset(value) {
                    self.font_charsets.insert(self.state.font, decoder);
                }
                if !self.state.font_file && value == 2.0 {
                    self.symbol_charset_fonts.insert(self.state.font);
                } else if !self.state.font_file {
                    self.symbol_charset_fonts.remove(&self.state.font);
                }
            }
            b"cpg" if self.state.font_table && !self.state.font_file => {
                if let Some(decoder) = Decoder::of_code_page(value) {
                    self.font_code_pages.insert(self.state.font, decoder);
                }
            }
            _ => {}
        }
        match name {
            b"listtext" | b"pntext" => self.state.list_text = true,
            // A paragraph property: it lasts until `\pard`.
            b"intbl" => self.state.in_table = true,
            b"pard" => self.state.in_table = false,
            _ => {}
        }
        // A raised or lowered run keeps its position only when it is a number.
        if matches!(name, b"super" | b"sub" | b"up" | b"dn") {
            let from = (at + 1).min(self.source.len());
            let run = &self.source[from..self.source.len().min(at + 200)];
            let script = if matches!(name, b"sub" | b"dn") {
                Script::Sub
            } else {
                Script::Super
            };
            self.state.script =
                (value != 0.0 && script_number_run(run, self.state.uc)).then_some(script);
        } else if name == b"nosupersub" {
            self.state.script = None;
        }
        self.text_control(name, value)?;
        let fonts = self.font_charsets.len()
            + self.font_code_pages.len()
            + self.symbol_fonts.len()
            + self.symbol_charset_fonts.len();
        if fonts > MAX_DEFINED {
            return Err(Stop::Truncated);
        }
        Ok(at)
    }

    /// Visibility, code pages and the controls that write something.
    fn text_control(&mut self, name: &[u8], value: f64) -> Flow {
        let defined = self.state.defined_style;
        if name == b"deleted" || name == b"v" {
            let on = value != 0.0;
            match (defined, name == b"deleted") {
                (Some(style), true) => self.styles.styles[style].deleted = Some(Some(on)),
                (Some(style), false) => self.styles.styles[style].hidden = Some(Some(on)),
                (None, true) => self.state.deleted = Some(on),
                (None, false) => self.state.hidden_text = Some(on),
            }
        } else if name == b"plain" {
            if let Some(style) = defined {
                self.styles.styles[style].deleted = Some(Some(false));
                self.styles.styles[style].hidden = Some(Some(false));
            }
            let state = &mut self.state;
            state.deleted = None;
            state.hidden_text = None;
            state.style_deleted = false;
            state.inherited_deleted = false;
            state.style_hidden = false;
            state.inherited_hidden = false;
            state.font = self.default_font;
            state.script = None;
        }
        match name {
            b"mac" => {
                if let Some(decoder) = Decoder::of_label("macintosh") {
                    self.state.decoder = decoder;
                }
            }
            b"pc" => self.state.decoder = Decoder::Dos(DOS_US),
            b"pca" => self.state.decoder = Decoder::Dos(DOS_MULTILINGUAL),
            b"ansicpg" => {
                self.state.decoder = Decoder::of_code_page(value)
                    .ok_or(Stop::Invalid("Unsupported RTF code page"))?;
            }
            b"uc" => {
                if !safe(value) || value < 0.0 {
                    return Err(Stop::Invalid("Invalid RTF fallback count"));
                }
                self.state.uc = value as u64;
            }
            b"u" => self.unicode(value)?,
            b"par" | b"line" | b"sect" | b"page" | b"column" if !self.state.hidden() => {
                // A cell's paragraphs share its column.
                let cell = self.state.in_table && matches!(name, b"par" | b"line");
                self.emit.text(if cell { " " } else { "\n" })?;
            }
            // Table structure survives tracked deletions.
            b"row" if !self.state.skip => self.emit.text("\n")?,
            b"cell" if !self.state.skip => self.emit.column()?,
            b"nestcell" if !self.state.skip => self.emit.after_nested_cell = true,
            _ if self.state.hidden() => {}
            b"tab" | b"pmartabql" | b"pmartabqc" | b"pmartabqr" | b"pindtabql" | b"pindtabqc"
            | b"pindtabqr" => self.character(9)?,
            _ => {
                if let Some(text) = symbol(name) {
                    self.emit.text(text)?;
                }
            }
        }
        Ok(())
    }

    fn unicode(&mut self, value: f64) -> Flow {
        let code = if value < 0.0 { value + 65536.0 } else { value };
        // `fromCharCode` keeps the low 16 bits.
        let unit = if code.is_finite() {
            code.rem_euclid(65536.0) as u16
        } else {
            0
        };
        if !self.state.hidden() {
            let whole = safe(code) && (0.0..=f64::from(u32::MAX)).contains(&code);
            let number = if whole { code as u32 } else { 0 };
            let glyph = self
                .state
                .list_text
                .then(|| list_bullet(number))
                .flatten()
                .or_else(|| {
                    self.symbol_fonts
                        .contains(&self.state.font)
                        .then(|| word::symbol_text(Some("Symbol"), Some(&format!("{number:x}"))))
                        .flatten()
                });
            match glyph {
                Some(glyph) => {
                    let mut buffer = [0; 4];
                    self.emit.text(glyph.encode_utf8(&mut buffer))?;
                }
                None => self.character(unit)?,
            }
        }
        self.fallback = self.state.uc;
        Ok(())
    }

    /// What follows a backslash at `at`; returns the last byte read.
    fn escape(&mut self, at: usize) -> Flow<usize> {
        let rest = &self.source[at + 1..self.source.len().min(at + 80)];
        if let [b'\'', a, b, ..] = *rest
            && a.is_ascii_hexdigit()
            && b.is_ascii_hexdigit()
        {
            if self.fallback > 0 {
                self.fallback -= 1;
            } else if !self.state.hidden() {
                let nibble = |it: u8| char::from(it).to_digit(16).unwrap_or(0) as u8;
                self.byte(nibble(a) * 16 + nibble(b))?;
            }
            return Ok(at + 3);
        }
        let letters = rest
            .iter()
            .take_while(|it| it.is_ascii_alphabetic())
            .count();
        if letters > 0 {
            let mut end = letters;
            end += usize::from(rest.get(end) == Some(&b'-'));
            let digits = rest[end..]
                .iter()
                .take_while(|it| it.is_ascii_digit())
                .count();
            let (value, mut end) = if digits > 0 {
                let value = std::str::from_utf8(&rest[letters..end + digits])
                    .ok()
                    .and_then(|it| it.parse::<f64>().ok())
                    .unwrap_or(f64::NAN);
                (value, end + digits)
            } else {
                (f64::NAN, letters)
            };
            end += usize::from(rest.get(end) == Some(&b' '));
            let name = &self.source[at + 1..at + 1 + letters];
            let mut last = at + end;
            if name == b"bin" {
                if !safe(value) || value < 0.0 {
                    return Err(Stop::Invalid("Invalid RTF binary length"));
                }
                last = last.saturating_add(value as usize);
            }
            if self.fallback > 0 {
                self.fallback -= 1;
                return Ok(last);
            }
            self.flush()?;
            return self.control(name, value, last);
        }
        let next = rest.first().copied();
        let at = at + 1;
        if self.fallback > 0 {
            self.fallback -= 1;
        } else if !self.state.hidden()
            && let Some(byte @ (b'\\' | b'{' | b'}')) = next
        {
            self.byte(byte)?;
        } else {
            self.flush()?;
            let starred = next == Some(b'*');
            // Shape instructions can hold a text box, and some writers star
            // character styles in body text.
            let kept = || {
                let word = newlines(self.source, at + 1);
                let rest = self.source.get(word..).unwrap_or_default();
                let shape = rest.len() >= 8
                    && rest[..8].eq_ignore_ascii_case(b"\\shpinst")
                    && !rest.get(8).is_some_and(u8::is_ascii_alphabetic);
                let style = rest
                    .strip_prefix(b"\\cs")
                    .is_some_and(|it| matches!(it, [b'0'..=b'9', ..] | [b'-', b'0'..=b'9', ..]));
                shape || style
            };
            if starred && !kept() {
                self.state.skip = true;
            } else if !self.state.hidden() && matches!(next, Some(b'\n' | b'\r')) {
                // A backslash before a line break is `\par`.
                self.emit
                    .text(if self.state.in_table { " " } else { "\n" })?;
            } else if !self.state.hidden()
                && let Some(next) = next
                && let Some(text) = symbol(&[next])
            {
                self.emit.text(text)?;
            }
        }
        Ok(at)
    }

    fn run(&mut self) -> Flow {
        let mut at = 0;
        let mut steps = 0_u32;
        while at < self.source.len() {
            steps = steps.wrapping_add(1);
            if steps.is_multiple_of(1024) {
                self.cancel.check()?;
            }
            let byte = self.source[at];
            if matches!(byte, b'{' | b'}') {
                self.flush()?;
                self.fallback = 0;
            }
            match byte {
                b'{' => {
                    self.open_group()?;
                    let mut note = newlines(self.source, at + 1);
                    if self.source[note.min(self.source.len())..].starts_with(b"\\*") {
                        note = newlines(self.source, note + 2);
                    }
                    if let Some(end) = control_word(self.source, note, b"\\footnote") {
                        at = end - 1;
                        if self.state.hidden() || self.footnote_depth.is_some() {
                            self.state.skip = true;
                        } else {
                            self.footnote_depth = Some(self.stack.len());
                            self.emit.out.push(Part::RtfNoteStart)?;
                        }
                    }
                }
                b'}' => {
                    if self.footnote_depth == Some(self.stack.len()) {
                        self.footnote_depth = None;
                        self.emit.out.push(Part::RtfNoteEnd)?;
                    }
                    if let Some(state) = self.stack.pop() {
                        self.state = state;
                    }
                }
                b'\\' => at = self.escape(at)?,
                b'\n' | b'\r' => {}
                _ => {
                    if self.fallback > 0 {
                        self.fallback -= 1;
                    } else if !self.state.hidden() {
                        // Printable ASCII goes as one run, except where a byte
                        // may trail a multibyte character.
                        let plain = |it: &u8| matches!(it, 0x20..=0x5b | 0x5d..=0x7a | b'|' | b'~');
                        let length = if self.encoded.is_empty()
                            && self.state.script.is_none()
                            && self.footnote_depth.is_none()
                        {
                            self.source[at..]
                                .iter()
                                .take(MAX_OUTPUT + 1)
                                .take_while(|it| plain(it))
                                .count()
                        } else {
                            0
                        };
                        if length > 0 {
                            let text: String = self.source[at..at + length]
                                .iter()
                                .map(|&it| char::from(it))
                                .collect();
                            self.emit.text(&text)?;
                            at += length - 1;
                        } else {
                            self.byte(byte)?;
                        }
                    } else {
                        let length = self.source[at..]
                            .iter()
                            .take_while(|it| !matches!(it, b'\\' | b'{' | b'}'))
                            .count();
                        at += length.saturating_sub(1);
                    }
                }
            }
            at = at.saturating_add(1);
        }
        self.flush()
    }
}

pub(crate) fn read(source: &[u8], cancel: &Cancel, out: &mut Writer) -> Flow {
    if !source.starts_with(b"{\\rtf") {
        return Err(Stop::Invalid("Invalid RTF document"));
    }
    let pattern = |source| Regex::new(source).map_err(|_| Stop::Invalid("bad pattern"));
    let ansi = Decoder::of_label("windows-1252").ok_or(Stop::Invalid("no decoder"))?;
    let mut reader = Reader {
        source,
        cancel,
        emit: Emitter {
            out,
            last: None,
            after_nested_cell: false,
            high: None,
        },
        state: State {
            skip: false,
            deleted: None,
            hidden_text: None,
            style_hidden: false,
            style_deleted: false,
            inherited_hidden: false,
            inherited_deleted: false,
            in_table: false,
            uc: 1,
            font: 0,
            font_table: false,
            font_file: false,
            list_text: false,
            stylesheet: false,
            defined_style: None,
            decoder: ansi,
            script: None,
        },
        stack: Vec::new(),
        font_charsets: HashMap::new(),
        font_code_pages: HashMap::new(),
        symbol_fonts: HashSet::new(),
        symbol_charset_fonts: HashSet::new(),
        default_font: 0,
        encoded: Vec::new(),
        capacity: source.len().min(MAX_OUTPUT * 4 + 4),
        fallback: 0,
        verified_through: 0,
        styles: StyleSheet::default(),
        footnote_depth: None,
        drop_downs: fields::DropDowns::new(source),
        shown_entry: None,
        macro_button: pattern(r"(?-u)^ *MACROBUTTON +[^\t\n\x0B\x0C\r \xa0\\{}]+ [ \r\n]*")?,
        font_entry: pattern(r"(?-u)^(?:\{[^{}]*\}|[^{};])*;")?,
        font_entry_markup: pattern(r"(?i-u)\{[^{}]*\}|\\[a-z]+-?[0-9]* ?")?,
    };
    reader.run()?;
    if reader.emit.high.take().is_some() {
        reader.emit.write("\u{fffd}")?;
    }
    Ok(())
}
