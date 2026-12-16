# Contributing

Thanks for wanting to help. Bug reports, ideas and pull requests are all
welcome.

## Issues

- **A bug:** the bug report form asks for the version (`imux --version`),
  the system, the terminal you attach from, and the steps to see it.
- **An idea:** the feature form; say what you want to do, not only how.
- **A security hole:** never in an issue; see [SECURITY.md](SECURITY.md).

## Building

You need Rust (the toolchain in `rust-toolchain.toml`; rustup picks it
up), and on Linux a C and C++ compiler for the search's model.

```console
$ git clone https://github.com/rangertaha/imux && cd imux
$ make build          # a debug build
$ make run            # session `dev` on this build (ARGS=--fresh)
$ make check          # format, help widths, clippy and every test, as CI
```

`make help` lists the rest. [docs/development.md](docs/development.md)
tells how the crates fit together, and `make book` builds the docs
(`pip install -r docs/requirements.txt` first).

## Pull requests

- Branch from `develop`, and open the pull request against `develop`.
  CI runs with each release's tag, not on every push: `make check` is
  the check before then, and a maintainer can run CI on a branch by hand
  (`gh workflow run CI --ref BRANCH`). `main` only takes what has passed
  it.
- `make check` passes before you push. A bug fix comes with a test that
  fails without it.
- Keep a pull request to one change. Docs in `docs/` change with the
  behaviour they describe.
- Commit messages say what changed and why, in plain sentences: the
  first sentence is the summary.
- No new `unsafe`: the workspace forbids it. A new dependency must pass
  `make deny` (licences and advisories).

By contributing you agree your work is published under the
[GNU GPL, version 3 or later](LICENSE) (GPL-3.0-or-later).
