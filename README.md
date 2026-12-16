# Windows Installation error

Issue **astral-sh/uv#23922**

Classification **duplicate**

## Summary

The documented Windows standalone installer for uv 0.13.16 reports the target `x86_64-pc-windows-msvc`, prints `yt-dlp.exe: error: no such option: -d`, then reaches the install directory and fails with `Cannot index into a null array`. The reporter says the same command works when the child PowerShell starts with `-NoProfile` and asks for that flag in the documented invocation.

axodotdev/cargo-dist#1675 tracks adding `-NoProfile` to the Windows install command. The earlier uv proposal, astral-sh/uv#10299, and the upstream implementation attempt, axodotdev/cargo-dist#2445, both closed unmerged.

## Draft response

The installer defines a `Download` function. If your PowerShell profile aliases `Download` to `yt-dlp.exe`, PowerShell will run the alias first. That would explain the `-d` error and why the installer then had no download result. `-NoProfile` skips loading the profile.

The change to add `-NoProfile` to the install command is tracked in axodotdev/cargo-dist#1675. Could you share the name and target of the profile alias or function there so we can confirm what happened?

## Classification

The report adds a concrete profile-sensitive installation failure to the same `-NoProfile` change proposed in astral-sh/uv#10299 and tracked in open axodotdev/cargo-dist#1675. A local PowerShell check confirmed that an alias can shadow the installer’s `Download` function and produce the null-array error, while the exact profile entry on the reporter’s machine remains unknown. Both earlier `-NoProfile` PRs closed unmerged, and uv 0.13.15 and 0.13.16 use the same call.

## Fix considerations

A uv maintainer raised a compatibility concern about adding `-NoProfile` to the documented command. The reporter gave two examples of what the child PowerShell can lose when it skips its startup profiles. A profile that calls `Start-Transcript` would no longer start a transcript for that session, and a profile that sets or overrides environment variables would no longer apply those assignments. The child still inherits environment variables already set in the parent process. Proxy configuration is one setting discussed in astral-sh/uv#10299. [Windows PowerShell options](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_powershell_exe?view=powershell-5.1#-noprofile) · [Start-Transcript](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.host/start-transcript?view=powershell-5.1) · [PowerShell environment variables](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_environment_variables?view=powershell-5.1)

The maintainer pointed to the unqualified `Download` call in the cargo-dist template and gave `Set-Alias download yt-dlp.exe` as an example that could explain the output. The reporter has yet to confirm their profile entry. [cargo-dist template](https://github.com/axodotdev/cargo-dist/blob/v0.32.0/cargo-dist/templates/installer/installer.ps1.j2#L159-L162)

The maintainer suggested renaming internal helpers or invoking the function explicitly with `& ${function:Download}` to avoid alias lookup while keeping profiles enabled. That change would be in the upstream cargo-dist template. The maintainer also flagged the issue for consideration when evaluating a cargo-dist replacement. [PowerShell command precedence](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_command_precedence?view=powershell-5.1#find-hidden-commands)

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
