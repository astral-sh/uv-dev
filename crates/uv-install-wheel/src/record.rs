use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::Path;

use data_encoding::BASE64URL_NOPAD;
use fs_err::File;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use uv_fs::Simplified;

use crate::wheel::find_dist_info;
use crate::{Error, FormatError};

/// Line in a RECORD file
/// <https://www.python.org/dev/peps/pep-0376/#record>
///
/// ```csv
/// tqdm/cli.py,sha256=x_c8nmc4Huc-lKEsAXj78ZiyqSJ9hJ71j7vltY67icw,10509
/// tqdm-4.62.3.dist-info/RECORD,,
/// ```
#[derive(Deserialize, Serialize, PartialOrd, PartialEq, Ord, Eq)]
pub struct RecordEntry {
    pub path: String,
    pub hash: Option<String>,
    #[allow(dead_code)]
    pub size: Option<u64>,
}

impl RecordEntry {
    pub(crate) fn from_bytes(relative_path: &Path, content: &[u8]) -> Self {
        let hash = Sha256::digest(content);
        let encoded_hash = format!("sha256={}", BASE64URL_NOPAD.encode(&hash));
        Self {
            path: relative_path.portable_display().to_string(),
            hash: Some(encoded_hash),
            size: Some(content.len() as u64),
        }
    }
}

fn archive_entries(
    reader: csv::Reader<impl Read>,
) -> impl Iterator<Item = Result<RecordEntry, Error>> {
    reader.into_deserialize::<RecordEntry>().map(|entry| {
        let entry = entry?;
        Ok(RecordEntry {
            // Some wheels list the archive member `pkg/file.py` as `/pkg/file.py` in `RECORD`.
            path: entry.path.trim_start_matches('/').to_string(),
            ..entry
        })
    })
}

fn record_reader<R: Read>(record: R) -> csv::Reader<R> {
    csv::ReaderBuilder::new()
        .has_headers(false)
        .escape(Some(b'"'))
        .from_reader(record)
}

/// Reject rows with fields we would lose when serializing a [`RecordEntry`].
fn record_reader_for_rewrite<R: Read>(record: R) -> Result<csv::Reader<R>, Error> {
    let mut reader = record_reader(record);
    // Serde ignores trailing fields. The CSV reader checks each row against the first,
    // which `headers` lets us inspect without consuming it.
    let first = reader.headers()?;
    if !first.is_empty() && first.len() != 3 {
        return Err(FormatError::RecordFieldCount(first.len()).into());
    }
    Ok(reader)
}

/// Check the first row of a cached wheel's `RECORD` without deserializing the whole file.
pub fn check_wheel_record_width(wheel: &Path) -> Result<(), Error> {
    let prefix = find_dist_info(wheel)?;
    let file = File::open(wheel.join(format!("{prefix}.dist-info/RECORD")))?;
    record_reader_for_rewrite(file)?;
    Ok(())
}

/// Read a wheel's `RECORD` for rewriting, normalizing archive paths.
pub(crate) fn read_wheel_record(record: impl Read) -> Result<Vec<RecordEntry>, Error> {
    archive_entries(record_reader_for_rewrite(record)?).collect()
}

/// Read an installed `RECORD` for rewriting, keeping absolute paths intact.
pub(crate) fn read_installed_record(record: impl Read) -> Result<Vec<RecordEntry>, Error> {
    Ok(record_reader_for_rewrite(record)?
        .into_deserialize()
        .collect::<Result<_, _>>()?)
}

/// Read `RECORD` entries without requiring that we can write them back.
pub fn read_record_into_iter(
    record: impl Read,
) -> impl Iterator<Item = Result<RecordEntry, Error>> {
    archive_entries(record_reader(record))
}

pub fn read_record(record: impl Read) -> Result<Vec<RecordEntry>, Error> {
    read_record_into_iter(record).collect()
}

/// Remove entries for the files being replaced or deleted in this `.dist-info` directory.
pub(crate) fn remove_dist_info_entries(
    record: &mut Vec<RecordEntry>,
    site_packages: &Path,
    dist_info: &Path,
    should_remove: impl Fn(&OsStr) -> bool,
) {
    record.retain(|entry| {
        let path = Path::new(&entry.path);
        if !path.file_name().is_some_and(&should_remove) {
            return true;
        }
        let Some(parent) = path.parent() else {
            return true;
        };
        // Let the filesystem resolve symlinks before `..`. Compare the parent directories
        // because unrelated files with the same name can be hardlinked.
        uv_fs::is_same_file_allow_missing(&site_packages.join(parent), dist_info) != Some(true)
    });
}

pub(crate) fn write_record(
    site_packages: &Path,
    dist_info_prefix: &str,
    record: Vec<RecordEntry>,
) -> Result<(), Error> {
    let record_file = site_packages.join(format!("{dist_info_prefix}.dist-info/RECORD"));
    write_record_entries(File::create(record_file)?, record)
}

pub(crate) fn write_record_entries(
    file: impl Write,
    mut record: Vec<RecordEntry>,
) -> Result<(), Error> {
    let mut record_writer = csv::WriterBuilder::new()
        .has_headers(false)
        .escape(b'"')
        .from_writer(file);
    record.sort();
    for entry in record {
        record_writer.serialize(entry)?;
    }
    record_writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{self, ErrorKind};

    use indoc::indoc;

    use super::read_record;
    use crate::Error;

    #[test]
    fn record_io_error_is_unexpected() {
        let error = csv::Error::from(io::Error::from(ErrorKind::PermissionDenied));
        assert!(!Error::RecordCsv(error).is_user_failure());
    }

    #[test]
    fn record_with_absolute_paths() {
        let record: &str = indoc! {"
            /selenium/__init__.py,sha256=l8nEsTP4D2dZVula_p4ZuCe8AGnxOq7MxMeAWNvR0Qc,811
            /selenium/common/exceptions.py,sha256=oZx2PS-g1gYLqJA_oqzE4Rq4ngplqlwwRBZDofiqni0,9309
            selenium-4.1.0.dist-info/METADATA,sha256=jqvBEwtJJ2zh6CljTfTXmpF1aiFs-gvOVikxGbVyX40,6468
            selenium-4.1.0.dist-info/RECORD,,
        "};

        let entries = read_record(&mut record.as_bytes()).unwrap();
        let expected = [
            "selenium/__init__.py",
            "selenium/common/exceptions.py",
            "selenium-4.1.0.dist-info/METADATA",
            "selenium-4.1.0.dist-info/RECORD",
        ]
        .map(ToString::to_string)
        .to_vec();
        let actual = entries
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<String>>();
        assert_eq!(expected, actual);
    }
}
