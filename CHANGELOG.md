# Changelog

## Unreleased

- Add opt-in SCSI and ambient sonification for Linux process monitoring and
  NDJSON replay. Ambient combines independently selectable disk, CPU, and
  network layers. The audio-enabled build uses the optional `scsi-audio` feature.
- Add `--audio-only` for foreground operation without a terminal, including
  from a systemd user service. Use `--audio-volume` to set the initial level
  and press `m` to mute in terminal sessions.

## 0.3.0 - 2026-07-31

- Add continuous host CPU and memory ratio gauges and directional
  `/proc/net/dev` byte deltas to unprivileged process mode, with
  physical-interface auto-selection and a repeatable `--net-interface`
  override.
- Add a calibrated `meter` equalizer view (`--view meter`, key `3`) with a
  stable six-lane contract, sample-and-hold gauges, covered-duration rates,
  retention-bounded peak caps, and clip markers, externally reviewed with
  findings locked in as regression tests.
- Add perceptual square-root rate-lane projection with a
  `--meter-scale linear` opt-in and status-line disclosure of projection and
  non-neutral gain.
- Add `rainbow` and `pastel` themes with hash-stable lane hues, theme aliases
  `matrix`/`ice`/`mono`, and an xterm-256 color tier between truecolor and
  named 16-color.
- Fix a cold-theme inbound blue-channel overflow that panicked debug builds
  at full intensity.

## 0.2.1 - 2026-07-26

- Add a read-only `doctor` with schema-v1 JSON, conservative terminal/procfs/
  eBPF readiness, explicit active attach checks, and public-safe output.
- Add deterministic Bash, Zsh, and Fish completions plus a Clap-derived
  `synesthesia(1)` man page.
- Add a real rendering of a sanitized replay excerpt from the controlled live
  TCP eBPF capture, with its source pulses and VHS recipe.
- Ship generated documentation, completions, and the kernel-weather GIF in a
  reproducible versioned `bin/` and `share/` archive layout.

## 0.2.0 - 2026-07-26

- Add a bounded event-driven particle layer with deterministic direction,
  source-neutral magnitude scaling, ASCII/ANSI grammar, and a `p` toggle.
- Add unprivileged Linux process weather from bounded `/proc` sampling,
  including CPU, readable I/O, process birth/exit, runqueue, anonymized
  recording, and a sanitized replay fixture.
- Add deterministic x86_64 Linux glibc release packaging, SHA-256 checksums,
  push/PR CI, and a tag-triggered GitHub release workflow.
- Add an experimental x86_64 Linux scheduler source backed by four stable
  scheduler tracepoints and an ephemeral Aya-loaded eBPF program.
- Add a separate bounded collector helper that normalizes and aggregates
  scheduler activity before fixed binary pulses cross into the renderer.
- Add stable CPU weather lanes, scheduler-specific rates and loss accounting,
  normalized recording, unprivileged replay, and a sanitized scheduler fixture.
- Add an experimental x86_64 Linux TCP-pathology source for retransmit, sent
  reset, and received reset tracepoints.
- Add a separate bounded TCP collector with 33 ms flow/kind aggregation,
  versioned fixed binary pulses, and four-boundary loss accounting.
- Add stable-flow retransmit lightning, directional reset impacts, compact TCP
  rates, sanitized unprivileged replay, and a contained namespace/netem lab.
- Add a bounded pre-trigger flight recorder for scheduler and TCP semantic
  events with typed automatic/manual triggers and a bounded post-trigger tail.
- Add atomic no-overwrite NDJSON incident publication, explicit loss metadata,
  sanitized source fixtures, and unprivileged replay trigger markers.

## 0.1.0 - 2026-07-26

- Add deterministic demo, line, NDJSON v1, and exact tshark TSV sources.
- Add bounded ingestion with explicit overload accounting.
- Add decaying temporal flow model, normalized recording, and timed replay.
- Add distinct weather and waterfall views in strict ASCII and color ANSI modes.
- Add safe interactive terminal lifecycle, controls, resize handling, and
  deterministic headless snapshots.
