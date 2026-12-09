---
title: Diff and known diffs
description: diff replays every recorded case against the Rust. known-diffs.jsonl records intended differences, and stale recordings fail the gate.
---

# Diff and known diffs

```sh
rust-anything build <crate>
rust-anything diff <crate>                     # must be N/N
rust-anything diff <crate> --json
rust-anything diff <crate> --all               # every mismatch, not only the first 20
```

`diff` replays `cases.jsonl` against the built Rust module, called the way the original's callers call it, and lists the mismatches. A mismatch is a behavior difference: fix the port, never the recording.

```
comparison: exact
199/200 cases match
1 distinct difference in 1 case:
     1  5c1f3a90  fuzzyScore: return $ (value)
- fuzzyScore("b😀", "a😀b😀c"): expected {"ok":1997}, got {"ok":1998}
  at return $ (value): expected 1997, got 1998
```

The `comparison:` line comes first and says how strictly the results were compared. Each distinct difference groups the failing cases that first differ at the same place, with how many cases it covers and a short id, so one fix often clears many cases; the `at` line under a mismatch says where in the result it first differs.

Groups also name the likely cause when the two values show one: float rounding, int vs float, number as text, null vs undefined, undefined vs missing, whitespace, letter case, unicode, error class or error message. Each group prints one example case, largest group first. A mismatch whose case came from a test, an inputs file or a fuzz find says so on a `from` line (`from tests "parses hours" (test/ms.test.ts:12)`), and `--json` carries the same `from`. `diff` lists the first 20 mismatches; `--all` lists every one, and the groups always count them all.

## Known failures

A port can land a function at a time. List the cases it does not match yet in `<crate>/known-failures.txt`, one `<function> <case>` per line, where the case is the hash `diff --redact` prints:

```sh
rust-anything diff <crate> --write-known-failures   # list every case failing now
rust-anything diff <crate> --prune-known-failures   # delete the lines that pass now
```

A listed case that fails counts as a known failure, not a failure, and `diff` prints `Progress: passing 80, known-failing 15, failing 5 of 100 cases`. A listed case that passes fails `gate` and names the line to delete, so the list only shrinks. See [Gate](/docs/concepts/gate#known-failures-and-progress).

## Known diffs

Sometimes the port is meant to differ: the user wants it to fix a bug of the original. Ask first, then add one line per case to `<crate>/known-diffs.jsonl`:

**known-diffs.jsonl**
```json
{"fn": "...", "args": [...], "actual": ..., "reason": "..."}
```

Copy `fn`, `args` and `actual` from `diff --json`. That case then passes only with exactly that result, and `gate` fails once it no longer differs, so remove the line then.

## Stale recordings

`record` saves a fingerprint of the original unit's files in `recorded-from.json`. When the original changes later, `diff` reports a stale recording (and exits 1, even when every case matches) and `gate` fails until you record again, instead of passing against what the original used to do. If `gate` says the recording is stale, record again before porting further.

## When the port stalls

`diff` tracks progress across builds. When it says the port is stalled (its `trend.stalled`: three changes to `port.rs` in a row gained no matching case), stop editing. The remaining mismatches may need a rule only the user knows, or those functions may stay in the original for now.

## Errors

Both sides throwing counts as a match when the error classes agree; a Rust panic never matches a recorded error, except in a Swift crate, where a panic is a trap and matches a recorded trap (and only a trap). The message is compared too only for a crate recorded with `--messages`, and otherwise `diff` says how many recorded errors were checked by class only. See [Record](/docs/concepts/record#error-messages).

## Float tolerance

If the crate was recorded with `--float-tolerance`, `diff` uses it; `--float-tolerance` on `diff` overrides it for one run. See [Float tolerance](/docs/concepts/float-tolerance).
