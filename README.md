# [Test] Authenticate issue triage with OpenAI OIDC

Issue astral-sh/uv#23845 is classified as `question`.

## Summary

Opened on December 15, 2026, this issue is a live smoke test for astral-sh/uv#23840. The initial
triage run should authenticate to OpenAI through GitHub OIDC and persist the issue context. An
eligible follow-up comment should find and resume the saved review thread.

## Classification

This is a post-merge verification case, not a uv CLI bug report. The report describes the behavior
to verify but supplies no observed failure, uv command, project configuration, or uv or Python
version. Those details are not needed for this workflow smoke test.

## Reproduction

**Outcome: `needs_more_information`.** The supplied local context contains this issue's README and
triage JSON. The saved issue number and title match the event, and the structured triage result
classifies it as `question`. This confirms that the context is available locally, but it does not
independently verify live OIDC authentication, remote persistence, or follow-up thread resumption.

The checked-in `.github/workflows/codex-issue-triage.yml` configures GitHub OIDC for
`openai/codex-action` v1.15 (Codex 0.172.0) on the repository's Ubuntu 24.04 x86-64 Actions runner.
`.github/workflows/issue-triage.yml` persists the context, and
`.github/workflows/update-issue-context.yml` checks the producer run and saved session before
resuming it. The migration's test plan records mocked checks for context persistence and thread
lookup; neither those checks nor the workflow definitions establish a live result.

Unauthenticated GitHub Actions metadata requests returned HTTP 403. No workflow was triggered and
no comment was posted. To complete verification, obtain sanitized evidence from the initial run
showing OIDC authentication, context persistence, and thread upload, and from an eligible follow-up
run showing that it resumed the same saved thread. No credential values are needed.

## Related

- astral-sh/uv#23840 migrated issue triage to GitHub OIDC and called for live verification on a
  newly opened issue.
- astral-sh/uv#23208 tied issue artifacts to workflow run names so the comment workflow can find
  the correct saved thread.
- astral-sh/uv#23704, astral-sh/uv#23820, and astral-sh/uv#23837 migrated the PR labeler, workflow
  failure diagnosis, and PR code quality review, respectively. They do not cover issue triage.
