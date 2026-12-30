# Working on Earshot

## Before every push

1. Once per copy of the project: `git config core.hooksPath .githooks`. It switches on the push guard.
2. Run `bash scripts/check.sh`. It is the same command GitHub runs. If it fails here, it fails there.
   It also lints the workflows and scripts when `shellcheck` and `actionlint` are installed.
3. Push a branch and open a pull request. `main` is locked and takes nothing else.

Never use `git push --no-verify`.

## When GitHub fails

- Reproduce it here first, then push the fix. Do not push to find out whether something works.
- After two failed rounds on the same pull request, stop and tell Mehul what fails and why.

## Tests

- No test may depend on a live website, or fail because a machine is slow. Leave a wide margin on any time limit.
- Do not raise a limit, skip a test or add a retry to get a pass, unless you say so in the pull request.

## The pipeline

- A pull request that changes only Markdown files skips the tests and builds. `scripts/changed.sh` decides, here and on GitHub.
- The builds are cached between runs. If a cache ever seems to hold something stale, change `prefix-key` in `build.yml`.
- Actions are pinned to a commit. Dependabot proposes new versions once a month.

## Windows

The check runs on Linux. The Windows programs are built on GitHub for every pull request that changes more than
documentation, and `main` waits for them too.
Changes to `cfg(windows)` code, `.cargo/config.toml` or a dependency with C or C++ in it can only break there, so say in the
pull request that you have not tried them.
