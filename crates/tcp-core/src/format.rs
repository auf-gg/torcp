//! `BytesFormat`, `FormatSizeToBytes`, `CompareNaturalText`, `Comp*`, list sorting/deduplication,
//! `SampleDown`, `CheckFileVersion`, `GetLogFileName`, and `Languages.TranslateTime`.

use crate::model::{AddressType, ListType, NodeDataType, RouterInfo};
use crate::validate::{classify_node, valid_address, valid_int};
use chrono::{Datelike, Local, NaiveDate};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    None,
    Ascending,
    Descending,
}

/// Labels are supplied by i18n. Exactly 1024 remains in the smaller unit, as in Delphi.
pub fn bytes_format(mut bytes: f64, labels: &[&str]) -> String {
    if labels.is_empty() {
        return format!("{bytes:.1}");
    }
    let mut index = 0;
    while bytes > 1024.0 && index + 1 < labels.len() {
        bytes /= 1024.0;
        index += 1;
    }
    format!("{bytes:.1} {}", labels[index])
}

pub fn format_size_to_bytes(text: &str, labels: &[&str]) -> i64 {
    let Some((number, label)) = text.split_once(' ') else {
        return 0;
    };
    let Some(index) = labels.iter().position(|p| *p == label) else {
        return 0;
    };
    let Ok(number) = number.trim().parse::<f64>() else {
        return 0;
    };
    if !number.is_finite() {
        return 0;
    }
    (number * 1024f64.powi(index as i32)).round_ties_even() as i64
}

/// Numeric runs use Delphi's overflow-limited i32 accumulator. Non-numeric runs use
/// deterministic Unicode lexical comparison instead of Windows' user-locale collation.
pub fn compare_natural_text(a: &str, b: &str, case_sensitive: bool) -> Ordering {
    fn run(s: &str, digits: bool) -> (&str, &str) {
        let end = s
            .char_indices()
            .find(|(_, c)| c.is_ascii_digit() != digits)
            .map(|(i, _)| i)
            .unwrap_or(s.len());
        (&s[..end], &s[end..])
    }
    fn number(text: &str) -> i32 {
        text.bytes().fold(0, |n, c| {
            if n <= (i32::MAX - 10) / 10 {
                n * 10 + i32::from(c - b'0')
            } else {
                n
            }
        })
    }
    let (mut a, mut b) = (a, b);
    loop {
        if a.is_empty() || b.is_empty() {
            return a.len().cmp(&b.len());
        }
        let da = a.as_bytes()[0].is_ascii_digit();
        let db = b.as_bytes()[0].is_ascii_digit();
        if da != db {
            return if da {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let (ra, next_a) = run(a, da);
        let (rb, next_b) = run(b, db);
        let result = if da {
            number(ra).cmp(&number(rb))
        } else if case_sensitive {
            ra.cmp(rb)
        } else {
            ra.to_lowercase().cmp(&rb.to_lowercase())
        };
        if result != Ordering::Equal {
            return result;
        }
        a = next_a;
        b = next_b;
    }
}

pub fn comp_asc(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}
pub fn comp_desc(a: &str, b: &str) -> Ordering {
    comp_asc(b, a)
}
pub fn comp_text_asc(a: &str, b: &str) -> Ordering {
    compare_natural_text(a, b, false)
}
pub fn comp_text_desc(a: &str, b: &str) -> Ordering {
    comp_text_asc(b, a)
}
pub fn comp_int_asc(a: &str, b: &str) -> Ordering {
    valid_int(a, i32::MIN as i64, i32::MAX as i64)
        .unwrap_or(0)
        .cmp(&valid_int(b, i32::MIN as i64, i32::MAX as i64).unwrap_or(0))
}
pub fn comp_int_desc(a: &str, b: &str) -> Ordering {
    comp_int_asc(b, a)
}
pub fn comp_size_asc(a: &str, b: &str, labels: &[&str]) -> Ordering {
    format_size_to_bytes(a, labels).cmp(&format_size_to_bytes(b, labels))
}
pub fn comp_size_desc(a: &str, b: &str, labels: &[&str]) -> Ordering {
    comp_size_asc(b, a, labels)
}
pub fn comp_params_asc(a: &RouterInfo, b: &RouterInfo) -> Ordering {
    a.params.bits().cmp(&b.params.bits())
}
pub fn comp_params_desc(a: &RouterInfo, b: &RouterInfo) -> Ordering {
    comp_params_asc(b, a)
}
pub fn comp_flags_asc(a: &str, b: &str) -> Ordering {
    comp_int_asc(
        a.split('|').next().unwrap_or_default(),
        b.split('|').next().unwrap_or_default(),
    )
}
pub fn comp_flags_desc(a: &str, b: &str) -> Ordering {
    comp_flags_asc(b, a)
}

pub fn delete_duplicates_from_list(list: &mut Vec<String>) {
    let mut seen = HashSet::with_capacity(list.len());
    list.retain(|item| seen.insert(item.clone()));
}
pub fn delete_duplicates_from_sorted_array(list: &mut Vec<String>) {
    list.dedup();
}

pub fn sort_hosts_list(list: &mut [String], order: SortOrder) {
    if order == SortOrder::None {
        return;
    }
    let rank = |host: &str| match valid_address(host, false, false) {
        AddressType::IPv4 => 0,
        AddressType::IPv6 => 1,
        _ => 2,
    };
    list.sort_by(|a, b| {
        let cmp = rank(a).cmp(&rank(b)).then_with(|| comp_text_asc(a, b));
        if order == SortOrder::Descending {
            cmp.reverse()
        } else {
            cmp
        }
    });
}

pub fn sort_nodes_list(list: &mut Vec<String>, order: SortOrder) {
    if order == SortOrder::None || list.len() < 2 {
        return;
    }
    list.retain(|s| classify_node(s).is_some());
    let rank = |s: &str| match classify_node(s) {
        Some(NodeDataType::Code) => 0,
        Some(NodeDataType::IPv4Cidr) => 1,
        Some(NodeDataType::IPv4) => 2,
        _ => 3,
    };
    list.sort_by(|a, b| {
        let ra = rank(a);
        let cmp = ra.cmp(&rank(b)).then_with(|| {
            if ra == 0 || ra == 3 {
                comp_asc(a, b)
            } else {
                comp_text_asc(a, b)
            }
        });
        if order == SortOrder::Descending {
            cmp.reverse()
        } else {
            cmp
        }
    });
}

pub fn sort_list(list: &mut Vec<String>, kind: ListType, order: SortOrder) {
    if order == SortOrder::None || list.len() < 2 {
        return;
    }
    match kind {
        ListType::Host => sort_hosts_list(list, order),
        ListType::Node => sort_nodes_list(list, order),
        _ => list.sort_by(|a, b| {
            let cmp = if kind == ListType::Hash {
                comp_asc(a, b)
            } else {
                comp_text_asc(a, b)
            };
            if order == SortOrder::Descending {
                cmp.reverse()
            } else {
                cmp
            }
        }),
    }
}

pub fn check_file_version(version: &str, required: &str) -> bool {
    let version = version.split('-').next().unwrap_or_default();
    let required = required.split('-').next().unwrap_or_default();
    compare_natural_text(version, required, false) != Ordering::Less
}

/// Word forms: abbreviation, singular, few (2–4), many (0/5–19).
pub fn translate_time(
    number: i32,
    forms: [&str; 4],
    show_number: bool,
    abbreviation: bool,
) -> String {
    let tens = number % 100;
    let index = if abbreviation {
        0
    } else {
        match tens {
            0 => 3,
            1 => 1,
            2..=4 => 2,
            5..=19 => 3,
            _ => match tens % 10 {
                1 => 1,
                2..=4 => 2,
                _ => 3,
            },
        }
    };
    if show_number {
        format!("{number} {}", forms[index])
    } else {
        forms[index].into()
    }
}

pub fn get_log_file_name(logs_dir: &Path, separate_type: u8) -> PathBuf {
    get_log_file_name_at(logs_dir, separate_type, Local::now().date_naive())
}

pub fn get_log_file_name_at(logs_dir: &Path, separate_type: u8, date: NaiveDate) -> PathBuf {
    let name = match separate_type {
        1 => date.format("%Y-%m").to_string(),
        2 => {
            // ISO weeks start Monday; a short first week belongs to the previous month.
            let first_weekday =
                (date.weekday().num_days_from_monday() + 7 - (date.day() - 1) % 7) % 7;
            let offset = if first_weekday <= 3 {
                first_weekday as i32
            } else {
                first_weekday as i32 - 7
            };
            let week = (date.day() as i32 - 1 + offset).div_euclid(7) + 1;
            format!("{}-{week}W", date.format("%Y-%m"))
        }
        3 => date.format("%Y-%m-%d").to_string(),
        _ => "console".into(),
    };
    logs_dir.join(format!("{name}.log"))
}

/// Largest-Triangle-Three-Buckets downsampling, preserving endpoints and first-in-bucket ties.
pub fn sample_down(data: &[[f64; 2]], threshold: usize) -> Vec<[f64; 2]> {
    if threshold >= data.len() || threshold < 3 {
        return data.to_vec();
    }
    let every = (data.len() - 2) as f64 / (threshold - 2) as f64;
    let mut sampled = Vec::with_capacity(threshold);
    let mut a = 0;
    sampled.push(data[0]);
    for i in 0..threshold - 2 {
        let avg_start = (((i + 1) as f64 * every).floor() as usize + 1).min(data.len() - 1);
        let avg_end = (((i + 2) as f64 * every).floor() as usize + 1).min(data.len());
        let mut avg = [0.0, 0.0];
        for point in &data[avg_start..avg_end] {
            avg[0] += point[0];
            avg[1] += point[1];
        }
        let length = (avg_end - avg_start) as f64;
        avg[0] /= length;
        avg[1] /= length;
        let start = (i as f64 * every).floor() as usize + 1;
        let end = ((i + 1) as f64 * every).floor() as usize + 1;
        let mut max_area = -1.0;
        let mut next = start;
        for index in start..end {
            let area = ((data[a][0] - avg[0]) * (data[index][1] - data[a][1])
                - (data[a][0] - data[index][0]) * (avg[1] - data[a][1]))
                .abs()
                * 0.5;
            if area > max_area {
                max_area = area;
                next = index;
            }
        }
        sampled.push(data[next]);
        a = next;
    }
    sampled.push(data[data.len() - 1]);
    sampled
}
