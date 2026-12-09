---
title: Record
description: record runs the original on generated edge cases, semantic traps, its own tests and your inputs, and saves the results as cases.jsonl.
---

# Record

```sh
rust-anything record <crate>
rust-anything record <crate> --from-tests -- npx jest      # or: -- pytest, -- bundle exec rspec
rust-anything record <crate> --inputs extra.jsonl
```

`record` runs the original functions and saves what each one returns or throws in `cases.jsonl`, next to the crate: the behavior the port must match. A mismatch later is a behavior difference: fix the port, never the recording.

## Where the cases come from

- **Generated edge cases**: non-ASCII, emoji, `-0`, `NaN`, ints where floats are expected, and more (`--count` sets how many per function).
- **Semantic traps** in every parameter: string length and case, signed division, overflow edges, float printing, map and sort order.
- **Regex traps** for every function in a file that uses regexes: the Turkish dotless `ı`, the Kelvin sign, long s, Arabic-Indic digits, line separators, final sigma, zero-width joiners.
- **The original's own tests**: `--from-tests -- <test command>` records every call the test suite makes to the unit's exported functions (TS/JS with any runner, Python with pytest or unittest, Ruby with RSpec, Minitest or any runner). The source is restored afterwards. On vercel/ms it captured 340 calls from 167 Jest tests.
- **Your inputs**: `--inputs cases.jsonl` with one `{"fn": name, "args": [...]}` per line. Add real inputs (production samples, bug reports); the user input that breaks prod is rarely one a generator thinks of.

Python callers pass `1` as often as `1.0`, so recording passes integral numbers as ints in every fourth Python case.

Each case `record` did not generate keeps where it came from in a `from` field: the `--inputs` file and line, the test name and test file:line for `--from-tests` (Jest or Vitest test name, pytest id, unittest method, Ruby example), the seed and round of the `fuzz --keep` run that found it, or the shadow journal line for `fuzz --journal --keep`. A line without one is a generated case. `diff` shows it next to each mismatch, so a failing case leads back to the test or input that made it.

## Classes: every state

A class (TS/JS or Python) is a state machine: what `get` answers depends on the calls before it. Random call sequences reach few of its states, and a port can answer every recorded call right and still keep the wrong state. So `record` explores each class the way a model checker does:

- From each constructor it calls every method, on small shared arguments (`"a"`, `"b"`, `"c"`; `0`, `1`, `2`; every literal of a union), in every state found, breadth first, so each state is reached by its shortest call sequence.
- A state is the instance's own fields plus what each call answers there; two runs that end in the same state are explored once.
- Every transition is recorded, followed by the calls that tell the state it reaches from every other state found. A port of an LRU cache whose `get` forgets to mark the key as recently used answers that `get` right, and then evicts the wrong key: the calls after it show the difference.
- The search stops at `--explore-states` states (default 100) or `--explore-depth` calls (default 8), and says which bound stopped it. `--explore-states 0` turns it off.
- Every `fuzz` round and `gate`'s held-out check explore each class again with argument values drawn from their seed, and run what the recording does not hold through the original and the port, so a state only other values reach is checked too.

```sh
rust-anything explore <crate>                    # list each state by its shortest call sequence, with its fields
rust-anything explore <crate> --dot states.dot   # the state graph for Graphviz
```

`record` prints a line per class (`Lru: 37 states, 370 transitions, reached by up to 2 calls; 1143 scenarios take every transition and check the state each one reaches`), and `gate` and the `report` card repeat it. `explore.json` in the crate chooses the constructor and call arguments, fields to leave out of a state, and bounds per class:

```json
{ "Lru": { "ctor": [[2]], "calls": { "get": [["a"], ["b"]] }, "ignore": ["hits"], "states": 200 } }
```

The idea, the breadth-first search over every reachable state with a fingerprint per state and the shortest trace to each, comes from model checkers such as [everystate](https://github.com/mattzcarey/everystate) (a TLA+ checker in Rust). Here the original class is the spec.

## Markers in cases.jsonl

JSON cannot express `undefined`, NaN, Infinity, -0 or lone surrogates. Structured values carry markers that the generated `index.cjs` translates, with helpers in the crate's `js.rs`:

| Marker | Means |
| --- | --- |
| `{"$undefined": true}` | JavaScript `undefined` |
| `{"$num": "NaN"}` | a number JSON cannot hold (`NaN`, `Infinity`, `-0`) |
| `{"$utf16": [...]}` | a string given as UTF-16 code units, for lone surrogates |

`rust-anything cases <crate>` summarizes a recording without scripting over `cases.jsonl`: per function or class, the cases, the share that threw and the errors thrown most, with a warning for a function that throws on more than a third of at least 5 cases. `--stats` adds the kinds of value each argument took (string, integer, float, boolean, null, array and its item kinds, object, or a marker such as `$utf16`, `$bigint`, `$date`), the kinds of result, the error classes and where markers appear. `--json` prints the same as JSON, with the raw counts (`cases`, `threw`) and no share: divide `threw` by `cases`. Each function also counts its cases by source (`from: generated 120, tests 34`, `sources` in JSON).

`cases --minimize` lists the cases that add nothing new: exact duplicates of another line, and generated cases whose argument shapes (sign, size, text kind, list order, object keys) and outcome another case already has. Cases from tests, inputs files, fuzz finds and journals stay, and so does any case `known-diffs.jsonl` names. It writes nothing; `cases --minimize --write` drops them and updates `recorded-from.json`, so `diff` and `gate` still trust the recording. If the original keeps state between calls, record again instead.

C inputs outside a function's contract can crash the original. The C driver runs each case in a forked child and records `crash: SIGSEGV`; `diff` accepts any port behavior there, since C's is undefined.

## One run per case

`record` runs the original once per case and saves the value it got. A result that changes on every run (the clock, random numbers) is saved as it came out, and no port can match it: record with `record --pin-clock` (TS/JS with the napi bridge, and Python), which fixes the time and the random numbers during record, diff and gate, or pass the time and the seed in as parameters. Running each case twice and turning what differs into wildcards is what `app record` does for a whole app: see [Record and replay](/docs/whole-apps/record-replay).

## The recording remembers its original

`record` saves a fingerprint of the unit's files (`recorded-from.json`). When the original changes later, `diff` reports a stale recording (and exits 1, even when every case matches) and `gate` fails until you record again, instead of passing against what the original used to do. See [Diff](/docs/concepts/diff#stale-recordings).

## TypeScript specifics

`record` runs TS sources as they are: a Node resolve hook follows bundler-style imports (`./errors` to `./errors.ts`), `--resolve-from` supplies npm packages when the repo has none installed, and TS that needs transforming (enums, parameter properties) is retried with `--experimental-transform-types`. TS that cannot run directly in Node can be recorded from built output with `--module dist/x.mjs`, or with `--node-arg=--import=tsx`.

## Numeric code

For code where floats rarely match bit for bit, record with `--float-tolerance`. See [Float tolerance](/docs/concepts/float-tolerance).

## Error messages

A recorded error is matched on its class: a port that throws the same class with other text passes. Where the message is part of the contract (callers show it or test it), record with `--messages`:

```sh
rust-anything record <crate> --messages
```

It is saved with the crate, and `diff` and `gate` then compare the message too: the text after `TypeName: ` in the port's `Err("TypeName: message")`, which is the message the caller sees. `--no-messages` goes back to the class alone. Without the flag, a recording that holds errors makes `diff` and `gate` say `error messages not compared: N recorded errors checked by class only`. Go, C and Swift compare an error's text always.
