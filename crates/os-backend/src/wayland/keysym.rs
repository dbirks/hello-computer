//! XKB keysym names and Unicode conversion helpers.

#[must_use]
pub fn keysym_for_char(character: char) -> u32 {
    match character {
        '\n' | '\r' => 0xff0d,
        '\t' => 0xff09,
        '\u{8}' => 0xff08,
        '\u{1b}' => 0xff1b,
        c if (c as u32) <= 0xff => c as u32,
        c => 0x0100_0000 | (c as u32),
    }
}

#[must_use]
pub fn symbol_keysym(symbol: &str) -> Option<u32> {
    if let Some(hex) = symbol.strip_prefix('U') {
        return u32::from_str_radix(hex, 16).ok();
    }
    if let Some(hex) = symbol.strip_prefix("0x") {
        return u32::from_str_radix(hex, 16).ok();
    }
    if symbol.chars().count() == 1 {
        return symbol.chars().next().map(keysym_for_char);
    }
    named_keysym(symbol).or_else(|| latin1_keysym(symbol))
}

#[must_use]
pub fn symbol_char(symbol: &str) -> Option<char> {
    if let Some(hex) = symbol.strip_prefix('U') {
        return u32::from_str_radix(hex, 16).ok().and_then(char::from_u32);
    }
    if symbol.chars().count() == 1 {
        return symbol.chars().next();
    }
    if let Some(value) = symbol_keysym(symbol) {
        let codepoint = if value & 0xff00_0000 == 0x0100_0000 {
            value & 0x00ff_ffff
        } else {
            value
        };
        if (0x20..=0xff).contains(&codepoint) {
            return char::from_u32(codepoint);
        }
    }
    named_char(symbol)
}

fn named_keysym(name: &str) -> Option<u32> {
    Some(match name {
        "Escape" => 0xff1b,
        "Return" | "Enter" => 0xff0d,
        "Tab" => 0xff09,
        "BackSpace" => 0xff08,
        "Delete" => 0xffff,
        "space" => 0x20,
        "Left" => 0xff51,
        "Up" => 0xff52,
        "Right" => 0xff53,
        "Down" => 0xff54,
        "Home" => 0xff50,
        "End" => 0xff57,
        "Page_Up" => 0xff55,
        "Page_Down" => 0xff56,
        "Shift_L" => 0xffe1,
        "Shift_R" => 0xffe2,
        "Control_L" => 0xffe3,
        "Control_R" => 0xffe4,
        "Alt_L" => 0xffe9,
        "Alt_R" => 0xffea,
        "Super_L" => 0xffeb,
        "Super_R" => 0xffec,
        _ => return punctuation_keysym(name),
    })
}

fn punctuation_keysym(name: &str) -> Option<u32> {
    Some(match name {
        "exclam" => b'!' as u32,
        "quotedbl" => b'"' as u32,
        "numbersign" => b'#' as u32,
        "dollar" => b'$' as u32,
        "percent" => b'%' as u32,
        "ampersand" => b'&' as u32,
        "apostrophe" => b'\'' as u32,
        "parenleft" => b'(' as u32,
        "parenright" => b')' as u32,
        "asterisk" => b'*' as u32,
        "plus" => b'+' as u32,
        "comma" => b',' as u32,
        "minus" => b'-' as u32,
        "period" => b'.' as u32,
        "slash" => b'/' as u32,
        "colon" => b':' as u32,
        "semicolon" => b';' as u32,
        "less" => b'<' as u32,
        "equal" => b'=' as u32,
        "greater" => b'>' as u32,
        "question" => b'?' as u32,
        "at" => b'@' as u32,
        "bracketleft" => b'[' as u32,
        "backslash" => b'\\' as u32,
        "bracketright" => b']' as u32,
        "asciicircum" => b'^' as u32,
        "underscore" => b'_' as u32,
        "grave" => b'`' as u32,
        "braceleft" => b'{' as u32,
        "bar" => b'|' as u32,
        "braceright" => b'}' as u32,
        "asciitilde" => b'~' as u32,
        _ => return latin1_keysym(name),
    })
}

fn latin1_keysym(name: &str) -> Option<u32> {
    named_char(name).map(|character| character as u32)
}

fn named_char(name: &str) -> Option<char> {
    Some(match name {
        "eacute" => 'é',
        "Eacute" => 'É',
        "ccedilla" => 'ç',
        "Ccedilla" => 'Ç',
        "ntilde" => 'ñ',
        "Ntilde" => 'Ñ',
        "adiaeresis" => 'ä',
        "Adieresis" => 'Ä',
        "odiaeresis" => 'ö',
        "Odieresis" => 'Ö',
        "udiaeresis" => 'ü',
        "Udiaeresis" => 'Ü',
        "checkmark" => '✓',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_keysyms_round_trip() {
        assert_eq!(symbol_char("U00E9"), Some('é'));
        assert_eq!(symbol_keysym("U2713"), Some(0x2713));
        assert_eq!(keysym_for_char('✓'), 0x0100_2713);
    }
}
