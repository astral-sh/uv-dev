# Publish the prepared GitHub assets and retire cargo-dist

Issue: astral-sh/uv#23808

Classification: duplicate

## Summary

The issue asks the release workflow to publish the installers and manifest already prepared by the artifact workflow and to remove the remaining `cargo-dist` steps. It does not identify a failed release, a missing asset for a particular version, or an error. The open draft astral-sh/uv-dev#1347 covers both changes. The other relevant pull requests generate, test, or assemble the inputs without making the full publication switch.

## Draft response

This is already tracked in astral-sh/uv-dev#1347. That draft switches GitHub publication to the installers and manifest prepared by the artifact workflow and removes the remaining cargo-dist steps. It hasn’t merged, so the current release workflow still uses cargo-dist for those steps. Please keep feedback on the cutover in that pull request.

## Classification

astral-sh/uv-dev#1347 was opened on September 10, 2026, before astral-sh/uv#23808 was opened on December 14, 2026. The match is in the workflow diff, not just the title or the issue’s reference: the draft takes the prepared release from artifact testing, passes the manifest by artifact ID to publication and the versions index, and removes the old `dist` jobs, configuration, and dependency. This is the same proposed cutover, not a pull request opened in response to this issue or a regression after a fix.

## Related

- astral-sh/uv-dev#1347 (open draft) — “Publish the prepared GitHub assets and retire `cargo-dist`.” Tracks both the publication cutover and removal of the remaining `cargo-dist` machinery. This is the canonical discussion.
- astral-sh/uv-dev#1342 (open draft) — “Exercise the generated installers against release builds on native runners.” The cutover draft is based on this rehearsal branch. It prepares and tests the assets on Linux, macOS, and Windows but leaves production promotion to the cutover.
- astral-sh/uv-dev#1341 (open draft) — “Build checksum-pinned bootstrap installers from the release archives.” Supplies the shell and PowerShell installers and checksum files from the archives; it does not switch GitHub publication to those outputs.
- astral-sh/uv-dev#1346 (open draft) — “Generate the GitHub release manifest from the assembled assets.” Replaces `dist host` as the manifest generator, but does not promote the rehearsed installers or retire the tool throughout the workflow.
- astral-sh/uv#21556 (merged) — “Refactor release artifact handling.” Established the signed-artifact assembly and artifact-ID handoff, while explicitly retaining the `cargo-dist` asset list for GitHub publication.

## Supporting evidence

- In the checked-out `.github/workflows/release.yml`, `build-global-dist-artifacts` still runs `dist build`, `finalize-dist-manifest` runs `dist host`, and `publish-github` consumes that job’s artifacts. `.github/workflows/publish-versions.yml` still consumes the `cargo-dist` plan. The draft changes which assets are published and where their metadata comes from; it does not introduce GitHub publication itself.
- The open review thread on astral-sh/uv-dev#1347 flags inherited explicit uv configuration as a concern for the candidate installers. That is a review concern for the cutover, not a failure of a published release reported in this issue.

## Search scope

Searched open and closed issues and open, closed, and merged pull requests in astral-sh/uv. Literal terms covered “prepared GitHub assets,” “retire cargo-dist,” `assemble-release-artifacts`, and `publish-versions`. Conceptual and fix-oriented searches covered release asset publication, native installer rehearsal, signed artifact validation, release manifests, and replacement of `dist` jobs, using the `internal:releases` label and release-workflow history. Followed the reporter’s link, the draft’s branch history, and the relevant merged changes.

astral-sh/uv#18813 concerns a dry-run manifest job failure, not the production cutover. astral-sh/uv#22826 concerns a missing versions-index entry for uv 0.13.5 after GitHub publication, when the indexing job could not find its requested Python interpreter. astral-sh/uv#23493 moved artifact validation after signing but kept `finalize-dist-manifest` in the publication path.
