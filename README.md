# [Krypton](https://pinklamb.github.io/Krypton/)

**The guardrail for coding agents.** Site and docs: https://pinklamb.github.io/Krypton/

Agents are strong and fast, and every strong thing needs a check. Krypton is that check for code: it gives the code an agent writes a **purity score**, so you can see how bloated or pure it is to understand, after every change. It measures structure (decisions, nesting, bloated functions, tangled wiring) for JavaScript, TypeScript and Python. It runs entirely **on your machine**: a Rust program parses your code into syntax trees and scores them, with no account, no server and nothing uploaded. It is built to sit beside a coding agent: after each change the agent runs Krypton, sees what got heavy, and splits it before the weight costs tokens and invites mistakes. Because the score is kept after every change, you can also see whether your codebase got more or less pure after you switched models, and choose by cost and by what each model does to your code. It is not a linter; run yours too.

It is one program with nothing else to install: no Docker, no Rust, no runtime. You need git for `--base`, `order` and the push check.

Install it (it downloads the program for your computer from the latest release, checks it against the release's `SHA256SUMS`, and puts `krypton` on your PATH):

```bash
# macOS, Linux, WSL, Git Bash
curl -fsSL https://raw.githubusercontent.com/pinklamb/Krypton/main/install.sh | sh
```

```powershell
# Windows PowerShell (the command also works in cmd)
irm https://raw.githubusercontent.com/pinklamb/Krypton/main/install.ps1 | iex
```

Open a new terminal afterwards if it says it added a folder to your PATH, then check with `krypton --version`. Releases are built for macOS (Apple and Intel), Linux (x64 and ARM, static, any distribution) and Windows (x64; also runs on Windows on ARM); the program can also be downloaded by hand from the [releases page](https://github.com/pinklamb/Krypton/releases). Prefer to build it yourself? With [Rust](https://rustup.rs) installed, `sh install.sh --from-source` builds it (from a clone, that clone). Settings: `KRYPTON_VERSION` (a release to install instead of the latest), `KRYPTON_BIN_DIR`, and `--no-modify-path` / `-NoModifyPath` to leave your PATH alone.

Then, in your project:

```bash
cd your-project
krypton                                   # once per project: maps the codebase, asks for your settings here or on a local dashboard,
                                          # and can install a pre-push check that holds every git push to your rule
```

Updates: after a scan or setup at a terminal, at most once a day, Krypton says when a new version is out and asks *Update now?*; yes downloads the new program, checks it against the release's checksums and puts it in place of the old one, and `krypton update` does the same any time.

Everyday commands:

```bash
krypton scan src                          # the review for a folder
krypton scan . --base origin/main         # only what this branch changed (exit code 1 when it fails)
krypton order . --subdir src --model gpt-4o           # should this prompt's files be reordered?
```

### The pull request gate

The same check runs on GitHub for every pull request, on GitHub's machine: no account, no secret, nothing sent to Krypton. `krypton setup` writes the workflow for you with your rule (answer yes to *Check pull requests on GitHub too?*, or `krypton setup --workflow on`); commit and push it. Or write `.github/workflows/krypton.yml` yourself:

```yaml
name: Krypton
on: pull_request
permissions:
  contents: read
  pull-requests: write          # only for the comment; leave it out with comment: "false"
jobs:
  krypton:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0        # the gate needs the base commit
      - uses: pinklamb/Krypton@v2
        with:
          fail-on-worse: "true" # fail when the pull request lowers purity
          # target: "70"        # and/or: the files it changes must reach 70
          # comment: "false"    # no pull request comment, only the run summary
```

The Krypton check passes or fails with one line (`Purity ▼ 74% → 70% (−4) · 2 functions worse`); the scorecard, with each function that got worse and any new waivers, goes to the run summary and to one comment on the pull request that is edited on every push. The first run builds Krypton (a few minutes); later runs reuse the build. Make the check required in your branch protection to block merging. Locally, `krypton gate --base origin/main` runs the same check on the commit you have checked out.


## How scoring works

Krypton is built on [radon](https://radon.readthedocs.io/): it counts the decisions in every function exactly the way radon does (and, for JavaScript and TypeScript, the way ESLint's `complexity` rule does). Radon stops at that count. Krypton adds **where** each decision sits (a nested `if` costs more the deeper it is), **how long** the function really is, and rules that stop the score being gamed, then rolls it all into one purity score for a scan or for just the lines a branch changed.

Every formula, limit and weight is in **[SCORING.md](SCORING.md)** (also on the site as [How scoring works](https://pinklamb.github.io/Krypton/scoring)), with a worked example. The engine itself is in [`client/engine/`](client/engine/).

## What Krypton is

**Krypton keeps AI-written code from getting tangled as agents keep editing it.** In a 20-revision test, code held to Krypton's standard stayed within about 12 times the limit while unchecked code grew to about 1,900 times, and cleaned-up code was cheaper to change later (16.9% on average over six runs). It is a command-line program that parses your source code and scores how structurally heavy it is, on your machine. It gives every function and file a number, flags the ones that are too tangled to read or change safely, and tells you which block to pull out. It never edits or runs your code, and uses no AI.

It exists because AI coding agents write quickly but tend to pile up deeply nested, branch-heavy functions, which are harder to change and cost tokens every time the code is read again.

**Workflow:** scan (`krypton scan src` gives a 0 to 90 purity score and a ranked list), fix (hand the flagged functions to your agent; hints name the block to split), guard (the pre-push check, or `krypton scan --base` in CI, fails a change that breaks your rule).

**Three ways to use it:**

- **Keep code clean.** In a 20-revision agent test, holding each revision to Krypton's rule kept the worst function near 12 times the limit instead of about 1,900, for about 62% more cost per run.
- **Cut the prompt bill.** Order files from most stable to most volatile so providers can cache a long shared prefix. 35% cheaper on garth; a typical gain is about 4 points of cache reuse.
- **Measure the gap.** Compare AI-assisted code with the rest of your repository in the same size bands. A measurement of difference, not a verdict.

You choose how clean: `--level relaxed`, `standard` or `strict` sets how much tangle is tolerated (only `standard` has been tested with agents). Krypton is not a linter, not an AI, and not a formatter.

## What it does

- Scores each function and file for decisions, nesting and effective size, and flags the ones that are too heavy.
- Flags files coupled to many others, through imports or a shared global object.
- Lowers the purity score when a file is mostly trivial wrappers.
- Scores only the lines a branch changed (`--base`).
- Explains how to fix a heavy function and which block to pull out.
- Tells you, from your repository's own history, whether ordering files from most stable to most volatile would keep more of your prompt cached (`krypton order`).
- Reports files too large to analyze safely as `{error code: explanation}`, left out of the score, with the setting that would include them.

## What we measured

Measured on [garth](https://github.com/matin/garth), an open-source Garmin client, and for caching on 19 more open-source repositories.

- **Prompt caching:** on garth, ordering files by change history made the same prompts 35% cheaper on the live Claude API (71% of each prompt reused against 47% alphabetical). Across 20 repositories it beat alphabetical order on 12, tied on 1 and lost on 7, a typical gain of about 4 points of reuse. It depends on your repository.
- **Cleanup:** later changes were about 17% cheaper on average after a Krypton cleanup (six runs), about 6% for the typical run, and the cleanup costs money once. Cleaned code was not more correct.
- **Guardrail:** over 20 agent revisions of one feature, holding each revision to Krypton's rule kept the worst function near 12 times over the limit against about 1,900 times without it, with every revision correct, at about 62% higher cost.
- **Rebuild:** an agent that fixed garth's worst functions first with Krypton raised its structure score from 62 to 81, all 163 tests passing.

Full results, tables and caveats are on the [prompt caching page](https://pinklamb.github.io/Krypton/prompt-caching.html).

## Projected savings for a team

A model, not a measurement of your bill: 50 developers, 100 agent requests each per day, 22 days a month, a 25,000-line repository, list prices, counting only the cost of re-reading the code. It applies Krypton's file order (reuse rates measured on garth) and the cheaper later changes after a cleanup (16.9% on average over six runs).

| Model | Repository | Monthly, alphabetical | With file order | Saved by file order | Saved a month with cleanup too | Saved a year |
|---|---|---|---|---|---|---|
| Claude Sonnet 5.5 | garth, measured | $45.2K | $27.3K | $17.9K | **$22.5K** (50%) | $270.0K |
| Claude Opus 5.5 | garth, measured | $87.4K | $50.0K | $37.3K | **$45.8K** (52%) | $549.6K |

## Documentation

Start with the [documentation site](https://pinklamb.github.io/Krypton/): getting started, how it works, the command reference, integrations, prompt caching and an FAQ. The pages live in [`site/`](site/).

## The website

[`dashboard/`](dashboard/) holds the tiny static server that hosts [`site/`](site/) on Railway: no sign-in, no scanning, no data. See [`dashboard/DEPLOY.md`](dashboard/DEPLOY.md).

## Repository layout

| Path | What it is |
|---|---|
| [`client/`](client/) | the `krypton` command, in Rust: parses code, scores it, and everything around that |
| [`client/engine/`](client/engine/) | the scoring engine: ratings, flags, the purity score ([SCORING.md](SCORING.md)) |
| [`site/`](site/) | the documentation site (deployed to GitHub Pages by `.github/workflows/pages.yml`) |
| [`dashboard/`](dashboard/) | the static server for the site, with its Dockerfile and deploy notes |
| [`action.yml`](action.yml) | the pull request gate for GitHub Actions: builds Krypton on the runner and runs `krypton gate` |
| [`install.sh`](install.sh), [`install.ps1`](install.ps1) | the installers: download the release's program for this computer and check its checksum |
| [`scripts/`](scripts/) | `build_scoring_page.py`: builds `site/scoring.html` from `SCORING.md` |

## Status

Version 2.3.0: Krypton is a local command-line tool; the scoring engine moved into this repository and runs on your machine. See [`CHANGELOG.md`](CHANGELOG.md) for what changed and what has not come back yet.
