# Branch rules

The repository's rulesets, as GitHub's API takes them. GitHub applies rulesets to a private repository only on a
paid plan, so they are applied once the repository is public:

```
gh api -X POST repos/fusionpc/fusionpc/rulesets --input .github/rulesets/main.json
gh api -X POST repos/fusionpc/fusionpc/rulesets --input .github/rulesets/release.json
```

- `main.json`: `main` changes only through a pull request, merged by squashing, with every review thread resolved
  and the four CI checks green (`test (windows)`, `build for Arm64 (cross-check)`, `dependency licences and
  advisories`, `workflow files (actionlint)`). It cannot be deleted or force-pushed.
- `release.json`: `release` cannot be deleted or force-pushed, so it only moves forward from `main`.

`integration_id` 15368 is GitHub Actions: only checks reported by the workflows count. The check names must match
the job names in `.github/workflows/ci.yml`.
