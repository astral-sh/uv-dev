//! Resolve standalone release assets on GitHub and GitHub Enterprise.
use anyhow::{Context, Result, bail, ensure};
use http::StatusCode;
use semver::Version;
use serde::{Deserialize, de::DeserializeOwned};

use uv_bin_install::ReleaseArchive;
use uv_client::BaseClient;
use uv_redacted::SafeUrl;
use uv_static::EnvVars;

use super::update::{Release, archive_name};

/// The web and API release endpoints for the repository recorded in the receipt.
pub(super) struct GitHub {
    api: SafeUrl,
    pages: SafeUrl,
}

#[derive(Deserialize)]
struct Metadata {
    tag_name: String,
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    url: SafeUrl,
    digest: Option<String>,
}

impl GitHub {
    /// The public repository uses the Astral versions index unless a base URL is set.
    pub(super) fn for_install((owner, repo): (&str, &str)) -> Result<Option<Self>> {
        let setting = |key| std::env::var(key).ok().filter(|v| !v.is_empty());
        let enterprise = setting(EnvVars::UV_INSTALLER_GHE_BASE_URL);
        let github = setting(EnvVars::UV_INSTALLER_GITHUB_BASE_URL);
        if enterprise.is_none() && github.is_none() && (owner, repo) == ("astral-sh", "uv") {
            return Ok(None);
        }
        ensure!(
            enterprise.is_none() || github.is_none(),
            "Set only one of `UV_INSTALLER_GHE_BASE_URL` and `UV_INSTALLER_GITHUB_BASE_URL`"
        );
        for part in [owner, repo] {
            ensure!(
                !matches!(part, "" | "." | "..")
                    && part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
                "Invalid repository in install receipt"
            );
        }
        let base = enterprise
            .as_deref()
            .or(github.as_deref())
            .unwrap_or("https://github.com")
            .trim_end_matches('/');
        let web = SafeUrl::parse(&format!("{base}/"))?;
        ensure!(
            matches!(web.scheme(), "http" | "https")
                && web.query().is_none()
                && web.fragment().is_none(),
            "Invalid GitHub base URL"
        );
        let host = web.host_str().context("Missing GitHub hostname")?;
        let api = if enterprise.is_some() {
            web.join("api/v3/")?
        } else {
            let port = web
                .port()
                .map(|port| format!(":{port}"))
                .unwrap_or_default();
            SafeUrl::parse(&format!("{}://api.{host}{port}/", web.scheme()))?
        };
        Ok(Some(Self {
            api: api.join(&format!("repos/{owner}/{repo}/releases"))?,
            pages: web.join(&format!("{owner}/{repo}/releases/tag"))?,
        }))
    }

    pub(super) async fn resolve(
        &self,
        client: &BaseClient,
        tag: Option<&str>,
        token: Option<&str>,
    ) -> Result<Release> {
        let filename = archive_name();
        if let Some(tag) = tag {
            ensure!(!matches!(tag, "" | "." | ".."), "Invalid release tag");
            let mut url = self.api.clone();
            url.path_segments_mut()
                .expect("HTTP URL")
                .extend(["tags", tag]);
            let metadata = get_json::<Metadata>(client, &url, token)
                .await?
                .with_context(|| format!("No release with tag `{tag}`"))?;
            ensure!(
                metadata.tag_name == tag,
                "Expected release `{tag}`, found `{}`",
                metadata.tag_name
            );
            return self
                .select(&metadata, &filename)?
                .with_context(|| format!("No installable `{filename}` in release `{tag}`"));
        }

        let mut latest = self.api.clone();
        latest.path_segments_mut().expect("HTTP URL").push("latest");
        if let Some(metadata) = get_json::<Metadata>(client, &latest, token).await?
            && !metadata.prerelease
            && !metadata.draft
            && let Some(release) = self.select(&metadata, &filename)?
        {
            return Ok(release);
        }
        // GitHub's designated latest release can be for another package
        // or lack a build for this target. The releases API is ordered by date.
        let mut best: Option<Release> = None;
        for page in 1.. {
            let mut url = self.api.clone();
            url.query_pairs_mut()
                .append_pair("per_page", "100")
                .append_pair("page", &page.to_string());
            let entries = get_json::<Vec<Metadata>>(client, &url, token)
                .await?
                .context("Could not find the release repository")?;
            for entry in &entries {
                if !entry.draft
                    && !entry.prerelease
                    && let Some(release) = self.select(entry, &filename)?
                    && best.as_ref().is_none_or(|b| release.version > b.version)
                {
                    best = Some(release);
                }
            }
            if entries.len() < 100 {
                break;
            }
        }
        best.with_context(|| format!("No stable `{filename}` release at {}", self.api))
    }

    fn select(&self, release: &Metadata, filename: &str) -> Result<Option<Release>> {
        let tag = release.tag_name.rsplit('/').next().unwrap_or_default();
        let tag = tag.strip_prefix("uv-").unwrap_or(tag);
        let Ok(version) = Version::parse(tag.strip_prefix('v').unwrap_or(tag)) else {
            return Ok(None);
        };
        let find = |name: &str| release.assets.iter().find(|a| a.name == name);
        let Some(asset) = find(filename) else {
            return Ok(None);
        };
        let sha256 = asset
            .digest
            .as_deref()
            .and_then(|v| v.strip_prefix("sha256:"))
            .map(uv_pypi_types::Digest::from_hex)
            .transpose()?;
        let sidecar = find(&format!("{filename}.sha256")).map(|asset| asset.url.clone());
        let mut page = self.pages.clone();
        page.path_segments_mut()
            .expect("HTTP URL")
            .push(&release.tag_name);
        Ok(Some(Release {
            version,
            page,
            origin: self.api.clone(),
            archive: ReleaseArchive::from_asset(filename, asset.url.clone(), sha256, sidecar)?,
        }))
    }
}

async fn get_json<T: DeserializeOwned>(
    client: &BaseClient,
    url: &SafeUrl,
    token: Option<&str>,
) -> Result<Option<T>> {
    let mut request = client
        .for_host(url)
        .get(url.clone())
        .header("Accept", "application/vnd.github+json");
    if let Some(token) = token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let response = request.send().await?;
    match response.status() {
        StatusCode::NOT_FOUND => return Ok(None),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
            if token.is_none()
                && response
                    .headers()
                    .get("x-ratelimit-remaining")
                    .is_some_and(|v| v == "0") =>
        {
            bail!(
                "GitHub API rate limit exceeded. Please provide a GitHub token via the `--token` option."
            );
        }
        _ => {}
    }
    let bytes = response.error_for_status()?.bytes().await?;
    Ok(Some(serde_json::from_slice(&bytes).with_context(|| {
        format!("Invalid release metadata from {url}")
    })?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use uv_client::BaseClientBuilder;
    use wiremock::matchers::{header, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// An enterprise server can publish the checksum as a sidecar and serve
    /// the asset from a separate host. Only the API gets the token.
    #[tokio::test]
    async fn enterprise_release_with_sidecar() -> Result<()> {
        let server = MockServer::start().await;
        let assets = MockServer::start().await;
        let api = SafeUrl::parse(&format!("{}/api/v3/repos/org/uv/releases", server.uri()))?;
        let github = GitHub {
            pages: api.clone(),
            api,
        };
        let name = archive_name();
        let release = |tag, prerelease| {
            json!({
                "tag_name": tag, "prerelease": prerelease,
                "assets": [
                    {"url": format!("{}/archive",assets.uri()), "name": name},
                    {"url": format!("{}/checksum",server.uri()), "name": format!("{name}.sha256")}
                ]
            })
        };
        // With no designated latest release, choose the highest stable version.
        Mock::given(path("/api/v3/repos/org/uv/releases"))
            .and(header("Authorization", "Bearer test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                release("1.0.0", false),
                release("uv/v2.0.0", false),
                release("3.0.0-rc.1", true)
            ])))
            .mount(&server)
            .await;
        Mock::given(path("/checksum"))
            .and(header("Authorization", "Bearer test"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(format!("{} *{name}\n", "0".repeat(64))),
            )
            .mount(&server)
            .await;
        Mock::given(path("/archive"))
            .respond_with(ResponseTemplate::new(200).set_body_string("wrong archive"))
            .mount(&assets)
            .await;

        let builder = BaseClientBuilder::default().retries(0);
        let retry = builder.retry_policy();
        let client = builder.build()?;
        let release = github.resolve(&client, None, Some("test")).await?;
        assert_eq!(release.version, Version::new(2, 0, 0));
        let dir = tempfile::tempdir()?;
        let error = release
            .archive
            .extract_verified(
                dir.path(),
                &client,
                retry,
                None,
                Some((&release.origin, "test")),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(error, uv_bin_install::Error::ChecksumMismatch { .. }),
            "{error}"
        );
        let requests = assets.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert!(!requests[0].headers.contains_key("Authorization"));
        Ok(())
    }
}
