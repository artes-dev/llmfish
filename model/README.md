# Compact command predictor

The default llmfish build embeds sixteen inference files. Together they
occupy 3,091,842 bytes, below the 10,000,000-byte limit. The comparison
GGUF occupies 105,494,112 bytes. These are model bytes on disk. The default
release executable on this machine is 4,713,640 bytes including the model.
In-memory indexes, the Fish process and build directories are separate.

| File | Purpose |
| --- | --- |
| `syntax.bin` | 24,054 sorted commands and prefixes, sharing leading bytes with the preceding entry, with log-scaled counts |
| `transitions.tsv` | Probabilities of command pairs from simulated sessions |
| `patterns.tsv` | Command templates with slots for files and directories |
| `packages.tsv` | Observed command and import names paired with package names |
| `teacher.tsv` | 284 command pairs weighted by v5 predictions |
| `endings.tsv` | 24 common partial file extensions and their v5 continuations |
| `fragments.tsv` | 26,450 command-specific and shared word counts |
| `generator.bin` | 375,844-byte quantized character network, biases and scales |
| `ranker.bin` | Initial score and 80 regression trees with quantized leaves |
| `context.bin` | 209,104-byte quantized network for next character, remaining length and copy source |
| `utility.bin` | Initial score and 120 trees comparing whole candidates |
| `lexemes.tsv` | 55,485 word counts by program, preceding argument or shared vocabulary |
| `routes.tsv` | 116 counts for common command sequences and their prior frequencies |
| `subwords.tsv` | 40,545 continuations of partial words, options and paths |
| `subjects.tsv` | 111 position-specific counts of words from simulated commit messages |
| `source.bin` | 4,933 bytes of regression trees scoring typed context matches |

## Prediction

A binary search finds matching syntax. The worker combines the strongest
matches with recent commands, names in the working directory and words from
the visible screen. Context rules can reuse an argument across different
commands or bind a filename to a slot. The first scorer uses 29 numeric features
including lexical support, history recency, file type, ambiguity, project
markers and exit status. Its score estimates utility. Different thresholds
apply to grounded matches (0.175), switches and strong supporting context
(0.21), ordinary text (0.265), ambiguous short words (0.32), and apparently
complete commands (0.42). These scores are not calibrated probabilities.

If no ranked candidate qualifies, a word lookup and an autoregressive
character generator can supply new text. For an existing program the
worker checks command-specific fragments, shared word stems and the
network's next-character probabilities. It requires stronger evidence
for short prefixes. It rejects hidden-path guesses and skips generation
for sensitive or high-consequence command classes. The network can be
interrupted between characters and generates at most 32. This first
stage supplies a candidate for the final decision.

The [contextual decoder](../src/compact/sequence.rs) keeps up to three
continuations by cumulative log probability for at most 36 steps. A step
can produce a printable character, cross a word boundary, or copy a whole
matching operand. The copy probability is divided among matching values
from that source. Entering another command or adding arbitrary flags from
screen text is disallowed. A [binding pass](../src/compact/bindings.rs)
transforms arguments such as a remote branch into a local name, or a
previous listing into a path. A unique contextual binding can bypass
statistical ranking. A unique long history match still takes priority.

The second scorer compares the other candidates using model confidence,
predicted length, source ambiguity, lexical support and context. A score
below −0.15 abstains. Existing high-confidence candidates receive a score
floor of zero unless both stop estimates are high. A shorter version of
the same candidate incurs a 0.4 penalty. These are utility scores.
Suggestions can still be wrong and never run automatically.

A separate [collector](../src/collector.rs) prepares metadata on a
background thread. It sends prompt-specific snapshots to the predictor,
which discards outdated results. No disk or subprocess lookup is needed
to rank a prefix. Recent unique history matches still have priority.
The [additional scorer](../src/sources/mod.rs) considers matches only in
appropriate argument positions, such as an npm script after `npm run`.
It checks source type, prefix and suffix lengths, ambiguity, history age
and other context. It requires a score of at least 0.60 and a lead of
at least 0.12 over another candidate. Otherwise the regular decoder can
still answer. A busy history index is skipped. See the [data sources and
limits](../README.md#context-and-privacy) for the launch settings.

The optional [local preferences](../README.md#local-personalization) run
before the shared models. They use at most 512 recent eligible observations
from successful opted-in commands. After two matches in one directory the
worker counts each observation once, adding 4 for a match on the
previous command or 16 for a match on both previous commands. Recency
breaks ties. Old observations with a single predecessor remain readable.
Offline replays never load a user's preferences. The workflow probes use
synthetic observations in memory.

## Training

### Candidate ranker

The first stage retains the previous compact ranker and static tables. It uses
**sequence-level distillation** from the pinned
[terllm v5 Q4_K_M](https://huggingface.co/partum/terllm/tree/d80936a6cea7539fe6915b6e8ff30b8a07c0756c/v5)
model. The simulator release numbers below refer to data generation software.

1. [Generate training prefixes](../tools/train.py) from the training
   templates, public command syntax and synthetic copy cases. No personal
   history or test templates go into this step.
2. [Query v5 locally](../tools/teacher.py) on every sampled simulator prefix
   and a deterministic one-in-twelve sample of the auxiliary inputs. The
   teacher receives only typed text and context. It uses the plugin's prompt,
   greedy decoder and safety checks with both history shortcuts disabled.
   Of 19,586 distinct inputs, 17,314 yielded text and 2,272 yielded silence
   after filtering. Repeated inputs reuse the same label.
3. Count the teacher's continuations within the known syntax vocabulary
   after each previous command. Keep pairs seen at least three times with
   a positive rounded score. Learn common file endings from the teacher
   when at least 12 examples support one continuation with at least 85%
   of the votes. The endings table stores no filename stems.
4. Use the Rust candidate generator for fitting and runtime. Score each
   candidate as 1 for the entire suffix, 0.6 for a useful prefix or 0
   otherwise. For a labeled input, blend 65% of the known-target score
   with 35% of the teacher score. Silence scores every candidate zero on
   the teacher side. Other examples use the known target alone. Divide
   sample weights by the square root of the candidate count and multiply
   by 1.6 for labeled inputs. Fit 80 depth-five regression trees and
   quantize their leaves in units of 0.0001.

The fit used 76,768 prefixes and 348,954 candidates. Of the 19,959 labeled
prefixes including duplicates, 11,700 had an exact nonempty teacher
completion in the candidate set. The scorer can also learn from partial
matches. Its candidate vocabulary limits how closely it can reproduce v5.

### Character generation and word fragments

[Generator training](../tools/generator.py) expands English common and
Linux tldr examples with option variants and placeholder substitutions.
It adds training-only simulated workflows, synthetic path and argument
reuse, and weighted everyday commands. All sources are public or synthetic.
Across 164,448 command instances (114,983 distinct commands), the model
trains on 3,803,226 next-character targets including end-of-line stops.
There are 1,327,107 distinct typed strings. Repeated prefixes can have
different context or targets. [Word counts](../tools/fragments.py) use
distinct command lines from the same corpus.

The generator embeds the last 16 characters and four hashed inputs covering
the program name, previous command and failure status, current word stem
and preceding word. Two hidden layers with 256 and 128 units predict the
95 printable ASCII characters and a stop class. Character generation
combines these signals without the cost of running v5 at each keystroke.

For 24,000 simulator inputs and 8,000 public syntax inputs, the v5 decoder
computes a softmax over the full vocabulary. It adds up the probabilities
of tokens starting with the same printable ASCII byte and assigns other
tokens to stop. The resulting 96 probabilities supervise the student on
alternatives, including inputs where the normal decoder would abstain.
The first eight epochs train on the next characters of known completions.
The last six use 80% known-target cross-entropy and 20% cross-entropy
against the v5 probabilities. The export quantizes each matrix to signed
8-bit weights with a separate scale and stores float biases. Rust unpacks
them once at load time. Model file size excludes resident memory.

### Context, copying and stopping

[Workflow generation](../tools/workflows.py) combines expanded public
examples, the simulator training split and 22,500 sets of synthetic
project workflows. The examples include multi-operand paths, package and
command failures, version control, services, retries and unrelated recent
commands. The corpus has **890,052 command instances** and **20,932,115
prefix positions**, including 890,052 stops and 8,780,069 copy targets.
Repetition is intentional. These counts include repeated text with
different inputs and targets. No personal shell history is used.

[Hard-example selection](../tools/distill.py) runs the previous compact
predictor on two random cuts. A command qualifies when at least one
prediction fails to finish it. The sample contains 17,000 commands from
the context-free pool and 11,500 simulator records. The pinned v5 GGUF
provides **771,457 soft labels**, including 28,500 stops. These are
teacher-forced prefix positions from 28,500 traces. The teacher receives
the base context followed by the command in a causal pass. It omits
prefix-dependent history and filesystem hints during tracing. At token
boundaries we marginalize the next-token distribution over the first
byte. Within a token we condition on the bytes already consumed from that
piece. This approximation can differ from retokenizing every prefix.

The [shared encoder](../src/compact/signals.rs) builds 32 indices for
the recent 16 bytes, program, prior word, three recent command heads,
current directory name, failure state, file types, screen cue, project
marker and six source-match counts. The sources are files, directories,
the last command's operands, older operands, visible words and derived
values. [Training](../tools/context_train.py) embeds each index in eight
dimensions and applies hidden layers of 160 and 128 units. The three
heads predict 96 next-character classes, eight remaining-length buckets
and seven copy classes including no copy. Loss weights are 1, 0.32 and
0.45 with an additional 0.14 for v5 distribution matching on hard cases.
The optimizer sees the entire corpus once, then seven samples of six
million rows, mixing 2,048 hard cases into each 8,192-row batch. The
export uses signed 8-bit weights with float scales and biases.

[Word counts](../tools/phrases.py), [partial spellings](../tools/subwords.py)
and [subject vocabulary](../tools/subjects.py) provide further candidates.
[Utility training](../tools/choice.py) uses the same Rust search as
inference. It includes masked program names for unfamiliar CLI syntax
and completed lines for negative examples. On 191,246 prefix cases it
scores 620,343 candidates, of which 149,255 match at least part of the
intended suffix. Exact answers earn 1.0, partial answers 0.47, plus up
to 0.34 for the fraction of remaining typing saved after acceptance.
A wrong suggestion earns −0.85 and an extension on a finished line
earns −1.5. Each case's candidate weights scale by the inverse square
root of its candidate count.

### Additional context scorer

[Training](../tools/source_train.py) generates 30,400 synthetic prefixes
across 19 kinds of evidence, including distractors, ambiguous prefixes
and finished lines. Rust exports the 12 features it uses at inference
for 36,674 eligible candidates. A regression forest of 48 depth-four
trees learns to predict an exact suffix match. Its training labels are
synthetic, independent of the v5 distillation corpus. The shared decoder
and its v5 supervision are unchanged.

### Reproduction

Run the following from the checkout in a Python 3.14 virtual environment
with the [GGUF prerequisites](../README.md#optional-terllm-backend).
The CPU trainer was tested with PyTorch 2.15.0. The first run downloads
pinned inputs, checks their SHA-256 hashes and imports the upstream Python
simulator. Generated commands are never executed. Start from the shipped model files because the Rust example
embeds them during compilation. The scripts replace the model files.
To retrain only the contextual stages, keep the first-stage files and
start at `tools/workflows.py` after setting up the environment and v5.
Allow several GB for intermediate files and additional RAM for training.

```sh
python3 -m pip install -r tools/requirements.txt
python3 -m pip install torch --index-url https://download.pytorch.org/whl/cpu
./setup.sh --terllm
python3 tools/train.py
python3 tools/fragments.py
python3 tools/generator.py
python3 tools/workflows.py
python3 tools/distill.py
python3 tools/context_train.py
python3 tools/phrases.py
python3 tools/subwords.py
python3 tools/subjects.py
python3 tools/choice.py
python3 tools/source_train.py
./setup.sh
cargo test --release --locked
```

The standard installation requires none of the Python tooling. The
[training script](../tools/train.py) fixes the random seeds. The installer,
trainer and comparison script check the [same checksum](teacher.sha256).
The teacher outputs are cached under `.cache/teacher/` and `.cache/traces/` by model digest,
decoder sources and serialized inputs. Toolchain and library versions can
affect predictions and fitted trees.

## Evaluation

Use the prebuilt model files to run the comparison. Replay needs Python
3.12 or later, PyYAML, and the [optional build prerequisites](../README.md#optional-terllm-backend).
The command below also runs the real Fish integration tests, which need
pexpect. The final setup command restores the smaller release build.

```sh
./setup.sh --terllm
PYTHONPATH=tools python3 tests/distillation.py
python3 tools/benchmark.py --compare --seed 47471
TEST_TERLLM=1 python3 tests/interactive.py
TEST_TERLLM=fallback python3 tests/interactive.py
./setup.sh
python3 tests/interactive.py
```

Use `python3 tools/benchmark.py` for compact-only replay, `--dev` for
development templates, and `--seed` to resample names, cuts and copy probes.
Pass `--previous /path/to/replay` to include a saved earlier compact build.
The comparison here used a snapshot of the 1,077,552-byte v5-trained
compact build with the first character network and adaptive thresholds.
The [driver](../tools/benchmark.py) sends each prefix and its context to
the [Rust replay executable](../examples/replay.rs). It withholds the
untyped suffix. All engines use the same filtering, history shortcut and
directory snapshot. Each prefix is evaluated independently. This isolates
generation from the display's reuse of an already visible suggestion.

Template IDs are partitioned by a hash into training (70% of buckets),
development (10%) and test (20%). Seeds within a template stay together.
The test cases include successful simulated targets, 600 public cheat-sheet
commands without context, and 80 synthetic probes each for files, screen
and repeats. The latter use random names with distractors. A further 240
complete lines test abstention separately. Each simulator class is capped
at 150 distinct target lines. The synthetic natural-language category
(`t2c`) supplies only the shell prefix and context, as in the plugin.

We examined earlier replay summaries and used development workflows and
separate tldr platforms to adjust confidence thresholds. An extra seed
changes names and prefix positions after calibration. The replays reuse
the same sources. Syntax overlaps with training, and the simulator is
related to terllm's own training corpus. These figures do not predict any
particular user's acceptance rate.

### Additional context evaluation

Run `python3 tools/source_bench.py` for the [paired report](source-benchmark.txt)
and `python3 tests/context_pty.py` after `./setup.sh` for interactive tests.
The replay compares the same compact model with and without the additional
evidence. Both receive the original recent history, visible text and file
listing. The baseline workflow profile uses one predecessor. No target
suffix is passed to the predictor. Replay timings include ranking and
generation but exclude context collection. For finished lines, an exact
result means the predictor stayed silent.

| Targeted synthetic group, 200 each | Exact before | Exact after | Wrong before | Wrong after |
| --- | ---: | ---: | ---: | ---: |
| Older commands | 0 | 140 | 11 | 23 |
| Project scripts | 0 | 140 | 106 | 46 |
| Git branches | 0 | 140 | 103 | 44 |
| Compiler diagnostics | 0 | 140 | 110 | 46 |
| Nested paths | 0 | 140 | 54 | 30 |
| Two-command workflows | 60 | 140 | 140 | 60 |

These probes measure specific capabilities. For the first five groups
the same synthetic design gives 70% unique correct evidence, 10%
ambiguous correct evidence and 20% missing targets. The workflow generator
makes two predecessors favor the target in 70% of cases. The combined
change from 60 to 840 exact matches across 1,200 probes depends heavily
on those choices. Each group tests one narrow use case. These numbers
cannot estimate an everyday acceptance rate.

On the original 4,110 incomplete commands, each configuration offered
2,833 suggestions including 2,416 useful prefixes and 1,657 full matches.
Both stayed silent on 704 of 720 complete lines. These inputs lack deep
history, manifests, Git state, nested listings and profile observations.
The extra terminal parser alone made no aggregate difference.

We used a 64-entry history stress test to refine when older commands
should defer to local files or incomplete subcommands. Both versions
made 234 wrong suggestions on the 1,590 noise cases after this change.
With a known repeat at position 32, full matches increased from 0 to
127 of 240. A separate run on 1,583 simulated workflows with unrelated
1,000-command histories produced 756 full matches and 275 mistakes,
compared with 754 full matches and 273 mistakes using only the newest
20. Both stayed silent on 687 of 720 finished commands. Adding history
can introduce incorrect suggestions even after filtering.

### Fish timing with additional context

On this Linux machine with Fish 4.9.3, tests used a temporary home and a
local Git repository with a manifest, a modified file, a nested directory
and 10,000 synthetic history entries. Each group contains 100 trials from
prefix input through the expected visible suggestion in a pseudo-terminal.

| Warm compact task with the 10,000-entry limit | Median | p95 |
| --- | ---: | ---: |
| Common commands | 1.46 ms | 2.19 ms |
| Older history, script, branch and nested path | 1.38 ms | 2.02 ms |
| Generated continuations | 1.42 ms | 2.15 ms |

The standard interactive suite in a smaller fixture measured 1.26 ms
median and 2.18 ms p95 for common commands versus 1.10 ms and 1.73 ms
before adding these sources. Continuing through visible text took 0.33 ms
median and 0.49 ms p95 versus 0.32 ms and 0.37 ms. These are separate
runs subject to scheduling variation. They exclude monitor refresh.

Fish sends the older history records at startup. With the same
10,000-entry history file and interleaved launches, median time to the
first prompt was 28.39 ms with a 20-entry limit, 32.59 ms at the
1,000-entry default and 39.30 ms at 10,000 (12 launches per limit).
The prompt can appear before every source is ready. A slow filesystem
or a large repository can delay the first suggestion using those names.
These timings do not bound startup or latency on another system.

### Earlier comparison with terllm v5

The following results and Fish timings predate the additional context
sources. The compact accuracy counts were rechecked above.

Release build on a Ryzen AI Max+ 395, Linux x86-64, Fish 4.9.3. The
first table pools 4,110 incomplete commands from seeds
[47471](benchmark.txt), [94823](benchmark-second.txt) and
[108577](benchmark-third.txt). Each command is scored at one prefix.
The same task families recur across seeds.

| Model | Coverage | Precision | Full completion | Useful | Wrong |
| --- | ---: | ---: | ---: | ---: | ---: |
| terllm v5 | 81.5% | 66.7% | 44.3% | 2,233 | 1,117 |
| Previous compact | 66.2% | 86.6% | 39.5% | 2,358 | 364 |
| New compact | 68.9% | 85.3% | 40.3% | 2,416 | 417 |
| Compact with v5 fallback | 87.9% | 75.2% | 44.5% | 2,715 | 897 |

The new compact model produced 58 additional useful suggestions,
including 35 additional exact matches, and 53 additional incorrect suggestions relative to the previous compact
build. It met the 85% pooled precision target. It fell short of the
85–90% coverage and 50–55% full-completion targets. The public commands
without context are particularly challenging. For seed 47471, they
account for 600 of 1,375 incomplete lines.

The [fresh sample](benchmark-fresh.txt) uses seed 731891 selected after
calibration and contains 1,365 incomplete commands from the same sources.

| Model | Coverage | Precision | Full completion | Useful | Wrong |
| --- | ---: | ---: | ---: | ---: | ---: |
| terllm v5 | 82.1% | 64.6% | 43.1% | 723 | 397 |
| Previous compact | 65.3% | 86.5% | 39.9% | 771 | 120 |
| New compact | 67.9% | 85.0% | 40.9% | 788 | 139 |
| Compact with v5 fallback | 88.4% | 73.6% | 44.5% | 888 | 318 |

Coverage counts nonempty suggestions, including mistakes. Precision
counts a suggestion as useful if the intended remainder starts with it.
Full completion requires the entire remainder and counts abstentions as
misses. Estimated savings subtract one acceptance key and divide by all
remaining characters. A one-character match saves no typing. These
measures assume perfect acceptance decisions.

For seed 47471, the [detailed report](benchmark.txt) includes 240
additional complete lines for measuring abstention.

| Measure | terllm v5 | Previous compact | New compact | Compact with v5 fallback |
| --- | ---: | ---: | ---: | ---: |
| Embedded tables and required weights | 105.49 MB | 1.08 MB | 3.09 MB | 108.58 MB |
| Suggestions offered | 1114 | 898 | 936 | 1194 |
| Estimated remaining keystrokes saved | 33.8% | 31.0% | 31.6% | 35.3% |
| Stayed silent on 240 complete lines | 97.1% | 98.3% | 99.2% | 96.2% |
| Median when offering text | 14249.71 µs | 3.41 µs | 47.32 µs | 122.35 µs |
| p95 when offering text | 41532.60 µs | 24.88 µs | 192.28 µs | 28699.69 µs |

Timings above measure one Rust prediction call including the history
shortcut, excluding loading, directory enumeration and terminal rendering.
The v5-only path prepares context at the prompt. Fallback defers this work
until a miss. The engines offer suggestions on different subsets. Replay
was restricted to six CPU cores. Some runs overlapped other checks.
The contextual search increases CPU time over the previous compact model.
The optional fallback requires both models and exceeds the 10 MB limit.

### Fish latency

A separate run after replay used the default CPU scheduling. Each mode
completed `git st` and `cargo bu` 50 times each in Fish with a temporary
home. Matching next keys reuse the displayed text.

| Fish timing, 100 trials per mode | terllm v5 | New compact | Compact with v5 fallback |
| --- | ---: | ---: | ---: |
| Median prefix to visible suggestion | 12.85 ms | 1.10 ms | 5.03 ms |
| p95 prefix to visible suggestion | 14.59 ms | 1.70 ms | 6.28 ms |
| Median matching next key to visible remainder | 0.54 ms | 0.32 ms | 0.38 ms |

The generated completions for `head -n 5 n` and `cat /e` took
**1.45 ms median** and **2.21 ms p95** over 100 compact trials with
history and screen disabled. These four warm prefixes exclude startup
and monitor refresh. Results may vary by machine and workload. Fish's
automatic quote pairing can suppress suggestions inside a quoted string.
No accuracy benefit from personalization is assumed.

## Data and attribution

- [tldr-pages team and contributors](https://github.com/tldr-pages/tldr/tree/499daeff16eb29b22b5c9ac4780af10bc7724ab2),
  [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The training
  scripts extract syntax and flag variants from English common and Linux
  examples, substitute or remove placeholders and estimate word and
  subword counts from the examples and their English descriptions.
  [Hand-authored priors](priors.txt) adjust the frequencies of everyday tools.
- [terllm v0.3.0](https://github.com/partum55/terllm/tree/f3ef93b98bf8fb7aaab920c95f5a5f1d130fb62f)
  and [v0.4.0 error fixtures](https://github.com/partum55/terllm/blob/192ba99ebea75aef95f7100288e6bf9d97f11155/data/harvest/errors.json),
  by Nazar Mykhailyshchuk, [MIT](TERLLM-LICENSE). We generate sessions,
  extract recurring syntax, slots, package mappings and transitions, and
  fit the ranker on candidate features.
- [cheat/cheatsheets](https://github.com/cheat/cheatsheets/tree/36bdb99dcfadde210503d8c2dcf94b34ee950e1d),
  [CC0](https://github.com/cheat/cheatsheets/blob/36bdb99dcfadde210503d8c2dcf94b34ee950e1d/.github/LICENSE.txt).
  Used only for evaluation. The parser selects simple single-line commands
  beginning with the sheet name and excluding shell operators and placeholders.
- [terllm v5 Q4_K_M](https://huggingface.co/partum/terllm/tree/d80936a6cea7539fe6915b6e8ff30b8a07c0756c/v5)
  from partum supplies predictions for training, the reference backend and
  optional fallback. The compact model contains no GGUF weights.
