# SCSI Sonification Implementation Plan

Make existing process I/O events audible on demand in live and replay sessions.
Feed the existing normalized read/write deltas to a bounded, nonblocking audio
worker. Use ALSA through an optional Linux build feature and synthesize
repeatable mechanical impacts. Preserve the recording format and headless path.

- [x] Exercise audio flags, quiet and stale input, read/write timbre, burst bounds,
  and mute in headless tests. The existing process fixtures cover quiet baselines,
  counter resets, and unreadable counters.
- [x] Connect live process samples and timed replay to the audio worker. Keep the
  producer queue at eight batches and the synthesizer at eight pending strikes
  plus one active strike.
- [x] Document controls and process-counter limits. Verify the local gate and
  exercise playback, mute, shutdown, and unavailable-device handling in a PTY
  with an ALSA file sink.

Crow smoke testing captured audio from an existing process recording and from
two disposable-file write phases. It observed 14 live write deltas with a quiet
baseline and idle tail. Replay peaked at 2,296 of 32,767 PCM counts at default
volume. The final 20,000 samples after mute were zero. An invalid ALSA device
left rendering available. A snapshot emitted no PCM. Quit restored the terminal
settings. In one 2.2-second debug replay, process CPU time was 159 ms with audio
and 144 ms with audio off. This is a smoke measurement on a virtual sink.

- [ ] Listen on a Linux desktop to check the character and level of the impacts
  and the default ALSA device. The bounded sequential and random phases used
  different write sizes, so the captured difference represents byte deltas.
  Crow has no playback device for an acoustic check.
