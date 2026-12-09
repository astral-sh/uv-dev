use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use tar_codec::ExtractError;

use uv_macros::DebugNoInline;

use crate::dirhash::DirhashError;
use crate::validate_archive_member_name;

#[derive(DebugNoInline, thiserror::Error)]
pub enum Error {
    #[error("I/O operation failed during extraction")]
    Io(#[from] io::Error),
    #[error("Invalid zip file structure")]
    AsyncZip(#[source] async_zip::error::ZipError),
    #[error("Invalid tar file")]
    Tar(
        #[source]
        #[from]
        tokio_tar::TarError,
    ),
    #[error("Invalid tar file")]
    TarCodec(
        #[source]
        #[from]
        ExtractError<tar_codec::DecodeError>,
    ),
    #[error("Hard link `{}` does not point to a previously extracted file: `{}`", path.display(), target.display())]
    InvalidHardLinkTarget { path: PathBuf, target: PathBuf },
    #[error(transparent)]
    DirectoryHash(#[from] DirhashError),
    #[error(
        "The top-level of the archive must only contain a list directory, but it contains: {0:?}"
    )]
    NonSingularArchive(Vec<OsString>),
    #[error("The top-level of the archive must only contain a list directory, but it's empty")]
    EmptyArchive,
    #[error("ZIP local header filename at offset {offset} does not use UTF-8 encoding")]
    LocalHeaderNotUtf8 { offset: u64 },
    #[error("ZIP central directory entry filename at index {index} does not use UTF-8 encoding")]
    CentralDirectoryEntryNotUtf8 { index: u64 },
    #[error("Bad CRC (got {computed:08x}, expected {expected:08x}) for file: {}", path.display())]
    BadCrc32 {
        path: PathBuf,
        computed: u32,
        expected: u32,
    },
    #[error("Bad uncompressed size (got {computed:08x}, expected {expected:08x}) for file: {}", path.display())]
    BadUncompressedSize {
        path: PathBuf,
        computed: u64,
        expected: u64,
    },
    #[error("Bad compressed size (got {computed:08x}, expected {expected:08x}) for file: {}", path.display())]
    BadCompressedSize {
        path: PathBuf,
        computed: u64,
        expected: u64,
    },
    #[error("ZIP file contains multiple entries with different contents for: {}", path.display())]
    DuplicateLocalFileHeader { path: PathBuf },
    #[error("ZIP file contains multiple entries for the same output path: {}", path.display())]
    DuplicateOutputPath { path: PathBuf },
    #[error("ZIP file contains a local file header without a corresponding central-directory record entry for: {} ({offset})", path.display())]
    MissingCentralDirectoryEntry { path: PathBuf, offset: u64 },
    #[error("ZIP file contains an end-of-central-directory record entry, but no local file header for: {} ({offset}", path.display())]
    MissingLocalFileHeader { path: PathBuf, offset: u64 },
    #[error("ZIP file uses conflicting paths for the local file header at {} (got `{}`, expected `{}`)", offset, local_path.display(), central_directory_path.display())]
    ConflictingPaths {
        offset: u64,
        local_path: PathBuf,
        central_directory_path: PathBuf,
    },
    #[error("ZIP file uses conflicting entry types for the local file header and central-directory record for: {} ({offset})", path.display())]
    ConflictingEntryTypes { path: PathBuf, offset: u64 },
    #[error("ZIP file uses conflicting compression methods for {} at offset {offset} ({local_method} in the local file header, {central_directory_method} in the central directory)", path.display())]
    ConflictingCompressionMethods {
        path: PathBuf,
        offset: u64,
        local_method: u16,
        central_directory_method: u16,
    },
    #[error("ZIP file uses conflicting checksums for the local file header and central-directory record (got {local_crc32}, expected {central_directory_crc32}) for: {} ({offset})", path.display())]
    ConflictingChecksums {
        path: PathBuf,
        offset: u64,
        local_crc32: u32,
        central_directory_crc32: u32,
    },
    #[error("ZIP file uses conflicting compressed sizes (got {local_compressed_size}, expected {central_directory_compressed_size} from the central-directory record) for: {} ({offset})", path.display())]
    ConflictingCompressedSizes {
        path: PathBuf,
        offset: u64,
        local_compressed_size: u64,
        central_directory_compressed_size: u64,
    },
    #[error("ZIP file uses conflicting uncompressed sizes for the local file header and central-directory record (got {local_uncompressed_size}, expected {central_directory_uncompressed_size}) for: {} ({offset})", path.display())]
    ConflictingUncompressedSizes {
        path: PathBuf,
        offset: u64,
        local_uncompressed_size: u64,
        central_directory_uncompressed_size: u64,
    },
    #[error("ZIP file contains trailing contents after the end-of-central-directory record")]
    TrailingContents,
    #[error(
        "ZIP file reports a number of entries in the central directory that conflicts with the actual number of entries (got {actual}, expected {expected})"
    )]
    ConflictingNumberOfEntries { actual: u64, expected: u64 },
    #[error("Data descriptor is missing for file: {}", path.display())]
    MissingDataDescriptor { path: PathBuf },
    #[error("File contains an unexpected data descriptor: {}", path.display())]
    UnexpectedDataDescriptor { path: PathBuf },
    #[error("ZIP file contains a comment that appears to be an embedded ZIP file")]
    ZipInZip,
    #[error("ZIP64 end-of-central-directory record contains unsupported extensible data")]
    ExtensibleData,
    #[error("ZIP file end-of-central-directory record contains multiple entries with the same path, but conflicting modes: {}", path.display())]
    DuplicateExecutableFileHeader { path: PathBuf },
    #[error("Archive contains a file with an empty filename")]
    EmptyFilename,
    #[error("Archive contains unacceptable filename: {filename}")]
    UnacceptableFilename { filename: String },
    #[error(
        "Archive contains a file with an unsupported compression method; files must be compressed with 'stored', 'DEFLATE', or 'zstd'"
    )]
    UnsupportedCompression,
}

impl From<async_zip::error::ZipError> for Error {
    fn from(err: async_zip::error::ZipError) -> Self {
        match err {
            async_zip::error::ZipError::CompressionNotSupported(_) => Self::UnsupportedCompression,
            async_zip::error::ZipError::TrailingContents => Self::TrailingContents,
            async_zip::error::ZipError::ZipInZip => Self::ZipInZip,
            async_zip::error::ZipError::FileNameContainsNul { filename } => {
                let filename = String::from_utf8_lossy(&filename);
                validate_archive_member_name(&filename)
                    .expect_err("a filename containing an embedded NUL must be rejected")
            }
            error => Self::AsyncZip(error),
        }
    }
}

impl Error {
    /// Whether extraction failed because the archive is invalid or unsupported.
    pub fn is_user_failure(&self) -> bool {
        match self {
            Self::TarCodec(ExtractError::Filesystem { .. } | ExtractError::BlockingTask(_))
            | Self::DirectoryHash(DirhashError::Io(_)) => false,

            Self::Io(_)
            | Self::AsyncZip(_)
            | Self::Tar(_)
            | Self::TarCodec(ExtractError::Archive(_)) => causes(self).all(|cause| {
                if is_transport_cause(cause) || cause.is::<tokio::task::JoinError>() {
                    return false;
                }
                let Some(error) = cause.downcast_ref::<io::Error>() else {
                    return true;
                };
                match error.kind() {
                    // Decoders can report malformed data as a custom I/O error.
                    io::ErrorKind::InvalidData
                    | io::ErrorKind::InvalidInput
                    | io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::Other => true,
                    // A ZIP member can conflict with the path of another member.
                    io::ErrorKind::AlreadyExists
                    | io::ErrorKind::IsADirectory
                    | io::ErrorKind::NotADirectory => true,
                    _ => false,
                }
            }),

            Self::TarCodec(
                ExtractError::UnsafePath { .. }
                | ExtractError::PathCollision { .. }
                | ExtractError::UnsupportedMember { .. }
                | ExtractError::InvalidLink { .. }
                | ExtractError::PolicyViolation { .. },
            )
            | Self::DirectoryHash(
                DirhashError::InvalidPath { .. }
                | DirhashError::MissingPath { .. }
                | DirhashError::DuplicatePath { .. }
                | DirhashError::FileDirectoryConflict { .. }
                | DirhashError::SymlinkCycle { .. },
            )
            | Self::InvalidHardLinkTarget { .. }
            | Self::NonSingularArchive(_)
            | Self::EmptyArchive
            | Self::LocalHeaderNotUtf8 { .. }
            | Self::CentralDirectoryEntryNotUtf8 { .. }
            | Self::BadCrc32 { .. }
            | Self::BadUncompressedSize { .. }
            | Self::BadCompressedSize { .. }
            | Self::DuplicateLocalFileHeader { .. }
            | Self::DuplicateOutputPath { .. }
            | Self::MissingCentralDirectoryEntry { .. }
            | Self::MissingLocalFileHeader { .. }
            | Self::ConflictingPaths { .. }
            | Self::ConflictingEntryTypes { .. }
            | Self::ConflictingCompressionMethods { .. }
            | Self::ConflictingChecksums { .. }
            | Self::ConflictingCompressedSizes { .. }
            | Self::ConflictingUncompressedSizes { .. }
            | Self::TrailingContents
            | Self::ConflictingNumberOfEntries { .. }
            | Self::MissingDataDescriptor { .. }
            | Self::UnexpectedDataDescriptor { .. }
            | Self::ZipInZip
            | Self::ExtensibleData
            | Self::DuplicateExecutableFileHeader { .. }
            | Self::EmptyFilename
            | Self::UnacceptableFilename { .. }
            | Self::UnsupportedCompression => true,
        }
    }

    /// Windows can report permission denied when opening a directory as a file.
    /// Diagnose a conflicting archive member only when the output is a directory.
    pub(crate) fn zip_create(error: io::Error, output: &Path, member: &Path) -> Self {
        if output.is_dir() {
            return DirhashError::FileDirectoryConflict {
                path: member.to_path_buf(),
            }
            .into();
        }
        Self::Io(error)
    }

    /// When reading from a ZIP archive, the error can either be an I/O error from the underlying
    /// operating system, or an error with the archive. Both get wrapped into an I/O error through
    /// e.g., `io::copy`. This method extracts ZIP errors to distinguish them from invalid archives.
    pub(crate) fn io_or_zip(err: std::io::Error) -> Self {
        if err.kind() != std::io::ErrorKind::Other {
            return Self::Io(err);
        }

        let err = match err.downcast::<async_zip::error::ZipError>() {
            Ok(zip_err) => return Self::from(zip_err),
            Err(err) => err,
        };
        Self::Io(err)
    }

    /// When reading a tar archive, the error can either be an I/O error from the underlying
    /// reader or an error with the archive. Both get wrapped into an I/O error through operations
    /// such as `io::copy`. This method extracts tar errors to distinguish them from I/O errors.
    pub(crate) fn io_or_tar(err: std::io::Error) -> Self {
        if err.kind() != std::io::ErrorKind::Other {
            return Self::Io(err);
        }

        match err.downcast::<tokio_tar::TarError>() {
            Ok(tar_err) => Self::Tar(tar_err),
            Err(err) => Self::Io(err),
        }
    }

    /// Returns `true` if the error is due to the server not supporting HTTP streaming. Most
    /// commonly, this is due to serving ZIP files with features that are incompatible with
    /// streaming, like data descriptors.
    pub fn is_http_streaming_unsupported(&self) -> bool {
        matches!(
            self,
            Self::AsyncZip(async_zip::error::ZipError::FeatureNotSupported(_))
        )
    }

    /// Whether a failed streaming extraction warrants downloading the wheel to disk.
    pub fn is_http_streaming_failed(&self) -> bool {
        if let Self::AsyncZip(async_zip::error::ZipError::UpstreamReadError(_)) = self {
            return true;
        }
        is_transport_error(self)
    }
}

/// Whether reading an archive failed because of an HTTP error or a timeout.
///
/// A truncated ZIP can produce an upstream read error even when the entire
/// response arrived. Check the underlying cause before attributing it to the transfer.
pub fn is_transport_error(error: &(dyn std::error::Error + 'static)) -> bool {
    causes(error).any(is_transport_cause)
}

fn is_transport_cause(error: &(dyn std::error::Error + 'static)) -> bool {
    // Wheel downloads convert HTTP timeouts to I/O errors with a timeout hint.
    error.is::<reqwest::Error>()
        || error
            .downcast_ref::<io::Error>()
            .is_some_and(|error| error.kind() == io::ErrorKind::TimedOut)
}

/// Iterate over the error and its causes, including custom I/O errors skipped by `source()`.
fn causes<'a>(
    error: &'a (dyn std::error::Error + 'static),
) -> impl Iterator<Item = &'a (dyn std::error::Error + 'static)> {
    std::iter::successors(Some(error), |&error| {
        if let Some(error) = error.downcast_ref::<io::Error>()
            && let Some(inner) = error.get_ref()
        {
            return Some(inner);
        }
        error.source()
    })
}

#[cfg(test)]
mod tests {
    use std::io::{self, ErrorKind};

    use async_zip::error::ZipError;
    use tar_codec::ExtractError;

    use super::Error;

    #[test]
    fn extraction_filesystem_failures() {
        let zip = Error::Io(ErrorKind::StorageFull.into());
        assert!(!zip.is_user_failure());
        assert!(!zip.is_http_streaming_failed());

        let tar = Error::TarCodec(ExtractError::Filesystem {
            operation: "write",
            path: "file".into(),
            source: ErrorKind::PermissionDenied.into(),
        });
        assert!(!tar.is_user_failure());
        assert!(!tar.is_http_streaming_failed());
    }

    #[test]
    fn zip_read_errors() {
        let error = io::Error::other(io::Error::from(ErrorKind::PermissionDenied));
        assert!(!Error::AsyncZip(ZipError::UpstreamReadError(error)).is_user_failure());
        let truncated =
            Error::AsyncZip(ZipError::UpstreamReadError(ErrorKind::UnexpectedEof.into()));
        assert!(truncated.is_user_failure());
    }
}
