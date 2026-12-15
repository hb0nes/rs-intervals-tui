//! A stable split between the template list and wrapped workout text.
use super::*;
use crate::ui::{ACCENT, EASY, PLAN};
use ratatui::widgets::Wrap;
use std::cell::Cell;

#[derive(Default)]
pub(crate) struct Preview {
    offset: Cell<usize>,
    page: Cell<usize>,
    limit: Cell<usize>,
}

impl Preview {
    pub fn reset(&self) {
        self.offset.set(0);
    }

    pub fn scroll(&self, key: KeyEvent) -> bool {
        let step = (self.page.get() / 2).max(1);
        let at = self.offset.get();
        let next = if PAGE_UP.matches(key) || PREVIEW_UP.matches(key) {
            at.saturating_sub(step)
        } else if PAGE_DOWN.matches(key) || PREVIEW_DOWN.matches(key) {
            (at + step).min(self.limit.get())
        } else {
            return false;
        };
        self.offset.set(next);
        true
    }

    /// The caller reserves its header and optional message before splitting.
    pub fn split(area: Rect, items: usize) -> (usize, Rect) {
        let height = area.height;
        let list = if height < 4 {
            height
        } else {
            (height / 2).min(items.max(1) as u16).max(1)
        };
        (
            list.into(),
            Rect::new(area.x, area.y + list, area.width, height - list),
        )
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect, title: &str, lines: Vec<Line<'_>>) {
        if area.height < 2 || area.width == 0 {
            return;
        }
        let body = Rect::new(area.x, area.y + 1, area.width, area.height - 1);
        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        let total = paragraph.line_count(body.width);
        let page = usize::from(body.height);
        let limit = total.saturating_sub(page);
        let start = self.offset.get().min(limit);
        self.page.set(page);
        self.limit.set(limit);
        self.offset.set(start);
        let header = Rect { height: 1, ..area };
        buf.set_style(header, Style::new().bg(TINT));
        let right = if limit == 0 {
            String::new()
        } else {
            format!(
                "{PAGE_DOWN}/{PAGE_UP}  {}-{}/{}",
                start + 1,
                start + page,
                total
            )
        };
        let left = Rect {
            width: area.width.saturating_sub(right.len() as u16 + 1),
            ..header
        };
        Paragraph::new(Line::styled(title, Style::new().fg(ACCENT).bold())).render(left, buf);
        Paragraph::new(Line::styled(right, ORANGE).right_aligned()).render(header, buf);
        paragraph.scroll((start as u16, 0)).render(body, buf);
    }

    pub fn workout(&self, buf: &mut Buffer, area: Rect, event: &PlanEvent, prefix: &str) {
        let effort = if uses_power(&Script::parse(&event.description).steps()) {
            "Power · hard time unknown".into()
        } else {
            format!("{} hard", clock(event.metrics.zones[2..].iter().sum()))
        };
        let title = format!(
            "{prefix}{} · {} · {effort}",
            event.name,
            clock(event.metrics.secs)
        );
        self.draw(buf, area, &title, Self::steps(event));
    }

    pub fn steps(event: &PlanEvent) -> Vec<Line<'_>> {
        let mut lines: Vec<_> = event
            .description
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                if !s.starts_with(['-', '*']) {
                    return Line::styled(s, Style::new().fg(ORANGE).bold());
                }
                Line::from(
                    s.split_inclusive(char::is_whitespace)
                        .map(|w| {
                            let color = if w.contains('%') {
                                EASY
                            } else if w.starts_with(|c: char| c.is_ascii_digit()) {
                                PLAN
                            } else if w.starts_with("intensity=") {
                                MUTED
                            } else {
                                return Span::raw(w);
                            };
                            Span::styled(w, color)
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        if lines.is_empty() {
            lines.push(Line::styled("No structured steps", MUTED));
        }
        lines
    }
}
