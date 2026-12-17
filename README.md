# Windows Installation error

Issue **astral-sh/uv#23922**

Classification **duplicate**

## Summary

The documented Windows standalone installer for uv 0.13.16 reports the target `x86_64-pc-windows-msvc`, prints `yt-dlp.exe: error: no such option: -d`, then fails with `Cannot index into a null array` after printing the install directory. The reporter confirmed that their PowerShell profile contains `Set-Alias -Name 'download' -Value 'yt-dlp.exe'`. The install succeeds for them when the child PowerShell starts with `-NoProfile`.

axodotdev/cargo-dist#1675 tracks adding `-NoProfile` to the Windows install command. The earlier uv proposal, astral-sh/uv#10299, and the upstream implementation attempt, axodotdev/cargo-dist#2445, both closed unmerged.

## Classification

The report supplies an exact alias for reproducing the profile interference discussed in astral-sh/uv#10299 and tracked in axodotdev/cargo-dist#1675. The alias takes precedence over the installer's unqualified `Download` call, which is present in both uv 0.13.15 and 0.13.16. The local PowerShell check reproduced the downstream null-array error with a stand-in executable. [cargo-dist template](https://github.com/axodotdev/cargo-dist/blob/v0.32.0/cargo-dist/templates/installer/installer.ps1.j2#L159-L162)

## Fix considerations

The maintainer considers `-NoProfile` a reasonable workaround for affected users and prefers fixing the `Download` invocation in the installer long term. They identified `HTTPS_PROXY` as one setting users may rely on. The installer reads that variable from its process environment. The child PowerShell still inherits variables already set in the parent, while assignments made only by the child's skipped profiles are omitted. A skipped profile also cannot start a transcript for that session. [Windows PowerShell options](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_powershell_exe?view=powershell-5.1#-noprofile) · [PowerShell environment variables](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_environment_variables?view=powershell-5.1) · [Installer proxy lookup](https://github.com/axodotdev/cargo-dist/blob/v0.32.0/cargo-dist/templates/installer/installer.ps1.j2#L260-L266)

The maintainer suggested renaming internal helpers or invoking the function explicitly with `& ${function:Download}` to avoid alias lookup while keeping profiles enabled. The invocation is in the upstream cargo-dist template. The maintainer also flagged the issue for consideration when evaluating a cargo-dist replacement. [PowerShell command precedence](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_command_precedence?view=powershell-5.1#find-hidden-commands)

## Related

- axodotdev/cargo-dist#1675 (open issue) — The installer generator’s open issue tracks adding `-NoProfile` to prevent profile interference. It was filed from the uv discussion about the same install command and explicitly cites profile changes to command aliases.
- astral-sh/uv#10299 (closed pull request) — This uv PR proposed adding `-NoProfile` to the same PowerShell bootstrap command. Maintainers discussed alias interference and applying the change to the docs. It closed unmerged and led to axodotdev/cargo-dist#1675.
- axodotdev/cargo-dist#2445 (closed pull request) — This PR attempted to resolve axodotdev/cargo-dist#1675 by adding `-NoProfile` to generated install hints and CI commands. It closed unmerged before uv 0.13.16 shipped.

## Supporting evidence

- The landing page and installation guide run `powershell -ExecutionPolicy ByPass -c "irm https://astral.sh/uv/install.ps1 | iex"`, which loads PowerShell profiles. The examples are in `docs/index.md` and `docs/getting-started/installation.md`.
- The 0.13.16 release script invokes `Download -download_url ...` by its unqualified name, then passes the result to `Invoke-Installer`, which indexes the artifact collection after printing the install directory. PowerShell gives aliases precedence over functions. In a local Linux PowerShell check, aliasing `Download` to a stand-in executable that failed without writing to standard output left a null collection and reproduced `Cannot index into a null array`. The reporter's Windows profile and full installation were outside that check. [Released installer](https://github.com/astral-sh/uv/releases/download/0.13.16/uv-installer.ps1) · [PowerShell command precedence](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_command_precedence)
- The older ARM64 case was forwarded from astral-sh/uv#2246 to axodotdev/cargo-dist#834 and fixed in axodotdev/cargo-dist#835. It failed while looking up missing platform metadata after copying `uv.exe`. The current release has both ARM64 and x64 entries and checks the platform key before accessing its metadata.

## Search scope

Searched open and closed issues and open, closed, and merged PRs using the `yt-dlp.exe` and `no such option: -d` output, `Cannot index into a null array`, `install.ps1`, `-NoProfile`, and broader terms for PowerShell profiles, aliases, command shadowing, and the Windows standalone installer. Checked 0.13.16 against 0.13.15 and followed installer fixes, review comments, and cross-references into cargo-dist. GitHub’s text search sometimes returned issue records for PR queries, so PR checks also used all open PR titles, recently updated closed and merged PR titles, and linked PR diffs. Ruled out astral-sh/uv#2246 because its identical error came from ARM64 fallback, astral-sh/uv#16677 because it concerns `uvx` PATH ordering, astral-sh/uv#21602 because it concerns antivirus interference, and astral-sh/uv#11378 and astral-sh/uv#11380 because they concern execution policy.
