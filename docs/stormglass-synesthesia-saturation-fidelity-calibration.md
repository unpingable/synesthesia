# Stormglass — synesthesia-saturation-fidelity-calibration

- Codename: Stormglass
- Canonical slug: `synesthesia-saturation-fidelity-calibration`
- Track: `synesthesia-observation-fidelity`
- Campaign: Stormglass / `synesthesia-saturation-fidelity-calibration`
- Result classification: **A. FIDELITY-REPAIR-JUSTIFIED**
- Branch: `stormglass/synesthesia-saturation-fidelity-calibration`

Campaign identity and result classification are independent: “Stormglass” names
this one campaign; classification A is the evidence-based outcome of this run.

## Custody paths and privilege boundary

### Process source

```text
unprivileged launcher process
  -> /proc/stat, /proc/meminfo, /proc/net/dev
  -> /proc/<pid>/stat and readable /proc/<pid>/io
  -> bounded ProcSample
  -> bounded ProcTracker
  -> NormalizedEvent v1
  -> bounded 2,048-event renderer ingress
  -> TemporalModel
  -> weather / waterfall / meter
```

Process mode needs no elevated privilege. It reads only the repository's
documented procfs files and the existence of
`/sys/class/net/<name>/device`. There is no daemon or capture helper.

### Scheduler source

```text
four scheduler tracepoints
  -> 1 MiB ephemeral BPF ring + per-CPU loss map
  -> separate synesthesia-scheduler-collector process
  -> at most 4,096 raw records per poll
  -> bounded 33 ms CPU/kind aggregation (2,048 buckets)
  -> fixed 64-byte SYNB pulses over a blocking stdout pipe
  -> launcher materializes NormalizedEvent v1
  -> bounded 2,048-event renderer ingress
  -> TemporalModel
  -> terminal renderer
```

The collector attaches `sched_switch`, `sched_wakeup`, `sched_wakeup_new`, and
`sched_migrate_task`. Attachment commonly requires BPF/perf privileges granted
externally. The helper owns all attachment code, but it inherits the launcher OS
credentials. With the documented `sudo synesthesia ...` invocation, the
renderer therefore also runs under those externally supplied credentials; the
process boundary is not credential separation. Synesthesia does not invoke
`sudo`, grant capabilities, change kernel policy, mount filesystems, or pin
links/maps. Stormglass adds no privilege and does not move attachment into the
renderer. Dropping the helper kills and waits for it; dropping Aya detaches
ephemeral links and maps.

## Current proc semantics

The footer now says `proc evt/s`, not merely `proc/s`, and `tracked`, not
`active`.

- `proc evt/s`: normalized semantic events received by the temporal model in
  its bounded one-second rate window. This includes proc and host events
  produced by proc mode; it is neither snapshots/second nor processes/second.
- `cpu`: rate of `proc.cpu` semantic events. One is emitted for a tracked
  process with a positive user+system tick delta in a sample. It is not CPU
  utilization, ticks/second, or a task-switch count.
- `io`: combined rate of `proc.io.read` and `proc.io.write` semantic
  events with positive byte deltas. It is not bytes/second or I/O operations.
- `start/exit`: rates of observed process identity births and departures.
  PID reuse is separated with process start ticks.
- `tracked`: current bounded tracker cardinality, up to 4,096 identities. It
  does not mean runnable processes.
- `unread`: cumulative unreadable/incomplete procfs observations: unreadable
  or malformed meminfo/net rows, failed directory entries, process-stat
  read/parse failures other than ENOENT, and process-I/O read/parse failures
  other than ENOENT. It is not backlog.
- `vanish`: cumulative ENOENT results while reading a discovered PID's
  `stat` or `io`; it represents procfs churn during a scan.
- `refused`: cumulative bounded source omissions: scan candidates beyond
  8,192, new identities beyond the 4,096 tracker bound, and normalized events
  beyond the 8,192-per-sample bound.
- `user`: cumulative nonblocking renderer-ingress refusals. This is the
  existing user-space delivery drop counter.

Host `/proc/stat` read/parse failure stops the source rather than incrementing
`unread`. Counter regressions produce zero deltas and increment internal reset
diagnostics; those diagnostics are not currently in the footer.

### Proc temporal honesty

Before Stormglass, the displayed `250ms` was only the configured sleep after a
scan. Scan work and scheduler starvation extended start-to-start cadence but
were undisclosed.

The loop is now anchored to monotonic target deadlines and reports:

```text
cad TARGET/OBSERVEDms maxMAX missN
```

- `TARGET`: requested interval.
- `OBSERVED`: latest sample-start to sample-start interval.
- `MAX`: longest sample-start gap in this session.
- `miss`: cumulative whole target opportunities between consecutive sample
  starts that were never sampled.

A late sample is one later snapshot. It does not reconstruct intermediate
machine states. `miss` is deliberately not included in `refused` or
`user`: an unscheduled snapshot is not a buffered event drop. CPU, I/O, and
network deltas cover the actual observed gap, so they can summarize change
across states that were never individually seen. A proc scan is also not an
atomic machine-wide snapshot; its timestamp is the scan-start monotonic time.

## Current scheduler and loss semantics

- `sched/s`: sum of raw semantic multiplicities carried by
  `synesthesia.event_count` over the bounded one-second rate window.
- `switch`: `sched_switch` multiplicity/second.
- `wake`: combined `sched_wakeup` and `sched_wakeup_new`
  multiplicity/second.
- `migrate`: `sched_migrate_task` multiplicity/second. The paired arrival
  pulse carries semantic count zero, so a migration is counted once.
- `cpu`: distinct stable CPU lanes present in retained scheduler activity,
  not the host's configured/online CPU count and not CPU utilization.
- `loss k/c/u`:
  - `k`: kernel sensor records not emitted. The current BPF counter increments
    on ring reservation failure and on tracepoint field-read failure followed
    by ring discard.
  - `c`: raw records refused because a new CPU/kind aggregate key would exceed
    2,048 buckets in the current 33 ms collector window. Existing keys continue
    accumulating.
  - `u`: normalized scheduler events refused by the launcher's nonblocking
    2,048-event renderer ingress.

All three are saturating cumulative session counters. Kernel loss lives in an
ephemeral per-CPU BPF array and is summed on each flush. Collector loss persists
across window flushes. Renderer-ingress loss persists for the launcher session.
The blocking scheduler pipe has no ordinary IPC-drop counter: write/protocol/EOF
failure stops the helper/source instead of silently discarding a pulse.
Malformed fixed records are fatal to the live helper stream, not folded into
`k/c/u`.

The Rust field and flight metadata retain the historical
`kernel_ring_drops` / `kernel_ring_loss` spelling for format compatibility;
for scheduler capture their authoritative meaning is the broader kernel sensor
emission failure described above. This limitation is documented rather than
silently relabeled as a ring-only fact.

A `sched_migrate_task` record establishes only task movement between CPUs.
Stormglass adds no VM, QEMU, affinity, guest-vCPU, or workload attribution.

## Where information can be lost or merged

Collection/delivery loss can occur at the kernel sensor (`k`), collector
bucket bound (`c`), or renderer ingress (`u`). Source/protocol failure is
loud and terminal rather than counted as a drop.

Without collection loss, representation is still finite:

- raw scheduler records with the same CPU/kind in 33 ms are intentionally
  aggregated, preserving multiplicity but not intra-window ordering or task
  identity sequence;
- TemporalModel retains at most 4,096 activities and 2,048 particles;
- terminal cells resolve collisions by retaining the strongest cell;
- glyph/color ramps quantize continuous intensity;
- the terminal's finite area can make dense structures overlap;
- user gain can still drive calibrated values to display saturation.

These are representation/retention limits, not collector loss.

## Demonstrated dynamic-range defect

At the crow witness distribution, a 33 ms, 12-CPU average bucket is
approximately:

- switches: `9,200 / 30.3 / 12 ~= 25` events, magnitude about 1,600;
- wakes: `4,800 / 30.3 / 12 ~= 13` events, magnitude about 2,500;
- migrations: commonly a one-event bucket, magnitude 2,048/1,536 per phase.

The former weather transform used
`log2(aggregate_magnitude + 1) / 12`. The corresponding fresh weights are
roughly 0.89 switch, 0.94 wake, and 0.92 migration. Thus materially different
raw rates converged to almost the same intensity, and a migration bucket could
be brighter than a switch bucket despite a much smaller total rate.

The overlay amplified the collapse: representative high-rate switch and wake
pulses created about five and six particles respectively, while every migration
pulse created at least seven. At continuously populated CPU/kind windows this
can demand many thousands of particles/second and hold the 2,048-particle ring
at capacity. That explains a near-solid field with zero `k/c/u` loss as a
representation defect, not evidence of collector failure.

The deterministic qualification generates 30 33 ms windows across 12 CPUs at
about 9,000 switches/s, 5,040 wakes/s, and 360 migrations/s, plus the inverse
switch/wake distribution. It requires more than 150 materially different cells
between those two 100x30 ASCII frames.

## Transform alternatives

- Fixed linear ceiling: rejected because a ceiling high enough for the crow
  witness makes ordinary rates insensitive, while a lower ceiling hard-clips.
- Existing aggregate-magnitude logarithm: rejected for scheduler weather
  because event classes have different per-event magnitude constants and
  therefore converge without preserving their absolute multiplicities.
- Per-frame maximum or percentile normalization: rejected because identical
  intensity would change meaning as the current mix changed.
- Adaptive gain: rejected because this repair does not need hidden state or a
  moving reference.
- Fixed square-root soft knee: selected. It is monotonic, deterministic,
  bounded, stateless, sensitive at low rates, and asymptotic at high rates.

For each scheduler event class independently, but with the same absolute
reference:

```text
weight = clamp(sqrt(rate / (rate + 8000/s)), 0.08, 0.98)
```

The fixed 8,000 events/s knee is disclosed as
`scale knee8k fixed`. It is not a per-class normalization: 360 migrations/s
remain lower intensity than 9,000 switches/s. Life decay and explicit user gain
are then applied as before.

## Event-channel repair

- Switch: remains the common neutral field medium and no longer also spawns
  particles.
- Wake: remains an inbound motion/impulse channel, receives an explicit
  `!`/Unicode impulse center, and spawns one or two bounded particles based on
  aggregate semantic count.
- Migrate: retains paired outbound/inbound CPU-lane pulses, receives explicit
  directional arrows, and spawns one particle per pulse rather than at least
  seven.

Particle brightness for scheduler categories uses the same fixed rate transform
as the field. Disabling particles still leaves the calibrated underlying field
unchanged. No normalized event category, eBPF capture behavior, wire protocol,
or replay format changed.

## Stress qualification and performance

Focused debug qualification:

```sh
cargo test --workspace --all-features stormglass -- --nocapture
cargo test --workspace --all-features proc_cadence -- --nocapture
cargo test --workspace --all-features \
  proc_fixture_snapshot_is_deterministic_with_compact_source_status -- --nocapture
```

Focused release qualification:

```sh
cargo test --release --workspace --all-features stormglass -- --nocapture
```

On this qualification host, the already-built release-focused command completed
four Stormglass tests in 0.03 s; the complete cargo invocation measured 0.30 s
wall, 0.13 s user, 0.06 s system, and 46,584 KiB maximum RSS. This is a bounded
test-harness measurement, not a crow live-capture benchmark.

The renderer still performs work proportional only to bounded retained activity
and particles. The chosen transform is O(1) per rendered scheduler activity.
At the 12-CPU continuously populated test shape, new scheduler particle demand
is bounded by zero per switch pulse, at most two per wake pulse, and one per
migration phase pulse—substantially below the prior approximate five, six, and
seven-or-more respectively. No dependency or allocation-bearing history was
added.


Qualification mapping:

| Required shape/boundary | Deterministic coverage |
| --- | --- |
| Low, medium, and extreme scheduler rate | `stormglass_fixed_scheduler_scale_is_monotonic_across_low_medium_and_extreme_rates` |
| About 10k–20k scheduler events/s | `stormglass_asymmetric_14k_scheduler_distributions_remain_materially_distinct` |
| High switch / low migration | `stormglass_switch_wake_and_migration_adversarial_shapes_keep_their_hierarchy` |
| High wake / modest switch | same adversarial-shapes test |
| Migration burst | same adversarial-shapes test |
| Two formerly convergent high-rate distributions | asymmetric-14k test, unchanged >150-cell distinction threshold |
| Delayed proc scheduling | `proc_cadence_distinguishes_late_observation_from_unsampled_intervals` |
| Proc opportunities never sampled | same cadence test; 900 ms gap at 250 ms target yields two missed opportunities |
| Proc jitter without invented loss | `proc_cadence_jitter_does_not_invent_missed_snapshots_or_source_drops` |
| Kernel and collector loss | `stormglass_kernel_and_collector_loss_accounting_stays_cumulative_and_unambiguous` |
| Renderer/user ingress loss | existing `bounded_buffer_drops_without_growing`, plus nonzero scheduler footer test |
| Deterministic replay | existing `fixed_timestamps_produce_deterministic_evolution` and scheduler fixture snapshot test |
| Malformed/unsupported records | existing scheduler kernel/wire exact-size, magic, version, and kind refusal tests; NDJSON skip/count tests |
| Terminal/ASCII safety | existing terminal lifecycle tests and `ascii_snapshot_is_strict_plain_ascii_without_escapes` |

Repository-native final gates and `git diff --check` are recorded in closeout.

## Remaining epistemic limitations

- This workspace cannot reproduce crow's exact scheduler starvation, terminal,
  kernel, or workload mix; no post-repair crow live retest is claimed.
- A finite terminal still merges collisions, and explicit gain can still
  saturate it. The scale disclosure makes the base mapping inspectable but does
  not promise invertibility from a screenshot.
- `MAX_ACTIVITY` and the one-second rate ring are bounded. The normal 12-CPU
  aggregate cardinality fits, but adversarially huge CPU/key cardinality can
  first trigger collector refusal and eventually retention eviction.
- Proc `max` is a session maximum, not a rolling recent maximum. Proc scans
  are sequential rather than atomic.
- The scheduler `k` counter combines ring reservation and probe field-read
  failure; it does not locate those two kernel sub-causes separately.
- Live eBPF support remains the existing qualified Linux x86_64/BTF boundary.
- Task migration remains task migration only; stronger attribution requires
  evidence not collected here.

## Result

**A. FIDELITY-REPAIR-JUSTIFIED.**

Demonstrated defects were insufficient proc cadence disclosure and scheduler
representation collapse caused by class-weighted aggregate magnitude plus a
saturating particle overlay. Demonstrated non-defects were continued operation
with zero measured source/collector/user loss, the unchanged helper-owned
capture-code boundary, fixed binary aggregation, preserved event-type identity, and bounded
memory. Stormglass repairs only the evidence-backed honesty and dynamic-range
surfaces.

## Post-repair crow live qualification — 2026-08-28

- Codename: Stormglass
- Canonical slug: `synesthesia-saturation-fidelity-calibration`
- Track: `synesthesia-observation-fidelity`
- Campaign result classification: **A. FIDELITY-REPAIR-JUSTIFIED**
- Live qualification state: **POST-REPAIR-CROW-LIVE-QUALIFIED**

This section is the bounded live receipt for the campaign. It is distinct from
the deterministic campaign qualification above and does not replace the campaign
result classification.

### Repository, host, and build custody

Custody was checked before the live work:

```text
repository  /data/git/synesthesia
branch      stormglass/synesthesia-saturation-fidelity-calibration
HEAD        bc8064092e63ad2843c84550cade64f60a8a68aa
remote      git@github-unpingable:unpingable/synesthesia.git
host        crow
kernel      6.5.0-44-generic
CPUs        12 logical CPUs
version     synesthesia 0.3.0
```

`git merge-base --is-ancestor
bc8064092e63ad2843c84550cade64f60a8a68aa HEAD` succeeded. The worktree was
clean before qualification. The release binaries were built from that exact
HEAD with:

```sh
cargo build --release --features ebpf --bins
```

The executable hashes were:

```text
f9fc45a60cc0e613adb2c81b3bd1516ea9deab70a443a0e90e496c4b9cf4d781  synesthesia
cc2c24dc4247ad7363c56b530c4a3a99e21715dc0bcf3242125a29cd56909fb3  synesthesia-scheduler-collector
```

`synesthesia doctor --format json --verbose --check-ebpf` reported the embedded
Git commit as `bc8064092e63ad2843c84550cade64f60a8a68aa`, x86_64 eBPF support,
readable BTF, ring-buffer support, and the expected sibling collector. It also
correctly reported that crow's unprivileged-BPF policy requires externally
supplied privilege. An unprivileged scheduler invocation failed explicitly with
`insufficient eBPF permissions`; no capability, sysctl, kernel-policy, pinning,
daemon, or deployment change was made.

### Proc temporal-honesty observation

The initial crow context was 12 CPUs and load averages
`14.30, 15.00, 16.03`. A plain 180x30 ASCII snapshot used:

```sh
./target/release/synesthesia proc \
  --snapshot --width 180 --height 30 --mode ascii
```

It reported:

```text
54 proc evt/s  27 cpu  2 io  start/exit 0/0  392 tracked
cad 250/259ms max259 miss0
unread/vanish 1288/0  refused/user 0/0
```

A 12-second interactive 180x30 run remained responsive and reached
`cad 250/250ms max250 miss0`. When the natural one-minute load later subsided,
a bounded reversible qualification started twelve coreutils `yes` workers,
captured one default-cadence snapshot, and killed and waited for the exact worker
PIDs via a shell trap. No stress package was installed. That snapshot reported:

```text
137 proc evt/s  100 cpu  8 io  start/exit 0/0  400 tracked
cad 250/260ms max260 miss0
unread/vanish 1260/0  refused/user 0/0
```

The configured 250 ms target and 259–260 ms observed gap were separately
visible. `miss0` was not manufactured: crow scheduled every target opportunity
observed in these runs. It remained separate from `refused/user 0/0`, so the
live footer did not misdescribe unsampled snapshot opportunities as buffered
event loss. The cumulative `unread` values were high but semantically consistent
with incomplete per-process procfs observations; they were not presented as
instantaneous backlog. Proc mode remained unprivileged.

### Privileged scheduler witness and recording custody

The operator supplied privilege externally and reported this invocation:

```sh
sudo ./target/release/synesthesia ebpf scheduler --record schedular.ndjson
```

The resulting workspace file was named `scheduler.ndjson`; the reported command
spelling and observed filename are both retained here rather than silently
equated. The root-owned file was modified at
`2026-08-28 19:59:01.202432317 -0400` and had this bounded custody summary:

```text
size       3,260,455 bytes
records    10,490 normalized events
SHA-256    d007f30e7582463f17b2862228f352e8e7c10a9df370b4f126959d177c6197dc
first ts   25029.893933552 monotonic seconds
last ts    25042.972220835 monotonic seconds
duration   13.078287283 seconds
CPU lanes  12
```

Every line passed `jq -e .`. The recording was not committed because it is a
multi-megabyte live stream containing bounded task identities. This section is
the repository-appropriate derived receipt.

Semantic multiplicity from `synesthesia.event_count`, rather than NDJSON line
count, yielded:

| Class | Semantic events | Mean over observed duration |
| --- | ---: | ---: |
| switch | 144,778 | 11,070.1/s |
| wake | 73,609 | 5,628.3/s |
| migrate | 4,145 | 316.9/s |
| total | 222,532 | 17,015.4/s |

Of the twelve complete aligned one-second buckets, eleven carried between
10,454 and 19,620 scheduler events. One migration-heavy burst carried 71,569
events. Thus the live source exercised both the requested 10k–20k/s regime and
a bounded substantially higher burst. The recording completed as well-formed,
replayable normalized output; it contains no evidence of a loud helper, pipe,
or protocol failure.

### Live loss-accounting evidence boundary

An ordinary `--record` file contains normalized events only. `Recorder` writes
each event after helper-pulse normalization and before renderer-ingress
submission; it does not serialize the pulse's cumulative kernel or collector
loss fields, and it does not serialize renderer-ingress refusal. Therefore the
exact live `k/c/u` values from this run are **not recorded**. A replay footer's
`loss k/c/u 0/0/0` is replay-default status and is not attributed to the live
capture.

The authoritative meanings remain:

- `k`: kernel sensor emission failure;
- `c`: new collector aggregation bucket refused at the bounded ceiling;
- `u`: normalized event refused by renderer ingress.

The live recording neither contradicts these meanings nor independently proves
that any counter was zero. The blocking pipe still has no ordinary drop counter;
failure is terminal. Nonzero and cumulative behavior remains covered by the
deterministic tests listed above. This is a receipt limitation, not an ambiguous
replacement value.

### Renderer dynamic-range observation

The operator's live terminal observation was:

- switch activity remained the background field;
- wake impulses remained distinguishable;
- migration arrows remained distinguishable;
- the particle overlay did not collapse into the pre-Stormglass
  switch-dominated saturation state.

The exact live recording was then replayed twice with:

```sh
./target/release/synesthesia replay scheduler.ndjson \
  --snapshot --width 180 --height 30 --mode ascii
```

Both 5,030-byte, 30-line snapshots had SHA-256
`e0fd28a913454dacce7765ddf98345f81f62b7e8292b1e50af47e1ddde378ead`,
contained only printable ASCII and newlines, and exposed 838 wake `!` glyphs,
59 left arrows, and 99 right arrows in the field. The replay footer reported:

```text
10.4k sched/s  6.9k switch  3.5k wake  43 migrate  12 cpu
loss k/c/u 0/0/0  scale knee8k fixed  weather/ascii
```

Only the rates, CPU-lane count, visual structure, and scale disclosure are used
as replay evidence; as stated above, its zero loss fields are not live evidence.
The committed renderer uses the disclosed fixed monotonic mapping
`sqrt(rate / (rate + 8000/s))` with one absolute reference for switch, wake,
and migration. The live operator observation plus exact deterministic replay
supports the bounded conclusion that high switch rate did not erase wake and
migration structure or force all three classes to equal visual importance.
Finite terminal-cell merging still prevents a claim that every event remained
individually distinguishable.

### Live resource-cost receipt

No concurrent process-resource snapshot was supplied with the privileged run,
and ordinary NDJSON does not encode CPU usage, RSS, helper process count, or
terminal dimensions. Those values are unmeasured for this interval. No live
before/after performance improvement is claimed. The demonstrated fact is only
that the documented two-process scheduler architecture produced 222,532
normalized semantic events over 13.078 seconds while the terminal remained
usefully differentiated according to the operator witness.

### Determination and remaining live limits

**PASS — POST-REPAIR-CROW-LIVE-QUALIFIED.** Under this one documented crow
condition, the post-Stormglass build exposed honest proc cadence, sustained a
live scheduler stream averaging about 17k events/s, and retained useful
switch/wake/migration visual structure. The fixed scale was visible on exact
replay and no privilege boundary was expanded. No live evidence contradicts
**A. FIDELITY-REPAIR-JUSTIFIED**.

This determination combines three explicitly separate evidence classes:

1. deterministic campaign tests documented earlier;
2. the crow live proc observations, operator scheduler observation, and supplied
   scheduler recording documented here;
3. exact deterministic replay of that live recording.

It does not claim observed live-zero `k/c/u`, measured live CPU/RSS, a recorded
eBPF terminal size, complete event-by-event visual recoverability, or general
benchmark validity. The existing limitations also remain: finite terminal-cell
merging; possible explicit-gain saturation; session-wide rather than rolling
proc `max`; sequential/non-atomic proc scans; combined kernel loss sub-causes
within `k`; lack of credential separation when launcher and helper receive the
same externally supplied sudo credentials; and one crow run not constituting a
general performance benchmark.
