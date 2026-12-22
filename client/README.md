# krypton: the Krypton command

Parses Python, JavaScript and TypeScript into syntax trees and scores them with the Krypton engine ([`engine/`](engine/)), all on your
machine. No account, no server, nothing uploaded. How the score is worked out: [SCORING.md](../SCORING.md).

```
krypton setup [REPO]                         map the codebase, choose target, rule, max tries; optional pre-push check
krypton scan REPO [--level relaxed|standard|strict] [--base REF] [--full] [--json] [--save FILE] [--log --ticket TEXT]
krypton review | restore --run N             which functions are stuck after the agent's tries; put a run back
krypton impact [REPO]                        what a change reaches: the functions it touched and everything that calls them
krypton order REPO [--subdir DIR] [--ext .py,.ts] [--files LIST|-] [--model NAME] [--json] [--body]
krypton update                               pull the newest Krypton into your clone and rebuild
```

* `scan` builds the tree of every Python, JavaScript and TypeScript file under REPO (skipping `node_modules`, `dist`, `.git`, whatever
  `.gitignore` and `.kryptonignore` leave out, and the like), scores it in this process and prints the review with real function names.
* `order` reads the repository's git history here and decides whether a different file order would keep more of a prompt cache. File
  sizes are counted in the tokens of the model you name with `--model` (`gpt-4o` and the other OpenAI models offline with the real
  vocabularies; `claude-...` with Anthropic's counter and your own `ANTHROPIC_API_KEY`, which sends file text to Anthropic), or
  `--tokens-from COUNTS.json`; with no model it estimates and says so.

## Layout

| Path | What it is |
|---|---|
| `src/lang/`, `src/parse.rs`, `src/events.rs` | tree-sitter parsing for each language, and an iterative walk |
| `src/wire/` | the tree format the engine reads: kinds, offsets, line shapes, digests, imports |
| `src/scoring.rs` | hands a request to the engine and gets its answer, in this process |
| `engine/` | the scoring engine: measures, ratings, flags, purity, hints, file ordering ([SCORING.md](../SCORING.md)) |
| `src/scan_command.rs`, `src/setup_command.rs`, `src/prepush_command.rs`, `src/gate.rs`, `src/hook.rs` | scanning, setup, and the pre-push check with its rule |
| `src/review_command.rs`, `src/restore_command.rs`, `src/runlog.rs`, `src/attempts.rs` | the run log and putting a run back |
| `src/order_command.rs`, `src/tokens.rs`, `src/impact_command.rs`, `src/callgraph/` | file ordering, token counting, and the call graph |
| `tests/`, `engine/tests/` | the tree format against known values, and the engine against damaged input |
| `Dockerfile` | builds `krypton` as a local image (git included, for `--base`, `order` and `--log`) |
| `quality.sh` | formatting, strict clippy, documentation and tests, all in Docker |

## Building

Builds run in Docker like everything else here (no Rust on the host):

```
docker build -t krypton .                       # the client as a local image (Dockerfile in this folder)
docker run --rm -v "$PWD:/repo" krypton scan .      # run it on the repository in the current folder
sh quality.sh                                   # fmt, clippy -D warnings, docs, tests
```

There is no fallback anywhere: a file that cannot be read, parsed or scored is an error with a reason and a non-zero exit code.
