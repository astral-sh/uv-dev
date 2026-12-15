# [Test] Authenticate issue triage with OpenAI OIDC

Issue astral-sh/uv#23845 is classified as `question`.

## Summary

Opened on December 15, 2026, this issue is a live smoke test for the triage OIDC migration in
astral-sh/uv#23840. The initial triage run completed successfully and saved the issue context and
review thread. The follow-up comment tests the migration in astral-sh/uv#23850, including whether
its workflow can resume that thread and persist an updated README.

## Classification

This is a post-merge verification case, not a uv CLI bug report. The report describes the behavior
to verify but supplies no observed failure, uv command, project configuration, or uv or Python
version. Those details are not needed for this workflow smoke test.

## Reproduction

**Outcome: `needs_more_information` for the complete smoke test.** The local context includes a
README and structured triage result that match the issue. The saved triage result classifies the
issue as `question`.

### Initial triage run

The workflow at `.github/workflows/codex-issue-triage.yml` configures GitHub OIDC for Codex Action
v1.15 and Codex CLI 0.172.0 on the repository's Ubuntu 24.04 x86-64 runner. GitHub Actions reports
that the Codex triage step, the README and thread uploads, and the caller's context persistence
step all succeeded. The thread artifact is listed for this issue, and the linked context snapshot
is on the issue's context branch. [Initial Actions run](https://github.com/astral-sh/uv/actions/runs/49563482920)

The commenter reports that the uploaded README matched the saved snapshot byte for byte and that
the thread contained one root session in the expected workspace. The run and branch metadata
confirm the uploads and persistence step. The byte comparison and the session contents are
reported by the commenter.

### Follow-up run

astral-sh/uv#23850 migrated the comment-triggered context update workflow to GitHub OIDC. GitHub
Actions reports that the run triggered by this comment found, restored, and validated the saved
thread. The run was still in progress when checked. Successful session resumption and persistence
of this README update remain to be verified. [Follow-up Actions run](https://github.com/astral-sh/uv/actions/runs/49566790395)

## Related

- astral-sh/uv#23840 migrated issue triage to GitHub OIDC and called for live verification on a
  newly opened issue.
- astral-sh/uv#23850 migrated the follow-up context update workflow to GitHub OIDC and called for
  a live comment to verify thread resumption after merge.
- astral-sh/uv#23208 tied issue artifacts to workflow run names so the comment workflow can find
  the correct saved thread.
- astral-sh/uv#23704, astral-sh/uv#23820, and astral-sh/uv#23837 migrated the PR labeler, workflow
  failure diagnosis, and PR code quality review, respectively. They do not cover issue triage.
