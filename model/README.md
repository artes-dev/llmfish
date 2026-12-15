# Compact command predictor

llmfish embeds sixteen compact inference files. Together they occupy
3,091,842 bytes, below the 10,000,000-byte compact model limit. The
default setup also downloads a 105,494,112-byte GGUF for smart fallback.
The combined weights occupy 108,585,954 bytes. Use `./setup.sh --compact`
for the smaller build without llama.cpp or the GGUF download. Its release
executable on this machine is 4,763,752 bytes including the embedded
model. In-memory indexes, Fish and build directories are separate.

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

The [last-resort history search](../src/full_history.rs) is separate from
the trained scorers. It runs only after all active prediction backends
have abstained and pending context lookups have finished. The first miss
outside the recent window can start a Fish history export on a separate
thread. A 5 ms delay on that thread filters transient edits before a cold
import. Fish returns NUL-delimited commands in chronological order.
The worker filters them and builds a compressed prefix tree. Each node
remembers its newest eligible command, so a warm lookup follows the typed
prefix without scanning the history. An edited line or changed prompt
invalidates late results. A numeric history limit disables this step.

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
with the [GGUF prerequisites](../README.md#install-on-linux).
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
./setup.sh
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
3.12 or later, PyYAML, and the [default build prerequisites](../README.md#install-on-linux).
The command below also runs the real Fish integration tests, which need
pexpect. The last test disables v5 for that session.

```sh
./setup.sh
PYTHONPATH=tools python3 tests/distillation.py
python3 tools/benchmark.py --compare --seed 47471
TEST_TERLLM=1 python3 tests/interactive.py
TEST_TERLLM=default python3 tests/interactive.py
TEST_TERLLM=compact python3 tests/interactive.py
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

### Compact with terllm v5 fallback

The [fallback policy](../src/fallback.rs) keeps every compact hit. On a
miss, it checks the compact model's stop and remaining-length estimates
before processing the v5 prompt. If the worker does call v5, it
checks the first proposed token against compact next-character support.
An alternative token needs at least 8% of the v5 probability mass and
65% compact support for its first byte. A shared leading space cannot
qualify an alternative. Both choices use the same set of v5 logits.

The decoder gives more weight to v5 after a failed command or when the
program, project marker or partial word matches local context. Otherwise
it checks uncertain continuations against the compact model again and
requires higher confidence to start another argument. A rejected token
ends generation. The usual suffix safety checks and history fallback
still apply. This uses no extra weights. Standalone v5 and teacher
generation retain the original greedy decoder with a 35% token threshold.

The [paired replay](fallback-benchmark.txt) on a Ryzen AI Max+ 395 compares
the old serial policy (ask v5 on every compact miss) with selective
fallback. The four original seeds cover 5,480 incomplete lines and 960
complete lines. We examined these results during development and reserved
seed 9283471 for a separate check after choosing thresholds. That seed
resamples the same task families. The driver alternates engine order
across samples. No personal history or preference data was used. To
reproduce on Linux, run these commands from the checkout with the
evaluation prerequisites above.

```sh
./setup.sh
python3 tools/fallback_bench.py
python3 tests/fallback_pty.py
```

On the original four seeds, the old serial baseline reproduced every
suggestion and abstention from the prior run. Each row below covers
all 5,480 incomplete commands.

| Engine | Coverage | Precision | Full match | Useful | Wrong | Median | p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Compact | 69.05% | 85.25% | 40.09% | 3,226 | 558 | 0.050 ms | 0.182 ms |
| v5 | 81.51% | 66.55% | 44.09% | 2,973 | 1,494 | 12.481 ms | 35.098 ms |
| Serial fallback | 87.74% | 75.27% | 44.14% | 3,619 | 1,189 | 0.152 ms | 25.654 ms |
| Selective fallback | 85.04% | 79.16% | 44.09% | 3,689 | 971 | 0.142 ms | 22.232 ms |

Times cover Rust prediction calls including abstentions. Standalone v5
prepares the base prompt outside the timed call. Both fallback policies
defer that work until a miss. Replay excludes model loading, live context
collection, the full-history search and terminal rendering.

Selective fallback kept all 3,784 compact hits and skipped v5 on 40 of
the 1,696 remaining requests. Most of the change comes from the text
the decoder chooses to show after starting v5.

| On compact misses | Serial | Selective |
| --- | ---: | ---: |
| Suggestions | 1,024 | 876 |
| Useful prefixes | 393 | 463 |
| Incorrect suggestions | 631 | 413 |
| Precision | 38.38% | 52.85% |
| Full matches | 222 | 219 |
| Useful suggestions saving at least one key | 301 | 319 |
| Estimated total keystrokes saved | 1,981 | 1,951 |
| Median / p95 | 10.09 / 42.33 ms | 7.90 / 39.64 ms |

A one-character match counts as useful but takes one key to accept.
The new policy gave more correct suggestions, often shorter ones. The
two policies saved nearly the same fraction of remaining keystrokes
(35.25% serial, 35.20% selective). Each assumes perfect acceptance.
Selective fallback and v5 each had 2,416 full matches. On the 2,120
simulated workflows alone, v5 still led 65.09% to 56.42% on full matches.
A compact partial hit can prevent v5 from offering a better answer.

On the 960 already complete lines, selective fallback skipped 479 v5
calls after compact misses. It offered 38 unwanted extensions, compared
with 58 for serial fallback, 42 for v5 alone and 24 for compact alone.

On the fresh sample of 1,370 incomplete lines, precision for the extra
suggestions rose from 41.80% to 54.55%. Selective fallback added 120
useful suggestions and 100 incorrect ones, compared with 107 useful and
149 incorrect for serial fallback. Overall coverage was 86.28% selective,
88.91% serial and 81.82% v5. Full matches numbered 594, 596 and 583
respectively. These synthetic results measure agreement with recorded
commands. They cannot establish how often a user would accept suggestions.

#### Visible latency in Fish

Fish can emit several edits for one burst of input. If v5 starts on an
intermediate prefix, the next compact prediction can wait for the current
decode batch. The interactive hybrid now waits 400 microseconds after
a compact miss, checking for canceled edits before starting v5.
`LLMFISH_FALLBACK_DELAY_US=0` restores immediate fallback. The Rust
replay above evaluates isolated prefixes without this interactive delay.

| Mode | Common prefix, median / p95 | v5-only prefix, median / p95 | New key echoed, p95 | Warm RSS |
| --- | ---: | ---: | ---: | ---: |
| Compact | 1.35 / 2.10 ms | No prediction | 0.39 ms | 19.1 MiB |
| v5 | 12.94 / 15.19 ms | 14.59 / 16.95 ms | 0.40 ms | 160.3 MiB |
| Serial fallback with 400 µs wait | 1.36 / 1.94 ms | 13.49 / 16.01 ms | 0.39 ms | 172.4 MiB |
| Selective fallback, immediate | 4.81 / 6.28 ms | 14.63 / 18.15 ms | 0.40 ms | 172.2 MiB |
| Selective fallback with 400 µs wait | 1.40 / 2.06 ms | 12.37 / 15.51 ms | 0.37 ms | 172.5 MiB |

The [interactive benchmark](../tests/fallback_pty.py) used Fish 4.9.3
with a temporary home and disabled screen and history input. Each timing
uses 100 trials over two sessions in opposite mode order. Common prefixes
were `git st` and `cargo bu`. The other four were verified compact misses
where both policies and v5 produced the same text. Each prefix was sent
as a burst and measured through visible pseudo-terminal output. The echo
test sent another character 3 ms after a miss prefix and timed that
character appearing. RSS is the mean resident size of the llmfish process
after the trials, including mapped model pages and excluding Fish.

To include the serial policy in Fish, pass `--previous /path/to/llmfish`
to the interactive benchmark with a saved copy of the previous v5-enabled
build. The other modes use the current default build. These warm timings
depend on prefix, cache reuse and CPU scheduling.

### Full-history fallback timing

[Fish integration tests](../tests/history_pty.py) alternate the numeric
1,000-command limit with the default full fallback on the same 50,000
synthetic commands. Run `python3 tests/history_pty.py` after `./setup.sh`
and repeat with `TEST_TERLLM=compact` to disable v5. Timings in milliseconds
measure input to visible terminal output, including any v5 work before a
history lookup. The first lookup also includes opening and indexing the
history. It applies only to a miss that needs that history.

| Task | Trials per mode | Smart median | Smart p95 | Compact median | Compact p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| First full-history lookup | 4 | 113.66 | — | 73.02 | — |
| Warm full-history lookup | 100 | 6.11 | 7.63 | 1.28 | 4.44 |
| Common commands, numeric limit | 200 | 1.40 | 2.10 | 1.59 | 2.49 |
| Common commands, full fallback | 200 | 1.41 | 2.03 | 1.42 | 2.06 |
| Matching next key, numeric limit | 200 | 0.33 | 0.50 | 0.35 | 0.56 |
| Matching next key, full fallback | 200 | 0.33 | 0.48 | 0.33 | 0.54 |

Small differences vary between runs. Another test held the export open
until a new model suggestion appeared, then verified that the stale
result was discarded. In three separate runs on this fixture, the
llmfish process used an additional 6.49 MiB of resident memory after
indexing (median change in Linux `smaps_rollup` RSS). This excludes the
Fish processes. Memory cost depends on command length and shared prefixes.

The accuracy replays below measure the predictor with supplied context.
They do not load live history or measure the new fallback's accuracy.

### Additional context evaluation

Run `python3 tools/source_bench.py` for the [paired report](source-benchmark.txt)
and `TEST_TERLLM=compact python3 tests/context_pty.py` after `./setup.sh`
for compact-only interactive tests.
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

The following results and Fish timings predate smart fallback and the
additional context sources. The compact accuracy counts were rechecked above.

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
Fallback uses both models and exceeds the 10 MB compact model limit.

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
  smart fallback. The compact model contains no GGUF weights.
