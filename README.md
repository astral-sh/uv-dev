# [Test] Authenticate issue triage with OpenAI OIDC

Issue astral-sh/uv#23845 is classified as `question`.

## Summary

The issue was opened on December 15, 2026, less than a minute after the OIDC migration merged. It provides a live smoke test for two behaviors. The initial triage run should authenticate to OpenAI through GitHub OIDC and persist the issue context. An eligible follow-up comment should be able to find and resume the saved review thread.

astral-sh/uv#23840 implemented the OIDC migration under test. astral-sh/uv#23208 established the thread lookup checks that the follow-up comment path uses.

## Draft response

astral-sh/uv#23840 switched issue triage to GitHub OIDC and kept the issue-context and review-thread handoff in place. To finish the smoke test, check that this issue’s run authenticated and saved its context, then confirm that an eligible follow-up comment resumes the saved thread. Once those checks pass, this test issue can be closed.

## Classification

This issue is a post-merge verification case. The test plan in astral-sh/uv#23840 explicitly calls for checking live behavior on a newly opened issue, and this issue supplies that test case. The report describes the behavior to verify and contains no observed failure or request for a new capability.

## Related

- **Authenticate issue triage with OpenAI OIDC** (merged pull request). This pull request merged before the smoke test opened. It moved issue triage to GitHub OIDC, exercised context persistence and thread lookup with mocked responses, and called for live verification on a newly opened issue. astral-sh/uv#23840
- **Link issue artifacts to the workflow's run name** (merged pull request). This pull request tied issue-specific artifacts to workflow run names. Those checks help follow-up comments find the correct saved thread, which is the context-continuity part of the smoke test. astral-sh/uv#23208

## Supporting evidence

The reusable workflow in `.github/workflows/codex-issue-triage.yml` enables GitHub OIDC and uploads the edited README and Codex thread. The caller in `.github/workflows/issue-triage.yml` persists the README and triage JSON. The comment workflow in `.github/workflows/update-issue-context.yml` checks the producer run, validates the saved session, and resumes it. The merged workflow and the pull request’s mocked checks establish the intended handoff. The live checks on this issue remain to be confirmed.

## Search scope

Searched open and closed issues and open, closed, and merged pull requests with authenticated gh. Literal searches covered the issue title, OpenAI OIDC, GitHub OIDC, issue context, review thread, follow-up comments, and workflow filenames. Conceptual searches covered workload identity, smoke testing, session lookup, and thread artifacts. Pull request search omitted the known OIDC migration, so I checked recent pull requests, merged workflow history, linked changes, and their comments. The Dependency Dashboard at astral-sh/uv#2658 only lists workflow dependencies. The OIDC migrations in astral-sh/uv#23704, astral-sh/uv#23820, and astral-sh/uv#23837 apply to the PR labeler, workflow failure diagnosis, and PR code quality review respectively.
