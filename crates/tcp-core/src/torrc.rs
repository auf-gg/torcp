//! Comment-preserving `TConfigFile`, `TryGetOption`, `GetOptionName`, `Get/Set/Add/DeleteConfig`, `CheckFileEncoding`.

use crate::paths::{atomic_write, atomic_write_if_unchanged};
use crate::validate::valid_int;
use bitflags::bitflags;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("configuration is not valid UTF-8 or BOM-marked UTF-16")]
    Encoding,
    #[error("auto-save requires a configuration file name")]
    NoFileName,
    #[error("option names and values cannot contain newlines or NULs")]
    InvalidLine,
    #[error("configuration changed on disk since it was loaded")]
    Conflict,
}

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct ConfigFlags: u8 {
        const AUTO_SAVE = 1;
        const FIND_COMMENTS = 2;
        const EXIST_CHECK = 4;
        const DELETE_BLANK_LINES = 8;
        const PARAM_WITH_SPACE = 16;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamType {
    String,
    Integer { min: i64, max: i64 },
    Boolean,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileEncoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

#[derive(Debug, Clone)]
struct Line {
    text: String,
    ending: String,
}
#[derive(Debug, Clone, Copy)]
pub struct IndexData {
    pub index: usize,
    pub is_comment: bool,
}

/// Unlike `TryGetOption`, option indexing recognizes a tab delimiter; this is intentional.
pub fn get_option_name(line: &str, find_comments: bool) -> (String, bool) {
    let mut rest = line.trim_start_matches(' ');
    let comment = rest.starts_with('#');
    if comment && !find_comments {
        return (String::new(), true);
    }
    if find_comments {
        rest = rest.trim_start_matches('#');
    }
    rest = rest.trim_start_matches(' ');
    (
        rest.split([' ', '\t']).next().unwrap_or_default().into(),
        comment,
    )
}

/// Matches case-insensitively, requires a literal space after the entire parameter,
/// and strips everything after the first `#` (even inside quotes), as Delphi does.
pub fn try_get_option<'a>(
    line: &'a str,
    option: &str,
    find_comments: bool,
    find_only: bool,
) -> Option<&'a str> {
    if option.is_empty() {
        return None;
    }
    let mut rest = line.trim_start_matches(' ');
    if find_comments {
        rest = rest.trim_start_matches('#');
    } else if rest.starts_with('#') {
        return None;
    }
    rest = rest.trim_start_matches(' ');
    let prefix = rest.get(..option.len())?;
    if !prefix.eq_ignore_ascii_case(option) || rest.as_bytes().get(option.len()) != Some(&b' ') {
        return None;
    }
    if find_only {
        return Some("");
    }
    let value = rest[option.len() + 1..]
        .trim_start_matches(' ')
        .split('#')
        .next()?
        .trim_end_matches(' ');
    (!value.is_empty()).then_some(value)
}

#[derive(Debug, Clone)]
pub struct ConfigFile {
    pub file_name: Option<PathBuf>,
    pub encoding: FileEncoding,
    lines: Vec<Option<Line>>,
    index: HashMap<String, Vec<IndexData>>,
    newline: String,
    defaults: HashMap<String, String>,
    disk_bytes: Option<Vec<u8>>,
}

impl Default for ConfigFile {
    fn default() -> Self {
        Self::from_text("")
    }
}

impl ConfigFile {
    pub fn from_text(text: &str) -> Self {
        let (text, encoding) = match text.strip_prefix('\u{feff}') {
            Some(text) => (text, FileEncoding::Utf8Bom),
            None => (text, FileEncoding::Utf8),
        };
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" }.to_string();
        let lines = text
            .split_inclusive('\n')
            .map(|line| {
                let (text, ending) = if let Some(rest) = line.strip_suffix("\r\n") {
                    (rest, "\r\n")
                } else if let Some(rest) = line.strip_suffix('\n') {
                    (rest, "\n")
                } else {
                    (line, "")
                };
                Some(Line {
                    text: text.into(),
                    ending: ending.into(),
                })
            })
            .collect();
        let mut config = Self {
            file_name: None,
            encoding,
            lines,
            index: HashMap::new(),
            newline,
            defaults: crate::consts::TOR_DEFAULTS
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
            disk_bytes: None,
        };
        config.reindex();
        config
    }

    /// A missing file is an empty configuration; permission/encoding failures are not ignored.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let bytes = match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let (text, encoding) = match &bytes {
            Some(bytes) => decode_config(bytes)?,
            None => (String::new(), FileEncoding::Utf8),
        };
        let mut config = Self::from_text(&text);
        config.file_name = Some(path.into());
        config.encoding = encoding;
        config.disk_bytes = bytes;
        Ok(config)
    }

    pub fn set_defaults(&mut self, defaults: impl IntoIterator<Item = (String, String)>) {
        self.defaults = defaults.into_iter().collect();
    }

    pub fn option_index(&self) -> &HashMap<String, Vec<IndexData>> {
        &self.index
    }

    fn reindex(&mut self) {
        self.index.clear();
        for (i, line) in self.lines.iter().enumerate() {
            if let Some(line) = line {
                let (option, is_comment) = get_option_name(&line.text, true);
                if !option.is_empty() {
                    self.index
                        .entry(option.to_lowercase())
                        .or_default()
                        .push(IndexData {
                            index: i,
                            is_comment,
                        });
                }
            }
        }
    }

    pub fn to_text(&self) -> String {
        self.lines
            .iter()
            .flatten()
            .fold(String::new(), |mut output, line| {
                output.push_str(&line.text);
                output.push_str(&line.ending);
                output
            })
    }

    fn indices(&self, param: &str, flags: ConfigFlags) -> Vec<usize> {
        self.index
            .get(&param.to_lowercase())
            .into_iter()
            .flatten()
            .filter(|i| !i.is_comment || flags.contains(ConfigFlags::FIND_COMMENTS))
            .map(|i| i.index)
            .collect()
    }

    fn default_value(&self, param: &str) -> &str {
        self.defaults
            .get(param)
            .map(String::as_str)
            .unwrap_or_default()
    }

    pub fn get(
        &mut self,
        param: &str,
        default: &str,
        flags: ConfigFlags,
    ) -> Result<String, ConfigError> {
        self.get_typed(param, default, flags, ParamType::String)
    }

    pub fn get_typed(
        &mut self,
        param: &str,
        default: &str,
        flags: ConfigFlags,
        param_type: ParamType,
    ) -> Result<String, ConfigError> {
        let mut value = default.to_string();
        for index in self.indices(param, flags) {
            let Some(line) = &self.lines[index] else {
                continue;
            };
            let Some(found) = try_get_option(
                &line.text,
                param,
                flags.contains(ConfigFlags::FIND_COMMENTS),
                flags.contains(ConfigFlags::EXIST_CHECK),
            ) else {
                continue;
            };
            if flags.contains(ConfigFlags::EXIST_CHECK) {
                value = "1".into();
                break;
            }
            let valid = match param_type {
                ParamType::String => true,
                ParamType::Integer { min, max } => valid_int(found, min, max).is_some(),
                ParamType::Boolean => valid_int(found, 0, 1).is_some(),
            };
            if valid {
                value = found.into();
            } else {
                let (_, comment) = get_option_name(&line.text, true);
                if !comment {
                    if !default.is_empty() && self.default_value(param) != default {
                        if let Some(line) = self.lines[index].as_mut() {
                            line.text = format!("{param} {default}");
                        }
                    } else {
                        self.lines[index] = None;
                    }
                    self.reindex();
                }
            }
            break;
        }
        self.auto_save(flags)?;
        Ok(value)
    }

    pub fn get_integer(
        &mut self,
        param: &str,
        default: i64,
        min: i64,
        max: i64,
        flags: ConfigFlags,
    ) -> Result<i64, ConfigError> {
        let value = self.get_typed(
            param,
            &default.to_string(),
            flags,
            ParamType::Integer { min, max },
        )?;
        Ok(valid_int(&value, i64::MIN, i64::MAX).unwrap_or(default))
    }
    pub fn get_boolean(
        &mut self,
        param: &str,
        default: bool,
        flags: ConfigFlags,
    ) -> Result<bool, ConfigError> {
        let value = self.get_typed(
            param,
            if default { "1" } else { "0" },
            flags,
            ParamType::Boolean,
        )?;
        Ok(valid_int(&value, 0, 1).map(|v| v == 1).unwrap_or(default))
    }

    pub fn get_all(&mut self, param: &str, flags: ConfigFlags) -> Result<Vec<String>, ConfigError> {
        let values = self
            .indices(param, flags)
            .into_iter()
            .filter_map(|i| {
                let line = self.lines[i].as_ref()?;
                try_get_option(
                    &line.text,
                    param,
                    flags.contains(ConfigFlags::FIND_COMMENTS),
                    false,
                )
                .map(str::to_owned)
            })
            .collect();
        self.auto_save(flags)?;
        Ok(values)
    }

    pub fn set(&mut self, param: &str, value: &str, flags: ConfigFlags) -> Result<(), ConfigError> {
        validate_line(param, value)?;
        let value = if !value.is_empty() && self.default_value(param) != value {
            Some(format!("{param} {value}"))
        } else {
            None
        };
        if let Some(index) = self.indices(param, flags).first().copied() {
            if let Some(value) = value {
                if let Some(line) = &mut self.lines[index] {
                    line.text = value;
                }
            } else {
                self.lines[index] = None;
            }
        } else if let Some(value) = value {
            self.append(value);
        }
        self.reindex();
        self.auto_save(flags)
    }

    pub fn add(&mut self, param: &str, value: &str, flags: ConfigFlags) -> Result<(), ConfigError> {
        validate_line(param, value)?;
        if !value.is_empty() {
            self.append(format!("{param} {value}"));
            self.reindex();
        }
        self.auto_save(flags)
    }

    /// Empty lists delete all active occurrences; empty individual values are skipped.
    pub fn add_all(
        &mut self,
        param: &str,
        values: &[String],
        flags: ConfigFlags,
    ) -> Result<(), ConfigError> {
        for value in values {
            validate_line(param, value)?;
        }
        if values.is_empty() {
            self.delete(&[param], ConfigFlags::empty())?;
        } else {
            for value in values {
                if !value.is_empty() {
                    self.append(format!("{param} {value}"));
                }
            }
            self.reindex();
        }
        self.auto_save(flags)
    }

    pub fn delete(&mut self, params: &[&str], flags: ConfigFlags) -> Result<(), ConfigError> {
        for param in params {
            let key = param.split(' ').next().unwrap_or_default();
            for index in self.indices(key, flags) {
                let matches = !flags.contains(ConfigFlags::PARAM_WITH_SPACE)
                    || self.lines[index].as_ref().is_some_and(|l| {
                        try_get_option(
                            &l.text,
                            param,
                            flags.contains(ConfigFlags::FIND_COMMENTS),
                            true,
                        )
                        .is_some()
                    });
                if matches {
                    self.lines[index] = None;
                }
            }
            self.reindex();
        }
        self.auto_save(flags)
    }

    fn append(&mut self, text: String) {
        if let Some(last) = self.lines.iter_mut().rev().flatten().next()
            && last.ending.is_empty()
        {
            last.ending = self.newline.clone();
        }
        self.lines.push(Some(Line {
            text,
            ending: self.newline.clone(),
        }));
    }

    fn auto_save(&mut self, flags: ConfigFlags) -> Result<(), ConfigError> {
        if flags.contains(ConfigFlags::AUTO_SAVE) {
            self.save(flags)?;
        }
        Ok(())
    }

    pub fn save(&mut self, flags: ConfigFlags) -> Result<(), ConfigError> {
        let path = self.file_name.clone().ok_or(ConfigError::NoFileName)?;
        self.save_to(&path, flags)
    }

    pub fn save_to(&mut self, path: &Path, flags: ConfigFlags) -> Result<(), ConfigError> {
        let mut config = self.clone();
        config.lines = config
            .lines
            .into_iter()
            .enumerate()
            .filter_map(|(i, line)| {
                let line = line?;
                // Delphi preserves the second line even with cfDeleteBlankLines.
                if line.text == "\0"
                    || (flags.contains(ConfigFlags::DELETE_BLANK_LINES)
                        && line.text.is_empty()
                        && i != 1)
                {
                    None
                } else {
                    Some(Some(line))
                }
            })
            .collect();
        let text = config.to_text();
        let bytes = encode_config(&text, config.encoding);
        if self.file_name.as_deref() == Some(path) {
            if !atomic_write_if_unchanged(path, &bytes, self.disk_bytes.as_deref())? {
                return Err(ConfigError::Conflict);
            }
        } else {
            atomic_write(path, &bytes)?;
        }
        config.file_name = Some(path.into());
        config.disk_bytes = Some(bytes);
        config.reindex();
        *self = config;
        Ok(())
    }
}

fn validate_line(param: &str, value: &str) -> Result<(), ConfigError> {
    if param.is_empty() || param.contains(['\n', '\r', '\0']) || value.contains(['\n', '\r', '\0'])
    {
        Err(ConfigError::InvalidLine)
    } else {
        Ok(())
    }
}

pub fn decode_config(bytes: &[u8]) -> Result<(String, FileEncoding), ConfigError> {
    if let Some(bytes) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8(bytes.to_vec())
            .map(|s| (s, FileEncoding::Utf8Bom))
            .map_err(|_| ConfigError::Encoding);
    }
    let (data, encoding) = if let Some(bytes) = bytes.strip_prefix(&[0xff, 0xfe]) {
        (bytes, FileEncoding::Utf16Le)
    } else if let Some(bytes) = bytes.strip_prefix(&[0xfe, 0xff]) {
        (bytes, FileEncoding::Utf16Be)
    } else {
        return String::from_utf8(bytes.to_vec())
            .map(|s| (s, FileEncoding::Utf8))
            .map_err(|_| ConfigError::Encoding);
    };
    if data.len() % 2 != 0 {
        return Err(ConfigError::Encoding);
    }
    let words: Vec<_> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| {
            if encoding == FileEncoding::Utf16Le {
                u16::from_le_bytes([b[0], b[1]])
            } else {
                u16::from_be_bytes([b[0], b[1]])
            }
        })
        .collect();
    String::from_utf16(&words)
        .map(|s| (s, encoding))
        .map_err(|_| ConfigError::Encoding)
}

fn encode_config(text: &str, encoding: FileEncoding) -> Vec<u8> {
    match encoding {
        FileEncoding::Utf8 => text.as_bytes().into(),
        FileEncoding::Utf8Bom => [b"\xef\xbb\xbf".as_slice(), text.as_bytes()].concat(),
        FileEncoding::Utf16Le | FileEncoding::Utf16Be => {
            let le = encoding == FileEncoding::Utf16Le;
            let mut bytes = if le {
                vec![0xff, 0xfe]
            } else {
                vec![0xfe, 0xff]
            };
            for word in text.encode_utf16() {
                bytes.extend_from_slice(&if le {
                    word.to_le_bytes()
                } else {
                    word.to_be_bytes()
                });
            }
            bytes
        }
    }
}

/// Recover a missing/empty file from backup, then normalize to UTF-8 with BOM.
/// Legacy code-page decoding is explicit, not a lossy guess at a platform-specific ACP.
pub fn check_file_encoding(
    path: &Path,
    backup: &Path,
    legacy: Option<&'static encoding_rs::Encoding>,
) -> Result<(), ConfigError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::read(backup) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        },
        Err(error) => return Err(error.into()),
    };
    let decode = |bytes: &[u8]| -> Result<String, ConfigError> {
        match decode_config(bytes) {
            Ok((text, _)) => Ok(text),
            Err(_) if legacy.is_some() => {
                let Some(encoding) = legacy else {
                    return Err(ConfigError::Encoding);
                };
                let (text, _, errors) = encoding.decode(bytes);
                if errors {
                    Err(ConfigError::Encoding)
                } else {
                    Ok(text.into_owned())
                }
            }
            Err(error) => Err(error),
        }
    };
    let mut text = decode(&bytes)?;
    if text.trim().is_empty() {
        match fs::read(backup) {
            Ok(bytes) => text = decode(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
    }
    atomic_write(path, &encode_config(&text, FileEncoding::Utf8Bom))?;
    Ok(())
}
