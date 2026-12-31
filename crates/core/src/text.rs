//! Turns subtitle lines and recognised speech into comparable word lists.

use unicode_normalization::UnicodeNormalization;

/// Scripts written without spaces are split per character.
fn is_unspaced(c: char) -> bool {
    matches!(c as u32,
        0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF |
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

/// Indic vowel signs and viramas are not all "alphabetic", but splitting on
/// them would shred Hindi or Tamil words.
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || (0x0900..=0x0DFF).contains(&(c as u32)) && !matches!(c, '\u{0964}' | '\u{0965}')
}

/// Remove what nobody says aloud: [door slams], (sighs), "JOHN:".
fn spoken_only(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut depth = 0usize;
    for c in line.chars() {
        match c {
            '[' | '(' | '（' | '【' => depth += 1,
            ']' | ')' | '）' | '】' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    if let Some((label, rest)) = out.split_once(':') {
        let name = label.trim().trim_start_matches('-').trim();
        let shouty = name.chars().any(|c| c.is_uppercase()) && !name.chars().any(|c| c.is_lowercase());
        if shouty && name.chars().count() <= 24 && !name.ends_with(|c: char| c.is_ascii_digit()) {
            return rest.to_string();
        }
    }
    out
}

pub fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in s.nfkc().flat_map(char::to_lowercase) {
        if is_unspaced(c) {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            if c.is_alphanumeric() {
                out.push(c.to_string());
            }
        } else if is_word_char(c) {
            cur.push(c);
        } else if !matches!(c, '\'' | '’' | '‘' | '\u{200c}' | '\u{200d}') && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub fn cue_words(cue: &str) -> Vec<String> {
    cue.lines().flat_map(|l| words(&spoken_only(l))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_unspoken_parts() {
        assert_eq!(cue_words("[door slams]\n- MARK S.: Don't (sighs) go."), ["dont", "go"]);
        assert_eq!(cue_words("Remember this: run"), ["remember", "this", "run"]);
    }

    #[test]
    fn keeps_indic_words_whole() {
        assert_eq!(words("क्या हुआ।"), ["क्या", "हुआ"]);
        assert_eq!(words("என்ன ஆச்சு?"), ["என்ன", "ஆச்சு"]);
    }

    #[test]
    fn splits_unspaced_scripts() {
        assert_eq!(words("行こうok"), ["行", "こ", "う", "ok"]);
    }
}
