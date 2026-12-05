//! Rendering: header, filter chips, activity stream, log panel, footer and popups.

use ansi_to_tui::IntoText;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::app::{App, Focus, Mode, Popup, job_name};
use crate::follow::{FollowEvent, Kind, State};

/// Below this terminal height the log panel only shows when focused or zoomed.
const SPLIT_MIN_HEIGHT: u16 = 20;

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let [header_a, chips_a, body, footer_a] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(area);
    header(f, header_a, app);
    chips(f, chips_a, app);
    let body = if app.debug && body.height >= 6 {
        let dh = (body.height / 3)
            .max(6)
            .min(body.height.saturating_sub(3).max(6));
        let [main, dbg] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(dh)]).areas(body);
        debug_pane(f, dbg, app);
        main
    } else {
        body
    };
    let has_log = app.show_log && !app.tabs.is_empty();
    let log_only =
        has_log && (app.zoom || (area.height < SPLIT_MIN_HEIGHT && app.focus == Focus::Log));
    if log_only {
        log_panel(f, body, app);
    } else if has_log && area.height >= SPLIT_MIN_HEIGHT {
        let [s, l] = Layout::vertical([
            Constraint::Percentage(app.split),
            Constraint::Percentage(100 - app.split),
        ])
        .areas(body);
        stream(f, s, app);
        log_panel(f, l, app);
    } else {
        stream(f, body, app);
    }
    footer(f, footer_a, app);
    if app.popup.is_some() {
        popup(f, area, app);
    }
}

/// Truncate to `w` columns, ending with `…` when cut.
fn trunc(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if used + cw + 1 > w {
            break;
        }
        out.push(c);
        used += cw;
    }
    if w > 0 {
        out.push('…');
    }
    out
}

/// Like [`trunc`], with ASCII symbols in ASCII mode.
fn fit(t: &super::theme::Theme, s: &str, w: usize) -> String {
    let s = trunc(&t.sym(s), w);
    if t.ascii { s.replace('…', "~") } else { s }
}

fn pad(s: &str, w: usize) -> String {
    let s = trunc(s, w);
    let n = w.saturating_sub(s.width());
    format!("{s}{}", " ".repeat(n))
}

/// A line with `left` and `right` parts, padded to `width`.
fn spread(left: Vec<Span<'static>>, right: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let lw: usize = left.iter().map(|s| s.content.width()).sum();
    let rw: usize = right.iter().map(|s| s.content.width()).sum();
    let mut spans = left;
    spans.push(Span::raw(" ".repeat(width.saturating_sub(lw + rw).max(1))));
    spans.extend(right);
    Line::from(spans)
}

fn header(f: &mut Frame, area: Rect, app: &App) {
    let t = app.theme();
    let state = if app.paused {
        Span::styled(
            t.sym(&format!("⏸ paused · {} new", app.held.len())),
            t.state(State::Pending),
        )
    } else if let Some(e) = &app.status.last_error {
        Span::styled(
            t.sym(&format!("⚠ {}", trunc(e, 40))),
            t.state(State::Failed),
        )
    } else {
        let iv = humantime::format_duration(app.setup.interval).to_string();
        let ws = if app.status.websocket { " +ws" } else { "" };
        Span::styled(t.sym(&format!("● live {iv}{ws}")), t.state(State::Ok))
    };
    let budget = match app.status.rate {
        Some(r) if r.limit > 0 => format!("{}/{}", r.observed, r.limit),
        _ => format!("{} req", app.status.requests),
    };
    let clock = app
        .now()
        .to_zoned(app.tz.clone())
        .strftime("%H:%M:%S")
        .to_string();
    let mut right = Vec::new();
    if app.debug {
        right.push(Span::styled("DEBUG   ", t.state(State::Pending)));
    }
    right.extend([
        state,
        Span::styled(format!("   {budget}   "), t.dim()),
        Span::raw(format!("{clock} ")),
    ]);
    let rw: usize = right.iter().map(|s| s.content.width()).sum();
    let room = (area.width as usize).saturating_sub(rw + 13);
    let left = vec![
        Span::styled(" gled follow", t.accent()),
        Span::raw(fit(
            &t,
            &format!(" · {} · {}", app.setup.title, app.setup.host),
            room,
        )),
    ];
    f.render_widget(
        Paragraph::new(spread(left, right, area.width as usize)),
        area,
    );
}

fn chips(f: &mut Frame, area: Rect, app: &App) {
    let t = app.theme();
    let mut left = vec![Span::raw(" ")];
    for (i, k) in Kind::ALL.iter().enumerate() {
        let on = app.filters.kinds.contains(k);
        let style = if on {
            t.kind(*k).add_modifier(Modifier::BOLD)
        } else {
            t.dim()
        };
        left.push(Span::styled(
            format!("{}{}{}", i + 1, t.chip(on), k.title()),
            style,
        ));
        left.push(Span::raw("  "));
    }
    left.push(Span::styled(
        "@mine",
        if app.filters.mine {
            t.accent()
        } else {
            t.dim()
        },
    ));
    match app.mode {
        Mode::Search => left.push(Span::styled(
            t.sym(&format!("   /{}▏", app.filters.search)),
            t.accent(),
        )),
        _ if !app.filters.search.is_empty() => left.push(Span::styled(
            format!("   /{}", app.filters.search),
            t.accent(),
        )),
        _ => {}
    }
    let right = if app.failures > 0 {
        vec![Span::styled(
            format!("{} {} ", t.state_glyph(State::Failed), app.failures),
            t.danger(),
        )]
    } else {
        vec![]
    };
    f.render_widget(
        Paragraph::new(spread(left, right, area.width as usize)),
        area,
    );
}

fn block(app: &App, focused: bool) -> Block<'static> {
    let t = app.theme();
    Block::bordered()
        .border_set(t.border())
        .border_style(if focused { t.accent() } else { t.dim() })
}

fn stream(f: &mut Frame, area: Rect, app: &mut App) {
    let t = app.theme();
    let focused = app.focus == Focus::Stream && app.popup.is_none();
    let view: Vec<FollowEvent> = app.view().into_iter().cloned().collect();
    let position = if app.paused {
        format!(" ⏸ paused · {} new ", app.held.len())
    } else if app.live {
        format!(" {} · ⇡ live ", view.len())
    } else if app.unseen > 0 {
        format!(" ⇡ {} new · g to follow ", app.unseen)
    } else {
        format!(" {}/{} ", app.sel + 1, view.len())
    };
    let b = block(app, focused)
        .title(Span::styled(
            " Activity ",
            Style::new().add_modifier(Modifier::BOLD),
        ))
        .title(Line::from(t.sym(&position)).right_aligned());
    let inner = b.inner(area);
    let h = inner.height as usize;
    let w = inner.width as usize;
    let mut off = if app.live { 0 } else { app.offset };
    if app.sel < off {
        off = app.sel;
    }
    if h > 0 && app.sel >= off + h {
        off = app.sel + 1 - h;
    }
    app.offset = off;
    app.stream_height = h;

    if view.is_empty() {
        let msg = if app.rows.is_empty() {
            "Waiting for activity…"
        } else {
            "Nothing matches the filters · 0 shows all kinds · Esc clears the search"
        };
        let p = Paragraph::new(Line::styled(t.sym(msg), t.dim()).centered()).block(b);
        f.render_widget(p, area);
        return;
    }
    let pw = if app.setup.project_scope {
        0
    } else {
        view.iter()
            .map(|e| app.project_label(&e.project).width())
            .max()
            .unwrap_or(0)
            .min(18)
    };
    let shown = || view.iter().enumerate().skip(off).take(h);
    // Wider only when a row from another day is on screen.
    let tw = shown()
        .map(|(_, e)| app.time(&e.at).width())
        .max()
        .unwrap_or(0)
        .max(8);
    let lines: Vec<Line> = shown()
        .map(|(i, e)| row(app, e, w, pw, tw, i == app.sel && focused))
        .collect();
    f.render_widget(Paragraph::new(lines).block(b), area);
}

fn row(
    app: &App,
    e: &FollowEvent,
    width: usize,
    pw: usize,
    tw: usize,
    selected: bool,
) -> Line<'static> {
    let t = app.theme();
    let style = t.row(e);
    let mut left = vec![
        Span::styled(format!(" {:>tw$} ", app.time(&e.at)), t.dim()),
        Span::styled(format!("{} ", t.glyph(e)), style),
        Span::styled(format!("{:<9}", e.kind.name()), t.kind(e.kind)),
    ];
    if pw > 0 {
        left.push(Span::styled(
            format!("{} ", pad(app.project_label(&e.project), pw)),
            t.dim(),
        ));
    }
    let label = app.labels.get(&e.key).map(|l| {
        let hot = matches!(&app.mode, Mode::Jump(p) if l.starts_with(p.as_str()));
        let st = if hot {
            t.label()
        } else if matches!(app.mode, Mode::Jump(_)) {
            t.dim()
        } else {
            t.accent().remove_modifier(Modifier::BOLD)
        };
        Span::styled(format!("[{l}]"), st)
    });
    let used: usize =
        left.iter().map(|s| s.content.width()).sum::<usize>() + if label.is_some() { 5 } else { 1 };
    let summary_style = if e.state == State::Failed {
        style
    } else {
        Style::new()
    };
    left.push(Span::styled(
        fit(&t, &e.summary, width.saturating_sub(used)),
        summary_style,
    ));
    let mut line = spread(
        left,
        label.into_iter().chain([Span::raw(" ")]).collect(),
        width,
    );
    if selected {
        line = line.style(t.selected());
    }
    line
}

fn log_panel(f: &mut Frame, area: Rect, app: &mut App) {
    let t = app.theme();
    let focused = app.focus == Focus::Log && app.popup.is_none();
    let Some(tab) = app.tabs.get(app.tab) else {
        return;
    };
    let mut title = vec![Span::raw(" ")];
    for (i, tb) in app.tabs.iter().enumerate() {
        let st = tb.state();
        let text = format!(" {} {} ", tb.name, t.state_glyph(st));
        let style = if i == app.tab {
            t.state(st)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            t.dim()
        };
        title.push(Span::styled(text, style));
        title.push(Span::raw(" "));
    }
    let mode = if !tab.loaded {
        "loading…".to_string()
    } else if tab.follow {
        "⇣ follow".to_string()
    } else {
        format!("line {}/{}", tab.cursor + 1, tab.rows.len())
    };
    let right = format!(" {mode} · {}/{} ", app.tab + 1, app.tabs.len());
    let bottom = match app.mode {
        Mode::LogSearch => Span::styled(format!(" /{}▏ ", app.log_query), t.accent()),
        _ if !app.log_query.is_empty() && focused => {
            Span::styled(format!(" /{} · n/N ", app.log_query), t.accent())
        }
        _ if tab.loaded && tab.error.is_some() => Span::styled(
            fit(
                &t,
                &format!(" ⚠ {} ", tab_error(tab)),
                area.width.saturating_sub(4) as usize,
            ),
            t.state(State::Failed),
        ),
        _ if !tab.finished && tab.loaded => Span::styled(
            " logs arrive in bursts unless the job is open in a browser ",
            t.dim(),
        ),
        _ => Span::raw(""),
    };
    let b = block(app, focused)
        .title(Line::from(title))
        .title(Line::from(t.sym(&right)).right_aligned())
        .title_bottom(Line::from(Span::styled(
            t.sym(&bottom.content),
            bottom.style,
        )));
    let inner = b.inner(area);
    let h = inner.height as usize;
    let w = inner.width as usize;
    let n = tab.rows.len();
    let mut off = tab.offset;
    if tab.follow {
        off = n.saturating_sub(h);
    }
    if tab.cursor < off {
        off = tab.cursor;
    }
    if h > 0 && tab.cursor >= off + h {
        off = tab.cursor + 1 - h;
    }
    let mut lines = Vec::new();
    for (vis, &li) in tab.rows.iter().enumerate().skip(off).take(h) {
        let l = &tab.log.lines[li];
        let mut spans = Vec::new();
        if app.show_ts {
            spans.push(Span::styled(
                format!("{:<8} ", l.ts.as_deref().unwrap_or("")),
                t.dim(),
            ));
        }
        let depth = match (l.header, l.section) {
            (true, Some(s)) => tab.log.sections[s].depth,
            (false, Some(s)) => tab.log.sections[s].depth + 1,
            _ => 0,
        };
        spans.push(Span::raw("  ".repeat(depth)));
        let mut line = if let (true, Some(s)) = (l.header, l.section) {
            let folded = tab.folded.get(s).copied().unwrap_or(false);
            let arrow = match (folded, t.ascii) {
                (true, false) => "▸ ",
                (false, false) => "▾ ",
                (true, true) => "> ",
                (false, true) => "v ",
            };
            spans.push(Span::styled(arrow, t.accent()));
            spans.push(Span::styled(
                l.plain.clone(),
                Style::new().add_modifier(Modifier::BOLD),
            ));
            let dur = tab.log.sections[s].duration().unwrap_or_default();
            spread(spans, vec![Span::styled(format!("{dur} "), t.dim())], w)
        } else {
            let styled = if t.color {
                l.text
                    .as_bytes()
                    .into_text()
                    .ok()
                    .and_then(|tx| tx.lines.into_iter().next())
            } else {
                None
            };
            match styled {
                Some(sl) => spans.extend(sl.spans),
                None => spans.push(Span::raw(l.plain.clone())),
            }
            Line::from(spans)
        };
        if focused && vis == tab.cursor {
            line = line.style(t.selected());
        }
        lines.push(line);
    }
    if !tab.loaded {
        match &tab.error {
            Some(_) => lines.push(Line::styled(
                t.sym(&format!(" ⚠ {}", tab_error(tab))),
                t.state(State::Failed),
            )),
            None => lines.push(Line::styled(t.sym(" fetching the log…"), t.dim())),
        }
    } else if n == 0 {
        lines.push(Line::styled(" (empty log)", t.dim()));
    }
    f.render_widget(Paragraph::new(lines).block(b), area);
    let i = app.tab;
    app.tabs[i].offset = off;
    app.log_height = h;
}

/// A tab's fetch error and what happens next.
fn tab_error(tab: &super::app::Tab) -> String {
    match &tab.error {
        Some((e, true)) => format!("{e} (retrying every 3s)"),
        Some((e, false)) => format!("{e} (stopped; ⏎ on the job tries again)"),
        None => String::new(),
    }
}

/// The newest captured diagnostics (`d`).
fn debug_pane(f: &mut Frame, area: Rect, app: &App) {
    let t = app.theme();
    let h = area.height.saturating_sub(2) as usize;
    let w = area.width.saturating_sub(3) as usize;
    let n = app.debug_lines.len();
    let lines: Vec<Line> = app
        .debug_lines
        .iter()
        .skip(n.saturating_sub(h))
        .map(|l| {
            let style = if l.contains(" WARN ") || l.contains(" ERROR ") {
                t.state(State::Failed)
            } else {
                t.dim()
            };
            Line::styled(format!(" {}", fit(&t, l, w)), style)
        })
        .collect();
    let empty = lines.is_empty();
    let b = block(app, false)
        .title(Line::from(Span::styled(" Debug ", t.accent())))
        .title(Line::from(format!(" {n} lines · d hide ")).right_aligned());
    let body = if empty {
        vec![Line::styled(" (nothing captured yet)", t.dim())]
    } else {
        lines
    };
    f.render_widget(Paragraph::new(body).block(b), area);
}

/// `key word  key word` hints: keys accented.
fn hints(app: &App, text: &str) -> Line<'static> {
    hints_fit(app, text, usize::MAX)
}

/// Hints that fit `width`: items are dropped from the end, but `? help` stays.
fn hints_fit(app: &App, text: &str, width: usize) -> Line<'static> {
    let t = app.theme();
    let text = t.sym(text);
    let mut items: Vec<&str> = text.split("  ").filter(|s| !s.is_empty()).collect();
    let help = items
        .iter()
        .position(|i| *i == "? help")
        .map(|p| items.remove(p));
    let total = |items: &[&str]| -> usize {
        1 + items.iter().map(|i| i.width() + 2).sum::<usize>() + help.map_or(0, |h| h.width() + 2)
    };
    while items.len() > 1 && total(&items) > width {
        items.pop();
    }
    items.extend(help);
    let mut spans = vec![Span::raw(" ")];
    for item in items {
        let (k, rest) = item.split_once(' ').unwrap_or((item, ""));
        spans.push(Span::styled(k.to_string(), t.accent()));
        spans.push(Span::styled(format!(" {rest}  "), t.dim()));
    }
    Line::from(spans)
}

fn footer(f: &mut Frame, area: Rect, app: &App) {
    let t = app.theme();
    if let Some(toast) = &app.toast {
        let st = if toast.ok {
            t.state(State::Ok)
        } else {
            t.state(State::Failed)
        };
        f.render_widget(
            Paragraph::new(Line::styled(format!(" {}", t.sym(&toast.text)), st)),
            area,
        );
        return;
    }
    let text = match (&app.mode, app.focus) {
        (Mode::Search, _) => "type to filter  ⏎ keep  Esc clear".to_string(),
        (Mode::Jump(p), _) => format!("jump {p}_  type a label  Esc cancel"),
        (Mode::LogSearch, _) => "type to search  ⏎ find  Esc cancel".to_string(),
        (_, Focus::Log) => {
            "↑↓ scroll  ⏎ fold  G follow  [/] tabs  x close  / search  r retry  e/E all  z zoom  s time  +/- size  o browser  d debug  Tab stream  ? help".to_string()
        }
        (_, Focus::Stream) => {
            let sel = app.selected();
            let item = match sel.map(|e| (e.kind, e.on)) {
                Some((Kind::Job, _)) => "␣ jump  ⏎ log  o browser  r retry  x cancel",
                Some((Kind::Pipeline, _)) => "␣ jump  ⏎ jobs  o browser  r retry  x cancel",
                Some((Kind::Mr, _)) | Some((Kind::Comment, Some(Kind::Mr))) => {
                    "⏎ details  o browser  a approve  M merge  c comment"
                }
                Some((Kind::Issue, _)) | Some((Kind::Comment, _)) => "⏎ details  o browser  c comment",
                _ => "⏎ details  o browser",
            };
            format!("{item}  R run  1-8 filter  @ mine  / search  p pause  d debug  ? help  q quit")
        }
    };
    f.render_widget(
        Paragraph::new(hints_fit(app, &text, area.width as usize)),
        area,
    );
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.saturating_sub(2));
    let h = h.min(area.height.saturating_sub(2));
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

const STREAM_KEYS: &[(&str, &str)] = &[
    ("↑↓ j k", "move"),
    ("PgUp PgDn", "page"),
    ("g / G", "newest (live) / oldest"),
    ("1-8 / 0", "toggle a kind / all kinds"),
    ("@", "only events involving me"),
    ("/", "search (Esc clears)"),
    ("␣ + label", "open a job log / pipeline"),
    ("⏎", "log · jobs · details"),
    ("o / y", "open in browser / copy URL"),
    ("r / x", "retry / cancel job or pipeline"),
    ("a / u", "approve / unapprove MR"),
    ("M", "merge MR"),
    ("c", "comment on MR or issue"),
    ("R", "run a pipeline"),
    ("p", "pause the display"),
    ("t", "absolute / relative times"),
    ("b", "bell on failures"),
    ("d", "debug pane"),
    ("L / Tab", "show logs / focus logs"),
    ("q", "quit"),
];

const LOG_KEYS: &[(&str, &str)] = &[
    ("↑↓ PgUp PgDn", "scroll"),
    ("g / G", "top / follow the end"),
    ("f", "follow on/off"),
    ("[ ]", "previous / next tab"),
    ("x", "close the tab"),
    ("⏎ ␣", "fold / unfold a section"),
    ("e / E", "expand / collapse all"),
    ("s", "runner timestamps"),
    ("/ n N", "search, next, previous"),
    ("z", "zoom"),
    ("+ / -", "bigger / smaller panel"),
    ("r", "retry this job"),
    ("d", "debug pane"),
    ("Tab Esc", "back to the stream"),
    ("", ""),
    ("Dialogs", ""),
    ("y ⏎ / n Esc", "confirm / cancel"),
    ("s d (merge)", "squash / delete branch"),
];

fn key_lines(app: &App, title: &str, keys: &[(&str, &str)]) -> Vec<Line<'static>> {
    let t = app.theme();
    let mut lines = vec![Line::styled(title.to_string(), t.accent()), Line::raw("")];
    for (k, d) in keys {
        if d.is_empty() && !k.is_empty() {
            lines.push(Line::styled(k.to_string(), t.accent()));
            continue;
        }
        lines.push(Line::from(vec![
            Span::styled(
                format!("{:<14}", t.sym(k)),
                Style::new().add_modifier(Modifier::BOLD),
            ),
            Span::raw(d.to_string()),
        ]));
    }
    lines
}

fn popup(f: &mut Frame, area: Rect, app: &App) {
    let t = app.theme();
    let Some(p) = &app.popup else { return };
    let ok_cancel = |yes: &str| hints(app, &format!("y {yes}  Esc cancel"));
    match p {
        Popup::Help => {
            let r = centered(area, 96, 26);
            f.render_widget(Clear, r);
            let b = block(app, true)
                .title(" Keys ")
                .title_bottom(" any key closes ");
            let inner = b.inner(r);
            f.render_widget(b, r);
            let scroll = app.help_scroll as u16;
            if inner.width >= 80 {
                let [a, c] =
                    Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                        .areas(inner);
                f.render_widget(
                    Paragraph::new(key_lines(app, "Stream", STREAM_KEYS)).scroll((scroll, 0)),
                    a,
                );
                f.render_widget(
                    Paragraph::new(key_lines(app, "Log panel", LOG_KEYS)).scroll((scroll, 0)),
                    c,
                );
            } else {
                let mut lines = key_lines(app, "Stream", STREAM_KEYS);
                lines.push(Line::raw(""));
                lines.extend(key_lines(app, "Log panel", LOG_KEYS));
                f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), inner);
            }
        }
        Popup::Confirm {
            title,
            body,
            danger,
            ..
        } => {
            let mut lines: Vec<Line> = vec![Line::raw("")];
            lines.extend(body.iter().map(|l| Line::raw(format!(" {l}"))));
            lines.push(Line::raw(""));
            lines.push(ok_cancel("confirm"));
            let r = centered(area, 72, lines.len() as u16 + 2);
            f.render_widget(Clear, r);
            let mut b = block(app, true).title(format!(" {title} "));
            if *danger {
                b = b.border_style(t.danger());
            }
            f.render_widget(Paragraph::new(lines).block(b), r);
        }
        Popup::Merge {
            iid,
            title,
            target,
            sha,
            squash,
            remove_branch,
            ..
        } => {
            let check = |on: bool| if on { "[x]" } else { "[ ]" };
            let lines = vec![
                Line::raw(""),
                Line::raw(format!(" {}", trunc(title, 66))),
                Line::styled(t.sym(&format!(" into {target} at {sha}")), t.dim()),
                Line::raw(""),
                Line::raw(format!(" s  {} squash commits", check(*squash))),
                Line::raw(format!(
                    " d  {} delete the source branch",
                    check(*remove_branch)
                )),
                Line::raw(""),
                ok_cancel("merge"),
            ];
            let r = centered(area, 72, lines.len() as u16 + 2);
            f.render_widget(Clear, r);
            let b = block(app, true)
                .title(format!(" Merge !{iid}? "))
                .border_style(t.danger());
            f.render_widget(Paragraph::new(lines).block(b), r);
        }
        Popup::Comment {
            on,
            iid,
            title,
            input,
            ..
        } => {
            let sigil = if *on == Kind::Mr { "!" } else { "#" };
            let lines = vec![
                Line::styled(format!(" {}", trunc(title, 70)), t.dim()),
                Line::raw(""),
                Line::from(vec![
                    Span::styled(" > ", t.accent()),
                    Span::raw(t.sym(&format!("{input}▏"))),
                ]),
                Line::raw(""),
                hints(app, "⏎ send  Esc cancel"),
            ];
            let r = centered(area, 76, lines.len() as u16 + 2);
            f.render_widget(Clear, r);
            let b = block(app, true).title(format!(" Comment on {sigil}{iid} "));
            f.render_widget(Paragraph::new(lines).block(b), r);
        }
        Popup::Run {
            git_ref,
            vars,
            field,
            ..
        } => {
            let fld = |i: usize, label: &str, v: &str| {
                let cursor = if *field == i { "▏" } else { "" };
                let st = if *field == i {
                    t.accent()
                } else {
                    Style::new()
                };
                Line::from(vec![
                    Span::styled(format!(" {label:<10}"), st),
                    Span::raw(t.sym(&format!("{v}{cursor}"))),
                ])
            };
            let lines = vec![
                Line::raw(""),
                fld(0, "ref", git_ref),
                fld(1, "variables", vars),
                Line::styled("            K=V, separated by spaces", t.dim()),
                Line::raw(""),
                hints(app, "Tab next field  ⏎ run  Esc cancel"),
            ];
            let r = centered(area, 64, lines.len() as u16 + 2);
            f.render_widget(Clear, r);
            f.render_widget(
                Paragraph::new(lines).block(block(app, true).title(" Run a pipeline ")),
                r,
            );
        }
        Popup::Jobs {
            title,
            keys,
            selected,
        } => {
            let mut lines = Vec::new();
            for (i, k) in keys.iter().enumerate() {
                let Some(e) = app.rows.iter().find(|r| &r.key == k) else {
                    continue;
                };
                let label = app
                    .labels
                    .get(k)
                    .map(|l| format!("[{l}]"))
                    .unwrap_or_default();
                let mut line = Line::from(vec![
                    Span::styled(format!(" {} ", t.glyph(e)), t.row(e)),
                    Span::raw(pad(&job_name(e), 24)),
                    Span::styled(pad(&e.action, 10), t.row(e)),
                    Span::styled(label, t.accent()),
                ]);
                if i == *selected {
                    line = line.style(t.selected());
                }
                lines.push(line);
            }
            lines.push(Line::raw(""));
            lines.push(hints(app, "⏎ log  ↑↓ move  Esc close"));
            let r = centered(area, 50, lines.len() as u16 + 2);
            f.render_widget(Clear, r);
            f.render_widget(
                Paragraph::new(lines).block(block(app, true).title(t.sym(&format!(" {title} ")))),
                r,
            );
        }
        Popup::Details {
            title,
            lines,
            scroll,
            ..
        } => {
            let mut body: Vec<Line> = lines
                .iter()
                .map(|l| Line::raw(format!(" {}", t.sym(l))))
                .collect();
            body.push(Line::raw(""));
            body.push(hints(app, "o browser  ↑↓ scroll  Esc close"));
            let r = centered(area, 84, body.len() as u16 + 2);
            f.render_widget(Clear, r);
            let b = block(app, true).title(format!(" {} ", trunc(title, 70)));
            f.render_widget(Paragraph::new(body).block(b).scroll((*scroll as u16, 0)), r);
        }
    }
}
