use std::env;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use futures::FutureExt;
use futures::future::Shared;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::oneshot;
use tokio::time::{Instant, timeout_at};

use uv_cache::{Cache, CacheBucket, CacheEntry};
use uv_cache_key::cache_digest;
use uv_fs::which::is_executable;
use uv_static::EnvVars;

/// A locked install may only make one request. Give even a cold lookup time to
/// finish, but don't wait for a slow compiler on every request or retry.
const REQUEST_BUDGET: Duration = Duration::from_millis(100);
/// Allow a slow result to populate the cache for later requests, up to pip's limit.
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

/// Registry clients built from the same base client builder share one lookup.
#[derive(Debug, Default)]
pub(crate) struct RustcVersion(OnceLock<Lookup>);

#[derive(Debug)]
struct Lookup {
    deadline: Instant,
    result: Shared<oneshot::Receiver<Arc<str>>>,
}

impl RustcVersion {
    pub(super) async fn get(&self, cache: &Cache) -> Option<Arc<str>> {
        self.0
            .get_or_init(|| Lookup::start(cache.clone()))
            .get()
            .await
    }
}

impl Lookup {
    async fn get(&self) -> Option<Arc<str>> {
        if let Some(result) = self.result.peek() {
            return result.clone().ok();
        }
        if Instant::now() >= self.deadline {
            return self.result.clone().now_or_never()?.ok();
        }
        timeout_at(self.deadline, self.result.clone())
            .await
            .ok()?
            .ok()
    }

    fn start(cache: Cache) -> Self {
        let start = Instant::now();
        let (sender, receiver) = oneshot::channel();
        // PATH entries may be network mounts. Keep both lookup and process
        // creation off the single-threaded executor.
        tokio::task::spawn_blocking(move || {
            let _ = discover(cache, sender, start + PROBE_TIMEOUT);
        });
        Self {
            deadline: start + REQUEST_BUDGET,
            result: receiver.shared(),
        }
    }
}

fn discover(cache: Cache, sender: oneshot::Sender<Arc<str>>, deadline: Instant) -> Option<()> {
    let executable = format!("rustc{}", env::consts::EXE_SUFFIX);
    let rustc = env::split_paths(&env::var_os(EnvVars::PATH)?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&executable))
        .find(|path| is_executable(path))?;
    let entry = cache_entry(&cache, &rustc);
    if let Some(entry) = &entry
        && let Some(version) = cached_version(entry.path())
    {
        return sender.send(version.into()).ok();
    }

    if Instant::now() >= deadline {
        return None;
    }

    // Run from the compiler's directory to avoid selecting a project-local toolchain.
    // Disable auto-installation even for the default toolchain.
    let mut child = Command::new(&rustc)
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
        let Ok(Some(version)) = timeout_at(deadline, query(&mut child)).await else {
            // A timeout or oversized output can leave the child running. Reap it
            // here, with kill_on_drop as a fallback on runtime shutdown.
            let _ = child.kill().await;
            return;
        };
        let _ = sender.send(Arc::from(version.as_str()));
        if let Some(entry) = entry
            && !cache.is_temporary()
        {
            tokio::task::spawn_blocking(move || {
                // Hold the shared cache lock until the atomic write completes.
                let _cache = cache;
                if fs_err::create_dir_all(entry.dir()).is_ok() {
                    let _ = uv_fs::write_atomic_sync(entry.path(), version);
                }
            });
        }
    });
    Some(())
}

fn cache_entry(cache: &Cache, rustc: &Path) -> Option<CacheEntry> {
    let modified = fs_err::metadata(rustc).ok()?.modified().ok()?;
    let key = cache_digest(&(
        rustc,
        modified.duration_since(UNIX_EPOCH).ok()?.as_nanos(),
        env::var_os(EnvVars::RUSTUP_HOME).map(PathBuf::from),
        env::var(EnvVars::RUSTUP_TOOLCHAIN).ok(),
    ));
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

async fn query(child: &mut Child) -> Option<String> {
    // A shim can print arbitrarily much data. Reject truncated output.
    const MAX_OUTPUT: usize = 256;
    let mut output = String::new();
    let mut stdout = child.stdout.take()?.take(MAX_OUTPUT as u64);
    let size = stdout.read_to_string(&mut output).await.ok()?;
    if size == MAX_OUTPUT || !child.wait().await.ok()?.success() {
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
    use futures::FutureExt;
    use tokio::sync::oneshot;
    use tokio::time::Instant;

    use uv_cache::Cache;
    use uv_static::EnvVars;

    use super::{Lookup, cache_entry, cached_version, parse_version};

    #[tokio::test]
    async fn late_result_is_available_without_waiting_again() {
        let (sender, receiver) = oneshot::channel();
        let lookup = Lookup {
            deadline: Instant::now(),
            result: receiver.shared(),
        };
        assert_eq!(lookup.get().now_or_never(), Some(None));

        sender.send(Arc::from("1.88.0")).expect("receiver is live");
        assert_eq!(lookup.get().await.as_deref(), Some("1.88.0"));
    }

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
        let cached = fs_err::OpenOptions::new().write(true).open(entry.path())?;
        cached.set_modified(now - Duration::from_hours(1))?;
        assert_eq!(cached_version(entry.path()).as_deref(), Some("1.88.0"));

        let stable = temp_env::with_var(EnvVars::RUSTUP_TOOLCHAIN, Some("stable"), || {
            cache_entry(&cache, &rustc).expect("compiler has a timestamp")
        });
        let nightly = temp_env::with_var(EnvVars::RUSTUP_TOOLCHAIN, Some("nightly"), || {
            cache_entry(&cache, &rustc).expect("compiler has a timestamp")
        });
        assert_ne!(stable.path(), nightly.path());

        // Replacing the compiler with an older binary must also invalidate the entry.
        compiler.set_modified(now - Duration::from_hours(72))?;
        let replaced = cache_entry(&cache, &rustc).expect("compiler has a timestamp");
        assert_ne!(replaced.path(), entry.path());

        cached.set_modified(now - Duration::from_hours(25))?;
        assert_eq!(cached_version(entry.path()), None);
        Ok(())
    }
}
