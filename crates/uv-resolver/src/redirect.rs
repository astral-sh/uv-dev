use std::borrow::Cow;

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
    let Some((target, commit)) = redirect
        .as_str()
        .split(['?', '#'])
        .next()
        .and_then(|url| url.rsplit_once('@'))
    else {
        return redirect;
    };
    let implicit_git = redirect.scheme().strip_prefix("git+") == Some(url.scheme());
    let implicit_file = implicit_git && url.scheme() == "file";
    // Appending the commit changes the file extension, so the reader needs
    // the explicit Git transport and the encoded path from the resolved URL.
    if implicit_file && !given.contains("${") {
        return redirect;
    }

    let (before_fragment, fragment) = split_suffix(given, '#');
    // File requirements can contain a literal question mark in the filename.
    // For Git URLs, the resolver discards the query before fetching the repository.
    let base = if implicit_file {
        before_fragment
    } else {
        split_suffix(before_fragment, '?').0
    };
    let repository = if let Some((_, reference)) = url.raw().path().rsplit_once('@') {
        let (repository, requested) = split_suffix(base, '@');
        let requested = expand_env_vars(requested);
        let Some(requested) = requested.strip_prefix('@') else {
            return redirect;
        };
        if requested.split(['?', '#']).next() != Some(reference) {
            return redirect;
        }
        repository
    } else {
        base
    };
    // A variable in the requested revision or query can supply part of the fragment.
    // Making Git explicit can also change the meaning of selectors like #path.
    let removed = &before_fragment[repository.len()..];
    let from_suffix = expand_env_vars(removed).contains('#');
    let fragment = match redirect.fragment() {
        Some(value) if from_suffix || (implicit_git && !fragment.contains("${")) => {
            Cow::Owned(format!("#{value}"))
        }
        None if from_suffix || implicit_git => Cow::Borrowed(""),
        _ => Cow::Borrowed(fragment),
    };
    let given = if implicit_file {
        format!(
            "{}@{commit}{fragment}",
            local_git_template(repository, target)
        )
    } else if implicit_git {
        format!("git+{repository}@{commit}{fragment}")
    } else {
        format!("{repository}@{commit}{fragment}")
    };
    redirect.with_given(given)
}

/// Split a suffix at a literal delimiter or a variable supplying that delimiter.
/// A revision starts at the last `@`, after any username in the authority.
fn split_suffix(given: &str, separator: char) -> (&str, &str) {
    let mut indices = given
        .match_indices([separator, '$'])
        .filter_map(|(index, token)| {
            if token != "$" {
                return Some(index);
            }
            let rest = given[index..].strip_prefix("${")?;
            let end = rest.find(['{', '}'])?;
            let variable = &given[index..=index + 2 + end];
            expand_env_vars(variable)
                .starts_with(separator)
                .then_some(index)
        });
    let index = if separator == '@' {
        indices.next_back()
    } else {
        indices.next()
    };
    given.split_at(index.unwrap_or(given.len()))
}

/// Anchor a template to the resolved repository. A relative file requirement
/// can come from a dependency declared outside the working directory.
fn local_git_template(repository: &str, target: &str) -> String {
    // A question mark in a file requirement belongs to the filename.
    let repository = repository.replace('?', "%3F");
    let Some(index) = repository.find("${") else {
        return target.to_string();
    };
    let tail = &repository[index..];
    let expanded = expand_env_vars(tail);
    // Encode the expansion as path text to locate the variable in the
    // absolute URL. A prefix retains any leading slash in the expansion.
    if let Ok(url) = SafeUrl::parse(&format!("file:///_{expanded}"))
        && url.query().is_none()
        && url.fragment().is_none()
        && let Some(suffix) = url.path().strip_prefix("/_")
        && let Some(prefix) = target.strip_suffix(suffix)
    {
        return format!("{prefix}{tail}");
    }
    // A variable can supply the entire file URL. The requirements writer
    // checks that the expansion refers to the pinned source.
    format!("git+{repository}")
}

#[cfg(test)]
mod tests {
    use uv_pep508::{VerbatimUrl, VerbatimUrlError};
    use uv_redacted::SafeUrl;

    use crate::redirect::apply_redirect;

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
}
