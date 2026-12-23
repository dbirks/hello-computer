//! Small, safe XKB text keymap reader used by the EIS input path.

use std::collections::HashMap;

use super::keysym::{keysym_for_char, symbol_char, symbol_keysym};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyChoice {
    /// Linux evdev key code (XKB keycode minus eight).
    pub keycode: u32,
    pub shift: bool,
}

#[derive(Debug, Default)]
pub struct Keymap {
    by_name: HashMap<String, KeyChoice>,
    by_keysym: HashMap<u32, KeyChoice>,
    by_char: HashMap<char, KeyChoice>,
}

impl Keymap {
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let keycodes = parse_keycodes(section(text, "xkb_keycodes").unwrap_or(text));
        let symbols = section(text, "xkb_symbols").unwrap_or(text);
        let mut map = Self::default();
        for (name, body) in key_blocks(symbols) {
            let Some(xkb_keycode) = keycodes.get(name).copied() else {
                continue;
            };
            let keycode = xkb_keycode.saturating_sub(8);
            for (level, symbol) in first_symbol_levels(body).into_iter().enumerate().take(2) {
                let choice = KeyChoice {
                    keycode,
                    shift: level == 1,
                };
                map.by_name.insert(symbol.clone(), choice);
                if let Some(keysym) = symbol_keysym(&symbol) {
                    map.by_keysym.entry(keysym).or_insert(choice);
                }
                if let Some(character) = symbol_char(&symbol) {
                    map.by_char.entry(character).or_insert(choice);
                }
            }
        }
        map
    }

    #[must_use]
    pub fn choice_for_char(&self, character: char) -> Option<KeyChoice> {
        self.by_char
            .get(&character)
            .copied()
            .or_else(|| self.choice_for_keysym(keysym_for_char(character)))
    }

    #[must_use]
    pub fn choice_for_keysym(&self, keysym: u32) -> Option<KeyChoice> {
        self.by_keysym.get(&keysym).copied()
    }

    #[must_use]
    pub fn choice_for_name(&self, name: &str) -> Option<KeyChoice> {
        self.by_name.get(name).copied()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }
}

fn section<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let start = text.find(name)?;
    let after_name = &text[start + name.len()..];
    let open = after_name.find('{')?;
    let body_start = start + name.len() + open + 1;
    let body_end = matching_brace(&text[body_start..])?;
    Some(&text[body_start..body_start + body_end])
}

fn parse_keycodes(text: &str) -> HashMap<String, u32> {
    let mut result = HashMap::new();
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('>') else {
            break;
        };
        let name = rest[..end].to_owned();
        rest = &rest[end + 1..];
        let Some(equal) = rest.find('=') else {
            continue;
        };
        let after_equal = &rest[equal + 1..];
        let Some(semicolon) = after_equal.find(';') else {
            break;
        };
        if let Ok(code) = after_equal[..semicolon].trim().parse::<u32>() {
            result.insert(name, code);
        }
        rest = &after_equal[semicolon + 1..];
    }
    result
}

fn key_blocks(text: &str) -> Vec<(&str, &str)> {
    let mut blocks = Vec::new();
    let mut rest = text;
    while let Some(key) = rest.find("key") {
        let after_key = &rest[key + 3..];
        if !after_key.starts_with(char::is_whitespace) {
            rest = after_key;
            continue;
        }
        let Some(open) = after_key.find('<') else {
            break;
        };
        let Some(close) = after_key[open + 1..].find('>') else {
            break;
        };
        let name_end = open + 1 + close;
        let name = &after_key[open + 1..name_end];
        let after_name = &after_key[name_end + 1..];
        let Some(body_open) = after_name.find('{') else {
            break;
        };
        let body_start = name_end + 1 + body_open + 1;
        let Some(body_end) = matching_brace(&after_key[body_start..]) else {
            break;
        };
        blocks.push((name, &after_key[body_start..body_start + body_end]));
        rest = &after_key[body_start + body_end + 1..];
    }
    blocks
}

fn matching_brace(text: &str) -> Option<usize> {
    let mut depth = 0_u32;
    let mut quoted = false;
    let mut escaped = false;
    for (index, character) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if character == '\\' && quoted {
            escaped = true;
            continue;
        }
        if character == '"' {
            quoted = !quoted;
            continue;
        }
        if quoted {
            continue;
        }
        match character {
            '{' => depth += 1,
            '}' if depth == 0 => return Some(index),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn first_symbol_levels(body: &str) -> Vec<String> {
    let (open, close) = if let Some(symbols) = body.find("symbols") {
        let after_symbols = &body[symbols..];
        let Some(equal) = after_symbols.find('=') else {
            return Vec::new();
        };
        let after_equal = &after_symbols[equal + 1..];
        let Some(open) = after_equal.find('[') else {
            return Vec::new();
        };
        let open = symbols + equal + 1 + open;
        let Some(close) = body[open + 1..].find(']') else {
            return Vec::new();
        };
        (open, open + 1 + close)
    } else {
        let Some(open) = body.find('[') else {
            return Vec::new();
        };
        let Some(close) = body[open + 1..].find(']') else {
            return Vec::new();
        };
        (open, open + 1 + close)
    };
    body[open + 1..close]
        .split(',')
        .map(|symbol| symbol.trim().to_owned())
        .filter(|symbol| !symbol.is_empty() && symbol != "NoSymbol")
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_us_keycodes_and_shift() {
        let map = Keymap::parse(
            "xkb_keymap { xkb_keycodes { <ESC> = 9; <AD01> = 24; <LSFT> = 50; }; \
             xkb_symbols { key <ESC> { [ Escape ] }; key <AD01> { [ q, Q ] }; \
             key <LSFT> { [ Shift_L ] }; }; };",
        );
        assert_eq!(
            map.choice_for_char('q'),
            Some(KeyChoice {
                keycode: 16,
                shift: false
            })
        );
        assert_eq!(
            map.choice_for_char('Q'),
            Some(KeyChoice {
                keycode: 16,
                shift: true
            })
        );
        assert_eq!(
            map.choice_for_name("Escape"),
            Some(KeyChoice {
                keycode: 1,
                shift: false
            })
        );
        assert_eq!(
            map.choice_for_name("Shift_L"),
            Some(KeyChoice {
                keycode: 42,
                shift: false
            })
        );
    }

    #[test]
    fn reads_grouped_xkb_symbols() {
        let map = Keymap::parse(
            "xkb_keycodes { <AD01> = 24; <LSFT> = 50; }; \
             xkb_symbols { key <AD01> { type= \"FOUR_LEVEL\", \
             symbols[Group1]= [ q, Q, Greek_omega, Greek_Omega ] }; \
             key <LSFT> { symbols[Group1]= [ Shift_L ] }; };",
        );
        assert_eq!(
            map.choice_for_char('q').map(|choice| choice.keycode),
            Some(16)
        );
        assert_eq!(
            map.choice_for_char('Q'),
            Some(KeyChoice {
                keycode: 16,
                shift: true
            })
        );
    }

    #[test]
    fn unicode_names_are_supported() {
        let map = Keymap::parse(
            "xkb_keycodes { <AE01> = 10; }; xkb_symbols { key <AE01> { [ U00E9, U2713 ] }; };",
        );
        assert_eq!(
            map.choice_for_char('é').map(|choice| choice.keycode),
            Some(2)
        );
        assert_eq!(
            map.choice_for_char('✓').map(|choice| choice.keycode),
            Some(2)
        );
    }
}
