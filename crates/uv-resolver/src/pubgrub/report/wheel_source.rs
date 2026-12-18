use uv_distribution_filename::DistExtension;
use uv_fs::Simplified;
use uv_pypi_types::{ParsedUrl, VerbatimParsedUrl};
use uv_redacted::SafeUrl;

/// Identify a direct wheel by its local path or by its filename and server.
/// Remote directories and query parameters can contain access tokens.
pub(super) fn wheel_source(source: &VerbatimParsedUrl) -> Option<String> {
    let location = match &source.parsed_url {
        ParsedUrl::Archive(archive)
            if archive.ext == DistExtension::Wheel && archive.url.has_host() =>
        {
            let (directory, filename) = archive.url.path().rsplit_once('/')?;
            let prefix = if directory.is_empty() { "" } else { "…/" };
            format!("{}/{prefix}{filename}", server(&archive.url))
        }
        ParsedUrl::Path(path) if path.ext == DistExtension::Wheel => {
            path.install_path.portable_display().to_string()
        }
        ParsedUrl::GitPath(git) if git.ext == DistExtension::Wheel => {
            let url = git.url.url();
            let repository = if matches!(url.path(), "" | "/") {
                ""
            } else {
                "…"
            };
            let path = git.install_path.portable_display();
            format!("git+{}/{repository}#path={path}", server(url))
        }
        ParsedUrl::Archive(_)
        | ParsedUrl::Path(_)
        | ParsedUrl::GitPath(_)
        | ParsedUrl::Directory(_)
        | ParsedUrl::GitDirectory(_) => return None,
    };
    // Elide an unprintable directory while still identifying the wheel.
    if can_quote(&location) {
        Some(location)
    } else {
        let (_, filename) = location.rsplit_once('/')?;
        can_quote(filename).then(|| format!("…/{filename}"))
    }
}

fn can_quote(location: &str) -> bool {
    location.chars().all(|c| match c {
        '`' | char::REPLACEMENT_CHARACTER => false,
        ' '..='~' => true,
        _ => c.escape_debug().next() == Some(c),
    })
}

fn server(url: &SafeUrl) -> String {
    let url = url.without_credentials();
    format!("{}://{}", url.scheme(), url.authority())
}

#[cfg(test)]
mod tests {
    use test_case::test_case;
    use uv_fs::CWD;
    use uv_pep508::Pep508Url;

    use super::*;

    #[test_case(
        "https://user:password@host:8443/private-token/pkg-1-py3-none-any.whl?signature=secret#private",
        Some("https://host:8443/…/pkg-1-py3-none-any.whl");
        "signed_url"
    )]
    #[test_case(
        "https://token@[::1]/pkg-1-py3-none-any.whl",
        Some("https://[::1]/pkg-1-py3-none-any.whl");
        "host_root"
    )]
    #[test_case(
        "git+https://user:password@host/private@rev?signature=secret#path=dist/pkg-1-py3-none-any.whl&token=secret",
        Some("git+https://host/…#path=dist/pkg-1-py3-none-any.whl");
        "wheel_in_repository"
    )]
    #[test_case(
        "git+https://host/@rev#path=dist/pkg-1-py3-none-any.whl",
        Some("git+https://host/#path=dist/pkg-1-py3-none-any.whl");
        "repository_at_server_root"
    )]
    #[test_case("git+https://host/pkg-1-py3-none-any.whl", None; "repository_named_like_wheel")]
    #[test_case("https://host/pkg-1.tar.gz?file=pkg-1-py3-none-any.whl", None; "source_archive")]
    #[test_case("dist/pkg-1-py3-none-any.whl", Some("dist/pkg-1-py3-none-any.whl"); "relative_path")]
    #[test_case("dist\n\u{1b}[2K/pkg-1-py3-none-any.whl", Some("…/pkg-1-py3-none-any.whl"); "terminal_controls")]
    #[test_case("dist\u{202e}/pkg-1-py3-none-any.whl", Some("…/pkg-1-py3-none-any.whl"); "bidi_override")]
    fn source_location(
        input: &str,
        expected: Option<&str>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let source = VerbatimParsedUrl::parse_url(input, Some(&CWD))?;
        assert_eq!(wheel_source(&source).as_deref(), expected);
        Ok(())
    }
}
