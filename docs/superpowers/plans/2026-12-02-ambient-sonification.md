# Ambient Sonification Implementation Plan

Build on the SCSI worker with an ambient mixer driven by existing host CPU,
host network, and process I/O observations. Use the same producer, ALSA device,
and bounded queue for terminal and standalone sessions.

- [x] Extend CLI tests for standalone mode, layer selection, and conflicts.
- [x] Add the CPU bed and network pulses beside the existing SCSI voice.
  Exercise absent input, expiry, layer isolation, gain, and headroom in
  speaker-free tests.
- [x] Run process and replay producers without terminal initialization in
  audio-only mode. Exercise recording, EOF, signals, and backend failure.
- [x] Document foreground operation and the optional systemd user service.
- [ ] Listen on a Linux desktop during idle, interactive work, compilation,
  and file transfer, then through the return to idle. Tune for prolonged
  listening. Crow has no playback device.

The no-TTY smoke test used a virtual ALSA file sink and a disposable workload
of file writes, UDP traffic confined to loopback, and a brief local compute
burst. It captured real process, network, and host CPU observations, then
replayed that recording at 2× speed with each layer isolated. Every layer
produced nonzero PCM and returned to silence. A legacy recording without host
CPU or network events produced silence with those layers selected. SIGTERM
stopped live monitoring and SIGINT interrupted a 60-second replay gap. A
deliberately invalid device caused a nonzero standalone exit and preserved an
existing recording destination. These checks qualify the signal and audio data
paths on a virtual sink.
