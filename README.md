# @UPDATE

**Issue** astral-sh/uv#24215

**Classification** question

## Summary

The issue contains only “ONN” in its summary and leaves the example blank. The live issue has no comments. The report gives no command, uv version, platform, error, expected outcome, or requested capability. No related issues or pull requests were identified from the report.

## Draft response

Could you clarify what “ONN” refers to and what you’d like help with? If you ran a uv command, please share the exact command, your uv version, and what you expected and saw. If you’re requesting a change, a short example of what you’d like uv to do would help.

## Classification

The issue needs clarification. “@UPDATE” and “ONN” do not identify an intended change, incorrect behavior, or a discussion the reporter is asking about. The issue currently carries the `enhancement` label, which is consistent with the form it was filed through. The report needs enough detail to determine whether there is a feature request or a problem with existing behavior.

## Related

No related issues or pull requests were identified.

## Supporting evidence

The authenticated GitHub CLI searches covered the title “@UPDATE,” the text “ONN,” and the combination of the two. Searches for status updates, `uv self update`, and dependency upgrades including `--upgrade-package` checked possible interpretations of the title. Closed issues and merged pull requests provided historical context. The pull request search returned no results even for a known match, so the review also filtered 1,000 recent pull requests across open, closed, and merged states and 500 open pull requests, and followed direct references.

astral-sh/uv#5514 reports a macOS self-update hang. astral-sh/uv#12142 and its open fix, astral-sh/uv#23826, concern interrupted Windows self-updates that leave `uv.exe` missing. In the closed astral-sh/uv#21007, the updater did not see a specific published version until a failed release job was rerun. The current report gives no command, platform, version, or failure to connect it to those cases.

In astral-sh/uv#11973, maintainers explained the difference between updating the lockfile and changing the dependency bounds in `pyproject.toml`. They linked astral-sh/uv#6794, the open request for changing those bounds. The merged astral-sh/uv#19738 implements a single-constraint update for the hidden `uv upgrade` command. The current report gives no dependency, command, or change to project files to connect it to that work.
