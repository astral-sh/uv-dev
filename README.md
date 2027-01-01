# Windows: add VERSIONINFO to uv.exe and the entry point launchers

Issue astral-sh/uv#24249

Classification **enhancement**

## Summary

On Windows 11 with PowerShell 7, the reporter ran `uv tool install cowsay` using uv 0.14.0. PowerShell's `Get-Command` displayed `0.0.0.0` for both `uv.exe` and `cowsay.exe`, with blank `ProductName` and `ProductVersion` fields. Invoking the programs directly returned uv 0.14.0 and cowsay 6.1. The request is to expose the uv release identity on `uv.exe` and the installed distribution's identity on each generated entry-point executable so inventory tools can read them without running the programs.

The closest prior issue requested metadata for uv.exe and was closed as a duplicate of the Windows signing issue. Related work covers trampoline SBOMs and runtime resources. The request for per-package version metadata on generated entry points is new.

## Draft response

The behavior you reported matches the 0.14.0 code. `uv.exe` puts its name and version in an application manifest, and generated entry-point launchers store the script and Python path in their own resources. PowerShell reads the fields you showed from a separate `VERSIONINFO` resource. We can track adding that resource to both here. For package launchers, the next step is to define how the installed distribution’s version maps to Windows’ numeric and text version fields. There’s no release target for this request.

## Classification

The request adds Windows VERSIONINFO to the uv release executable and package entry-point launchers. The 0.14.0 source writes an application manifest for uv.exe and execution resources for the launchers. The earlier uv.exe metadata request was closed as a duplicate of the Windows signing issue. The linked fixes cover signing, SBOMs, and launcher execution data, and the request for installed-distribution metadata extends beyond the earlier issue.

## Related

- astral-sh/uv#18967 (closed issue) — Add Windows executable Metadata and Code Signing to uv.exe. The original report requested Product Name for uv.exe, and a later comment explicitly requested its name and version. The issue was closed as a duplicate of astral-sh/uv#10336, which addressed signing. Its metadata request covered uv.exe.
- astral-sh/uv#18352 (open issue) — Add SBOM to Windows trampolines. The originating review on astral-sh/uv#18276 asks about embedding a build dependency SBOM in the trampoline binaries. The new request concerns Windows product and version fields for the installed distribution.
- astral-sh/uv#18276 (merged pull request) — Use `cargo auditable` to include SBOM in uv builds. This embeds Rust build dependency data as JSON in a linker section of uv binaries. Windows FileVersionInfo reads a separate PE version resource.
- astral-sh/uv#10336 (closed issue) — Sign published executables for Windows. This was the closure target for astral-sh/uv#18967. It tracks Authenticode signatures for release binaries, which shipped in uv 0.12.12 through the release publishing work in astral-sh/uv#21447.
- astral-sh/uv#18713 (merged pull request) — Use `editpe` for trampoline resource edits. This moved writes of existing launcher resources to an in-memory PE editor to address NanoServer and antivirus compatibility. It establishes the writer used for launcher execution data in 0.14.0.
- astral-sh/uv#15068 (merged pull request) — Use `.rcdata` to store trampoline type + path to python binary. This addressed astral-sh/uv#15022 by moving the trampoline kind, Python path, and script payload to RT_RCDATA so they could still be located after signing. Those resources carry execution data. The requested product fields belong in RT_VERSION.

## Supporting evidence

- The 0.14.0 Windows build embeds the name `uv` and the release version in the XML application manifest. PowerShell's file version properties come from the separate `VERSIONINFO` resource. [uv build script](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv/build.rs#L21-L39)
- Wheel installation calls `windows_script_launcher` for console and GUI entry points with the launcher script, GUI flag, and Python executable. The builder writes `RT_RCDATA` entries for the trampoline kind, Python path, and script payload. The checked-in x86-64 console and GUI trampoline templates each have an `RT_MANIFEST` resource and lack `RT_VERSION`. [Wheel installer](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-install-wheel/src/wheel.rs#L363-L397) · [Trampoline builder](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-trampoline-builder/src/lib.rs#L392-L426)
- Release 0.12.12 introduced Authenticode signing for published Windows executables. The reported version is 0.14.0, released December 17, 2026. The version-resource behavior is supported by tagged source and the PowerShell output in the report. [0.12.12 release](https://github.com/astral-sh/uv/releases/tag/0.12.12) · [0.14.0 release](https://github.com/astral-sh/uv/releases/tag/0.14.0)

## Implementation proposal

A prospective contributor offered to add a build-time `VERSIONINFO` resource to `uv.exe` as a first pull request. In a separate change, the installer would write the installed distribution’s name and version into each generated entry-point launcher.

The discussion leaves three decisions open for maintainers.

- Whether to take the `uv.exe` change on its own first.
- Which fields to include in `uv.exe`, including the numeric version, `ProductName`, `CompanyName`, and `FileDescription`.
- Whether to use a build dependency such as `embed-resource` or `winresource`, or a hand-written `.rc` file.

## Search coverage

Searched open and closed issues and open, closed, and merged pull requests in astral-sh/uv. Queried the literal identifiers VERSIONINFO, FileVersionInfo, ProductName, ProductVersion, Get-Command, 0.0.0.0, uv.exe, and the cowsay installation example. Broadened to executable metadata, file version resources, console script launchers, trampolines, signing, and embedded SBOMs. The PR search index missed known matches, so I also filtered titles and bodies from the authenticated PR listings across all states. Checked linked merged fixes and the 0.14.0 source. Ruled out astral-sh/uv#13927 and astral-sh/uv#15479, which read Python interpreter metadata during discovery, astral-sh/uv#23688, which requests a different venv launcher for an endpoint-security block, and astral-sh/uv#1918, which changes pip launcher filenames.
