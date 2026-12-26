use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LrcWord {
    pub time_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LrcLine {
    pub time_ms: u64,
    pub text: String,
    pub words: Vec<LrcWord>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LrcDocument {
    pub lines: Vec<LrcLine>,
}

impl LrcDocument {
    /// Parses standard `[mm:ss.xx]` (including multi-tag lines) and enhanced
    /// word-level `<mm:ss.xx>` LRC lyrics.
    #[must_use]
    pub fn parse(input: &str) -> Self {
        let input = input.strip_prefix('\u{FEFF}').unwrap_or(input);
        let mut lines = Vec::new();

        for raw_line in input.lines() {
            let mut rest = raw_line.trim();
            if rest.is_empty() {
                continue;
            }
            let mut timestamps = Vec::new();
            while let Some(after_open) = rest.strip_prefix('[') {
                let Some(close_idx) = after_open.find(']') else {
                    break;
                };
                let tag = &after_open[..close_idx];
                if let Some(ms) = parse_timestamp_ms(tag) {
                    timestamps.push(ms);
                    rest = &after_open[close_idx + 1..];
                } else {
                    // Preserve bracketed annotations like [Chorus] on timestamped lines;
                    // pure metadata lines ([ar:...]) have timestamps.is_empty() and are skipped below.
                    break;
                }
            }

            if timestamps.is_empty() {
                continue;
            }

            let body = rest.trim();
            let (plain_text, words) = parse_enhanced_words(body);

            for ts in timestamps {
                lines.push(LrcLine {
                    time_ms: ts,
                    text: plain_text.clone(),
                    words: words.clone(),
                });
            }
        }

        lines.sort_by_key(|l| l.time_ms);
        Self { lines }
    }

    #[must_use]
    pub fn first_lyric_ms(&self) -> Option<u64> {
        self.lines
            .iter()
            .find(|l| !l.text.trim().is_empty())
            .map(|l| l.time_ms)
    }

    #[must_use]
    pub fn last_lyric_ms(&self) -> Option<u64> {
        self.lines
            .iter()
            .rev()
            .find(|l| !l.text.trim().is_empty())
            .map(|l| l.words.last().map_or(l.time_ms, |w| w.time_ms))
    }

    /// Returns the index of the active lyric line at `pts_ms`.
    #[must_use]
    pub fn active_line_index(&self, pts_ms: u64) -> Option<usize> {
        if self.lines.is_empty() {
            return None;
        }
        let pos = self.lines.partition_point(|l| l.time_ms <= pts_ms);
        pos.checked_sub(1)
    }
}

fn parse_timestamp_ms(tag: &str) -> Option<u64> {
    let (min_str, sec_str) = tag.trim().split_once(':')?;
    if !min_str.is_ascii() || !sec_str.is_ascii() {
        return None;
    }
    let minutes: u64 = min_str.parse().ok()?;
    let (whole_sec, frac_ms) = if let Some((s, frac)) = sec_str.split_once('.') {
        let secs: u64 = s.parse().ok()?;
        let ms = match frac.len() {
            1 => frac.parse::<u64>().ok()?.checked_mul(100)?,
            2 => frac.parse::<u64>().ok()?.checked_mul(10)?,
            3 => frac.parse::<u64>().ok()?,
            _ if frac.len() > 3 => frac.get(..3)?.parse::<u64>().ok()?,
            _ => 0,
        };
        (secs, ms)
    } else {
        (sec_str.parse::<u64>().ok()?, 0)
    };
    minutes
        .checked_mul(60_000)?
        .checked_add(whole_sec.checked_mul(1_000)?)?
        .checked_add(frac_ms)
}

fn parse_enhanced_words(body: &str) -> (String, Vec<LrcWord>) {
    if !body.contains('<') {
        return (body.to_string(), Vec::new());
    }

    let mut plain = String::new();
    let mut words = Vec::new();
    let mut rest = body;

    while let Some(open_idx) = rest.find('<') {
        let prefix = &rest[..open_idx];
        if !prefix.is_empty() {
            plain.push_str(prefix);
        }
        let after_open = &rest[open_idx + 1..];
        let Some(close_idx) = after_open.find('>') else {
            plain.push_str(&rest[open_idx..]);
            break;
        };
        let tag = &after_open[..close_idx];
        let after_close = &after_open[close_idx + 1..];
        let next_open = after_close.find('<').unwrap_or(after_close.len());
        let segment = &after_close[..next_open];

        if let Some(ms) = parse_timestamp_ms(tag) {
            plain.push_str(segment);
            words.push(LrcWord {
                time_ms: ms,
                text: segment.to_string(),
            });
        } else {
            plain.push('<');
            plain.push_str(tag);
            plain.push('>');
            plain.push_str(segment);
        }
        rest = &after_close[next_open..];
    }

    (plain.trim().to_string(), words)
}
