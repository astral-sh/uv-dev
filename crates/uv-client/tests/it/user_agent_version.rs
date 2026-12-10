use std::str::FromStr;

use anyhow::Result;
use insta::{assert_json_snapshot, assert_snapshot, with_settings};

use uv_cache::Cache;
use uv_client::BaseClientBuilder;
use uv_client::RegistryClientBuilder;
use uv_pep508::{MarkerEnvironment, MarkerEnvironmentBuilder};
use uv_platform_tags::{Arch, Os, Platform};
use uv_redacted::SafeUrl;
use uv_version::version;

/// Return the current uv version as a regex-escaped string for use in snapshot filters.
fn escaped_version() -> String {
    regex::escape(version())
}

use crate::http_util::start_http_user_agent_server;

#[tokio::test]
async fn test_user_agent_has_version() -> Result<()> {
    // Initialize dummy http server
    let (server_task, addr) = start_http_user_agent_server().await?;

    // Initialize uv-client
    let cache = Cache::temp()?.init().await?;
    let client = RegistryClientBuilder::new(BaseClientBuilder::default(), cache).build()?;

    // Send request to our dummy server
    let url = SafeUrl::from_str(&format!("http://{addr}"))?;
    let res = client
        .cached_client()
        .uncached()
        .for_host(&url)
        .get(url)
        .send()
        .await?;

    // Check the HTTP status
    assert!(res.status().is_success());

    // Check User Agent
    let body = res.text().await?;

    let (uv_version, uv_linehaul) = body
        .split_once(' ')
        .expect("Failed to split User-Agent header");

    let linehaul: serde_json::Value = serde_json::from_str(uv_linehaul)?;

    // Assert linehaul user agent
    let version = escaped_version();
    let filters = vec![(version.as_str(), "[VERSION]")];
    with_settings!({
        filters => filters
    }, {
        // Assert uv version
        assert_snapshot!(uv_version, @"uv/[VERSION]");
        // Assert linehaul json
        assert_json_snapshot!(&linehaul["installer"], @r#"
        {
          "name": "uv",
          "subcommand": null,
          "version": "[VERSION]"
        }
        "#);
    });

    // Wait for the server task to complete, to be a good citizen.
    let _ = server_task.await?;

    Ok(())
}

#[tokio::test]
async fn test_user_agent_has_subcommand() -> Result<()> {
    // Initialize dummy http server
    let (server_task, addr) = start_http_user_agent_server().await?;

    // Initialize uv-client
    let cache = Cache::temp()?.init().await?;
    let client = RegistryClientBuilder::new(
        BaseClientBuilder::default().subcommand(vec!["foo".to_owned(), "bar".to_owned()]),
        cache,
    )
    .build()?;

    // Send request to our dummy server
    let url = SafeUrl::from_str(&format!("http://{addr}"))?;
    let res = client
        .cached_client()
        .uncached()
        .for_host(&url)
        .get(url)
        .send()
        .await?;

    // Check the HTTP status
    assert!(res.status().is_success());

    // Check User Agent
    let body = res.text().await?;

    let (uv_version, uv_linehaul) = body
        .split_once(' ')
        .expect("Failed to split User-Agent header");

    let linehaul: serde_json::Value = serde_json::from_str(uv_linehaul)?;

    // Assert linehaul user agent
    let version = escaped_version();
    let filters = vec![(version.as_str(), "[VERSION]")];
    with_settings!({
        filters => filters
    }, {
        // Assert uv version
        assert_snapshot!(uv_version, @"uv/[VERSION]");
        // Assert linehaul json
        assert_json_snapshot!(&linehaul["installer"], @r#"
        {
          "name": "uv",
          "subcommand": [
            "foo",
            "bar"
          ],
          "version": "[VERSION]"
        }
        "#);
    });

    // Wait for the server task to complete, to be a good citizen.
    let _ = server_task.await?;

    Ok(())
}

#[tokio::test]
async fn test_user_agent_has_linehaul() -> Result<()> {
    // Initialize dummy http server
    let (server_task, addr) = start_http_user_agent_server().await?;

    // Add some representative markers for an Ubuntu CI runner
    let markers = MarkerEnvironment::try_from(MarkerEnvironmentBuilder {
        implementation_name: "cpython",
        implementation_version: "3.12.2",
        os_name: "posix",
        platform_machine: "x86_64",
        platform_python_implementation: "CPython",
        platform_release: "6.5.0-1016-azure",
        platform_system: "Linux",
        platform_version: "#16~22.04.1-Ubuntu SMP Fri Feb 16 15:42:02 UTC 2024",
        python_full_version: "3.12.2",
        python_version: "3.12",
        sys_platform: "linux",
    })?;

    // Initialize uv-client
    let cache = Cache::temp()?.init().await?;
    let mut builder =
        RegistryClientBuilder::new(BaseClientBuilder::default(), cache).markers(&markers);

    let linux = Platform::new(
        Os::Manylinux {
            major: 2,
            minor: 38,
        },
        Arch::X86_64,
    );
    let macos = Platform::new(
        Os::Macos {
            major: 14,
            minor: 4,
        },
        Arch::Aarch64,
    );
    if cfg!(target_os = "linux") {
        builder = builder.platform(&linux);
    } else if cfg!(target_os = "macos") {
        builder = builder.platform(&macos);
    }
    let client = builder.build()?;

    // Send request to our dummy server
    let url = SafeUrl::from_str(&format!("http://{addr}"))?;
    let res = client
        .cached_client()
        .uncached()
        .for_host(&url)
        .get(url)
        .send()
        .await?;

    // Check the HTTP status
    assert!(res.status().is_success());

    // Check User Agent
    let body = res.text().await?;

    // Wait for the server task to complete, to be a good citizen.
    let _ = server_task.await?;

    // Unpack User-Agent with linehaul
    let (uv_version, uv_linehaul) = body
        .split_once(' ')
        .expect("Failed to split User-Agent header");

    let linehaul: serde_json::Value = serde_json::from_str(uv_linehaul)?;

    // Assert linehaul user agent
    let version = escaped_version();
    let filters = vec![(version.as_str(), "[VERSION]")];
    with_settings!({
        filters => filters
    }, {
        // Assert uv version
        assert_snapshot!(uv_version, @"uv/[VERSION]");
        // Assert linehaul json
        assert_json_snapshot!(&linehaul, {
            ".distro" => "[distro]",
            ".ci" => "[ci]"
        }, @r#"
        {
          "ci": "[ci]",
          "cpu": "x86_64",
          "distro": "[distro]",
          "implementation": {
            "name": "CPython",
            "version": "3.12.2"
          },
          "installer": {
            "name": "uv",
            "subcommand": null,
            "version": "[VERSION]"
          },
          "openssl_version": null,
          "python": "3.12.2",
          "setuptools_version": null,
          "system": {
            "name": "Linux",
            "release": "6.5.0-1016-azure"
          }
        }
        "#);
    });

    // Assert distro
    if cfg!(windows) {
        assert_json_snapshot!(&linehaul["distro"], @"null");
    } else if cfg!(target_os = "linux") {
        assert_json_snapshot!(&linehaul["distro"], {
            ".id" => "[distro.id]",
            ".name" => "[distro.name]",
            ".version" => "[distro.version]"
            // We mock the libc version already
        }, @r#"
        {
          "id": "[distro.id]",
          "libc": {
            "lib": "glibc",
            "version": "2.38"
          },
          "name": "[distro.name]",
          "version": "[distro.version]"
        }
        "#
        );
        // Check dynamic values
        let distro_info = &linehaul["distro"];
        // Gather distribution info from /etc/os-release.
        let release_info = uv_platform::LinuxOsRelease::from_env()
            .expect("got no os release info, but expected one in linux");
        assert_eq!(
            distro_info["id"].as_str(),
            release_info.version_codename.as_deref()
        );
        assert_eq!(distro_info["name"].as_str(), release_info.name.as_deref());
        assert_eq!(
            distro_info["version"].as_str(),
            release_info.version_id.as_deref()
        );
    } else if cfg!(target_os = "macos") {
        // We mock the macOS distro
        assert_json_snapshot!(&linehaul["distro"], @r###"
            {
              "id": null,
              "libc": null,
              "name": "macOS",
              "version": "14.4"
            }"###
        );
    }

    Ok(())
}

#[cfg(unix)]
mod rustc {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    use anyhow::Result;
    use http::Extensions;
    use http::header::USER_AGENT;
    use insta::assert_json_snapshot;
    use reqwest::{Request, Response};
    use reqwest_middleware::{Middleware, Next};
    use temp_env::async_with_vars;

    use uv_cache::Cache;
    use uv_client::{BaseClientBuilder, ExtraMiddleware, RegistryClientBuilder};
    use uv_redacted::SafeUrl;
    use uv_static::EnvVars;

    /// Capture the header for a real PyPI URL without sending the request over the network.
    struct EchoUserAgent;

    #[async_trait::async_trait]
    impl Middleware for EchoUserAgent {
        async fn handle(
            &self,
            request: Request,
            _extensions: &mut Extensions,
            _next: Next<'_>,
        ) -> reqwest_middleware::Result<Response> {
            let mut response = http::Response::new("");
            if let Some(header) = request.headers().get(USER_AGENT) {
                response.headers_mut().insert(USER_AGENT, header.clone());
            }
            Ok(response.into())
        }
    }

    /// A locked install can start with a download and never request the Simple API.
    #[tokio::test]
    async fn first_download_includes_rustc_version() -> Result<()> {
        let bin = tempfile::tempdir()?;
        let rustc = bin.path().join("rustc");
        fs_err::write(
            &rustc,
            r#"#!/bin/sh
[ "$1" = "--version" ] && [ "$RUSTUP_AUTO_INSTALL" = "0" ] || exit 1
echo called >> calls
echo 'rustc 1.88.0 (6b00bc388 2025-06-23)'
"#,
        )?;
        fs_err::set_permissions(&rustc, Permissions::from_mode(0o755))?;
        let cache = Cache::temp()?.init().await?;
        let builder = BaseClientBuilder::default()
            .extra_middleware(ExtraMiddleware(vec![Arc::new(EchoUserAgent)]));
        let client = RegistryClientBuilder::new(builder, cache).build()?;
        async_with_vars([(EnvVars::PATH, Some(bin.path()))], async {
            let mirror = SafeUrl::parse("https://example.org/simple/foo/")?;
            let response = client
                .uncached_client(&mirror)
                .get(mirror.clone())
                .send()
                .await?;
            assert!(!response.headers().contains_key(USER_AGENT));
            assert!(!bin.path().join("calls").exists());

            let url = SafeUrl::parse("https://files.pythonhosted.org/packages/foo.tar.gz")?;
            let download = client.uncached_client(&url).get(url).send().await?;
            let user_agent = download.headers()[USER_AGENT].to_str()?;
            let (_, metadata) = user_agent.split_once(' ').expect("Linehaul metadata");
            let linehaul: serde_json::Value = serde_json::from_str(metadata)?;
            assert_json_snapshot!(linehaul["rustc_version"], @r#""1.88.0""#);

            let url = SafeUrl::parse("https://pypi.org/simple/foo/")?;
            let index = client.uncached_client(&url).get(url.clone()).send().await?;
            assert_eq!(index.headers()[USER_AGENT], user_agent);

            let custom = client
                .uncached_client(&url)
                .get(url)
                .header(USER_AGENT, "custom")
                .send()
                .await?;
            assert_eq!(custom.headers()[USER_AGENT], "custom");
            let response = client.uncached_client(&mirror).get(mirror).send().await?;
            assert!(!response.headers().contains_key(USER_AGENT));
            assert_eq!(
                fs_err::read_to_string(bin.path().join("calls"))?,
                "called\n"
            );
            Ok(())
        })
        .await
    }
}
