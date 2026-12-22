//! A serde serializer that writes what `JSON.stringify` writes, straight into
//! a byte buffer.

use serde::ser::{self, Error as _, Serialize};
use serde_json::Error;

use crate::number::{write_f64, write_i64, write_u64};
use crate::scan::find_special;
use crate::utf16::lone_surrogate;

/// The name serde_json's `RawValue` serializes itself under.
const RAW_VALUE: &str = "$serde_json::private::RawValue";

/// The first byte of every surrogate stand-in's UTF-8 form.
const STAND_IN_LEAD: u8 = 0xF4;

const HEX: &[u8; 16] = b"0123456789abcdef";

fn write_unit_escape(out: &mut Vec<u8>, unit: u16) {
    out.extend_from_slice(b"\\u");
    for shift in [12, 8, 4, 0] {
        out.push(HEX[usize::from((unit >> shift) & 0xf)]);
    }
}

fn char_at(text: &str, at: usize) -> Option<char> {
    text.get(at..).and_then(|rest| rest.chars().next())
}

/// Writes `text` as a JSON string literal.
pub(crate) fn write_str(out: &mut Vec<u8>, text: &str) {
    let bytes = text.as_bytes();
    out.push(b'"');
    let mut copied = 0;
    let mut at = find_special(bytes, 0, STAND_IN_LEAD);
    while at < bytes.len() {
        let byte = bytes[at];
        let mut next = at + 1;
        if byte == STAND_IN_LEAD {
            let ch = char_at(text, at);
            let Some(unit) = ch.and_then(lone_surrogate) else {
                at = find_special(bytes, at + 4, STAND_IN_LEAD);
                continue;
            };
            out.extend_from_slice(&bytes[copied..at]);
            next = at + 4;
            // Two halves that were concatenated again are a character, which
            // JSON.stringify writes as it is.
            let low = char_at(text, next)
                .and_then(lone_surrogate)
                .filter(|low| unit < 0xDC00 && *low >= 0xDC00);
            let pair = low.and_then(|low| char::decode_utf16([unit, low]).next()?.ok());
            if let Some(pair) = pair {
                out.extend_from_slice(pair.encode_utf8(&mut [0; 4]).as_bytes());
                next += 4;
            } else {
                write_unit_escape(out, unit);
            }
        } else {
            out.extend_from_slice(&bytes[copied..at]);
            match byte {
                b'"' => out.extend_from_slice(b"\\\""),
                b'\\' => out.extend_from_slice(b"\\\\"),
                0x08 => out.extend_from_slice(b"\\b"),
                b'\t' => out.extend_from_slice(b"\\t"),
                b'\n' => out.extend_from_slice(b"\\n"),
                0x0C => out.extend_from_slice(b"\\f"),
                b'\r' => out.extend_from_slice(b"\\r"),
                _ => write_unit_escape(out, u16::from(byte)),
            }
        }
        copied = next;
        at = find_special(bytes, next, STAND_IN_LEAD);
    }
    out.extend_from_slice(&bytes[copied..]);
    out.push(b'"');
}

/// A key JavaScript orders as an array index: the canonical decimal form of
/// an integer below 2^32 - 1.
#[must_use]
pub fn array_index(key: &str) -> Option<u32> {
    let bytes = key.as_bytes();
    if !bytes.first().is_some_and(u8::is_ascii_digit)
        || bytes.len() > 10
        || (bytes.len() > 1 && bytes[0] == b'0')
        || !bytes.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    key.parse().ok().filter(|index| *index != u32::MAX)
}

pub(crate) struct Writer<'a> {
    pub(crate) out: &'a mut Vec<u8>,
    pub(crate) pretty: bool,
    pub(crate) depth: usize,
    /// Past this many bytes in `out`, no further entry is written.
    pub(crate) limit: usize,
}

impl Writer<'_> {
    fn within_limit(&self) -> Result<(), Error> {
        if self.out.len() > self.limit {
            return Err(Error::custom("too long"));
        }
        Ok(())
    }

    fn newline(&mut self) {
        self.out.push(b'\n');
        for _ in 0..self.depth {
            self.out.extend_from_slice(b"  ");
        }
    }

    fn open(&mut self, bracket: u8) {
        self.out.push(bracket);
        self.depth += 1;
    }

    fn separate(&mut self, first: bool) {
        if !first {
            self.out.push(b',');
        }
        if self.pretty {
            self.newline();
        }
    }

    fn close(&mut self, bracket: u8, empty: bool) {
        self.depth -= 1;
        if self.pretty && !empty {
            self.newline();
        }
        self.out.push(bracket);
    }

    /// `{"variant":` of an externally tagged enum variant.
    fn open_variant(&mut self, variant: &str) {
        self.open(b'{');
        self.separate(true);
        write_str(self.out, variant);
        self.colon();
    }

    fn colon(&mut self) {
        self.out.push(b':');
        if self.pretty {
            self.out.push(b' ');
        }
    }
}

/// An open array or object.
pub(crate) struct Compound<'a, 'b> {
    writer: &'a mut Writer<'b>,
    empty: bool,
    /// Whether to close the object around an enum variant too.
    variant: bool,
    /// Where an object's first entry begins.
    body: usize,
    /// The object's last array-index key, whether it has had another key, and
    /// whether that has put its keys out of JavaScript's order.
    last_index: Option<u32>,
    named: bool,
    unsorted: bool,
    /// The text of a `RawValue`, which is written as it is.
    raw: bool,
}

impl<'a, 'b> Compound<'a, 'b> {
    fn new(writer: &'a mut Writer<'b>, bracket: u8, variant: bool) -> Self {
        writer.open(bracket);
        let body = writer.out.len();
        Self {
            writer,
            empty: true,
            variant,
            body,
            last_index: None,
            named: false,
            unsorted: false,
            raw: false,
        }
    }

    fn element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.writer.within_limit()?;
        self.writer.separate(self.empty);
        self.empty = false;
        value.serialize(&mut *self.writer)
    }

    fn note_index(&mut self, index: Option<u32>) {
        match index {
            Some(index) => {
                self.unsorted |= self.named || self.last_index.is_some_and(|last| last > index);
                self.last_index = Some(index);
            }
            None => self.named = true,
        }
    }

    fn field<T: Serialize + ?Sized>(&mut self, key: &str, value: &T) -> Result<(), Error> {
        self.writer.within_limit()?;
        self.writer.separate(self.empty);
        self.empty = false;
        self.note_index(array_index(key));
        write_str(self.writer.out, key);
        self.writer.colon();
        value.serialize(&mut *self.writer)
    }

    fn end_array(self) -> Result<(), Error> {
        self.writer.close(b']', self.empty);
        if self.variant {
            self.writer.close(b'}', false);
        }
        Ok(())
    }

    fn end_object(self) -> Result<(), Error> {
        if self.unsorted {
            reorder(self.writer.out, self.body);
        }
        self.writer.close(b'}', self.empty);
        if self.variant {
            self.writer.close(b'}', false);
        }
        Ok(())
    }
}

/// Puts the array-index keys of the object whose entries start at `body` first,
/// in ascending order. Rare, so the entries are found by reading what was
/// written instead of being recorded on every object.
fn reorder(out: &mut Vec<u8>, body: usize) {
    let text = out.split_off(body);
    let mut entries: Vec<(Option<u32>, &[u8])> = Vec::new();
    let (mut depth, mut in_string, mut escaped, mut start) = (0usize, false, false, 0);
    for (at, &byte) in text.iter().enumerate() {
        if in_string {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            b',' if depth == 0 => {
                entries.push((None, &text[start..at]));
                start = at + 1;
            }
            _ => {}
        }
    }
    entries.push((None, &text[start..]));
    // The newline and indent before each entry, the same for all of them.
    let lead = text.iter().position(|&byte| byte == b'"').unwrap_or(0);
    for entry in &mut entries {
        entry.1 = entry.1.get(lead..).unwrap_or_default();
        // An index has no escapes, so the key ends at the next quote.
        let key = entry.1.get(1..).and_then(|key| {
            let end = key.iter().position(|&byte| byte == b'"')?;
            std::str::from_utf8(&key[..end]).ok()
        });
        entry.0 = key.and_then(array_index);
    }
    // Stable: the other keys keep their order.
    entries.sort_by_key(|(index, _)| index.map_or((1, 0), |index| (0, index)));
    for (position, (_, entry)) in entries.iter().enumerate() {
        if position > 0 {
            out.push(b',');
        }
        out.extend_from_slice(&text[..lead]);
        out.extend_from_slice(entry);
    }
}

impl<'a, 'b> ser::Serializer for &'a mut Writer<'b> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Compound<'a, 'b>;
    type SerializeTuple = Compound<'a, 'b>;
    type SerializeTupleStruct = Compound<'a, 'b>;
    type SerializeTupleVariant = Compound<'a, 'b>;
    type SerializeMap = Compound<'a, 'b>;
    type SerializeStruct = Compound<'a, 'b>;
    type SerializeStructVariant = Compound<'a, 'b>;

    fn serialize_bool(self, v: bool) -> Result<(), Error> {
        self.out
            .extend_from_slice(if v { b"true" } else { b"false" });
        Ok(())
    }

    fn serialize_i8(self, v: i8) -> Result<(), Error> {
        self.serialize_i64(v.into())
    }

    fn serialize_i16(self, v: i16) -> Result<(), Error> {
        self.serialize_i64(v.into())
    }

    fn serialize_i32(self, v: i32) -> Result<(), Error> {
        self.serialize_i64(v.into())
    }

    fn serialize_i64(self, v: i64) -> Result<(), Error> {
        write_i64(self.out, v);
        Ok(())
    }

    fn serialize_i128(self, v: i128) -> Result<(), Error> {
        match i64::try_from(v) {
            Ok(v) => write_i64(self.out, v),
            #[allow(clippy::cast_precision_loss)]
            Err(_) => write_f64(self.out, v as f64),
        }
        Ok(())
    }

    fn serialize_u8(self, v: u8) -> Result<(), Error> {
        self.serialize_u64(v.into())
    }

    fn serialize_u16(self, v: u16) -> Result<(), Error> {
        self.serialize_u64(v.into())
    }

    fn serialize_u32(self, v: u32) -> Result<(), Error> {
        self.serialize_u64(v.into())
    }

    fn serialize_u64(self, v: u64) -> Result<(), Error> {
        write_u64(self.out, v);
        Ok(())
    }

    fn serialize_u128(self, v: u128) -> Result<(), Error> {
        match u64::try_from(v) {
            Ok(v) => write_u64(self.out, v),
            #[allow(clippy::cast_precision_loss)]
            Err(_) => write_f64(self.out, v as f64),
        }
        Ok(())
    }

    fn serialize_f32(self, v: f32) -> Result<(), Error> {
        self.serialize_f64(v.into())
    }

    fn serialize_f64(self, v: f64) -> Result<(), Error> {
        write_f64(self.out, v);
        Ok(())
    }

    fn serialize_char(self, v: char) -> Result<(), Error> {
        self.serialize_str(v.encode_utf8(&mut [0; 4]))
    }

    fn serialize_str(self, v: &str) -> Result<(), Error> {
        write_str(self.out, v);
        Ok(())
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<(), Error> {
        v.serialize(self)
    }

    fn serialize_none(self) -> Result<(), Error> {
        self.serialize_unit()
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), Error> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), Error> {
        self.out.extend_from_slice(b"null");
        Ok(())
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<(), Error> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<(), Error> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        self.open_variant(variant);
        value.serialize(&mut *self)?;
        self.close(b'}', false);
        Ok(())
    }

    fn serialize_seq(self, _len: Option<usize>) -> Result<Compound<'a, 'b>, Error> {
        Ok(Compound::new(self, b'[', false))
    }

    fn serialize_tuple(self, _len: usize) -> Result<Compound<'a, 'b>, Error> {
        Ok(Compound::new(self, b'[', false))
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Compound<'a, 'b>, Error> {
        Ok(Compound::new(self, b'[', false))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Compound<'a, 'b>, Error> {
        self.open_variant(variant);
        Ok(Compound::new(self, b'[', true))
    }

    fn serialize_map(self, _len: Option<usize>) -> Result<Compound<'a, 'b>, Error> {
        Ok(Compound::new(self, b'{', false))
    }

    fn serialize_struct(self, name: &'static str, _len: usize) -> Result<Compound<'a, 'b>, Error> {
        if name == RAW_VALUE {
            let body = self.out.len();
            return Ok(Compound {
                writer: self,
                empty: true,
                variant: false,
                body,
                last_index: None,
                named: false,
                unsorted: false,
                raw: true,
            });
        }
        Ok(Compound::new(self, b'{', false))
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Compound<'a, 'b>, Error> {
        self.open_variant(variant);
        Ok(Compound::new(self, b'{', true))
    }
}

impl ser::SerializeSeq for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.element(value)
    }

    fn end(self) -> Result<(), Error> {
        self.end_array()
    }
}

impl ser::SerializeTuple for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.element(value)
    }

    fn end(self) -> Result<(), Error> {
        self.end_array()
    }
}

impl ser::SerializeTupleStruct for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.element(value)
    }

    fn end(self) -> Result<(), Error> {
        self.end_array()
    }
}

impl ser::SerializeTupleVariant for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.element(value)
    }

    fn end(self) -> Result<(), Error> {
        self.end_array()
    }
}

impl ser::SerializeMap for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Error> {
        self.writer.within_limit()?;
        self.writer.separate(self.empty);
        self.empty = false;
        let at = self.writer.out.len();
        key.serialize(KeyWriter {
            out: self.writer.out,
        })?;
        // Only a key that starts with a digit can be an array index, and an
        // index is written without escapes.
        let written = &self.writer.out[at + 1..self.writer.out.len() - 1];
        let index = written
            .first()
            .filter(|byte| byte.is_ascii_digit())
            .and_then(|_| std::str::from_utf8(written).ok())
            .and_then(array_index);
        self.note_index(index);
        self.writer.colon();
        Ok(())
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        value.serialize(&mut *self.writer)
    }

    fn end(self) -> Result<(), Error> {
        self.end_object()
    }
}

impl ser::SerializeStruct for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        if self.raw {
            // The one field of a `RawValue` is its JSON text.
            let text = serde_json::to_value(value)?;
            let text = text.as_str().ok_or_else(|| Error::custom("raw value"))?;
            self.writer.out.extend_from_slice(text.as_bytes());
            return Ok(());
        }
        self.field(key, value)
    }

    fn end(self) -> Result<(), Error> {
        if self.raw {
            return Ok(());
        }
        self.end_object()
    }
}

impl ser::SerializeStructVariant for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        self.field(key, value)
    }

    fn end(self) -> Result<(), Error> {
        self.end_object()
    }
}

/// Writes a map key, which is always a string.
struct KeyWriter<'a> {
    out: &'a mut Vec<u8>,
}

impl KeyWriter<'_> {
    fn quoted(self, write: impl FnOnce(&mut Vec<u8>)) -> Result<(), Error> {
        self.out.push(b'"');
        write(self.out);
        self.out.push(b'"');
        Ok(())
    }
}

fn not_a_key() -> Error {
    Error::custom("key must be a string")
}

macro_rules! integer_keys {
    ($($method:ident($type:ty) => $write:ident as $wide:ty,)*) => {$(
        fn $method(self, v: $type) -> Result<(), Error> {
            self.quoted(|out| $write(out, <$wide>::from(v)))
        }
    )*};
}

impl ser::Serializer for KeyWriter<'_> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = ser::Impossible<(), Error>;
    type SerializeTuple = ser::Impossible<(), Error>;
    type SerializeTupleStruct = ser::Impossible<(), Error>;
    type SerializeTupleVariant = ser::Impossible<(), Error>;
    type SerializeMap = ser::Impossible<(), Error>;
    type SerializeStruct = ser::Impossible<(), Error>;
    type SerializeStructVariant = ser::Impossible<(), Error>;

    integer_keys! {
        serialize_i8(i8) => write_i64 as i64,
        serialize_i16(i16) => write_i64 as i64,
        serialize_i32(i32) => write_i64 as i64,
        serialize_i64(i64) => write_i64 as i64,
        serialize_u8(u8) => write_u64 as u64,
        serialize_u16(u16) => write_u64 as u64,
        serialize_u32(u32) => write_u64 as u64,
        serialize_u64(u64) => write_u64 as u64,
        serialize_f32(f32) => write_f64 as f64,
        serialize_f64(f64) => write_f64 as f64,
    }

    fn serialize_str(self, v: &str) -> Result<(), Error> {
        write_str(self.out, v);
        Ok(())
    }

    fn serialize_char(self, v: char) -> Result<(), Error> {
        self.serialize_str(v.encode_utf8(&mut [0; 4]))
    }

    fn serialize_bool(self, v: bool) -> Result<(), Error> {
        self.serialize_str(if v { "true" } else { "false" })
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<(), Error> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        value.serialize(self)
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), Error> {
        value.serialize(self)
    }

    fn serialize_bytes(self, _v: &[u8]) -> Result<(), Error> {
        Err(not_a_key())
    }

    fn serialize_none(self) -> Result<(), Error> {
        Err(not_a_key())
    }

    fn serialize_unit(self) -> Result<(), Error> {
        Err(not_a_key())
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<(), Error> {
        Err(not_a_key())
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _value: &T,
    ) -> Result<(), Error> {
        Err(not_a_key())
    }

    fn serialize_seq(self, _len: Option<usize>) -> Result<Self::SerializeSeq, Error> {
        Err(not_a_key())
    }

    fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, Error> {
        Err(not_a_key())
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleStruct, Error> {
        Err(not_a_key())
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleVariant, Error> {
        Err(not_a_key())
    }

    fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap, Error> {
        Err(not_a_key())
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStruct, Error> {
        Err(not_a_key())
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStructVariant, Error> {
        Err(not_a_key())
    }
}
