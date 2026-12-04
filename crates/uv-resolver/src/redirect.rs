use std::borrow::Cow;
use std::path::Path;

use uv_fs::CWD;
use uv_git::GitResolver;
use uv_pep508::{VerbatimUrl, expand_env_vars};
use uv_pypi_types::{ParsedGitDirectoryUrl, ParsedGitPathUrl, ParsedUrl, VerbatimParsedUrl};
use uv_redacted::SafeUrl;

/// Map a URL to a precise URL, if possible.
pub(crate) fn url_to_precise(url: VerbatimParsedUrl, git: &GitResolver) -> VerbatimParsedUrl {
    match &url.parsed_url {
        ParsedUrl::GitDirectory(ParsedGitDirectoryUrl {
            url: git_url,
            subdirectory,
        }) => {
            let Some(new_git_url) = git.precise(git_url.clone()) else {
                debug_assert!(false, "Unresolved Git URL: {}, {git_url:?}", url.verbatim);
                return url;
            };

            let new_parsed_url = ParsedGitDirectoryUrl {
                url: new_git_url,
                subdirectory: subdirectory.clone(),
            };
            let new_url = SafeUrl::from(new_parsed_url.clone());
            let new_verbatim_url = apply_redirect(&url.verbatim, new_url);
            VerbatimParsedUrl {
                parsed_url: ParsedUrl::GitDirectory(new_parsed_url),
                verbatim: new_verbatim_url,
            }
        }
        ParsedUrl::GitPath(ParsedGitPathUrl {
            url: git_url,
            install_path,
            ext,
        }) => {
            let Some(new_git_url) = git.precise(git_url.clone()) else {
                debug_assert!(false, "Unresolved Git URL: {}, {git_url:?}", url.verbatim);
                return url;
            };

            let new_parsed_url = ParsedGitPathUrl {
                url: new_git_url,
                install_path: install_path.clone(),
                ext: *ext,
            };
            let new_url = SafeUrl::from(new_parsed_url.clone());
            let new_verbatim_url = apply_redirect(&url.verbatim, new_url);
            VerbatimParsedUrl {
                parsed_url: ParsedUrl::GitPath(new_parsed_url),
                verbatim: new_verbatim_url,
            }
        }
        _ => url,
    }
}

/// Given a [`VerbatimUrl`] and a redirect, apply the redirect to the URL while preserving as much
/// of the verbatim representation as possible.
fn apply_redirect(url: &VerbatimUrl, redirect: SafeUrl) -> VerbatimUrl {
    let redirect = VerbatimUrl::from_url(redirect);

    let Some(given) = url.given() else {
        return redirect;
    };
    let Some((_, commit)) = redirect.raw().path().rsplit_once('@') else {
        return redirect;
    };
    let implicit_git = redirect.scheme().strip_prefix("git+") == Some(url.scheme());
    let implicit_file = implicit_git && url.scheme() == "file";
    // Appending the commit changes the file extension, so the reader needs
    // the explicit Git transport and the encoded path from the resolved URL.
    if implicit_file && !given.contains("${") {
        return redirect;
    }

    let (base, fragment) = split_suffix(given, '#');
    // File requirements can contain a literal question mark in the filename.
    // For Git URLs, the resolver discards the query before fetching the repository.
    let base = if implicit_file {
        base
    } else {
        split_suffix(base, '?').0
    };
    let repository = if let Some((_, reference)) = url.raw().path().rsplit_once('@') {
        let Some((repository, requested)) = base.rsplit_once('@') else {
            return redirect;
        };
        if reference != expand_env_vars(requested) {
            return redirect;
        }
        repository
    } else {
        base
    };
    // A fragment such as #path gains meaning with a git+ prefix. Emit the
    // fragment belonging to the selected source when making Git explicit.
    let fragment = match (implicit_git, redirect.fragment()) {
        (true, None) => Cow::Borrowed(""),
        (true, Some(value)) if !fragment.contains("${") => Cow::Owned(format!("#{value}")),
        _ => Cow::Borrowed(fragment),
    };
    let given = if implicit_file {
        format!("{}@{commit}{fragment}", local_git_template(repository))
    } else if implicit_git {
        format!("git+{repository}@{commit}{fragment}")
    } else {
        format!("{repository}@{commit}{fragment}")
    };
    redirect.with_given(given)
}

/// Locate the query or fragment in a verbatim URL. A variable can
/// supply the whole suffix, including its leading delimiter.
fn split_suffix(given: &str, separator: char) -> (&str, &str) {
    let end = given.find(separator).unwrap_or(given.len());
    let path = &given[..end];
    for (index, _) in path.match_indices("${") {
        let rest = &path[index + 2..];
        let Some(end) = rest.find(['{', '}']) else {
            break;
        };
        let variable = &path[index..=index + 2 + end];
        if variable.ends_with('}') && expand_env_vars(variable).starts_with(separator) {
            return given.split_at(index);
        }
    }
    given.split_at(end)
}

/// Keep variable references in a local Git source. File requirements permit a
/// literal question mark in the filename, which needs encoding in a Git URL.
fn local_git_template(repository: &str) -> String {
    let repository = repository.replace('?', "%3F");
    let path = repository
        .strip_prefix("file://")
        .or_else(|| repository.strip_prefix("file:"))
        .unwrap_or(&repository);
    let expanded = expand_env_vars(path);
    if expanded.starts_with("file:") {
        format!("git+{path}")
    } else if expanded.starts_with('/') || repository.starts_with("file://localhost/") {
        format!("git+file://{path}")
    } else if Path::new(expanded.as_ref()).is_absolute() {
        format!("git+file:///{path}")
    } else {
        let directory =
            SafeUrl::from_directory_path(CWD.as_path()).expect("absolute working directory");
        format!("git+{directory}{path}")
    }
}

#[cfg(test)]
mod tests {
    use uv_pep508::{VerbatimUrl, VerbatimUrlError};
    use uv_redacted::SafeUrl;

    use crate::redirect::apply_redirect;

    #[test]
    fn pin_repository_without_query() -> Result<(), VerbatimUrlError> {
        let url =
            VerbatimUrl::parse_url("git+https://example.org/repo?key=value#subdirectory=src")?
                .with_given("git+https://example.org/repo?key=${KEY}#subdirectory=src");
        let redirect = SafeUrl::parse("git+https://example.org/repo@abc#subdirectory=src")?;
        assert_eq!(
            apply_redirect(&url, redirect).given(),
            Some("git+https://example.org/repo@abc#subdirectory=src")
        );
        Ok(())
    }

    #[test]
    fn test_apply_redirect() -> Result<(), VerbatimUrlError> {
        // If there's no `@` in the original representation, we can just append the precise suffix
        // to the given representation.
        let verbatim = VerbatimUrl::parse_url("https://github.com/flask.git")?
            .with_given("git+https://github.com/flask.git");
        let redirect = SafeUrl::parse(
            "https://github.com/flask.git@b90a4f1f4a370e92054b9cc9db0efcb864f87ebe",
        )?;

        let expected = VerbatimUrl::parse_url(
            "https://github.com/flask.git@b90a4f1f4a370e92054b9cc9db0efcb864f87ebe",
        )?
        .with_given("https://github.com/flask.git@b90a4f1f4a370e92054b9cc9db0efcb864f87ebe");
        assert_eq!(apply_redirect(&verbatim, redirect), expected);

        // If there's an `@` in the original representation, and it's stable between the parsed and
        // given representations, we preserve everything that precedes the `@` in the precise
        // representation.
        let verbatim = VerbatimUrl::parse_url("https://github.com/flask.git@main")?
            .with_given("git+https://${DOMAIN}.com/flask.git@main");
        let redirect = SafeUrl::parse(
            "https://github.com/flask.git@b90a4f1f4a370e92054b9cc9db0efcb864f87ebe",
        )?;

        let expected = VerbatimUrl::parse_url(
            "https://github.com/flask.git@b90a4f1f4a370e92054b9cc9db0efcb864f87ebe",
        )?
        .with_given("https://${DOMAIN}.com/flask.git@b90a4f1f4a370e92054b9cc9db0efcb864f87ebe");
        assert_eq!(apply_redirect(&verbatim, redirect), expected);

        // If there's a conflict after the `@`, discard the original representation.
        let verbatim = VerbatimUrl::parse_url("https://github.com/flask.git@main")?
            .with_given("git+https://github.com/flask.git@${TAG}");
        let redirect = SafeUrl::parse(
            "https://github.com/flask.git@b90a4f1f4a370e92054b9cc9db0efcb864f87ebe",
        )?;

        let expected = VerbatimUrl::parse_url(
            "https://github.com/flask.git@b90a4f1f4a370e92054b9cc9db0efcb864f87ebe",
        )?;
        assert_eq!(apply_redirect(&verbatim, redirect), expected);

        // We should preserve subdirectory fragments.
        let verbatim = VerbatimUrl::parse_url("https://github.com/flask.git#subdirectory=src")?
            .with_given("git+https://github.com/flask.git#subdirectory=src");
        let redirect = SafeUrl::parse(
            "https://github.com/flask.git@b90a4f1f4a370e92054b9cc9db0efcb864f87ebe#subdirectory=src",
        )?;

        let expected = VerbatimUrl::parse_url(
            "https://github.com/flask.git@b90a4f1f4a370e92054b9cc9db0efcb864f87ebe#subdirectory=src",
        )?.with_given("git+https://github.com/flask.git@b90a4f1f4a370e92054b9cc9db0efcb864f87ebe#subdirectory=src");

        assert_eq!(apply_redirect(&verbatim, redirect), expected);

        Ok(())
    }
}
