//! The date and time computation of Kernel/KDate.HC. A `CDate` is an `i64`: the day
//! since AD 0 in the high 32 bits, signed, and 1/2^32 of a day in the low 32 bits
//! (Kernel/KernelA.HH:186).
use crate::hc::{CDATE_BASE_DAY_OF_WEEK, CDATE_YEAR_DAYS_INT, CDateStruct};

/// `mon_start_days1` and `mon_start_days2` (Kernel/KDate.HC:3-6) as they lie in the
/// kernel image: one after the other, behind a word that is zero. Month 0 reads the
/// entry before its table, month 13 of a common year the first of the leap table.
/// Months past the end read kernel code in the original and 0 here.
const MON_START: [u16; 25] = [
    0, 0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334, 0, 31, 60, 91, 121, 152, 182, 213,
    244, 274, 305, 335,
];

/// `YearStartDate` (Kernel/KDate.HC:8): the day number of January 1st of `year`.
pub fn year_start_date(year: i64) -> i64 {
    let y1 = year.wrapping_sub(1);
    year.wrapping_mul(365)
        // The compiler turns `/4` into a shift, which rounds down (Compiler/OptPass012.HC:847).
        .wrapping_add((y1 >> 2) - y1 / 100 + y1 / 400 - y1 / 4000)
}

/// `Struct2Date` (Kernel/KDate.HC:14). It ignores `day_of_week`.
pub fn struct2date(ds: &CDateStruct) -> i64 {
    let year = i64::from(ds.year);
    let start = year_start_date(year);
    let leap = year_start_date(year + 1) - start != 365;
    let mon = usize::from(ds.mon) + if leap { 12 } else { 0 };
    let days = i64::from(MON_START.get(mon).copied().unwrap_or(0));
    let date = (start + days + i64::from(ds.day_of_mon) - 1) as i32;
    let secs = i64::from(ds.sec) + 60 * (i64::from(ds.min) + 60 * i64::from(ds.hour));
    let t = i64::from(ds.sec10000) + 100 * (i64::from(ds.sec100) + 100 * secs);
    let time = ((t << 21) / (15 * 15 * 3 * 625)) as u32;
    i64::from(date) << 32 | i64::from(time)
}

/// `DayOfWeek` (Kernel/KDate.HC:30) of a day number; 0 is Sunday.
pub fn day_of_week(i: i64) -> i64 {
    let i = i.wrapping_add(CDATE_BASE_DAY_OF_WEEK);
    if i >= 0 {
        i % 7
    } else {
        6 - 6i64.wrapping_sub(i) % 7
    }
}

/// `Date2Struct` (Kernel/KDate.HC:39). The time is one ten-thousandth of a second
/// ahead of what `struct2date` was given, as in the original.
pub fn date2struct(cdt: i64) -> CDateStruct {
    let mut date = cdt >> 32;
    let dow = day_of_week(date) as u8;
    let mut year = (date + 1) * 100000 / CDATE_YEAR_DAYS_INT;
    let mut start = year_start_date(year);
    while start > date {
        year -= 1;
        start = year_start_date(year);
    }
    date -= start;
    let tbl = if year_start_date(year + 1) - start == 365 {
        1
    } else {
        13
    };
    let mut k = 0;
    while k < 11 && date >= i64::from(MON_START[tbl + k + 1]) {
        k += 1;
    }
    date -= i64::from(MON_START[tbl + k]);
    let mut t = ((625 * 15 * 15 * 3 * (cdt & 0xFFFF_FFFF)) >> 21) + 1;
    let mut part = |n: i64| {
        let r = (t % n) as u8;
        t /= n;
        r
    };
    CDateStruct {
        sec10000: part(100),
        sec100: part(100),
        sec: part(60),
        min: part(60),
        hour: part(256),
        day_of_week: dow,
        day_of_mon: (date + 1) as u8,
        mon: k as u8 + 1,
        year: year as i32,
    }
}

/// `FirstDayOfMon` (Kernel/KDate.HC:71), from day number to day number.
pub fn first_day_of_mon(i: i64) -> i64 {
    let mut ds = date2struct(i << 32);
    ds.day_of_mon = 1;
    struct2date(&ds) >> 32
}

/// `LastDayOfMon` (Kernel/KDate.HC:82). December becomes month 0 of the next year,
/// not month 1: the result is right when that year is a common year and 334 days
/// late when it is a leap year.
pub fn last_day_of_mon(i: i64) -> i64 {
    let mut ds = date2struct(i << 32);
    ds.mon += 1;
    if ds.mon == 13 {
        ds.mon = 0;
        ds.year += 1;
    }
    ds.day_of_mon = 1;
    (struct2date(&ds) >> 32) - 1
}

/// `FirstDayOfYear` (Kernel/KDate.HC:98).
pub fn first_day_of_year(i: i64) -> i64 {
    let mut ds = date2struct(i << 32);
    ds.day_of_mon = 1;
    ds.mon = 1;
    struct2date(&ds) >> 32
}

/// `LastDayOfYear` (Kernel/KDate.HC:110).
pub fn last_day_of_year(i: i64) -> i64 {
    let mut ds = date2struct(i << 32);
    ds.day_of_mon = 1;
    ds.mon = 1;
    ds.year += 1;
    (struct2date(&ds) >> 32) - 1
}

/// `Bcd2Bin` (Kernel/KDate.HC:123): sixteen BCD digits to a number.
pub fn bcd2bin(mut b: u64) -> i64 {
    let mut res = 0i64;
    for _ in 0..16 {
        res = res.wrapping_mul(10).wrapping_add((b >> 60) as i64);
        b <<= 4;
    }
    res
}

/// The part of `NowDateTimeStruct` (Kernel/KDate.HC:177-188) that follows the port
/// access. `reg` holds CMOS registers 0, 2, 4, 6, 7, 8 and 9: second, minute, hour,
/// day of week, day of month, month, year. `is_bcd` is true when bit 2 of register
/// 0x0B is clear.
pub fn now_date_time_struct(reg: [u8; 7], is_bcd: bool) -> CDateStruct {
    let v = |i: usize, max: u8| {
        let b = reg[i];
        (if is_bcd { bcd2bin(b.into()) as u8 } else { b }).min(max)
    };
    CDateStruct {
        sec10000: 0,
        sec100: 0,
        sec: v(0, 59),
        min: v(1, 59),
        hour: v(2, 23),
        day_of_week: v(3, 6),
        day_of_mon: v(4, 31),
        mon: v(5, 12),
        year: i32::from(v(6, 255)) + 2000,
    }
}

/// Unix seconds of a CMOS clock reading (see `now_date_time_struct`; `reg_b` is register 0x0B)
/// taken as UTC, for the modern profile's `clock_time` (AD13, docs/AD13-TLS.md). Unlike `Now`
/// it clamps nothing: a clock in 12-hour mode, a BCD digit above 9, a field out of range or a
/// day past its month's end gives `None`.
pub fn unix_time(reg: [u8; 7], reg_b: u8) -> Option<u64> {
    let is_bcd = reg_b & 4 == 0;
    if reg_b & 2 == 0 || is_bcd && reg.iter().any(|&b| b & 0xF > 9 || b >> 4 > 9) {
        return None;
    }
    let v = |i: usize| {
        if is_bcd {
            bcd2bin(reg[i].into())
        } else {
            i64::from(reg[i])
        }
    };
    let (sec, min, hour, day, mon, year) = (v(0), v(1), v(2), v(4), v(5), 2000 + v(6));
    // Years 2000 to 2255: 2100 and 2200 are the only multiples of 4 that are not leap years.
    let feb = if year % 4 == 0 && year % 100 != 0 || year == 2000 {
        29
    } else {
        28
    };
    let len = [31, feb, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if sec > 59
        || min > 59
        || hour > 23
        || !(1..=12).contains(&mon)
        || day < 1
        || day > len[mon as usize - 1]
    {
        return None;
    }
    // Days since 1970-01-01 (H. Hinnant's days_from_civil, years counted from March).
    let y = if mon <= 2 { year - 1 } else { year };
    let (era, yoe) = (y / 400, y % 400);
    let doy = (153 * ((mon + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some((days * 86_400 + hour * 3600 + min * 60 + sec) as u64)
}

/// Call 34 and the panel need two consecutive identical readings, including
/// the mode byte. A busy RTC breaks the pair. Space retries in elapsed
/// microseconds so fast port reads cannot exhaust the budget during an update.
pub fn stable_time(
    mut sample: impl FnMut() -> Option<([u8; 7], u8)>,
    mut delay_us: impl FnMut(u32) -> bool,
) -> Option<u64> {
    let mut previous = None;
    for remaining in (0..8).rev() {
        let current = sample();
        if current.is_none() && (remaining < 2 || !delay_us(500)) {
            return None;
        }
        if let Some((reg, mode)) = current
            && current == previous
        {
            return unix_time(reg, mode);
        }
        previous = current;
    }
    None
}

/// GUI16. Minutes east of UTC. Ignore unrelated settings and default to UTC.
pub fn utc_offset(settings: &[u8]) -> i16 {
    settings
        .split(|&b| b == b'\n')
        .find_map(|line| line.trim_ascii().strip_prefix(b"utc_offset_minutes="))
        .and_then(|v| core::str::from_utf8(v).ok()?.parse::<i16>().ok())
        .filter(|v| (-720..=840).contains(v))
        .unwrap_or(0)
}

/// Local minute and Sunday-first month grid for the modern panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calendar {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub first: u8,
    pub days: u8,
}

impl Calendar {
    /// Leave the displayed minute unchanged on a busy read. The next panel
    /// tick can try again without delaying input or scheduling.
    pub fn sample(sample: impl FnMut() -> Option<([u8; 7], u8)>, offset: i16) -> Option<Self> {
        Self::local(stable_time(sample, |_| false)?, offset)
    }

    /// Call 34 returns seconds in the RTC's 2000..=2255 range.
    pub fn local(seconds: u64, offset: i16) -> Option<Self> {
        let epoch = year_start_date(1970);
        if seconds >= ((year_start_date(2256) - epoch) * 86400) as u64 {
            return None;
        }
        let minutes = (seconds / 60) as i64 + i64::from(offset);
        let date = epoch + minutes.div_euclid(1440);
        let ds = date2struct(date << 32);
        let first = date + 1 - i64::from(ds.day_of_mon);
        // Avoid last_day_of_mon's compatibility quirk for December before leap years.
        let next = first_day_of_mon(first + 31);
        Some(Self {
            year: ds.year,
            month: ds.mon,
            day: ds.day_of_mon,
            hour: (minutes.rem_euclid(1440) / 60) as u8,
            minute: minutes.rem_euclid(60) as u8,
            first: day_of_week(first) as u8,
            days: (next - first) as u8,
        })
    }
}

/// `Now` (Kernel/KDate.HC:191) for a clock reading, see `now_date_time_struct`.
pub fn now(reg: [u8; 7], is_bcd: bool, local_time_offset: i64) -> i64 {
    struct2date(&now_date_time_struct(reg, is_bcd)).wrapping_sub(local_time_offset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;

    #[test]
    fn stable_midnight() {
        // The old time and new date together still form a valid timestamp.
        let mixed = ([59, 59, 23, 6, 1, 3, 24], 6);
        let midnight = ([0, 0, 0, 6, 1, 3, 24], 6);
        let mut samples = [mixed, midnight, midnight].into_iter();
        assert_eq!(
            stable_time(|| samples.next(), |_| false),
            Some(1_709_251_200)
        );
        let mut alternating = [mixed, midnight].into_iter().cycle().take(8);
        assert_eq!(stable_time(|| alternating.next(), |_| false), None);
        assert_eq!(alternating.next(), None);
        let mut busy = [Some(midnight), None].into_iter().cycle().take(8);
        assert_eq!(stable_time(|| busy.next().flatten(), |_| true), None);
    }

    #[test]
    fn stable_after_update() {
        use core::cell::Cell;
        let midnight = ([0, 0, 0, 6, 1, 3, 24], 6);
        let elapsed = Cell::new(0);
        let mut reads = 0;
        let time = stable_time(
            || {
                reads += 1;
                (elapsed.get() >= 2_500).then_some(midnight)
            },
            |us| {
                elapsed.set(elapsed.get() + us);
                true
            },
        );
        assert_eq!(time, Some(1_709_251_200));
        assert_eq!(reads, 7);
        assert_eq!(elapsed.get(), 2_500);
    }

    #[test]
    fn stable_limits() {
        let valid = ([0, 0, 0, 6, 1, 3, 24], 6);
        let invalid = ([0, 0, 0, 6, 31, 2, 24], 6);
        for (sample, expected) in [(valid, Some(1_709_251_200)), (invalid, None)] {
            let mut pair = [sample; 2].into_iter();
            assert_eq!(stable_time(|| pair.next(), |_| panic!()), expected);
            assert_eq!(pair.next(), None);
        }
        let mut waited = 0;
        assert_eq!(
            stable_time(
                || None,
                |us| {
                    waited += us;
                    true
                }
            ),
            None
        );
        assert_eq!(waited, 3_000);
        let mut stalled = [None, Some(valid), Some(valid)].into_iter();
        assert_eq!(stable_time(|| stalled.next().flatten(), |_| false), None);
        assert_eq!(stalled.len(), 2);
    }

    #[test]
    fn panel_skips_busy_update() {
        let midnight = ([0, 0, 0, 6, 1, 3, 24], 6);
        let mut reads = [Some(midnight), None, Some(midnight), Some(midnight)].into_iter();
        assert_eq!(Calendar::sample(|| reads.next().flatten(), 60), None);
        assert_eq!(reads.len(), 2);
        assert_eq!(
            Calendar::sample(|| reads.next().flatten(), 60),
            Calendar::local(1_709_251_200, 60)
        );
        assert_eq!(reads.len(), 0);
    }

    #[test]
    fn panel_calendar() {
        assert_eq!(utc_offset(b"other=60"), 0);
        assert_eq!(utc_offset(b"other=x\nutc_offset_minutes=+345\r\n"), 345);
        assert_eq!(utc_offset(b"utc_offset_minutes=-720"), -720);
        assert_eq!(utc_offset(b"utc_offset_minutes=840"), 840);
        for v in ["", "841", "-721", "999999", "+1:30", "12x"] {
            assert_eq!(utc_offset(format!("utc_offset_minutes={v}").as_bytes()), 0);
        }
        assert_eq!(Calendar::local(u64::MAX, 0), None);
        assert_eq!(
            Calendar::local(1_704_067_200 - 1800, utc_offset(b"utc_offset_minutes=60")),
            Some(Calendar {
                year: 2024,
                month: 1,
                day: 1,
                hour: 0,
                minute: 30,
                first: 1,
                days: 31,
            })
        );
        assert_eq!(
            Calendar::local(1_704_067_200, -30),
            Some(Calendar {
                year: 2023,
                month: 12,
                day: 31,
                hour: 23,
                minute: 30,
                first: 5,
                days: 31,
            })
        );
        assert_eq!(
            Calendar::local(1_709_164_800 - 60, 345),
            Some(Calendar {
                year: 2024,
                month: 2,
                day: 29,
                hour: 5,
                minute: 44,
                first: 4,
                days: 29,
            })
        );
        assert_eq!(
            Calendar::local(1_709_251_200 - 1, 1).map(|d| (d.month, d.day, d.hour, d.minute)),
            Some((3, 1, 0, 0))
        );
    }

    /// Recomputes every line the original printed for tools/scripts/probes/DateRef.HC.
    #[test]
    fn reference() {
        for line in include_str!("../tests/ref/Date.txt").lines() {
            let (name, rest) = line.split_once('(').unwrap();
            let (args, want) = rest.split_once(")=").unwrap();
            let a: Vec<&str> = args.split(',').collect();
            let n = |i: usize| a[i].parse::<i64>().unwrap();
            let got = match name {
                "YearStartDate" => format!("{}", year_start_date(n(0))),
                "DayOfWeek" => format!("{}", day_of_week(n(0))),
                "FirstDayOfMon" => format!("{}", first_day_of_mon(n(0))),
                "LastDayOfMon" => format!("{}", last_day_of_mon(n(0))),
                "FirstDayOfYear" => format!("{}", first_day_of_year(n(0))),
                "LastDayOfYear" => format!("{}", last_day_of_year(n(0))),
                "Bcd2Bin" => format!("{}", bcd2bin(n(0) as u64)),
                "Date2Struct" => {
                    let d = date2struct(n(0));
                    let year = d.year;
                    format!(
                        "{},{},{},{},{},{},{},{},{}",
                        year,
                        d.mon,
                        d.day_of_mon,
                        d.day_of_week,
                        d.hour,
                        d.min,
                        d.sec,
                        d.sec100,
                        d.sec10000
                    )
                }
                "Struct2Date" => {
                    let b = |i: usize| n(i) as u8;
                    let ds = CDateStruct {
                        sec10000: b(7),
                        sec100: b(6),
                        sec: b(5),
                        min: b(4),
                        hour: b(3),
                        day_of_week: 0,
                        day_of_mon: b(2),
                        mon: b(1),
                        year: n(0) as i32,
                    };
                    format!("{}", struct2date(&ds))
                }
                "Print" => {
                    let fmt = format!("[%{}]", a[0]);
                    let none = |_: &[u8]| None;
                    // SAFETY: the format takes no string argument.
                    let v = unsafe { crate::str_print_join(fmt.as_bytes(), &[n(1)], &none, n(2)) };
                    String::from_utf8(v.unwrap()).unwrap()
                }
                _ => panic!("{line}"),
            };
            assert_eq!(got, want, "{line}");
        }
    }

    #[test]
    fn unix() {
        // Register 0x0B: 24-hour mode, binary (bit 2) or BCD.
        const BIN: u8 = 6;
        const BCD: u8 = 2;
        assert_eq!(unix_time([0, 0, 0, 6, 1, 1, 0], BIN), Some(946_684_800));
        assert_eq!(
            unix_time([0, 0, 0, 2, 0x01, 0x12, 0x26], BCD),
            Some(1_796_083_200)
        );
        assert_eq!(
            unix_time([0x56, 0x34, 0x12, 4, 0x29, 0x02, 0x24], BCD),
            Some(1_709_210_096)
        );
        assert_eq!(
            unix_time([59, 59, 23, 4, 31, 12, 99], BIN),
            Some(4_102_444_799)
        );
        for bad in [
            [60, 0, 0, 0, 1, 1, 26],
            [0, 60, 0, 0, 1, 1, 26],
            [0, 0, 24, 0, 1, 1, 26],
            [0, 0, 0, 0, 0, 1, 26],
            [0, 0, 0, 0, 1, 0, 26],
            [0, 0, 0, 0, 1, 13, 26],
            [0, 0, 0, 0, 29, 2, 25],
            [0, 0, 0, 0, 29, 2, 100],
            [0, 0, 0, 0, 31, 4, 26],
        ] {
            assert_eq!(unix_time(bad, BIN), None, "{bad:?}");
        }
        assert_eq!(unix_time([0, 0, 0, 0, 29, 2, 28], BIN), Some(1_835_395_200));
        // 12-hour mode, and BCD digits above 9 (0x0F would read as hour 15, 0xFF as year 2165).
        assert_eq!(unix_time([0, 0, 0, 2, 1, 1, 26], 4), None);
        assert_eq!(unix_time([0, 0, 0x0F, 2, 0x01, 0x12, 0x26], BCD), None);
        assert_eq!(unix_time([0, 0, 0, 2, 0x01, 0x12, 0xFF], BCD), None);
    }

    #[test]
    fn clock() {
        // 23:59:58 on Friday 2023-12-15, in BCD and in binary.
        let bcd = [0x58, 0x59, 0x23, 0x05, 0x15, 0x12, 0x23];
        let bin = [58, 59, 23, 5, 15, 12, 23];
        let want = struct2date(&CDateStruct {
            sec10000: 0,
            sec100: 0,
            sec: 58,
            min: 59,
            hour: 23,
            day_of_week: 0,
            day_of_mon: 15,
            mon: 12,
            year: 2023,
        });
        assert_eq!(now(bcd, true, 0), want);
        assert_eq!(now(bin, false, 5), want - 5);
        let d = now_date_time_struct([99, 99, 99, 99, 99, 99, 255], false);
        let year = d.year;
        assert_eq!(
            (
                d.sec,
                d.min,
                d.hour,
                d.day_of_week,
                d.day_of_mon,
                d.mon,
                year
            ),
            (59, 59, 23, 6, 31, 12, 2255)
        );
    }
}
