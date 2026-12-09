use std::env;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Once, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

use uv_cache::{Cache, CacheBucket, CacheEntry};
use uv_cache_key::cache_digest;
use uv_fs::which::is_executable;
use uv_static::EnvVars;

#[derive(Debug, Default)]
pub(crate) struct RustcVersion {
    started: Once,
    version: OnceLock<String>,
}

impl RustcVersion {
    /// Never wait for the compiler, even on a cache miss. A request sent before the
    /// result is ready uses the client's default User-Agent.
    pub(super) fn get(self: &Arc<Self>, cache: &Cache) -> Option<&str> {
        self.started.call_once(|| {
            let this = self.clone();
            let cache = cache.clone();
            // PATH entries may be network mounts. Keep both lookup and process
            // creation off the single-threaded executor.
            tokio::task::spawn_blocking(move || {
                let _ = this.discover(cache);
            });
        });
        self.version.get().map(String::as_str)
    }

    fn discover(self: Arc<Self>, cache: Cache) -> Option<()> {
        let executable = format!("rustc{}", env::consts::EXE_SUFFIX);
        let rustc = env::split_paths(&env::var_os(EnvVars::PATH)?)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(&executable))
            .find(|path| is_executable(path))?;
        let entry = cache_entry(&cache, &rustc)?;
        if let Some(version) = cached_version(entry.path()) {
            return self.version.set(version).ok();
        }

        // Run from the compiler's directory so rustup ignores the invoking project's
        // rust-toolchain.toml. Disable auto-installation even for the default toolchain.
        let child = Command::new(&rustc)
            .arg("--version")
            .current_dir(rustc.parent()?)
            .env(EnvVars::RUSTUP_AUTO_INSTALL, "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;

        tokio::spawn(async move {
            let Ok(Some(version)) =
                tokio::time::timeout(Duration::from_millis(500), query(child)).await
            else {
                return;
            };
            let _ = self.version.set(version.clone());
            if !cache.is_temporary() {
                tokio::task::spawn_blocking(move || {
                    if fs_err::create_dir_all(entry.dir()).is_ok() {
                        let _ = uv_fs::write_atomic_sync(entry.path(), version);
                    }
                });
            }
        });
        Some(())
    }
}

fn cache_entry(cache: &Cache, rustc: &Path) -> Option<CacheEntry> {
    let modified = fs_err::metadata(rustc).ok()?.modified().ok()?;
    let key = cache_digest(&(rustc, modified.duration_since(UNIX_EPOCH).ok()?.as_nanos()));
    Some(cache.entry(CacheBucket::Linehaul, "rustc", key))
}

fn cached_version(path: &Path) -> Option<String> {
    let metadata = fs_err::metadata(path).ok()?;
    let modified = metadata.modified().ok()?;
    // A shim like rustup can change the selected compiler without changing itself.
    if modified.elapsed().ok()? >= Duration::from_hours(24)
        || !metadata.is_file()
        || metadata.len() > 64
    {
        return None;
    }
    let version = fs_err::read_to_string(path).ok()?;
    is_version(&version).then_some(version)
}

async fn query(mut child: Child) -> Option<String> {
    // A shim can print arbitrarily much data. Reject truncated output.
    const MAX_OUTPUT: usize = 256;
    let mut output = String::new();
    let mut stdout = child.stdout.take()?.take(MAX_OUTPUT as u64);
    let (size, status) = tokio::try_join!(stdout.read_to_string(&mut output), child.wait()).ok()?;
    if !status.success() || size == MAX_OUTPUT {
        return None;
    }
    parse_version(&output).map(str::to_owned)
}

fn parse_version(output: &str) -> Option<&str> {
    let version = output
        .strip_prefix("rustc ")?
        .split_ascii_whitespace()
        .next()?;
    is_version(version).then_some(version)
}

/// Only send a version number, never arbitrary text from a shim or cache file.
fn is_version(version: &str) -> bool {
    fn numeric(part: &str) -> bool {
        !part.is_empty() && part.len() <= 5 && part.bytes().all(|byte| byte.is_ascii_digit())
    }

    let release = match version.split_once('-') {
        None => version,
        Some((release, "nightly" | "dev" | "beta")) => release,
        Some((release, suffix)) if suffix.strip_prefix("beta.").is_some_and(numeric) => release,
        Some(_) => return false,
    };
    let mut parts = release.split('.');
    (0..3).all(|_| parts.next().is_some_and(numeric)) && parts.next().is_none()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    use anyhow::Result;
    use http::header::USER_AGENT;
    use reqwest::{Method, Request};

    use uv_cache::Cache;

    use super::{RustcVersion, cache_entry, cached_version, parse_version};
    use crate::linehaul::{LineHaul, LineHaulMiddleware};

    #[test]
    fn parse_rustc_version() {
        assert_eq!(
            parse_version("rustc 1.88.0 (6b00bc388 2025-06-23)\n"),
            Some("1.88.0")
        );
        assert_eq!(
            parse_version("rustc 1.90.0-nightly\r\n"),
            Some("1.90.0-nightly")
        );
        assert_eq!(parse_version("rustc 1.89.0-beta.2"), Some("1.89.0-beta.2"));
        assert_eq!(parse_version("rustup 1.28.0"), None);
        assert_eq!(parse_version("rustc "), None);
        assert_eq!(parse_version("rustc 1.88.0-private"), None);
    }

    #[test]
    fn rustc_cache_freshness() -> Result<()> {
        let cache = Cache::temp()?;
        let rustc = cache.root().join("rustc");
        let now = SystemTime::now();
        let compiler = fs_err::File::create(&rustc)?;
        compiler.set_modified(now - Duration::from_hours(48))?;
        let entry = cache_entry(&cache, &rustc).expect("compiler has a timestamp");
        fs_err::create_dir_all(entry.dir())?;
        fs_err::write(&entry, "1.88.0")?;
        assert_eq!(cached_version(entry.path()).as_deref(), Some("1.88.0"));

        // Replacing the compiler with an older binary must also invalidate the entry.
        compiler.set_modified(now - Duration::from_hours(72))?;
        let replaced = cache_entry(&cache, &rustc).expect("compiler has a timestamp");
        assert_ne!(replaced.path(), entry.path());

        fs_err::OpenOptions::new()
            .write(true)
            .open(entry.path())?
            .set_modified(now - Duration::from_hours(25))?;
        assert_eq!(cached_version(entry.path()), None);
        Ok(())
    }

    #[test]
    fn rustc_version_is_opportunistic() -> Result<()> {
        let version = Arc::new(RustcVersion::default());
        let middleware = LineHaulMiddleware::new(
            LineHaul::new(None, None, None),
            version.clone(),
            Cache::temp()?,
        );
        let mut mirror = Request::new(Method::GET, "https://example.org/simple/foo/".parse()?);
        middleware.apply(&mut mirror);
        assert!(!version.started.is_completed());

        // Model a pending query without depending on the host's compiler or timing.
        version.started.call_once(|| {});
        let mut index = Request::new(Method::GET, "https://pypi.org/simple/foo/".parse()?);
        middleware.apply(&mut index);
        assert!(!index.headers().contains_key(USER_AGENT));

        version
            .version
            .set("1.88.0".to_string())
            .expect("first result");
        let mut download = Request::new(
            Method::GET,
            "https://files.pythonhosted.org/packages/foo.tar.gz".parse()?,
        );
        middleware.apply(&mut download);
        let user_agent = download.headers()[USER_AGENT].to_str()?;
        let (_, metadata) = user_agent.split_once(' ').expect("Linehaul metadata");
        let linehaul: serde_json::Value = serde_json::from_str(metadata)?;
        assert_eq!(linehaul["rustc_version"], "1.88.0");

        middleware.apply(&mut mirror);
        assert!(!mirror.headers().contains_key(USER_AGENT));
        index.headers_mut().insert(USER_AGENT, "custom".parse()?);
        middleware.apply(&mut index);
        assert_eq!(index.headers()[USER_AGENT], "custom");
        Ok(())
    }
}
