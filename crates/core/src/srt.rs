//! Tolerant SRT / WebVTT parser.

#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

fn timestamp(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let mut total = 0.0;
    let parts: Vec<&str> = s.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    for p in parts {
        total = total * 60.0 + p.trim().parse::<f64>().ok()?;
    }
    (total.is_finite() && total >= 0.0).then_some(total)
}

fn timing(line: &str) -> Option<(f64, f64)> {
    let (a, b) = line.split_once("-->")?;
    // WebVTT may append cue settings after the end time.
    let b = b.split_whitespace().next()?;
    Some((timestamp(a)?, timestamp(b)?))
}

/// Remove `<i>` style tags and `{\an8}` style overrides.
fn strip_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(['<', '{']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let is_tag = tail.starts_with("{\\")
            || (tail.starts_with('<') && tail[1..].starts_with(|c: char| c == '/' || c.is_ascii_alphabetic()));
        let close = if tail.starts_with('<') { '>' } else { '}' };
        match (is_tag, tail.find(close)) {
            (true, Some(j)) => rest = &tail[j + 1..],
            _ => {
                out.push_str(&tail[..1]);
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn parse(input: &str) -> Vec<Cue> {
    let input = input
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let lines: Vec<&str> = input.lines().collect();
    let mut cues = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Some((start, end)) = timing(lines[i]) else {
            i += 1;
            continue;
        };
        i += 1;
        let mut body: Vec<&str> = Vec::new();
        while i < lines.len() && timing(lines[i]).is_none() {
            body.push(lines[i]);
            i += 1;
        }
        // Drop the next cue's number, which sits directly above its timing.
        if i < lines.len() && body.last().is_some_and(|l| l.trim().parse::<u32>().is_ok()) {
            body.pop();
        }
        let text = body
            .iter()
            .map(|l| strip_markup(l).trim().to_string())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if end > start && !text.is_empty() {
            cues.push(Cue { start, end, text });
        }
    }
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    cues
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_messy_srt() {
        let c = parse("\u{feff}1\r\n00:00:01,500 --> 00:00:03,000\r\n<i>Hello</i>\r\n{\\an8}there\r\n\r\n2\r\n00:01:00.000 --> 00:01:02.000\r\nx < 3\r\n");
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].text, "Hello\nthere");
        assert_eq!((c[0].start, c[0].end), (1.5, 3.0));
        assert_eq!(c[1].text, "x < 3");
        assert_eq!(c[1].start, 60.0);
    }

    #[test]
    fn parses_vtt_and_skips_garbage() {
        let c = parse(
            "WEBVTT\n\n00:05.000 --> 00:06.000 align:start\nHi\n\nbad --> line\n\n00:09.000 --> 00:07.000\nbackwards\n",
        );
        assert_eq!(
            c,
            vec![Cue {
                start: 5.0,
                end: 6.0,
                text: "Hi\n\nbad --> line".replace("\n\n", "\n")
            }]
        );
    }

    #[test]
    fn keeps_a_number_that_is_dialogue() {
        let c = parse("1\n00:00:01,000 --> 00:00:02,000\n42\n\n2\n00:00:03,000 --> 00:00:04,000\nWhat?\n");
        assert_eq!(c[0].text, "42");
    }
}
