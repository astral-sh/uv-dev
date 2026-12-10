use std::env;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, UNIX_EPOCH};

use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::OnceCell;
use tokio::time::{Instant, timeout_at};

use uv_cache::{Cache, CacheBucket, CacheEntry};
use uv_cache_key::cache_digest;
use uv_fs::which::is_executable;
use uv_static::EnvVars;

/// PATH entries can be on network mounts. Limit the wait for a cache hit or
/// a running compiler, even on systems without Rust.
const LOOKUP_TIMEOUT: Duration = Duration::from_millis(100);
/// Match pip's 500 ms limit, including the time already spent on lookup.
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);
const TIMEOUT_MARKER: &str = "timeout";

/// Registry clients built from the same base client builder share one lookup.
#[derive(Debug, Default)]
pub(crate) struct RustcVersion(OnceCell<Option<String>>);

impl RustcVersion {
    pub(super) async fn get(&self, cache: &Cache) -> Option<&str> {
        self.0.get_or_init(|| discover(cache)).await.as_deref()
    }
}

enum Lookup {
    Cached(String),
    TimedOut,
    Started(Box<Child>, Option<CacheEntry>),
}

async fn discover(cache: &Cache) -> Option<String> {
    let start = Instant::now();
    let deadline = start + LOOKUP_TIMEOUT;
    let worker = tokio::task::spawn_blocking({
        let cache = cache.clone();
        move || lookup(&cache, deadline)
    });
    let Ok(Ok(Some(lookup))) = timeout_at(deadline, worker).await else {
        return None;
    };
    let (mut child, entry) = match lookup {
        Lookup::Cached(version) => return Some(version),
        Lookup::TimedOut => return None,
        Lookup::Started(child, entry) => (child, entry),
    };

    let result = timeout_at(start + PROBE_TIMEOUT, query(&mut child)).await;
    if let Ok(None) | Err(_) = &result {
        // Reaping a stuck child can outlive the request deadline.
        tokio::spawn(async move {
            let _ = child.kill().await;
        });
    }
    let version = match result {
        Ok(Some(version)) => Some(version),
        Ok(None) => return None,
        Err(_) => None,
    };
    if let Some(entry) = entry {
        let cache = cache.clone();
        let contents = version.clone().unwrap_or_else(|| TIMEOUT_MARKER.to_owned());
        tokio::task::spawn_blocking(move || {
            // Hold the shared cache lock until the atomic write completes.
            let _cache = cache;
            if fs_err::create_dir_all(entry.dir()).is_ok() {
                let _ = uv_fs::write_atomic_sync(entry.path(), contents);
            }
        });
    }
    version
}

fn lookup(cache: &Cache, deadline: Instant) -> Option<Lookup> {
    let executable = format!("rustc{}", env::consts::EXE_SUFFIX);
    let rustc = env::split_paths(&env::var_os(EnvVars::PATH)?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&executable))
        .find(|path| is_executable(path))?;
    let entry = cache_entry(cache, &rustc);
    if let Some(entry) = &entry
        && let Some(cached) = cached_version(entry.path())
    {
        return Some(cached);
    }
    if Instant::now() >= deadline {
        return None;
    }

    // Run from the compiler's directory to avoid selecting a project-local toolchain.
    // Disable auto-installation even for the default toolchain.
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
    Some(Lookup::Started(Box::new(child), entry))
}

fn cache_entry(cache: &Cache, rustc: &Path) -> Option<CacheEntry> {
    if cache.is_temporary() {
        return None;
    }
    let modified = fs_err::metadata(rustc).ok()?.modified().ok()?;
    let key = cache_digest(&(
        rustc,
        modified.duration_since(UNIX_EPOCH).ok()?.as_nanos(),
        env::var_os(EnvVars::RUSTUP_HOME).map(PathBuf::from),
        env::var(EnvVars::RUSTUP_TOOLCHAIN).ok(),
    ));
    Some(cache.entry(CacheBucket::Linehaul, "rustc", key))
}

fn cached_version(path: &Path) -> Option<Lookup> {
    let metadata = fs_err::metadata(path).ok()?;
    let age = metadata.modified().ok()?.elapsed().ok()?;
    // A shim like rustup can change the selected compiler without changing itself.
    if age >= Duration::from_hours(24) || !metadata.is_file() || metadata.len() > 64 {
        return None;
    }
    let version = fs_err::read_to_string(path).ok()?;
    // A hung wrapper should not delay every command while it is broken.
    if version == TIMEOUT_MARKER && age < Duration::from_secs(60) {
        return Some(Lookup::TimedOut);
    }
    is_version(&version).then_some(Lookup::Cached(version))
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
    use std::time::{Duration, SystemTime};

    use anyhow::Result;

    use uv_cache::Cache;
    use uv_static::EnvVars;

    use super::{Lookup, TIMEOUT_MARKER, cache_entry, cached_version, parse_version};

    #[test]
    fn retry_timed_out_compiler_after_one_minute() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("rustc");
        fs_err::write(&path, TIMEOUT_MARKER)?;
        let file = fs_err::OpenOptions::new().write(true).open(&path)?;
        let now = SystemTime::now();
        file.set_modified(now - Duration::from_secs(10))?;
        assert!(matches!(cached_version(&path), Some(Lookup::TimedOut)));
        file.set_modified(now - Duration::from_secs(61))?;
        assert!(cached_version(&path).is_none());
        Ok(())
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
        let root = tempfile::tempdir()?;
        let cache = Cache::from_path(root.path());
        let rustc = cache.root().join("rustc");
        let now = SystemTime::now();
        let compiler = fs_err::File::create(&rustc)?;
        compiler.set_modified(now - Duration::from_hours(48))?;
        let entry = cache_entry(&cache, &rustc).expect("compiler has a timestamp");
        fs_err::create_dir_all(entry.dir())?;
        fs_err::write(&entry, "1.88.0")?;
        let cached = fs_err::OpenOptions::new().write(true).open(entry.path())?;
        cached.set_modified(now - Duration::from_hours(1))?;
        assert!(
            matches!(cached_version(entry.path()), Some(Lookup::Cached(version)) if version == "1.88.0")
        );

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
        assert!(cached_version(entry.path()).is_none());
        Ok(())
    }
}
