// SPDX-License-Identifier: GPL-3.0-or-later
//! Where each event goes in the day and week views: days, minutes and side-by-side columns.
//! Plain calculations, without widgets.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Timelike, Weekday};

pub const DAY_MINUTES: u32 = 24 * 60;
/// Shorter events take up this much, so that their title can be read.
pub const MIN_MINUTES: u32 = 30;

/// Place of an event within one day. Minutes count from midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub day: usize,
    pub start: u32,
    pub end: u32,
    /// Column among those that overlap, and how many share the width (see [`arrange`]).
    pub column: usize,
    pub columns: usize,
}

/// First day of the week of `d`.
pub fn week_start(d: NaiveDate, first: Weekday) -> NaiveDate {
    d - Duration::days(d.weekday().days_since(first).into())
}

/// Splits `[start, end)` by days, counting from `first`; what falls outside `days` is left out.
pub fn split_days(
    start: NaiveDateTime,
    end: NaiveDateTime,
    first: NaiveDate,
    days: usize,
) -> Vec<Block> {
    let minute = |t: NaiveDateTime| t.hour() * 60 + t.minute();
    let mut out = Vec::new();
    for day in 0..days {
        let date = first + Duration::days(day as i64);
        let continues = start.date() < date;
        // One that ends at midnight does not reach the next day.
        if date < start.date() || date > end.date() || (continues && end <= date.into()) {
            continue;
        }
        let from = if continues { 0 } else { minute(start) }.min(DAY_MINUTES - MIN_MINUTES);
        let to = if end.date() > date { DAY_MINUTES } else { minute(end) };
        out.push(Block {
            day,
            start: from,
            end: to.max(from + MIN_MINUTES),
            column: 0,
            columns: 1,
        });
    }
    out
}

/// Places the overlapping blocks of each day side by side. Those chained by overlaps share the
/// number of columns, so that they all have the same width.
pub fn arrange<T>(blocks: &mut [(T, Block)]) {
    blocks.sort_by_key(|(_, b)| (b.day, b.start, std::cmp::Reverse(b.end)));
    let mut from = 0;
    while from < blocks.len() {
        let day = blocks[from].1.day;
        // Minute at which each column becomes free.
        let mut free: Vec<u32> = Vec::new();
        let mut to = from;
        while let Some((_, b)) = blocks.get_mut(to) {
            if b.day != day || (to > from && free.iter().all(|f| *f <= b.start)) {
                break;
            }
            b.column = free.iter().position(|f| *f <= b.start).unwrap_or(free.len());
            if b.column == free.len() {
                free.push(b.end);
            } else {
                free[b.column] = b.end;
            }
            to += 1;
        }
        for (_, b) in &mut blocks[from..to] {
            b.columns = free.len();
        }
        from = to;
    }
}

/// Row for each all-day event, given its first and last day, so that none covers another.
pub fn rows(spans: &[(usize, usize)]) -> Vec<usize> {
    let mut taken: Vec<Vec<(usize, usize)>> = Vec::new();
    spans
        .iter()
        .map(|&(a, b)| {
            let free = |row: &Vec<(usize, usize)>| row.iter().all(|&(c, d)| b < c || a > d);
            let row = taken.iter().position(free).unwrap_or(taken.len());
            if row == taken.len() {
                taken.push(Vec::new());
            }
            taken[row].push((a, b));
            row
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
    }

    fn at(d: u32, h: u32, m: u32) -> NaiveDateTime {
        day(d).and_hms_opt(h, m, 0).unwrap()
    }

    fn spans(blocks: &[Block]) -> Vec<(usize, u32, u32)> {
        blocks.iter().map(|b| (b.day, b.start, b.end)).collect()
    }

    /// (column, columns) of each block of a day, in order of start time.
    fn columns(times: &[(u32, u32)]) -> Vec<(usize, usize)> {
        let mut blocks: Vec<_> = times
            .iter()
            .map(|&(start, end)| ((), Block { day: 0, start, end, column: 0, columns: 1 }))
            .collect();
        arrange(&mut blocks);
        blocks.iter().map(|(_, b)| (b.column, b.columns)).collect()
    }

    #[test]
    fn weeks() {
        // 23 December 2026 is a Wednesday.
        assert_eq!(week_start(day(23), Weekday::Mon), day(21));
        assert_eq!(week_start(day(23), Weekday::Sun), day(20));
        assert_eq!(week_start(day(23), Weekday::Sat), day(19));
        assert_eq!(week_start(day(21), Weekday::Mon), day(21));
        assert_eq!(week_start(day(27), Weekday::Mon), day(21));
    }

    #[test]
    fn events_are_split_by_days() {
        let split = |a, b| spans(&split_days(a, b, day(21), 7));
        assert_eq!(split(at(23, 9, 30), at(23, 11, 0)), [(2, 570, 660)]);
        // Past midnight: end of one day and start of the next.
        assert_eq!(split(at(23, 22, 0), at(24, 2, 0)), [(2, 1320, 1440), (3, 0, 120)]);
        // Up to midnight sharp: only its day.
        assert_eq!(split(at(23, 22, 0), at(24, 0, 0)), [(2, 1320, 1440)]);
        // From the week before, and outside.
        assert_eq!(split(at(20, 22, 0), at(21, 1, 0)), [(0, 0, 60)]);
        assert_eq!(split(at(20, 22, 0), at(21, 0, 0)), []);
        assert_eq!(split(at(28, 9, 0), at(28, 10, 0)), []);
    }

    #[test]
    fn short_events_have_a_minimum() {
        let split = |a, b| spans(&split_days(a, b, day(21), 7));
        assert_eq!(split(at(21, 9, 0), at(21, 9, 0)), [(0, 540, 570)]);
        assert_eq!(split(at(21, 23, 50), at(21, 23, 55)), [(0, 1410, 1440)]);
        // When the clocks go back, an event can end "before" it starts.
        assert_eq!(split(at(21, 2, 45), at(21, 2, 15)), [(0, 165, 195)]);
    }

    #[test]
    fn overlaps_go_side_by_side() {
        assert_eq!(columns(&[(60, 120), (120, 180)]), [(0, 1), (0, 1)]);
        assert_eq!(columns(&[(60, 120), (90, 180)]), [(0, 2), (1, 2)]);
        // The third reuses the first column, and the fourth is on its own.
        assert_eq!(
            columns(&[(60, 120), (90, 240), (120, 180), (240, 300)]),
            [(0, 2), (1, 2), (0, 2), (0, 1)]
        );
        assert_eq!(columns(&[(0, 60), (0, 60), (0, 60)]), [(0, 3), (1, 3), (2, 3)]);
    }

    #[test]
    fn days_do_not_mix() {
        let block = |day| ((), Block { day, start: 60, end: 120, column: 0, columns: 1 });
        let mut blocks = [block(1), block(0), block(1)];
        arrange(&mut blocks);
        let got: Vec<_> = blocks.iter().map(|(_, b)| (b.day, b.column, b.columns)).collect();
        assert_eq!(got, [(0, 0, 1), (1, 0, 2), (1, 1, 2)]);
    }

    #[test]
    fn all_day_rows() {
        assert_eq!(rows(&[(0, 2), (1, 1), (3, 4), (2, 6)]), [0, 1, 0, 1]);
    }
}
