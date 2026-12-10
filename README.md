# Windows: option for `uv venv` to use CPython's `venvlauncher.exe` as `Scripts\python.exe` (uv's launcher is blocked by endpoint security)

Issue: astral-sh/uv#23688

Classification: enhancement

## Summary

On corporate-managed Windows 11, the reporter says `uv venv .venv --python 3.13` succeeds with uv 0.13.14 and uv-managed CPython 3.13.18, but the resulting `Scripts\python.exe` immediately returns `Access is denied` and cannot be read (`0x80070005`). An environment created with `python -m venv` from the same interpreter works. The reporter says substituting CPython's launchers in the uv-created environment also works, but the substitution is lost when uv recreates the environment. They want a persistent launcher choice, potentially in `uv.toml` or `[tool.uv]`, for `uv venv` and for environments created by commands such as `uv sync` and `uv run`.

The closest reports cover Windows security products or policies blocking executables, but none tracks opting into CPython's bundled launchers for an otherwise patch-upgradeable uv environment.

## Draft response

With `--python 3.13`, uv uses its own Windows launchers when it can follow the managed Python minor-version junction for automatic patch upgrades. There isn't a setting to select CPython's launchers while keeping that behavior. For a fresh environment, try `uv venv .venv --python 3.13.18`: pinning the patch version takes the path that copies CPython's bundled launchers when available, but the environment won't follow future patch upgrades automatically.

Please work with your security team to identify what blocked the file. If you can share the endpoint product, the detection or rule ID, and any vendor ticket number, that would help distinguish this from the earlier reports in astral-sh/uv#20792.

## Classification

The request is for a new launcher-selection setting. uv intentionally generates its launchers when using the Windows minor-version junction for transparent patch upgrades. The reported denial affects the finished file after successful creation; the endpoint product and rule are not confirmed, and there is no evidence that uv generated an incorrect executable or that the earlier PE resource-editing failure regressed. The existing AV/EDR umbrella is relevant support guidance, not a tracker for this capability.

## Maintainer Assessment

A maintainer noted that uv uses the same techniques for its console-script launchers, which the reporter says still run, and assessed the block as an endpoint security false positive. The vendor and detection rule remain unconfirmed. The maintainer said a uv-side workaround is unlikely unless the issue turns out to be widespread, because supporting another launcher path would add complexity.

## Related

- astral-sh/uv#6584 (open issue): The same venv interpreter path is blocked on corporate Windows, but that report has group-policy error 1260 and describes location-based restrictions, not a comparison of launcher binaries or a request to select one.
- astral-sh/uv#20792 (open issue): Maintainer guidance for Windows AV/EDR interference and vendor tickets. It collects several failure modes and explicitly directs new ones to separate issues; it does not track this launcher option.
- astral-sh/uv#20955 (closed issue): Bitdefender interfered when uv reopened a temporary trampoline to update PE resources. That failed during generation, unlike the reported denial reading or running the completed venv executable.
- astral-sh/uv#18713 (merged pull request): Closes astral-sh/uv#20955 by editing PE resources in memory. The fix shipped in uv 0.12.13 and is present in 0.13.14; it changes how uv builds its trampoline, not which launcher it installs.
- astral-sh/uv#20567 (closed issue): Another `uv venv` report under endpoint protection, but Bitdefender aborted creation during a temporary PE resource update. It was closed in favor of astral-sh/uv#20792.
- astral-sh/uv#7324 (open issue): CrowdStrike quarantined uv-generated GUI package entry points after installation. This is a similar outcome for a different executable: package entry points rather than `Scripts\python.exe`. The new reporter says uv's `pip.exe` still runs.
- astral-sh/uv#13954 (merged pull request): Introduced transparent patch upgrades using Windows junctions and uv trampolines. It explains why this path generates a launcher and why an exact patch pin changes that behavior; it does not add launcher selection.

## Supporting Evidence

- In the uv 0.13.14 tag, `crates/uv-virtualenv/src/virtualenv.rs:229` selects a minor-version link when eligible, and `crates/uv-virtualenv/src/virtualenv.rs:310` writes uv's console and windowed trampolines for that path. Without the junction, the CPython path goes through `copy_launcher_windows`, which looks for the standard-library launchers, including `venvlauncher.exe` and `venvwlauncher.exe`.
- `UpgradePolicy::from_request` in `crates/uv-python-managed/src/managed.rs:750` selects a fixed installation for an exact patch request such as `3.13.18`. `uv venv --link-mode copy` is unrelated: its help specifies that it affects seed-package installation, not the interpreter launcher.
- The release notes and tagged trampoline-builder source put the in-memory PE edit in uv 0.12.13, released September 10, 2026. The uv 0.12.3 tag still uses `EndUpdateResourceW`, despite the version named in a closing comment. The reported version, uv 0.13.14, already uses `editpe`.
- The reporter's same-interpreter comparison and matching SHA-256 for the stdlib-created launcher support a launcher-specific difference on that machine. They do not identify the policy rule or establish that signatures, executable names, metadata, or hashes triggered the block. The patch-pin suggestion follows from the release source; it was not tested on that machine.

## Search Scope

Used authenticated `gh` to search open and closed issues and to check open, closed, and merged pull requests through search, direct PR listings, linked PRs, and launcher file history. Searched literal launcher names, proposed settings, `--copies`, `Scripts\python.exe`, `Access is denied`, `0x80070005`, and uv 0.13.14; separately checked project environment settings, interpreter copying, redirectors and trampolines, Windows junctions, AV/EDR, group policy, quarantine, signing, and PE resource fixes. Ruled out astral-sh/uv#2103 and astral-sh/uv#6782: they seek interpreter copying or hardlinking for portability, not selecting a Windows launcher. The reports in astral-sh/uv#19226 and astral-sh/uv#19235 concern the GUI subsystem of `pythonw.exe`; astral-sh/uv#10336 concerns signing published executables, not choosing the venv interpreter launcher.
