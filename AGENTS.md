# dominomap - A local tool for tracing code without executing the target

## Read what your task touches
- Follow the scope and evidence rules in `docs/specs/overview.md` and the decisions in `docs/specs/decisions.md`.
- Load the devflow skill before changing `docs/risk-paths.txt` or a listed path, for multiple PRs or a requested contract, and to approve, review, merge or deploy.

## Rules
- Check the current branch before editing. Use a task branch and a squash PR. Never push to the default branch.
- Keep private inputs, evaluation scripts and local databases out of Git. Use invented examples in `tests/fixtures/`.
- Write public documentation, commits and PRs in English.
