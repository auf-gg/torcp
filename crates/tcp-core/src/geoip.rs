//! Tor GeoIP range loading, `GetCountryValue` and `UpdateGeoFileID`.
//!
//! Both address families use sorted, non-overlapping inclusive ranges. Reloads
//! replace a family only after the entire input has been validated.

use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader},
    net::{IpAddr, Ipv6Addr},
    path::Path,
    time::SystemTime,
};

use thiserror::Error;

use crate::model::{CountryId, DEFAULT_COUNTRY_ID, country_id};

#[derive(Debug, Error)]
pub enum GeoIpError {
    #[error("GeoIP I/O: {0}")]
    Io(#[from] io::Error),
    #[error("invalid GeoIP range at line {line}: {reason}")]
    Invalid { line: usize, reason: &'static str },
}

/// Portable replacement for Delphi's Windows-specific file ID. Access time is
/// deliberately excluded: merely reading a database must not invalidate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileId {
    pub length: u64,
    pub modified: SystemTime,
}

impl FileId {
    pub fn read(path: impl AsRef<Path>) -> io::Result<Self> {
        let metadata = fs::metadata(path)?;
        Ok(Self {
            length: metadata.len(),
            modified: metadata.modified()?,
        })
    }

    pub fn changed(&self, path: impl AsRef<Path>) -> io::Result<bool> {
        Ok(*self != Self::read(path)?)
    }
}

#[derive(Debug, Clone)]
struct Range<T> {
    start: T,
    end: T,
    country: CountryId,
}

#[derive(Debug, Clone, Default)]
pub struct GeoIpDb {
    ipv4: Vec<Range<u32>>,
    ipv6: Vec<Range<u128>>,
    pub ipv4_file_id: Option<FileId>,
    pub ipv6_file_id: Option<FileId>,
}

impl GeoIpDb {
    pub fn load_ipv4(&mut self, reader: impl BufRead) -> Result<usize, GeoIpError> {
        let ranges = parse_ranges(reader, |s| s.parse::<u32>().ok())?;
        let count = ranges.len();
        self.ipv4 = ranges;
        self.ipv4_file_id = None;
        Ok(count)
    }

    pub fn load_ipv6(&mut self, reader: impl BufRead) -> Result<usize, GeoIpError> {
        let ranges = parse_ranges(reader, |s| s.parse::<Ipv6Addr>().ok().map(u128::from))?;
        let count = ranges.len();
        self.ipv6 = ranges;
        self.ipv6_file_id = None;
        Ok(count)
    }

    pub fn load_ipv4_file(&mut self, path: impl AsRef<Path>) -> Result<usize, GeoIpError> {
        let path = path.as_ref();
        let id = FileId::read(path)?;
        let count = self.load_ipv4(BufReader::new(File::open(path)?))?;
        self.ipv4_file_id = Some(id);
        Ok(count)
    }

    pub fn load_ipv6_file(&mut self, path: impl AsRef<Path>) -> Result<usize, GeoIpError> {
        let path = path.as_ref();
        let id = FileId::read(path)?;
        let count = self.load_ipv6(BufReader::new(File::open(path)?))?;
        self.ipv6_file_id = Some(id);
        Ok(count)
    }

    pub fn lookup(&self, ip: IpAddr) -> CountryId {
        match ip {
            IpAddr::V4(ip) => lookup(&self.ipv4, u32::from(ip)),
            IpAddr::V6(ip) => lookup(&self.ipv6, u128::from(ip)),
        }
    }

    pub fn lookup_str(&self, ip: &str) -> CountryId {
        ip.parse()
            .map(|ip| self.lookup(ip))
            .unwrap_or(DEFAULT_COUNTRY_ID)
    }
}

fn parse_ranges<T: Ord + Copy>(
    reader: impl BufRead,
    parse: impl Fn(&str) -> Option<T>,
) -> Result<Vec<Range<T>>, GeoIpError> {
    let mut ranges: Vec<Range<T>> = Vec::new();
    for (index, line) in reader.lines().enumerate() {
        let line = line?;
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let invalid = |reason| GeoIpError::Invalid {
            line: index + 1,
            reason,
        };
        let mut fields = line.split(',').map(str::trim);
        let start = fields
            .next()
            .and_then(&parse)
            .ok_or_else(|| invalid("invalid start address"))?;
        let end = fields
            .next()
            .and_then(&parse)
            .ok_or_else(|| invalid("invalid end address"))?;
        let code = fields.next().ok_or_else(|| invalid("missing country"))?;
        if fields.next().is_some() || code.len() != 2 || start > end {
            return Err(invalid("expected start,end,country with start <= end"));
        }
        ranges.push(Range {
            start,
            end,
            country: country_id(code).unwrap_or(DEFAULT_COUNTRY_ID),
        });
    }
    ranges.sort_unstable_by_key(|range| range.start);
    if ranges.windows(2).any(|pair| pair[0].end >= pair[1].start) {
        return Err(GeoIpError::Invalid {
            line: 0,
            reason: "overlapping ranges",
        });
    }
    Ok(ranges)
}

fn lookup<T: Ord + Copy>(ranges: &[Range<T>], ip: T) -> CountryId {
    let index = ranges.partition_point(|range| range.start <= ip);
    index
        .checked_sub(1)
        .and_then(|i| ranges.get(i))
        .filter(|range| ip <= range.end)
        .map(|range| range.country)
        .unwrap_or(DEFAULT_COUNTRY_ID)
}
