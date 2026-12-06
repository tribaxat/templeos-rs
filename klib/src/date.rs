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
