//! "Group by": which section an entry belongs to, and how a sorted
//! listing's sections map onto virtualized rows. [`super::sort_entries`]
//! orders by [`Grouper::rank`] first, so each section is one contiguous run
//! and a folder's whole layout is a handful of [`Groups`] heads.

use std::ops::Range;
use std::time::SystemTime;

use chrono::{DateTime, Datelike as _, Days, NaiveDate, TimeZone, Utc};

use super::{Entry, FileKind, kind_order};
use crate::settings::{GroupBy, SortBy, SortSettings};

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;

/// Date sections, newest first; [`date_starts`] gives where each begins.
const DATES: [&str; 7] = [
    "Today",
    "Yesterday",
    "Earlier this week",
    "Last week",
    "Earlier this month",
    "Last month",
    "Earlier this year",
];

/// Assigns entries to sections. Built once per sort, so every comparison
/// sees the same "today".
pub(super) struct Grouper {
    by: GroupBy,
    /// Sections run from the highest rank down.
    reversed: bool,
    folders_first: bool,
    dates: [SystemTime; DATES.len()],
}

impl Grouper {
    pub(super) fn new(sort: &SortSettings) -> Self {
        Self::at(sort, SystemTime::now(), &chrono::Local)
    }

    fn at<Tz: TimeZone>(sort: &SortSettings, now: SystemTime, tz: &Tz) -> Self {
        // Sorting by what the sections are made of turns them around too;
        // otherwise they keep their natural order (newest dates first).
        let same_key = matches!(
            (sort.group, sort.by),
            (GroupBy::Name, SortBy::Name)
                | (GroupBy::Modified, SortBy::Modified)
                | (GroupBy::Kind, SortBy::Kind)
                | (GroupBy::Size, SortBy::Size)
        );
        Self {
            by: sort.group,
            reversed: if same_key {
                !sort.ascending
            } else {
                sort.group == GroupBy::Modified
            },
            folders_first: sort.directories_first,
            dates: date_starts(now, tz),
        }
    }

    /// The entry's section, before direction is applied.
    fn section(&self, entry: &Entry) -> u32 {
        match self.by {
            GroupBy::None => 0,
            GroupBy::Name => match entry.name.chars().next() {
                Some(c) if c.is_ascii_digit() => 1,
                Some(c) if c.is_alphabetic() => 2 + c.to_uppercase().next().unwrap_or(c) as u32,
                _ => 0,
            },
            GroupBy::Modified => match entry.modified {
                None => 0,
                Some(time) => {
                    let older = self.dates.iter().position(|start| time >= *start);
                    1 + (DATES.len() - older.unwrap_or(DATES.len())) as u32
                }
            },
            GroupBy::Kind => u32::from(kind_order(FileKind::of(&entry.name, entry.is_dir))),
            GroupBy::Size if entry.is_dir => 0,
            GroupBy::Size => match entry.size {
                0 => 1,
                s if s < 16 * KB => 2,
                s if s < MB => 3,
                s if s < 128 * MB => 4,
                s if s < 1024 * MB => 5,
                _ => 6,
            },
        }
    }

    /// Where the entry's section sits in the listing (ascending).
    pub(super) fn rank(&self, entry: &Entry) -> u32 {
        // A "Folders" section obeys "folders first" whatever the direction.
        let folders = matches!(self.by, GroupBy::Kind | GroupBy::Size) && entry.is_dir;
        if folders && self.folders_first {
            return 0;
        }
        let section = self.section(entry);
        if self.reversed {
            u32::MAX - section
        } else {
            section
        }
    }

    fn label(&self, entry: &Entry) -> String {
        let section = self.section(entry);
        let fixed = match self.by {
            GroupBy::None => "",
            GroupBy::Name => match section {
                0 => "#",
                1 => "0–9",
                _ => return char::from_u32(section - 2).unwrap_or('#').to_string(),
            },
            GroupBy::Modified => match section {
                0 => "Unknown",
                1 => "A long time ago",
                n => DATES[DATES.len() + 1 - n as usize],
            },
            GroupBy::Kind => match FileKind::of(&entry.name, entry.is_dir) {
                FileKind::Directory => "Folders",
                FileKind::Image => "Images",
                FileKind::Video => "Videos",
                FileKind::Audio => "Audio",
                FileKind::Archive => "Archives",
                FileKind::Code => "Code",
                FileKind::Document => "Documents",
                FileKind::Other => "Other",
            },
            GroupBy::Size => match section {
                0 => "Folders",
                1 => "Empty",
                2 => "Tiny (under 16 KB)",
                3 => "Small (16 KB – 1 MB)",
                4 => "Medium (1 – 128 MB)",
                5 => "Large (128 MB – 1 GB)",
                _ => "Huge (over 1 GB)",
            },
        };
        fixed.to_string()
    }
}

/// When each of [`DATES`] begins, in the user's time zone. Weeks start on
/// Monday. A start later than the one before it (January's "last month"
/// against "this year") just leaves the later section empty, since an entry
/// takes the first section it reaches.
fn date_starts<Tz: TimeZone>(now: SystemTime, tz: &Tz) -> [SystemTime; DATES.len()] {
    let today = DateTime::<Utc>::from(now).with_timezone(tz).date_naive();
    let back = |date: NaiveDate, days: u32| {
        date.checked_sub_days(Days::new(u64::from(days)))
            .unwrap_or(date)
    };
    let week = back(today, today.weekday().num_days_from_monday());
    let month = back(today, today.day0());
    let last_month = back(month, back(month, 1).day());
    let year = back(today, today.ordinal0());
    [
        today,
        back(today, 1),
        week,
        back(week, 7),
        month,
        last_month,
        year,
    ]
    .map(|date| {
        let midnight = date.and_time(chrono::NaiveTime::MIN);
        // Midnight can fall in a DST gap; UTC's is close enough then.
        tz.from_local_datetime(&midnight)
            .earliest()
            .map_or_else(|| midnight.and_utc(), |time| time.with_timezone(&Utc))
            .into()
    })
}

/// How entries are laid onto uniform rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// Entries per row.
    pub cols: usize,
    /// Section headings take a row of their own (the list); the grid draws
    /// them above a section's first strip instead.
    pub heading_rows: bool,
}

impl Layout {
    pub const LIST: Self = Self {
        cols: 1,
        heading_rows: true,
    };

    pub fn grid(cols: usize) -> Self {
        Self {
            cols: cols.max(1),
            heading_rows: false,
        }
    }
}

/// What one row shows.
#[derive(Debug, PartialEq, Eq)]
pub enum Line<'a> {
    Heading(&'a str),
    /// Entry indices, with the heading when the section starts here and
    /// headings have no row of their own.
    Entries(Range<usize>, Option<&'a str>),
}

#[derive(Debug)]
struct Head {
    label: String,
    start: usize,
}

/// A listing's sections, in order. Without grouping there are none, and
/// rows are plain runs of entries.
#[derive(Debug, Default)]
pub struct Groups {
    heads: Vec<Head>,
    len: usize,
}

impl Groups {
    /// The sections of `entries`, already ordered by `sort`. A binary search
    /// per section, so it is cheap enough for the UI thread at any size.
    pub fn new(entries: &[Entry], sort: &SortSettings) -> Self {
        let mut heads = Vec::new();
        if sort.group != GroupBy::None {
            let grouper = Grouper::new(sort);
            let mut start = 0;
            while let Some(first) = entries.get(start) {
                let rank = grouper.rank(first);
                // At least one entry each: the sort ran a moment ago, so a
                // date boundary may have moved since.
                let len = entries[start..]
                    .partition_point(|entry| grouper.rank(entry) <= rank)
                    .max(1);
                heads.push(Head {
                    label: format!("{} ({len})", grouper.label(first)),
                    start,
                });
                start += len;
            }
        }
        Self {
            heads,
            len: entries.len(),
        }
    }

    pub fn is_grouped(&self) -> bool {
        !self.heads.is_empty()
    }

    /// Each section as (first row, heading, entries). Ungrouped, the whole
    /// listing is one section without a heading.
    fn sections(
        &self,
        layout: Layout,
    ) -> impl Iterator<Item = (usize, Option<&str>, Range<usize>)> {
        let plain = (!self.is_grouped()).then_some((None, 0..self.len));
        let grouped = self.heads.iter().enumerate().map(|(ix, head)| {
            let end = self.heads.get(ix + 1).map_or(self.len, |next| next.start);
            (Some(head.label.as_str()), head.start..end)
        });
        plain
            .into_iter()
            .chain(grouped)
            .scan(0, move |row, (label, entries)| {
                let first = *row;
                *row += entries.len().div_ceil(layout.cols)
                    + usize::from(label.is_some() && layout.heading_rows);
                Some((first, label, entries))
            })
    }

    pub fn rows(&self, layout: Layout) -> usize {
        let headings = if layout.heading_rows {
            self.heads.len()
        } else {
            0
        };
        self.sections(layout)
            .map(|(_, _, entries)| entries.len().div_ceil(layout.cols))
            .sum::<usize>()
            + headings
    }

    pub fn line(&self, row: usize, layout: Layout) -> Option<Line<'_>> {
        let (first, label, entries) = self
            .sections(layout)
            .take_while(|(first, ..)| *first <= row)
            .last()?;
        let mut strip = row - first;
        if let Some(label) = label.filter(|_| layout.heading_rows) {
            if strip == 0 {
                return Some(Line::Heading(label));
            }
            strip -= 1;
        }
        let start = entries.start + strip * layout.cols;
        if start >= entries.end {
            return None;
        }
        Some(Line::Entries(
            start..(start + layout.cols).min(entries.end),
            label.filter(|_| strip == 0 && !layout.heading_rows),
        ))
    }

    /// The row holding entry `ix`.
    pub fn row_of(&self, ix: usize, layout: Layout) -> usize {
        self.sections(layout)
            .take_while(|(_, _, entries)| entries.start <= ix)
            .last()
            .map_or(0, |(first, label, entries)| {
                first
                    + usize::from(label.is_some() && layout.heading_rows)
                    + (ix - entries.start) / layout.cols
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::sort_entries;
    use super::*;
    use std::time::Duration;

    fn entry(name: &str, is_dir: bool, size: u64) -> Entry {
        Entry {
            name: name.into(),
            path: name.into(),
            is_dir,
            size,
            modified: None,
            is_hidden: false,
            badge: None,
        }
    }

    fn grouped(group: GroupBy, by: SortBy, ascending: bool) -> SortSettings {
        SortSettings {
            by,
            ascending,
            directories_first: true,
            group,
        }
    }

    /// Every row of a layout as text, headings in brackets.
    fn drawn(entries: &[Entry], groups: &Groups, layout: Layout) -> Vec<String> {
        (0..groups.rows(layout))
            .map(|row| match groups.line(row, layout).unwrap() {
                Line::Heading(label) => format!("[{label}]"),
                Line::Entries(range, label) => {
                    let names: Vec<_> = range.clone().map(|ix| &*entries[ix].name).collect();
                    for ix in range {
                        assert_eq!(groups.row_of(ix, layout), row);
                    }
                    let label = label.map(|l| format!("[{l}] ")).unwrap_or_default();
                    label + &names.join(" ")
                }
            })
            .collect()
    }

    fn sized() -> Vec<Entry> {
        vec![
            entry("big", false, 200 * MB),
            entry("b", false, 10),
            entry("dir", true, 0),
            entry("a", false, 20),
            entry("c", false, 30),
            entry("none", false, 0),
        ]
    }

    #[test]
    fn sections_are_contiguous_and_map_to_rows_both_ways() {
        let mut entries = sized();
        let sort = grouped(GroupBy::Size, SortBy::Name, true);
        sort_entries(&mut entries, &sort);
        let groups = Groups::new(&entries, &sort);
        assert_eq!(
            drawn(&entries, &groups, Layout::LIST),
            [
                "[Folders (1)]",
                "dir",
                "[Empty (1)]",
                "none",
                "[Tiny (under 16 KB) (3)]",
                "a",
                "b",
                "c",
                "[Large (128 MB – 1 GB) (1)]",
                "big",
            ]
        );
        assert_eq!(
            drawn(&entries, &groups, Layout::grid(2)),
            [
                "[Folders (1)] dir",
                "[Empty (1)] none",
                "[Tiny (under 16 KB) (3)] a b",
                "c",
                "[Large (128 MB – 1 GB) (1)] big",
            ]
        );
        assert_eq!(groups.line(10, Layout::LIST), None);
    }

    /// Sorting by the grouped key turns the sections around with it, but
    /// "folders first" still holds.
    #[test]
    fn descending_reverses_sections_of_the_same_key_only() {
        let names = |sort: SortSettings| {
            let mut entries = sized();
            sort_entries(&mut entries, &sort);
            entries.into_iter().map(|e| e.name).collect::<Vec<_>>()
        };
        assert_eq!(
            names(grouped(GroupBy::Size, SortBy::Size, false)),
            ["dir", "big", "c", "a", "b", "none"]
        );
        assert_eq!(
            names(grouped(GroupBy::Size, SortBy::Name, false)),
            ["dir", "none", "c", "b", "a", "big"]
        );
    }

    #[test]
    fn ungrouped_rows_are_plain_runs() {
        let entries = sized();
        let groups = Groups::new(&entries, &SortSettings::default());
        assert!(!groups.is_grouped());
        assert_eq!(groups.rows(Layout::LIST), 6);
        assert_eq!(groups.rows(Layout::grid(4)), 2);
        assert_eq!(
            groups.line(1, Layout::grid(4)),
            Some(Line::Entries(4..6, None))
        );
        // Regression: grid reveal scrolled to the entry index, not its row.
        assert_eq!(groups.row_of(5, Layout::grid(4)), 1);
        let empty = Groups::default();
        assert_eq!(empty.rows(Layout::LIST), 0);
        assert_eq!(empty.line(0, Layout::LIST), None);
    }

    #[test]
    fn names_group_by_first_letter_ignoring_case() {
        let sort = grouped(GroupBy::Name, SortBy::Name, true);
        let mut entries = ["beta", "7z", "Alpha", "_x", "apple", "Éclair"]
            .map(|name| entry(name, false, 1))
            .to_vec();
        sort_entries(&mut entries, &sort);
        let groups = Groups::new(&entries, &sort);
        let labels: Vec<_> = groups.heads.iter().map(|h| h.label.as_str()).collect();
        assert_eq!(labels, ["# (1)", "0–9 (1)", "A (2)", "B (1)", "É (1)"]);
    }

    #[test]
    fn dates_fall_into_calendar_sections_newest_first() {
        // Wednesday 2026-12-16, noon UTC.
        let now = Utc.with_ymd_and_hms(2026, 12, 16, 12, 0, 0).unwrap();
        let sort = grouped(GroupBy::Modified, SortBy::Name, true);
        let grouper = Grouper::at(&sort, now.into(), &Utc);
        let at = |y, m, d| {
            let time = Utc.with_ymd_and_hms(y, m, d, 1, 0, 0).unwrap();
            Entry {
                modified: Some(time.into()),
                ..entry("x", false, 1)
            }
        };
        let expected = [
            (at(2026, 12, 16), "Today"),
            (at(2026, 12, 15), "Yesterday"),
            (at(2026, 12, 14), "Earlier this week"),
            (at(2026, 12, 13), "Last week"),
            (at(2026, 12, 6), "Earlier this month"),
            (at(2026, 11, 30), "Last month"),
            (at(2026, 10, 31), "Earlier this year"),
            (at(2025, 12, 31), "A long time ago"),
            (entry("x", false, 1), "Unknown"),
        ];
        for (entry, label) in &expected {
            assert_eq!(grouper.label(entry), *label);
        }
        assert!(
            expected
                .windows(2)
                .all(|pair| grouper.rank(&pair[0].0) < grouper.rank(&pair[1].0))
        );
        // A clock-skewed future time still counts as today.
        let future = Entry {
            modified: Some(SystemTime::from(now) + Duration::from_secs(90_000)),
            ..entry("x", false, 1)
        };
        assert_eq!(grouper.label(&future), "Today");
    }
}
