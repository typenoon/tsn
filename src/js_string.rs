//! HIR string values and property names use the checker's cooked string
//! representation. It is valid UTF-8 even for unpaired JS surrogates.

/// For text that bypassed the scanner, such as a text import or a raw template.
pub(crate) fn cook(s: &str) -> String {
    tsrs_core::stringutil::encode_js_string(s).into_owned()
}

/// Read code units without interpreting the checker's internal escape characters
/// as JavaScript data. A supplementary code point yields two units.
pub(crate) fn units(mut s: &str) -> impl Iterator<Item = u16> + '_ {
    let mut low = None;
    std::iter::from_fn(move || {
        if let Some(unit) = low.take() {
            return Some(unit);
        }
        let &first = s.as_bytes().first()?;
        if first.is_ascii() {
            s = &s[1..];
            return Some(first as u16);
        }
        let (cp, width) = tsrs_core::stringutil::decode_js_string_rune(s);
        s = &s[width..];
        if cp < 0x10000 {
            return Some(cp as u16);
        }
        let v = cp - 0x10000;
        low = Some((0xdc00 + (v & 0x3ff)) as u16);
        Some((0xd800 + (v >> 10)) as u16)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cooked_code_units() {
        for unit in 0xd800..=0xdfff {
            let text = tsrs_core::stringutil::encode_js_string_rune(unit);
            assert!(units(&text).eq([unit as u16]));
        }
        let raw = "aé日😀\u{fdd0}\u{fde0}\u{fde0}\u{fdef}";
        assert!(units(&cook(raw)).eq(raw.encode_utf16()));
    }
}
