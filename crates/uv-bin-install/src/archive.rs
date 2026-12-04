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
    pub(super) sha256: Option<Digest<32>>,
}

impl ReleaseArchive {
    /// Extract a verified archive beside the destination for atomic replacement.
    pub async fn extract_verified(
        &self,
        directory: &Path,
        client: &BaseClient,
        retry_policy: ExponentialBackoff,
        override_url: Option<&SafeUrl>,
        authorization: Option<(&SafeUrl, &str)>,
    ) -> Result<TempDir, Error> {
        let expected = self.sha256.as_ref().ok_or(Error::MissingChecksum)?;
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
