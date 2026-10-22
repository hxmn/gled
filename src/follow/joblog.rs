//! Job trace parsing for the log panel: runner timestamps, `\r` overwrites, `+` continuation
//! lines and collapsible `section_start`/`section_end` sections.
//! <https://docs.gitlab.com/ci/jobs/job_logs/#custom-collapsible-sections>

/// A collapsible section. Its header is the line at `header`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub header: usize,
    pub parent: Option<usize>,
    pub depth: usize,
    pub start: Option<i64>,
    pub end: Option<i64>,
    /// `[collapsed=true]` in the marker.
    pub collapsed: bool,
}

impl Section {
    /// `m:ss` once the section has ended.
    pub fn duration(&self) -> Option<String> {
        let secs = self.end?.checked_sub(self.start?)?.max(0);
        Some(format!("{}:{:02}", secs / 60, secs % 60))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// Runner timestamp, `HH:MM:SS` (UTC).
    pub ts: Option<String>,
    /// The text with ANSI styling kept.
    pub text: String,
    /// The text without escape sequences (search, width).
    pub plain: String,
    /// The innermost section containing this line; for a header, the section it heads.
    pub section: Option<usize>,
    pub header: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Log {
    pub lines: Vec<LogLine>,
    pub sections: Vec<Section>,
}

/// Split `2026-10-21T23:14:13.884123Z 00O+text` into (`23:14:13`, continuation, `text`).
fn split_timestamp(raw: &str) -> (Option<&str>, bool, &str) {
    let b = raw.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    let ok = b.len() >= 32
        && digits(0..4)
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && b[19] == b'.'
        && digits(20..26)
        && b[26] == b'Z'
        && b[27] == b' '
        && b[28..30].iter().all(u8::is_ascii_hexdigit)
        && matches!(b[30], b'O' | b'E')
        && matches!(b[31], b' ' | b'+');
    if ok {
        (Some(&raw[11..19]), b[31] == b'+', &raw[32..])
    } else {
        (None, false, raw)
    }
}

/// Remove ANSI escape sequences (CSI and OSC).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.peek() == Some(&'\\')) {
                        if c == '\x1b' {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// What a terminal shows of a line containing carriage returns: the text after the last `\r`,
/// without erase-line codes.
fn settle(s: &str) -> String {
    let last = s.rsplit('\r').find(|p| !strip_ansi(p).trim().is_empty());
    last.unwrap_or("")
        .replace("\x1b[0K", "")
        .replace("\x1b[K", "")
}

const START: &str = "section_start:";
const END: &str = "section_end:";

pub fn parse(text: &str) -> Log {
    // 1. Logical lines: join `+` continuations. The runner breaks lines after a `\r` too
    //    (`section_start:…\r` + `\n` + `…+\e[0Kheader`), so `\r` is only stripped after joining.
    let mut logical: Vec<(Option<String>, String)> = Vec::new();
    let mut pieces: Vec<&str> = text.split('\n').collect();
    if pieces.last() == Some(&"") {
        pieces.pop();
    }
    for raw in pieces {
        let (ts, cont, body) = split_timestamp(raw);
        match logical.last_mut() {
            Some(last) if cont => last.1.push_str(body),
            _ => logical.push((ts.map(str::to_string), body.to_string())),
        }
    }

    // 2. Section markers.
    let mut log = Log::default();
    let mut stack: Vec<usize> = Vec::new();
    for (ts, body) in logical {
        let mut rest = body.strip_suffix('\r').unwrap_or(&body);
        let mut header: Option<usize> = None;
        let mut had_marker = false;
        loop {
            let s = rest.find(START).map(|p| (p, true));
            let e = rest.find(END).map(|p| (p, false));
            let Some((pos, is_start)) = [s, e].into_iter().flatten().min_by_key(|(p, _)| *p) else {
                break;
            };
            had_marker = true;
            let kw = if is_start { START.len() } else { END.len() };
            let end = rest[pos..].find('\r').map_or(rest.len(), |i| pos + i + 1);
            let spec = rest[pos + kw..end].trim_end_matches('\r');
            let (when, name) = spec.split_once(':').unwrap_or(("", spec));
            let when = when.parse::<i64>().ok();
            let (name, opts) = match name.split_once('[') {
                Some((n, o)) => (n, o),
                None => (name, ""),
            };
            rest = &rest[end..];
            if is_start {
                let parent = stack.last().copied();
                let idx = log.sections.len();
                log.sections.push(Section {
                    name: name.to_string(),
                    header: usize::MAX,
                    parent,
                    depth: stack.len(),
                    start: when,
                    end: None,
                    collapsed: opts.contains("collapsed=true"),
                });
                stack.push(idx);
                header = Some(idx);
            } else if let Some(at) = stack.iter().rposition(|&i| log.sections[i].name == name) {
                log.sections[stack[at]].end = when;
                stack.truncate(at);
            }
        }
        let shown = settle(rest);
        let plain = strip_ansi(&shown);
        if let Some(idx) = header {
            let (text, plain) = if plain.trim().is_empty() {
                (
                    log.sections[idx].name.clone(),
                    log.sections[idx].name.clone(),
                )
            } else {
                (shown, plain)
            };
            log.sections[idx].header = log.lines.len();
            log.lines.push(LogLine {
                ts,
                text,
                plain,
                section: Some(idx),
                header: true,
            });
        } else if !had_marker || !plain.trim().is_empty() {
            log.lines.push(LogLine {
                ts,
                text: shown,
                plain,
                section: stack.last().copied(),
                header: false,
            });
        }
    }
    log
}

impl Log {
    /// Indices of the lines shown with the given folds (`folded[i]` hides section `i`'s body).
    pub fn visible(&self, folded: &[bool]) -> Vec<usize> {
        let hidden = |mut s: Option<usize>| {
            while let Some(x) = s {
                if folded.get(x).copied().unwrap_or(false) {
                    return true;
                }
                s = self.sections[x].parent;
            }
            false
        };
        (0..self.lines.len())
            .filter(|&i| {
                let l = &self.lines[i];
                let owner = if l.header {
                    l.section.and_then(|s| self.sections[s].parent)
                } else {
                    l.section
                };
                !hidden(owner)
            })
            .collect()
    }

    /// Default folds: sections marked collapsed; for a failed job the sections around the last
    /// line stay open.
    pub fn default_folds(&self, failed: bool) -> Vec<bool> {
        let mut folded: Vec<bool> = self.sections.iter().map(|s| s.collapsed).collect();
        if failed {
            let mut s = self.lines.last().and_then(|l| l.section);
            while let Some(x) = s {
                folded[x] = false;
                s = self.sections[x].parent;
            }
        }
        folded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TS: &str = "2026-10-21T23:14:13.884123Z 00O ";

    #[test]
    fn plain_text_without_markers() {
        let log = parse("hello\nworld\n");
        let texts: Vec<_> = log.lines.iter().map(|l| l.plain.as_str()).collect();
        assert_eq!(texts, ["hello", "world"]);
        assert!(log.sections.is_empty());
    }

    #[test]
    fn timestamps_and_continuations() {
        let text = format!(
            "{TS}first\n2026-10-21T23:14:14.000001Z 00O+ continued\n2026-10-21T23:14:15.000001Z 01E second\n"
        );
        let log = parse(&text);
        assert_eq!(log.lines.len(), 2);
        assert_eq!(log.lines[0].plain, "first continued");
        assert_eq!(log.lines[0].ts.as_deref(), Some("23:14:13"));
        assert_eq!(log.lines[1].ts.as_deref(), Some("23:14:15"));
    }

    #[test]
    fn carriage_returns_keep_the_last_state() {
        let log = parse("progress 10%\rprogress 50%\rprogress 100%\n");
        assert_eq!(log.lines[0].plain, "progress 100%");
    }

    #[test]
    fn sections_fold_and_time() {
        let text = "\x1b[0Ksection_start:100:prepare[collapsed=true]\r\x1b[0K\x1b[36;1mPreparing\x1b[0;m\n\
                    inside prepare\n\
                    \x1b[0Ksection_end:103:prepare\r\x1b[0K\n\
                    \x1b[0Ksection_start:103:step_script\r\x1b[0KExecuting\n\
                    \x1b[0Ksection_start:104:inner\r\x1b[0K\n\
                    deep\n\
                    \x1b[0Ksection_end:110:inner\r\x1b[0K\n\
                    $ cargo test\n\
                    \x1b[0Ksection_end:231:step_script\r\x1b[0K\n\
                    Job failed\n";
        let log = parse(text);
        let plain: Vec<_> = log.lines.iter().map(|l| l.plain.as_str()).collect();
        assert_eq!(
            plain,
            [
                "Preparing",
                "inside prepare",
                "Executing",
                "inner",
                "deep",
                "$ cargo test",
                "Job failed"
            ]
        );
        assert_eq!(log.sections.len(), 3);
        assert!(log.sections[0].collapsed);
        assert_eq!(log.sections[0].duration().as_deref(), Some("0:03"));
        assert_eq!(log.sections[1].duration().as_deref(), Some("2:08"));
        assert_eq!(log.sections[2].parent, Some(1));
        assert_eq!(log.sections[2].depth, 1);
        assert!(log.lines[0].header && log.lines[0].section == Some(0));
        assert_eq!(log.lines[4].section, Some(2));
        assert_eq!(log.lines[6].section, None);

        let folds = log.default_folds(false);
        assert_eq!(folds, [true, false, false]);
        assert_eq!(log.visible(&folds), [0, 2, 3, 4, 5, 6]);
        // Folding step_script hides its body and the nested section, not its header.
        assert_eq!(log.visible(&[true, true, false]), [0, 2, 6]);
    }

    #[test]
    fn runner_timestamped_sections() {
        // As GitLab Runner 18.11 writes it (captured from the e2e instance).
        let text = "2026-10-22T17:30:45.143972Z 00O \x1b[0KRunning with gitlab-runner 18.11.4\x1b[0;m\n\
                    2026-10-22T17:30:45.144010Z 00O section_start:1792690245:prepare_executor\r\n\
                    2026-10-22T17:30:45.144011Z 00O+\x1b[0K\x1b[0K\x1b[36;1mPreparing the \"shell\" executor\x1b[0;m\x1b[0;m\n\
                    2026-10-22T17:30:45.144097Z 00O \x1b[0KUsing Shell (bash) executor...\x1b[0;m\n\
                    2026-10-22T17:30:45.144098Z 00O section_end:1792690245:prepare_executor\r\n\
                    2026-10-22T17:30:45.144099Z 00O+\x1b[0Ksection_start:1792690246:prepare_script\r\n\
                    2026-10-22T17:30:45.144230Z 00O+\x1b[0K\x1b[0K\x1b[36;1mPreparing environment\x1b[0;m\n\
                    2026-10-22T17:30:46.000000Z 00O Running on host\n";
        let log = parse(text);
        let plain: Vec<_> = log.lines.iter().map(|l| l.plain.as_str()).collect();
        assert_eq!(
            plain,
            [
                "Running with gitlab-runner 18.11.4",
                "Preparing the \"shell\" executor",
                "Using Shell (bash) executor...",
                "Preparing environment",
                "Running on host"
            ]
        );
        let names: Vec<_> = log.sections.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["prepare_executor", "prepare_script"]);
        assert!(log.lines[1].header && log.lines[3].header);
        assert_eq!(log.lines[2].section, Some(0));
        assert_eq!(log.lines[4].section, Some(1));
        assert_eq!(log.sections[0].duration().as_deref(), Some("0:00"));
    }

    #[test]
    fn failed_jobs_open_the_last_section() {
        let text = "section_start:1:a[collapsed=true]\rA\nboom\n";
        let log = parse(text);
        assert_eq!(log.default_folds(false), [true]);
        assert_eq!(log.default_folds(true), [false]);
    }

    #[test]
    fn strips_escape_sequences() {
        assert_eq!(strip_ansi("\x1b[32;1mok\x1b[0;m done"), "ok done");
        assert_eq!(strip_ansi("\x1b]8;;http://x\x07link\x1b]8;;\x07"), "link");
    }
}
