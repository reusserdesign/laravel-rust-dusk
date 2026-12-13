//! WebDriver's key codes, which Dusk names in braces, such as `{enter}`.

/// The code WebDriver uses for the key named `name`, such as `enter` or `shift`, case-insensitive.
/// These are the names of php-webdriver's `WebDriverKeys` constants, which Dusk accepts.
#[must_use]
pub fn code(name: &str) -> Option<char> {
    let code = match name.to_ascii_lowercase().as_str() {
        "null" => '\u{E000}',
        "cancel" => '\u{E001}',
        "help" => '\u{E002}',
        "backspace" | "back_space" => '\u{E003}',
        "tab" => '\u{E004}',
        "clear" => '\u{E005}',
        "return" | "return_key" => '\u{E006}',
        "enter" => '\u{E007}',
        "shift" | "left_shift" => '\u{E008}',
        "control" | "left_control" => '\u{E009}',
        "alt" | "left_alt" => '\u{E00A}',
        "pause" => '\u{E00B}',
        "escape" => '\u{E00C}',
        "space" => '\u{E00D}',
        "page_up" | "pageup" => '\u{E00E}',
        "page_down" | "pagedown" => '\u{E00F}',
        "end" => '\u{E010}',
        "home" => '\u{E011}',
        "arrow_left" | "left" => '\u{E012}',
        "arrow_up" | "up" => '\u{E013}',
        "arrow_right" | "right" => '\u{E014}',
        "arrow_down" | "down" => '\u{E015}',
        "insert" => '\u{E016}',
        "delete" => '\u{E017}',
        "semicolon" => '\u{E018}',
        "equals" => '\u{E019}',
        "numpad0" => '\u{E01A}',
        "numpad1" => '\u{E01B}',
        "numpad2" => '\u{E01C}',
        "numpad3" => '\u{E01D}',
        "numpad4" => '\u{E01E}',
        "numpad5" => '\u{E01F}',
        "numpad6" => '\u{E020}',
        "numpad7" => '\u{E021}',
        "numpad8" => '\u{E022}',
        "numpad9" => '\u{E023}',
        "multiply" => '\u{E024}',
        "add" => '\u{E025}',
        "separator" => '\u{E026}',
        "subtract" => '\u{E027}',
        "decimal" => '\u{E028}',
        "divide" => '\u{E029}',
        "f1" => '\u{E031}',
        "f2" => '\u{E032}',
        "f3" => '\u{E033}',
        "f4" => '\u{E034}',
        "f5" => '\u{E035}',
        "f6" => '\u{E036}',
        "f7" => '\u{E037}',
        "f8" => '\u{E038}',
        "f9" => '\u{E039}',
        "f10" => '\u{E03A}',
        "f11" => '\u{E03B}',
        "f12" => '\u{E03C}',
        "meta" | "command" => '\u{E03D}',
        "zenkaku_hankaku" => '\u{E040}',
        _ => return None,
    };
    Some(code)
}

/// A key given as Dusk gives keys: a key name in braces, such as `{enter}`, becomes its code, and
/// anything else is typed as it is.
///
/// # Panics
///
/// Panics when the braces name no key.
#[must_use]
pub fn parse(key: &str) -> String {
    match key.strip_prefix('{').and_then(|rest| rest.strip_suffix('}')) {
        Some(name) => code(name)
            .unwrap_or_else(|| panic!("there's no key named `{name}`"))
            .to_string(),
        None => key.to_owned(),
    }
}

/// Keys pressed together, as Dusk's `['{shift}', 'taylor']`: the keys are held while the rest is
/// typed, then released. Pass the result to [`keys`](crate::Steps::keys) among other keys:
///
/// ```
/// let keys = ["{enter}".to_owned(), dusk::chord(["{shift}", "taylor"]), "swift".to_owned()];
/// # let _ = keys;
/// ```
pub fn chord<I: IntoIterator<Item = S>, S: AsRef<str>>(keys: I) -> String {
    let mut chord: String = keys.into_iter().map(|key| parse(key.as_ref())).collect();
    chord.push('\u{E000}');
    chord
}

/// Every key, encoded for WebDriver, in one string.
pub fn encode<I: IntoIterator<Item = S>, S: AsRef<str>>(keys: I) -> String {
    keys.into_iter().map(|key| parse(key.as_ref())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_braces_become_codes() {
        assert_eq!(parse("{enter}"), "\u{E007}");
        assert_eq!(parse("{ENTER}"), "\u{E007}");
        assert_eq!(parse("taylor"), "taylor");
        assert_eq!(parse("{"), "{");
    }

    #[test]
    fn chords_release_their_keys() {
        assert_eq!(chord(["{shift}", "taylor"]), "\u{E008}taylor\u{E000}");
        assert_eq!(
            encode(["{command}".to_owned(), chord(["{shift}", "x"]), "y".to_owned()]),
            "\u{E03D}\u{E008}x\u{E000}y"
        );
    }

    #[test]
    #[should_panic(expected = "there's no key named `nope`")]
    fn unknown_names_panic() {
        let _ = parse("{nope}");
    }
}
