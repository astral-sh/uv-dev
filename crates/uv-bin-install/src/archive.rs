//! Fetch a complete standalone archive, authenticating its bytes before extraction.

use std::path::Path;

use futures::TryStreamExt;
use futures::future::Either;
use reqwest_retry::policies::ExponentialBackoff;
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;
use tokio::io::{AsyncSeekExt, AsyncWriteExt, BufWriter};

use uv_client::{BaseClient, fetch_with_url_fallback};
use uv_extract::stream;
use uv_pypi_types::Digest;
use uv_redacted::SafeUrl;
use uv_static::TarBackend;

use super::{ArchiveFormat, Error, download};

#[derive(Debug)]
pub struct ReleaseArchive {
    pub(super) urls: Vec<SafeUrl>,
    pub(super) format: ArchiveFormat,
    pub(super) checksum: Option<Checksum>,
}

#[derive(Debug)]
pub(super) enum Checksum {
    Sha256(Digest<32>),
    Sidecar { url: SafeUrl, filename: String },
}

impl ReleaseArchive {
    /// An asset with a digest from its release record or a separate sha256sum file.
    pub fn from_asset(
        filename: &str,
        url: SafeUrl,
        sha256: Option<Digest<32>>,
        sidecar: Option<SafeUrl>,
    ) -> Result<Self, Error> {
        let format = if Path::new(filename)
            .extension()
            .is_some_and(|ext| ext == "zip")
        {
            ArchiveFormat::Zip
        } else if filename.ends_with(".tar.gz") {
            ArchiveFormat::TarGz
        } else {
            return Err(Error::UnsupportedArchiveFormat(filename.to_string()));
        };
        let checksum = sha256.map(Checksum::Sha256).or_else(|| {
            sidecar.map(|url| Checksum::Sidecar {
                url,
                filename: filename.to_owned(),
            })
        });
        Ok(Self {
            urls: vec![url],
            format,
            checksum,
        })
    }

    /// Extract a verified archive beside the destination for atomic replacement.
    pub async fn extract_verified(
        &self,
        directory: &Path,
        client: &BaseClient,
        retry_policy: ExponentialBackoff,
        override_url: Option<&SafeUrl>,
        authorization: Option<(&SafeUrl, &str)>,
    ) -> Result<TempDir, Error> {
        let sidecar;
        let expected = match self.checksum.as_ref().ok_or(Error::MissingChecksum)? {
            Checksum::Sha256(hash) => hash,
            Checksum::Sidecar { url, filename } => {
                sidecar = fetch_with_url_fallback(
                    std::slice::from_ref(url),
                    retry_policy,
                    "standalone checksum",
                    |url| async move {
                        let response = download(client, &url, authorization).await?;
                        let text = response.text().await.map_err(|source| Error::Stream {
                            url: url.clone(),
                            source,
                        })?;
                        parse_checksum(&url, &text, filename)
                    },
                )
                .await?;
                &sidecar
            }
        };
        let urls = override_url.map_or(self.urls.as_slice(), std::slice::from_ref);
        let mut file = fetch_with_url_fallback(
            urls,
            retry_policy,
            "standalone archive",
            |url: SafeUrl| async move {
                // Only an explicit download override may read from the local filesystem.
                let mut chunks =
                    if override_url.is_some() && url.scheme() == "file" {
                        let path = url
                            .to_file_path()
                            .map_err(|()| Error::InvalidFileUrl(Box::new(url.clone())))?;
                        let source = fs_err::tokio::File::open(path).await?;
                        Either::Left(tokio_util::io::ReaderStream::new(source).map_err(Error::Io))
                    } else {
                        let response = download(client, &url, authorization).await?;
                        let url = url.clone();
                        Either::Right(response.bytes_stream().map_err(move |source| {
                            Error::Stream {
                                url: url.clone(),
                                source,
                            }
                        }))
                    };
                let file = fs_err::tokio::File::from_std(fs_err::File::from_parts(
                    tempfile::tempfile_in(directory)?,
                    directory,
                ));
                let mut writer = BufWriter::new(file);
                let mut sha256 = Sha256::new();
                while let Some(chunk) = chunks.try_next().await? {
                    sha256.update(&chunk);
                    writer.write_all(&chunk).await?;
                }
                let actual = Digest::from_bytes(sha256.finalize().into());
                if expected != &actual {
                    return Err(Error::ChecksumMismatch {
                        url: Box::new(url),
                        expected: expected.as_str().to_owned(),
                        actual: actual.as_str().to_owned(),
                    });
                }
                writer.flush().await?;
                Ok(writer.into_inner())
            },
        )
        .await?;
        file.rewind().await?;
        let target = tempfile::tempdir_in(directory)?;
        let (target, _) = stream::archive(
            &mut file,
            self.format.into(),
            target,
            TarBackend::from_env(),
        )
        .await
        .map_err(|source| Error::Extract { source })?;
        Ok(target)
    }
}

fn parse_checksum(url: &SafeUrl, text: &str, filename: &str) -> Result<Digest<32>, Error> {
    let invalid = |source| Error::InvalidChecksum {
        filename: filename.to_owned(),
        url: Box::new(url.clone()),
        source,
    };
    let mut fields = text.split_whitespace();
    let hash = fields.next().ok_or_else(|| invalid(None))?;
    if fields
        .next()
        .is_some_and(|name| name.strip_prefix('*').unwrap_or(name) != filename)
        || fields.next().is_some()
    {
        return Err(invalid(None));
    }
    Digest::from_hex(hash).map_err(|err| invalid(Some(err)))
}
