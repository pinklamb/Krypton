# How Krypton scores code

Krypton gives your code one number, the **purity score**, from 0% to 90%. Higher means less tangled. This page explains exactly how
that number is worked out: what is counted, how branches are penalized, every limit and weight, and how it all grew out of
[radon](https://radon.readthedocs.io/). Everything here runs on your machine, in the `krypton` command (the engine is in
[`client/engine/`](client/engine/src/score/)). Nothing is sent anywhere.

- [1. Where it comes from: radon](#1-where-it-comes-from-radon)
- [2. What is measured](#2-what-is-measured)
- [3. How branches are penalized: the rating](#3-how-branches-are-penalized-the-rating)
- [4. The limits](#4-the-limits)
- [5. Flags](#5-flags)
- [6. The purity score](#6-the-purity-score)
- [7. How the score behaves](#7-how-the-score-behaves)
- [8. A worked example](#8-a-worked-example)
- [9. From score to rule: the push check](#9-from-score-to-rule-the-push-check)
- [10. Every constant](#10-every-constant)

---

## 1. Where it comes from: radon

Krypton started as an attempt to answer one question for code written by AI agents: *which functions will be expensive to read and
easy to break?* The obvious starting point was **radon**, the standard Python tool for
[cyclomatic complexity](https://en.wikipedia.org/wiki/Cyclomatic_complexity). Radon counts the decisions in a function (each `if`,
loop, `except`, boolean operator and so on), adds 1, and grades the result from A to F:

| radon grade | A | B | C | D | E | F |
|---|---|---|---|---|---|---|
| complexity | 1–5 | 6–10 | 11–20 | 21–30 | 31–40 | 41+ |

Krypton keeps radon's count exactly. For every Python file it counts decisions the way radon 6.0.1 does, and for JavaScript and
TypeScript the way ESLint's `complexity` rule does. This was checked on 14,051 Python files and 2,505 JavaScript and TypeScript files
with no mismatches. There are three deliberate differences, listed in [section 2](#decisions-branches). The only other change is
dropping radon's +1 base: a function with no decisions counts 0, not 1.

Using radon on real codebases, and on code agents wrote, showed three gaps that Krypton fills:

1. **Radon cannot see depth.** Three `if`s one after another and three `if`s nested inside each other both score 4. The nested
   version is much harder to follow, so Krypton adds a second count, the **nesting score**, where each decision costs more the deeper
   it sits. This is the same idea as cognitive complexity.

   ```python
   def pay(order):
       if order.paid:                 # decision 1, depth 0, costs 1
           for item in order.items:   # decision 2, depth 1, costs 2
               if item.taxable:       # decision 3, depth 2, costs 3
                   add_tax(item)
   ```

   radon: complexity 4, the same as if the three sat side by side. Krypton: 3 decisions and a nesting score of 1 + 2 + 3 = 6. Side by
   side they would score 1 + 1 + 1 = 3.

2. **Radon ignores size.** Ten decisions in a 12-line function and ten spread through 200 lines get the same grade. Krypton
   multiplies by the function's length, measured in **effective lines** that count statements and characters, so packing code onto
   fewer lines does not help. It also squares the decision count, so a few extra branches cost much more than a few extra lines.

3. **Radon grades functions; a team needs one number for a change.** Krypton turns the per-function ratings into one score for a
   whole scan, or for just the lines a branch changed, so "did this change make things worse?" has a yes-or-no answer.

On top of that sit the rules that stop the score being gamed: returning a different value from every branch, splitting a function into
dozens of one-line wrappers, or cutting a file into tiny files that import each other ([section 7](#ways-to-lower-the-score-without-simplifying-and-what-stops-them)).

Here is how Krypton's limit compares with radon's grades. It shows the fewest decisions that put a Python function with one output over
the limit at the standard level, and what radon would grade that function:

| effective lines | decisions to go over | radon complexity | radon grade |
|---|---|---|---|
| 5 | 18 | 19 | C |
| 10 | 13 | 14 | C |
| 20 | 9 | 10 | B |
| 40 | 7 | 8 | B |
| 80 | 5 | 6 | B |
| 160 | 4 | 5 | A |

Short functions get more room than radon's usual "keep it at C or better", and long ones get much less. A long function can only stay
under the limit if it makes very few decisions.

---

## 2. What is measured

Krypton parses each file with [tree-sitter](https://tree-sitter.github.io/) on your machine. It walks each syntax tree once, depth
first, keeping an explicit stack in which every entry is tagged with its depth, so very deep code cannot overflow the call stack. For
every function, and for each file's top-level code (shown as `<module>`), it records four numbers.

### Decisions (branches)

A flat count, +1 per decision, with no +1 base.

| Counted, +1 each | Not counted |
|---|---|
| `if`, `elif`, `else if`; loops (`for`, `while`, `do`); a Python `else` on a loop or a `try` | a plain `else`; `try`, `finally`, `with`; `default:` |
| each `except` / `catch`; each `case`; ternaries | the first unguarded catch-all `case _:` |
| `and`, `or`, `&&`, `\|\|`, `??` and their assignment forms (`&&=`, `??=`, …); `assert` | `?.` calls; default parameters |
| each `for` and `if` clause of a comprehension | `assert` and its booleans in test files |

The three deliberate differences from radon: each `except*` handler counts, `and`/`or` inside an `assert` count, and a guarded
catch-all `case _ if x:` counts (radon treats it as free).

### Nesting score

The same decisions, weighted by how deep they sit. Depth starts at 0 in every function.

```
a structure (if, loop, except, case, ternary) at depth d     costs d + 1
a boolean operator (and, or, &&, ||, ??)                     costs 1
ok && run()  used as a statement                             an if in disguise: scored as a structure, its right side nested
a nested function or lambda                                  starts again at depth 0, and the enclosing function pays
                                                             inner score × (1 + the depth it was defined at)
```

The bodies of `if`/`else`, loops, `except`, `case` and both sides of a ternary are one level deeper. Conditions, `elif` chains, `try`,
`with`, `finally` and unparenthesised ternary chains stay at the same level. A comprehension is scored as the loop it unrolls to:
`[f(x) for a in b if c for x in a]` costs 1 + 2 + 3 = 6. The score is capped at 1,000,000 so absurd inputs cannot overflow.

The closure rule means you cannot hide a deep nest by wrapping it in a nested function. The nest is still charged to the function
that contains it, and charged more the deeper the closure is defined.

### Effective lines

```
weight(line) = max( 1, statements that start on the line, ceil(code characters / 40) )
blank and comment lines weigh 0
```

A line holding three statements weighs 3. A 120-character line weighs 3. A function owns the characters of its span except those of
the named functions nested inside it, and a line shared between two functions is split by each one's share of the characters.

Only **changed** lines count. A full scan treats every line as changed. With `--base REF`, only the lines changed since `REF` count, so a
ten-line edit inside a 200-line function is rated on its ten lines, not on the whole function.

### Outputs

```
outputs           = the distinct values the function returns or yields (in its own body, not in nested functions)
outputs_effective = clamp( outputs, 1, decisions + 1 )
```

Code after an unconditional `return`, `throw` or `raise` is ignored. The cap at decisions + 1 stops a function from lowering its
rating by returning a different value from every branch.

---

## 3. How branches are penalized: the rating

Each function gets two ratings, which are combined into one number.

```
L = effective changed lines

rating_master  = decisions² × L / outputs_effective
rating_nesting = nesting score × L / outputs_effective

scale          = master limit / nesting limit                  Python 1,550 / 254 = 6.10    JS/TS 2,227.5 / 357 = 6.24
rating         = max( rating_master, rating_nesting × scale )
times over     = rating / master limit                          over the limit when this is above 1
```

The **master rating** penalizes the *number* of branches, and it squares them. The **nesting rating** penalizes their *depth*. Scaling
the nesting rating by the ratio of the two limits puts both in the same units, so a function is over the limit when **either** rating
is over its own limit. A function with many shallow branches trips the first. A function with a few branches nested very deep trips
the second.

How the rating responds to a change in the function:

| Change | Master rating | Nesting rating |
|---|---|---|
| twice the changed lines | × 2 | × 2 |
| twice the decisions, same shape | × 4 | about × 2 |
| one decision moved one level deeper | unchanged | + L / outputs |
| twice the distinct outputs (up to decisions + 1) | ÷ 2 | ÷ 2 |
| split into two halves, each with half the lines and decisions | each ÷ 8 | each about ÷ 4 |

The squared term is the heart of it. Because decisions are squared and lines are multiplied, splitting a heavy function into two halves
cuts each half's master rating by a factor of 8. That is exactly the refactor Krypton wants to reward.

**Where the limit sits.** These are the fewest decisions, and the smallest nesting score, that put a function with one output over the
limit at the standard level:

| Effective lines | Python: decisions | Python: nesting score | JS/TS: decisions | JS/TS: nesting score |
|---|---|---|---|---|
| 5 | 18 | 51 | 22 | 72 |
| 10 | 13 | 26 | 15 | 36 |
| 20 | 9 | 13 | 11 | 18 |
| 40 | 7 | 7 | 8 | 9 |
| 80 | 5 | 4 | 6 | 5 |
| 160 | 4 | 2 | 4 | 3 |

The decisions needed fall with the square root of the length. Short functions with a huge number of branches are caught by a separate
floor of 30 decisions ([section 5](#5-flags)).

---

## 4. The limits

| Language family | Master limit | Nesting limit | Coupling limit | Files |
|---|---|---|---|---|
| Python | 1,550 | 254 | 28 | `.py` |
| JavaScript and TypeScript | 2,227.5 | 357 | 22 | `.js .jsx .mjs .cjs .ts .mts .cts .tsx` |

**How they were fitted.** We took the 95th percentile of each rating over the product functions of 28 established open-source projects:
16 in Python (70,757 functions) and 12 in JavaScript and TypeScript (28,114). That gave Python 3,100 / 508 and JS/TS 4,455 / 714. Those
values proved too lenient for a guardrail, so the default is half of them. With these limits, about 8% of functions in real projects
are over.

**Coupling limits** are the 95th percentile of coupling weight over files of at least 40 effective lines in the same projects. They are
not halved.

**Strictness levels** (`krypton scan --level`) multiply the master and nesting limits only:

```
relaxed × 3      standard × 1      strict × 0.5
```

The floors in section 5, the coupling limits and the purity weights do not change with the level.

**Earlier limits**, for anyone comparing old scores:

| Date (2026) | Python master / nesting | JS/TS master / nesting | Functions over | Why it changed |
|---|---|---|---|---|
| until 25 Nov | 648 / 162 | 648 / 162 | about 11% | fitted on two synthetic examples; most real projects failed |
| 25 Nov | 3,100 / 508 | 4,455 / 714 | about 5% | too lenient as a guardrail |
| 26 Nov to now | 1,550 / 254 | 2,227.5 / 357 | about 8% | |

---

## 5. Flags

A file is **flagged** for at most one reason: the first rule in this order that applies.

| Order | Flag | When | Lines that count |
|---|---|---|---|
| 1 | unparseable | more than 5% of the file's text is syntax errors | the whole file, at the full overshoot of 30 |
| 2 | concentration | more than 800 effective lines **and** more than 3 async boundaries | the whole file |
| 3 | semantic path | a function's rating is over the limit | the heavy functions only |
| 4 | function overload | a function has 30 or more decisions, or a nesting score of 100 or more, whatever its length | the heavy functions only |
| 5 | file overload | the file's total nesting score is 600 or more | the whole file |
| 6 | coupling hotspot | coupling weight over the limit (28 / 22) and at least 40 effective lines, when nothing else flagged the file | the whole file |

**Heavy functions** are the ones over the limit or past a floor (30 decisions, nesting score 100). If concentration or file overload
also applies, the whole file counts even when the reason shown is semantic path. A file can hold one heavy function and be too heavy
as a whole.

File overload is what catches splitting one heavy function into several medium ones in the same file. The total nesting is still there.

**Coupling weight** is the number of distinct scanned files a file imports, plus the number that import it. For JavaScript and
TypeScript it also counts links through a shared global object: if two or more files assign members on the same name at top level
(`Racer.world = ...`), a file that reads `Racer.world` links to the file that assigns it. A member assigned by more than two files is a
convention, such as `module.exports`, and links nothing.

**Left out of the score entirely:**

- **Waived functions.** A `# krypton: ignore -- reason` comment (`// krypton: ignore -- reason` in JavaScript and TypeScript) on a
  function's first line, or alone on the line above it, takes the function out of the score. The push check lists every new waiver
  with its reason, so waivers stay visible.
- **Files too large to check**: over 1,000,000 bytes, a line over 5,000 characters, or a node with over 50,000 children. Minified
  bundles usually land here. They are listed as errors and the score is computed without them.
- **Skipped files**: other file types, bundled libraries and generated code (recognised by path and content), and anything your
  `.gitignore` or `.kryptonignore` leaves out.

---

## 6. The purity score

```
T = effective changed lines, summed over every scored file
F = flagged lines:   a whole-file flag counts all of the file's changed lines; otherwise only its heavy functions' changed lines
O = overshoot:       the sum over heavy functions of  L × over(rating)
                     (a whole-file flag uses the file's lines and its worst rating; an unparseable file costs L × 30)
W = wrapper tax:     the sum over files of  L_file × tax(file)

raw    = 100 − 70 × F/T − O/T − W/T − 25 × fragmented
purity = min( 90, round( clamp(raw, 0, 100) ) )

nothing to score → 90          below 40 → the scan's conclusion is "failure" (exit 1)
```

Every penalty is a share of changed lines. Unchanged files and lines are not in `T` at all, so a branch cannot water down a heavy change
by touching files it does not really edit. One heavy function in a big file costs its own lines, not the whole file's.

### Overshoot

How far over the limit a heavy function is, added on top of the flag:

```
over(rating) = 0                                            if rating ≤ limit
             = min( 30, 10 × log10(rating / limit) )        otherwise
```

That is 10 points per line for every factor of 10 over the limit, capped at 30 points (reached at 1,000× the limit).

### Structural overhead tax

This rule stops people from dodging the rating by cutting everything into tiny functions:

```
trivial wrapper = a named function with at most 1 decision and at most 4 effective lines
density         = trivial wrappers / named functions in the file       (files with fewer than 6 named functions are never taxed)
tax(file)       = 0                                          if density ≤ 0.6
                = min( 15, 15 × (density − 0.6) / 0.4 )      otherwise, in points per changed line
```

Up to 60% wrappers is free. Above that, the tax rises in a straight line to 15 points per line for a file made only of wrappers. The tax
lowers the score but never flags a file.

### Fragmentation

The same trick at file level: tiny files that all import each other.

```
take the largest group of files connected by imports (direction ignored)
dense     : 3 or more files, and more than 4 imports per file
shattered : 4 or more files, more than 2 imports per file, and under 60 effective lines per file on average
either    → 25 points off the whole score
```

---

## 7. How the score behaves

### What each term can cost

| Term | The most it can take | When |
|---|---|---|
| flagged share | 70 | every changed line is in flagged code |
| overshoot | 30 | every changed line is flagged code at 1,000× the limit or more |
| wrapper tax | 15 | every file is made only of trivial wrappers |
| fragmentation | 25 | the largest import group is dense or shattered |
| ceiling | the top 10 | anything that would score 90 to 100 scores 90 |

Code that is entirely flagged at the overshoot cap scores 0. The ceiling of 90 is deliberate: no measurement of structure is certain
enough to call code perfect.

### What one heavy line costs

```
one heavy line costs  (70 + over(rating)) / T  points
```

In a 200-line change, a 21-line function just over the limit costs 70 × 21 / 200 = 7.35 points. At 10× over it costs
(70 + 10) × 21 / 200 = 8.4. The flag itself is most of the cost. Overshoot is a gentler second term that ranks functions that are all
over.

### The step at the limit

The flag is a step, not a slope. A function exactly at the limit costs nothing; one just over it costs 70 × L / T at once. This has two
effects. First, the score moves in steps as functions cross the limit, so the review also prints how many functions are over and the
worst multiple. Second, the same function costs more in a small change than in a full scan. A 21-line heavy function is 7.35 points of
a 200-line change, and 0.15 of a 10,000-line codebase.

### The ceiling hides small problems

Any raw score of 90 or more reports 90. In a 1,000-line change, up to 150 heavy lines just over the limit (70 × 150 / 1,000 = 10.5, and
89.5 rounds to 90) still report 90. That is also why a target can be at most 90.

### What the rating cannot see

- **Long straight-line code.** With no decisions, both ratings are 0. A 300-line function of assignments is never heavy on its own. Only
  concentration, file overload or the wrapper tax can reach it.
- **Shared state and data flow.** Ratings read structure only. Two functions coupled through a global or a mutable argument rate as if
  they were independent. The coupling rule sees links between files, not inside them.
- **What names mean.** A well-named and a badly-named function with the same shape score the same.
- **Python namespaces.** Links through a shared global object are tracked for JavaScript and TypeScript only.

### Ways to lower the score without simplifying, and what stops them

| The trick | What answers it |
|---|---|
| return a different value from every branch | outputs are capped at decisions + 1; the floors (30 decisions, nesting score 100) ignore outputs |
| pack code onto fewer lines | effective lines count statements and characters, not physical lines |
| split one heavy function into helpers in the same file | file overload: a total nesting score of 600 or more |
| split it into many one-line wrappers | the structural overhead tax |
| cut a file into tiny files that import each other | fragmentation |
| touch extra files in the same change | only changed lines count, so this does nothing |
| hide a deep nest inside closures | nested functions are charged to their parent, more the deeper they are defined |
| waive the function | allowed, but every new waiver is listed |

These rules set floors; they don't prove code is simple. Code can stay under every one and still be hard to follow. The weakest point
is adding genuinely new clean code alongside a heavy change. The share rule dilutes the heavy part by design, but the review still
counts and names every function that got worse.

---

## 8. A worked example

One Python file of 36 lines, scored with a full scan:

```python
def price(order, user, rules):                                   # depth  cost
    total = 0
    for item in order.items:                                     #   0     1
        if item.qty > 0:                                         #   1     2
            if item.sku in rules:                                #   2     3
                rule = rules[item.sku]
                if rule.kind == "bulk" and item.qty >= rule.min_qty: #   3     4 + 1 (and)
                    total += item.qty * rule.price
                elif rule.kind == "member" and user.is_member:   #   3     4 + 1 (and)
                    total += item.qty * rule.price
                else:
                    total += item.qty * item.price
            else:
                total += item.qty * item.price
    if user.coupon:                                              #   0     1
        if user.coupon.valid and total > user.coupon.minimum:    #   1     2 + 1 (and)
            total -= user.coupon.amount
    return total

def label(order):   return f"Order {order.id}"   # plus count() and is_empty() like it: 0 decisions, 2 lines each
def ship(order, carrier): ...                    # 1 decision, 5 lines, 2 outputs
```

| Step | Value | How |
|---|---|---|
| decisions in `price` | 10 | the `for`, 6 `if`s and `elif`s, 3 `and`s |
| nesting score of `price` | 20 | 1 + 2 + 3 + (4+1) + (4+1) + 1 + (2+1) |
| effective lines of `price` | 21 | 18 lines; three are 46 to 53 characters, so ceil(/40) = 2 each |
| outputs of `price` | 1 | it only returns `total` |
| master rating | 2,100 | 10² × 21 / 1 |
| nesting rating | 420 | 20 × 21 / 1 |
| combined rating | 2,563 | max(2,100, 420 × 1,550 / 254) |
| times over (Python limit 1,550) | 1.65 | the nesting rating is the one over: 420 > 254 |
| over() | 2.18 | 10 × log10(1.65) |
| flag | semantic path | 2,563 > 1,550, and no floor or whole-file rule applies |
| T | 32 | full scan: every line of the file |
| F | 21 | `price` only |
| O | 45.9 | 21 × 2.18 |
| W | 0 | 5 named functions, fewer than the 6 needed for the tax |
| **purity** | **53%** | 100 − 70 × 21/32 − 45.9/32 = 52.6, rounded |

The depth is what decided it. On decisions alone (master rating 2,100) `price` would be 1.35× over, but the depth of the pricing branch
makes it 1.65×. Move the rule lookup into a helper, `unit_price`, and the file scores **90%**: `unit_price` rates 168 (5 decisions,
11 lines, 2 outputs), `price` rates 293, and both are far under 1,550.

---

## 9. From score to rule: the push check

`krypton setup` asks for a **target** and a **rule**, and can install a git pre-push hook that applies the rule on your machine before
every push:

```
never worse : the push fails if the purity of the whole codebase goes down
target      : changed = purity of only the files and lines the push changes   (krypton scan --base <what the remote has>)
              the push fails if changed < target                               (target: 0 to 90)
              no source file changed → nothing to hold to the target, the push goes ahead
```

With the target rule, only new and changed code is judged, so old code never blocks anyone, and each change lifts the code it touches.
Setup suggests a target one step above the codebase's score today (rounded up to a multiple of 5, at most 90). It never suggests less
than a target you saved before, so the bar only rises.

`git push --no-verify` skips the check once. A push Krypton cannot score goes ahead with a warning, so the check never traps you.

The **pull request gate** (`krypton gate`, run by the GitHub Action) applies the same rules to a pull request against its base, on the CI
machine, with the rules set in the workflow: never worse, the target, both, or neither (report only). Unlike the push check, a pull request
Krypton cannot score fails the check, with Krypton's reason.

---

## 10. Every constant

All the numbers the engine uses, in one place (`client/engine/src/score/settings.rs` and `rules.rs`):

| Setting | Value | Used in |
|---|---|---|
| master limit (Python / JS-TS) | 1,550 / 2,227.5 | ratings, semantic path, overshoot |
| nesting limit (Python / JS-TS) | 254 / 357 | combined rating |
| level factor (relaxed / standard / strict) | 3 / 1 / 0.5 | both limits |
| coupling limit (Python / JS-TS) | 28 / 22 | coupling hotspot |
| coupling minimum lines | 40 | coupling hotspot |
| namespace minimum files / maximum providers | 2 / 2 | shared-namespace links |
| concentration lines / async boundaries | 800 / 3 | concentration |
| decisions floor / nesting floor | 30 / 100 | function overload |
| file nesting budget | 600 | file overload |
| error coverage | 5% | unparseable |
| flag weight | 70 | purity |
| overshoot cap | 30 | overshoot |
| trivial wrapper: decisions / lines | 1 / 4 | wrapper tax |
| wrapper tax: minimum functions / free density / maximum points | 6 / 0.6 / 15 | wrapper tax |
| fragmentation, dense: files / imports per file | 3 / 4 | fragmentation |
| fragmentation, shattered: files / imports per file / lines per file | 4 / 2 / 60 | fragmentation |
| fragmentation penalty | 25 | purity |
| purity ceiling | 90 | purity, highest target |
| failure below | 40 | the scan's conclusion |
| characters per effective line | 40 | effective lines |
| nesting score cap | 1,000,000 | nesting score |
| too large: bytes / line characters / children | 1,000,000 / 5,000 / 50,000 | files left out |

A `.kryptonignore` file, waivers and `--level` change what is scored and how strictly. The numbers above are fixed in the engine; to
change one, edit `settings.rs` and rebuild (`krypton update` rebuilds from your clone).
