# Contributing

Issues first: the bug report and feature request forms are the front door, and blank issues are
off so a report lands in a shape somebody can act on. Changes go through pull requests; the
[shared workflows](https://github.com/partsfoundry/crate-workflows) are the gate, and a red job
names its own fix.

## Who contributes

Outside contributions are welcome and are reviewed by what the diff does and what the proofs say.
Contributors may use any tools they like. Whether to say which is up to the author; the project
neither requires nor forbids it.


## What the gates will ask of a change

- The crate stays `no_std`-friendly, dual licensed `MIT OR Apache-2.0`, and free of vocabulary
  from any other tree (the `standalone` job of the shared `check` workflow reads for it).
- A proof harness carries a falsification patch, or a reason of at least 200 characters that it
  cannot.
- A dependency new to the graph holds the pull request until a maintainer approves it, and so does a
  breaking change against the last release. The hold check stays red until the maintainer clears
  the hold.
- Standing approval: `libfuzzer-sys` 0.4 is approved in advance as a dependency of the unpublished
  `fuzz/` crate (the cargo-fuzz layout) of any crate repository of this organization, and nowhere
  else, and so is that crate's path dependency on the crate it tests. A crate's own `Cargo.toml`
  never gets it. The labeler skips both only in a `fuzz/Cargo.toml` whose package sets
  `publish = false` and `[package.metadata] cargo-fuzz = true`, for `libfuzzer-sys` from crates.io at a
  requirement inside 0.4 and a path dependency on `..` named as that crate; any other dependency
  there holds the pull request like the rest. Its license, `(MIT OR Apache-2.0) AND` the
  National Center for Supercomputing Applications (NCSA) license, needs no `deny.toml` exception
  while `fuzz/` is a workspace of its own, because the supply-chain job reads the crate's manifest only.
  This repository has no `fuzz/` directory yet; the approval applies to a pull request that adds one.

## Running the gates locally

The [shared workflows](https://github.com/partsfoundry/crate-workflows) run on every pull request:
the `check` workflow runs formatting, clippy, host tests, coverage, the standalone checks and
supply-chain checks, and the `proofs` workflow runs Kani and replays every falsification patch.
[docs/reusable-workflows.md](https://github.com/partsfoundry/crate-workflows/blob/main/docs/reusable-workflows.md)
names each job. To run the main gates from the top directory of a checkout, with the Rust toolchain
and three bare-metal targets from the README, `cargo-deny` and Kani installed:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
for target in x86_64-unknown-none aarch64-unknown-none-softfloat riscv64imac-unknown-none-elf; do
    cargo clippy --target "$target" --lib -- -D warnings
done
cargo test
cargo deny --config deny.toml --all-features check advisories bans licenses sources
cargo kani
```

The shared helper `falsify.py` in
[partsfoundry/crate-workflows](https://github.com/partsfoundry/crate-workflows) checks the form of
every falsification patch and replays it. It needs a Linux host. On another host, the container that
the `Dockerfile` of that repository builds can run the first command below; the second also needs
Rust and Kani, which that image does not carry. Clone that repository beside this one and run these
from this repository's top directory:

```sh
python3 ../crate-workflows/helpers/falsify.py --manifest-path Cargo.toml --check --exact-patches --require-regions
python3 ../crate-workflows/helpers/falsify.py --manifest-path Cargo.toml
```

The shared workflows also run prose, naming, link and spelling checks; a red job names the helper
and the fix.

## Git hooks

The repository keeps optional hooks in `.githooks/`. Enable them in your checkout with:

    git config core.hooksPath .githooks

Turn them off again with `git config --unset core.hooksPath`.

With them enabled, `commit-msg` requires a `Co-Authored-By:` trailer with a non-empty value on a
commit made from a shell where `CLAUDECODE=1`, `OPENCODE=1` or `HERMES_SESSION_ID` is set, and
leaves a commit with none of them set untouched; a merge commit is exempt. The `pre-commit`,
`pre-merge-commit` and `pre-push` hooks refuse a commit, merge or push in a worktree whose open pull
request names another lane owner than the worktree's `lane.owner`; they allow where `lane.owner` is
unset, as in a contributor's checkout. The hooks run only in your local checkout, and no pull
request check depends on them.
