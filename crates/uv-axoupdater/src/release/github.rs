//! Fetching and processing from GitHub Releases

use super::{Asset, Release, ReleaseSource, UpdateRequest};
use crate::{
    app_name_to_env_var,
    errors::{AxoupdateError, AxoupdateResult},
};
use axotag::{Version, parse_tag};
use serde::{Deserialize, Serialize};
use std::env;
use uv_reqwest::header::{ACCEPT, USER_AGENT};

const GITHUB_USER_AGENT: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));

fn github_api(app_name: &str) -> AxoupdateResult<String> {
    github_api_from_env(app_name, |key| env::var(key).ok())
}

#[expect(
    clippy::disallowed_types,
    reason = "The GitHub Enterprise endpoint must be serialized as a request URL without redaction"
)]
fn github_api_from_env(
    app_name: &str,
    var: impl Fn(&str) -> Option<String>,
) -> AxoupdateResult<String> {
    let formatted_app_name = app_name_to_env_var(app_name);
    let ghe_env_var = format!("{formatted_app_name}_INSTALLER_GHE_BASE_URL");
    let github_env_var = format!("{formatted_app_name}_INSTALLER_GITHUB_BASE_URL");

    let ghe = var(&ghe_env_var);
    let github = var(&github_env_var);
    if ghe.is_some() && github.is_some() {
        return Err(AxoupdateError::MultipleGitHubAPIs {
            ghe_env_var,
            github_env_var,
        });
    }

    if let Some(value) = ghe {
        let parsed = url::Url::parse(&value)?;
        Ok(parsed.join("api/v3")?.to_string())
    } else if let Some(value) = github {
        let parsed = url::Url::parse(&value)?;
        let Some(domain) = parsed.domain() else {
            return Err(AxoupdateError::GitHubDomainParseError {
                env_var: github_env_var,
                ghe_env_var,
                url: value,
            });
        };
        let port = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
        Ok(format!("{}://api.{}{}", parsed.scheme(), domain, port))
    } else {
        Ok("https://api.github.com".to_string())
    }
}

/// A struct representing a specific GitHub Release
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct GithubRelease {
    /// The tag this release represents
    pub tag_name: String,
    /// The name of the release
    pub name: String,
    /// The URL at which this release lists
    pub url: String,
    /// All assets associated with this release
    pub assets: Vec<GithubAsset>,
    /// Whether or not this release is a prerelease
    pub prerelease: bool,
}

/// Represents a specific asset inside a GitHub Release.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct GithubAsset {
    /// The URL at which this asset can be found
    pub url: String,
    /// The URL at which this asset can be downloaded
    pub browser_download_url: String,
    /// This asset's name
    pub name: String,
}

pub(super) async fn get_release(
    source: &ReleaseSource,
    request: &UpdateRequest,
    client: &uv_reqwest::Client,
    token: Option<&str>,
) -> AxoupdateResult<Option<Release>> {
    let ReleaseSource {
        name,
        owner,
        app_name,
        ..
    } = source;
    match request {
        UpdateRequest::Latest | UpdateRequest::LatestMaybePrerelease => {
            let api = github_api(app_name)?;
            let stable_only = matches!(request, UpdateRequest::Latest);
            // GitHub's latest endpoint can save a paginated release listing.
            if stable_only
                && let Ok(Some(release)) =
                    get_latest_github_release(&api, name, owner, app_name, client, token).await
            {
                return Ok(Some(release));
            }
            let releases = get_github_releases(&api, name, owner, app_name, client, token).await?;
            Ok(releases
                .into_iter()
                .filter(|release| !stable_only || !release.prerelease)
                .max_by_key(|release| release.version.clone()))
        }
        UpdateRequest::SpecificTag(tag) => {
            let api = github_api(app_name)?;
            get_specific_github_tag(&api, name, owner, app_name, tag, client, token)
                .await
                .map(Some)
        }
        UpdateRequest::SpecificVersion(version) => {
            get_specific_github_version(name, owner, app_name, &version.parse()?, client, token)
                .await
                .map(Some)
        }
    }
}

async fn get_latest_github_release(
    api: &str,
    name: &str,
    owner: &str,
    app_name: &str,
    client: &uv_reqwest::Client,
    token: Option<&str>,
) -> AxoupdateResult<Option<Release>> {
    let mut request = client
        .get(format!("{api}/repos/{owner}/{name}/releases/latest"))
        .header(ACCEPT, "application/json")
        .header(USER_AGENT, GITHUB_USER_AGENT);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let gh_release: GithubRelease = request
        .send()
        .await?
        .error_for_status()
        .map_err(|_| AxoupdateError::NoStableReleases {
            app_name: app_name.to_owned(),
        })?
        .json()
        .await?;

    // Ensure that this release contains an installer asset; if not, it may be
    // a mismarked "latest" release that's not installable by us.
    // Returning None here will let us fall back to iterating releases.
    if !gh_release
        .assets
        .iter()
        .any(|asset| asset.name.starts_with(&format!("{app_name}-installer")))
    {
        return Ok(None);
    }

    match Release::try_from_github(app_name, gh_release) {
        Ok(release) => Ok(Some(release)),
        Err(e) => Err(e),
    }
}

async fn get_specific_github_tag(
    api: &str,
    name: &str,
    owner: &str,
    app_name: &str,
    tag: &str,
    client: &uv_reqwest::Client,
    token: Option<&str>,
) -> AxoupdateResult<Release> {
    let mut request = client
        .get(format!("{api}/repos/{owner}/{name}/releases/tags/{tag}"))
        .header(ACCEPT, "application/json")
        .header(USER_AGENT, GITHUB_USER_AGENT);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let gh_release: GithubRelease = request
        .send()
        .await?
        .error_for_status()
        .map_err(|_| AxoupdateError::VersionNotFound {
            name: name.to_owned(),
            app_name: app_name.to_owned(),
            version: tag.to_owned(),
        })?
        .json()
        .await?;

    Release::try_from_github(app_name, gh_release)
}

async fn get_specific_github_version(
    name: &str,
    owner: &str,
    app_name: &str,
    version: &Version,
    client: &uv_reqwest::Client,
    token: Option<&str>,
) -> AxoupdateResult<Release> {
    let releases =
        get_github_releases(&github_api(app_name)?, name, owner, app_name, client, token).await?;
    let release = releases.into_iter().find(|r| &r.version == version);

    if let Some(release) = release {
        Ok(release)
    } else {
        Err(AxoupdateError::VersionNotFound {
            name: name.to_owned(),
            app_name: app_name.to_owned(),
            version: version.to_string(),
        })
    }
}

async fn get_github_releases(
    api: &str,
    name: &str,
    owner: &str,
    app_name: &str,
    client: &uv_reqwest::Client,
    token: Option<&str>,
) -> AxoupdateResult<Vec<Release>> {
    let mut url = format!("{api}/repos/{owner}/{name}/releases");
    let mut pages_remain = true;
    let mut data: Vec<Release> = vec![];

    while pages_remain {
        // fetch the releases
        let resp = get_releases(client, &url, token).await?;

        // collect the response headers
        let headers = resp.headers();
        let link_header = &headers
            .get(uv_reqwest::header::LINK)
            .as_ref()
            .map(|link_header_val| {
                link_header_val
                    .to_str()
                    .expect("header was not ascii")
                    .to_string()
            });

        // append the data
        let mut body: Vec<Release> = resp
            .json::<Vec<GithubRelease>>()
            .await?
            .into_iter()
            .filter_map(|gh| Release::try_from_github(app_name, gh).ok())
            .collect();
        data.append(&mut body);

        // check headers to see pages remain and if they do update the URL
        pages_remain = if let Some(link_header) = link_header {
            if link_header.contains("rel=\"next\"") {
                url = get_next_url(link_header).expect("detected a next but it was a lie");
                true
            } else {
                false
            }
        } else {
            false
        };
    }

    Ok(data
        .into_iter()
        .filter(|r| {
            r.assets
                .iter()
                .any(|asset| asset.name.starts_with(&format!("{app_name}-installer")))
        })
        .collect())
}

// The format of the header looks like so:
// ```
// <https://api.github.com/repositories/1300192/issues?page=2>; rel="prev", <https://api.github.com/repositories/1300192/issues?page=4>; rel="next", <https://api.github.com/repositories/1300192/issues?page=515>; rel="last", <https://api.github.com/repositories/1300192/issues?page=1>; rel="first"
// ```
fn get_next_url(link_header: &str) -> Option<String> {
    let links = link_header.split(',').collect::<Vec<_>>();
    for entry in links {
        if entry.contains("next") {
            let mut link = entry.split(';').collect::<Vec<_>>()[0]
                .to_string()
                .trim()
                .to_string();
            link.remove(0);
            link.pop();
            return Some(link);
        }
    }
    None
}

async fn get_releases(
    client: &uv_reqwest::Client,
    url: &str,
    token: Option<&str>,
) -> AxoupdateResult<uv_reqwest::Response> {
    let mut request = client
        .get(url)
        .header(ACCEPT, "application/json")
        .header(USER_AGENT, GITHUB_USER_AGENT)
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    Ok(request.send().await?.error_for_status()?)
}

impl Release {
    /// Constructs a release from GitHub Releases data.
    pub(crate) fn try_from_github(
        package_name: &str,
        release: GithubRelease,
    ) -> AxoupdateResult<Self> {
        // try to parse the github release's tag using axotag
        let announce = parse_tag(
            &[axotag::Package {
                name: package_name.to_owned(),
                version: None,
            }],
            &release.tag_name,
        )?;
        let version = match announce.release {
            axotag::ReleaseType::None => unreachable!("parse_tag should never return None"),
            axotag::ReleaseType::Version(v) => v,
            axotag::ReleaseType::Package { version, .. } => version,
        };
        Ok(Self {
            tag_name: release.tag_name,
            version,
            name: release.name,
            url: String::new(),
            assets: release
                .assets
                .into_iter()
                .map(|asset| Asset {
                    url: asset.url,
                    browser_download_url: asset.browser_download_url,
                    name: asset.name,
                })
                .collect(),
            prerelease: release.prerelease,
        })
    }
}

#[cfg(test)]
mod test {
    use super::{
        GithubAsset, GithubRelease, get_github_releases, get_latest_github_release, get_next_url,
        get_specific_github_tag, github_api_from_env,
    };
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn test_link_header_parse() {
        let sample = r#"
    <https://api.github.com/repositories/1300192/issues?page=2>; rel="prev", <https://api.github.com/repositories/1300192/issues?page=4>; rel="next", <https://api.github.com/repositories/1300192/issues?page=515>; rel="last", <https://api.github.com/repositories/1300192/issues?page=1>; rel="first"
    "#;

        let result = get_next_url(sample);
        assert!(result.is_some());
        assert_eq!(
            "https://api.github.com/repositories/1300192/issues?page=4",
            result.unwrap()
        );
    }

    #[test]
    fn test_link_header_parse_next_missing() {
        let sample = r#"
    <https://api.github.com/repositories/1300192/issues?page=2>; rel="prev", <https://api.github.com/repositories/1300192/issues?page=515>; rel="last", <https://api.github.com/repositories/1300192/issues?page=1>; rel="first"
    "#;

        let result = get_next_url(sample);
        assert!(result.is_none());
    }

    #[test]
    fn test_link_header_parse_empty_header() {
        let sample = "";

        let result = get_next_url(sample);
        assert!(result.is_none());
    }

    #[test]
    fn test_github_api_no_env_var() -> crate::AxoupdateResult<()> {
        assert_eq!(
            github_api_from_env("dist", |_| None)?,
            "https://api.github.com"
        );
        Ok(())
    }

    #[test]
    fn test_github_api_overwrite() -> crate::AxoupdateResult<()> {
        let api = github_api_from_env("dist", |key| {
            (key == "DIST_INSTALLER_GITHUB_BASE_URL").then(|| "https://magic.com".to_owned())
        })?;
        assert_eq!(api, "https://api.magic.com");
        Ok(())
    }

    #[test]
    fn test_github_api_overwrite_ip() {
        let result = github_api_from_env("dist", |key| {
            (key == "DIST_INSTALLER_GITHUB_BASE_URL").then(|| "https://127.0.0.1".to_owned())
        });
        assert!(result.is_err());
    }

    #[test]
    fn test_github_api_overwrite_port() -> crate::AxoupdateResult<()> {
        let api = github_api_from_env("dist", |key| {
            (key == "DIST_INSTALLER_GITHUB_BASE_URL").then(|| "https://magic.com:8000".to_owned())
        })?;
        assert_eq!(api, "https://api.magic.com:8000");
        Ok(())
    }

    #[test]
    fn test_github_api_overwrite_bad_value() {
        let result = github_api_from_env("dist", |key| {
            (key == "DIST_INSTALLER_GITHUB_BASE_URL").then(|| "this is not a url".to_owned())
        });
        assert!(result.is_err());
    }

    #[test]
    fn test_conflicting_endpoints() {
        let result = github_api_from_env("dist", |_| Some("https://magic.com".to_owned()));
        assert!(matches!(
            result,
            Err(crate::AxoupdateError::MultipleGitHubAPIs { .. })
        ));
    }

    #[test]
    fn test_ghe_api_overwrite() -> crate::AxoupdateResult<()> {
        let api = github_api_from_env("dist", |key| {
            (key == "DIST_INSTALLER_GHE_BASE_URL").then(|| "https://magic.com".to_owned())
        })?;
        assert_eq!(api, "https://magic.com/api/v3");
        Ok(())
    }

    #[test]
    fn test_ghe_ip_api_overwrite() -> crate::AxoupdateResult<()> {
        let api = github_api_from_env("dist", |key| {
            (key == "DIST_INSTALLER_GHE_BASE_URL").then(|| "https://127.0.0.1".to_owned())
        })?;
        assert_eq!(api, "https://127.0.0.1/api/v3");
        Ok(())
    }

    #[tokio::test]
    async fn test_get_latest_github_release_custom_endpoint() -> crate::AxoupdateResult<()> {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(header(
                "user-agent",
                concat!("uv-axoupdater/", env!("CARGO_PKG_VERSION")),
            ))
            .and(path("/api/v3/repos/owner/name/releases/latest"))
            .respond_with(ResponseTemplate::new(200).set_body_json(build_test_git_hub_release()))
            .expect(1)
            .mount(&server)
            .await;

        let api = github_api_from_env("app", |key| {
            (key == "APP_INSTALLER_GHE_BASE_URL").then(|| server.uri())
        })?;
        let client = uv_reqwest::Client::builder().no_proxy().build()?;
        let result = get_latest_github_release(&api, "name", "owner", "app", &client, None).await?;
        assert!(result.is_some());
        Ok(())
    }

    fn build_test_git_hub_release() -> GithubRelease {
        GithubRelease {
            tag_name: String::from("1.0.0"),
            name: String::from("n"),
            url: String::from("u"),
            assets: vec![GithubAsset {
                url: String::from("un"),
                browser_download_url: String::from("bdu"),
                name: String::from("app-installer"),
            }],
            prerelease: false,
        }
    }

    #[tokio::test]
    async fn test_get_specific_github_tag_custom_endpoint() -> crate::AxoupdateResult<()> {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(header(
                "user-agent",
                concat!("uv-axoupdater/", env!("CARGO_PKG_VERSION")),
            ))
            .and(path("/api/v3/repos/owner/name/releases/tags/1.0.0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(build_test_git_hub_release()))
            .expect(1)
            .mount(&server)
            .await;

        let api = github_api_from_env("app", |key| {
            (key == "APP_INSTALLER_GHE_BASE_URL").then(|| server.uri())
        })?;
        let client = uv_reqwest::Client::builder().no_proxy().build()?;
        let result =
            get_specific_github_tag(&api, "name", "owner", "app", "1.0.0", &client, None).await?;
        assert_eq!(result.tag_name, "1.0.0");
        Ok(())
    }

    #[tokio::test]
    async fn test_get_github_releases_custom_endpoint() -> crate::AxoupdateResult<()> {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(header(
                "user-agent",
                concat!("uv-axoupdater/", env!("CARGO_PKG_VERSION")),
            ))
            .and(path("/api/v3/repos/owner/name/releases"))
            .respond_with(ResponseTemplate::new(200).set_body_json([build_test_git_hub_release()]))
            .expect(1)
            .mount(&server)
            .await;

        let api = github_api_from_env("app", |key| {
            (key == "APP_INSTALLER_GHE_BASE_URL").then(|| server.uri())
        })?;
        let client = uv_reqwest::Client::builder().no_proxy().build()?;
        let result = get_github_releases(&api, "name", "owner", "app", &client, None).await?;
        assert_eq!(result.len(), 1);
        Ok(())
    }
}
