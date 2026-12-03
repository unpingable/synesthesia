use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use alsa::{
    Direction, ValueOr,
    pcm::{Access, Format, HwParams, PCM, State},
};
use crossbeam_channel::{Receiver, Sender, bounded};

use crate::{
    cli::{AudioArgs, AudioLayer, AudioPreset},
    event::NormalizedEvent,
};

mod ambient;
use ambient::{Ambient, REPLAY_CPU_HOLD};

const RATE: u32 = 48_000;
const BLOCK: usize = 480;
const TICK: Duration = Duration::from_millis(10);
const MAX_AGE: Duration = Duration::from_millis(200);
const MAX_HITS: u8 = 8;
const IMPACT: usize = 1_056;
const GAP: usize = 1_200;

#[cfg(test)]
mod tests {
    use super::*;

    fn activity(category: &str, magnitude: f64) -> Activity {
        let mut activity = Activity::default();
        activity.observe(&NormalizedEvent {
            v: 1,
            timestamp: None,
            category: category.into(),
            origin: None,
            target: None,
            magnitude,
            direction: Default::default(),
            labels: Default::default(),
        });
        activity
    }

    fn samples(activity: Activity) -> Vec<i16> {
        let mut synth = Synth::new(18);
        synth.enqueue(activity);
        (0..RATE as usize).map(|_| synth.sample()).collect()
    }

    #[test]
    fn read_and_write_have_distinct_repeatable_impacts_and_idle_is_silent() {
        let read = samples(activity("proc.io.read", 4096.0));
        let write = samples(activity("proc.io.write", 4096.0));
        assert!(read.iter().any(|&x| x != 0));
        assert_ne!(read, write);
        assert_eq!(read, samples(activity("proc.io.read", 4096.0)));
        for quiet in [activity("proc.io.read", 0.0), activity("proc.cpu", 4096.0)] {
            assert!(samples(quiet).iter().all(|&x| x == 0));
        }
    }

    #[test]
    fn bursts_increase_activity_with_bounded_headroom_and_tail() {
        let little = samples(activity("proc.io.read", 4096.0));
        let burst = samples(activity("proc.io.read", f64::MAX));
        let nonzero = |pcm: &[i16]| pcm.iter().filter(|&&x| x != 0).count();
        assert!(nonzero(&burst) > nonzero(&little));
        assert!(nonzero(&burst) <= MAX_HITS as usize * IMPACT);
        assert!(burst[RATE as usize / 3..].iter().all(|&x| x == 0));
        assert!(burst.iter().all(|x| x.unsigned_abs() < 8192));
    }

    fn mix(layers: Vec<AudioLayer>, volume: u8, input: Activity) -> Vec<i16> {
        let args = AudioArgs {
            audio_volume: volume,
            audio_layers: layers,
            ..AudioArgs::default()
        };
        let mut mixer = Mixer::new(MixConfig::new(&args, AudioPreset::Ambient, None));
        let now = Instant::now();
        mixer.observe(input, Some(now));
        let mut samples = Vec::new();
        for block in 0..230 {
            mixer.ambient.start_block(now + TICK * block);
            samples.extend((0..BLOCK).map(|_| mixer.sample()));
        }
        samples
    }

    #[test]
    fn ambient_layers_are_selectable_and_do_not_fabricate_absent_inputs() {
        let examples = [
            (AudioLayer::Disk, activity("proc.io.write", 65_536.0)),
            (AudioLayer::Cpu, activity("host.cpu", 0.8)),
            (AudioLayer::Network, activity("host.net.tx", 65_536.0)),
        ];
        for (expected, activity) in examples {
            for layer in [AudioLayer::Disk, AudioLayer::Cpu, AudioLayer::Network] {
                let pcm = mix(vec![layer], 100, activity);
                assert_eq!(pcm.iter().any(|&sample| sample != 0), layer == expected);
                assert!(pcm[RATE as usize * 2..].iter().all(|&sample| sample == 0));
            }
        }
        let no_observation = activity("proc.cpu", 65_536.0);
        assert!(
            mix(vec![], 100, no_observation)
                .iter()
                .all(|&sample| sample == 0)
        );
    }

    #[test]
    fn ambient_mix_has_headroom_and_master_gain() {
        let input = Activity {
            read: f64::MAX,
            write: 0.0,
            cpu: Some(1.0),
            rx: 64_000_000.0,
            tx: 0.0,
        };
        let full = mix(vec![], 100, input);
        let quiet = mix(vec![], 18, input);
        assert!(full.iter().all(|x| x.unsigned_abs() < 16000));
        assert!(
            full.iter()
                .zip(&quiet)
                .all(|(&a, &b)| (f32::from(a) * 0.18 - f32::from(b)).abs() < 2.0)
        );
        assert!(mix(vec![], 0, input).iter().all(|&sample| sample == 0));
    }

    #[test]
    fn stale_and_muted_packets_cannot_restart_playback() {
        let now = Instant::now();
        let (tx, rx) = bounded(8);
        let bytes = activity("proc.io.write", 8192.0);
        let args = AudioArgs {
            audio_volume: 18,
            ..AudioArgs::default()
        };
        let mut synth = Mixer::new(MixConfig::new(&args, AudioPreset::Scsi, None));
        for (at, epoch) in [(now - MAX_AGE - TICK, 0), (now, 1), (now, 0)] {
            tx.send(Packet { at, epoch, bytes }).unwrap();
        }
        collect(&rx, 2, now, &mut synth);
        assert!((0..BLOCK).all(|_| synth.sample() == 0));
        tx.send(Packet {
            at: now,
            epoch: 2,
            bytes,
        })
        .unwrap();
        collect(&rx, 2, now, &mut synth);
        assert!((0..BLOCK).any(|_| synth.sample() != 0));
        synth.clear();
        assert!((0..BLOCK * 30).all(|_| synth.sample() == 0));
    }
}

#[derive(Clone, Copy, Default)]
struct Activity {
    read: f64,
    write: f64,
    cpu: Option<f32>,
    rx: f64,
    tx: f64,
}

impl Activity {
    fn observe(&mut self, event: &NormalizedEvent) {
        let total = match event.category.as_str() {
            "proc.io.read" => &mut self.read,
            "proc.io.write" => &mut self.write,
            "host.net.rx" => &mut self.rx,
            "host.net.tx" => &mut self.tx,
            "host.cpu" if (0.0..=1.0).contains(&event.magnitude) => {
                self.cpu = Some(event.magnitude as f32);
                return;
            }
            _ => return,
        };
        *total = (*total + event.magnitude).min(64.0 * 1024.0 * 1024.0);
    }

    fn is_empty(self) -> bool {
        self.disk_is_empty() && self.cpu.is_none() && self.rx == 0.0 && self.tx == 0.0
    }

    fn disk_is_empty(self) -> bool {
        self.read == 0.0 && self.write == 0.0
    }
}

struct Synth {
    volume: f32,
    seed: u32,
    pending: u8,
    write_share: f32,
    strength: f32,
    until_hit: usize,
    age: usize,
    frequency: f32,
    strike: f32,
}

impl Synth {
    fn new(volume: u8) -> Self {
        Self {
            volume: f32::from(volume) / 100.0,
            seed: 0x9e37_79b9,
            pending: 0,
            write_share: 0.0,
            strength: 0.0,
            until_hit: 0,
            age: IMPACT,
            frequency: 0.0,
            strike: 0.0,
        }
    }

    fn enqueue(&mut self, bytes: Activity) {
        if bytes.disk_is_empty() {
            return;
        }
        let total = bytes.read + bytes.write;
        let weight = (1.0 + total / 4096.0).log2();
        self.pending = self
            .pending
            .saturating_add((1.0 + weight / 2.0) as u8)
            .min(MAX_HITS);
        self.write_share = (bytes.write / total) as f32;
        self.strength = 0.55 + (weight as f32 / 16.0).min(1.0) * 0.45;
    }

    fn clear(&mut self) {
        self.pending = 0;
        self.until_hit = 0;
        self.age = IMPACT;
    }

    fn random(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        (self.seed >> 8) as f32 / 16_777_216.0
    }

    fn sample(&mut self) -> i16 {
        if self.until_hit == 0 && self.pending > 0 {
            self.pending -= 1;
            let write = self.random() < self.write_share;
            let base = if write { 370.0 } else { 610.0 };
            self.frequency = base * (0.88 + 0.24 * self.random());
            self.strike = self.strength * (0.72 + 0.28 * self.random());
            self.age = 0;
            self.until_hit = GAP + (self.random() * 408.0) as usize;
        }
        self.until_hit = self.until_hit.saturating_sub(1);
        if self.age >= IMPACT {
            return 0;
        }

        let time = self.age as f32 / RATE as f32;
        let phase = std::f32::consts::TAU * self.frequency * time;
        let attack = (time * 2400.0).min(1.0);
        let tail = (1.0 - self.age as f32 / IMPACT as f32).powi(2);
        // Chassis ring, a shorter metallic mode and the actuator's second impact.
        let ring = phase.sin() * (-135.0 * time).exp();
        let metal = (phase * 3.47).sin() * (-370.0 * time).exp();
        let rattle_time = (time - 0.0032).max(0.0);
        let rattle = (rattle_time * 5100.0).sin() * (-820.0 * rattle_time).exp();
        let grit = (2.0 * self.random() - 1.0) * (-720.0 * time).exp();
        self.age += 1;

        let sample = 0.42 * ring + 0.22 * metal + 0.16 * rattle + 0.12 * grit;
        (sample * attack * tail * self.strike * self.volume * f32::from(i16::MAX)) as i16
    }
}

#[derive(Clone, Copy)]
struct MixConfig {
    disk: bool,
    cpu: bool,
    network: bool,
    disk_gain: f32,
    volume: f32,
    cpu_hold: Duration,
}

impl MixConfig {
    fn new(args: &AudioArgs, preset: AudioPreset, interval: Option<Duration>) -> Self {
        let ambient = preset == AudioPreset::Ambient;
        let selected = |layer| args.audio_layers.is_empty() || args.audio_layers.contains(&layer);
        Self {
            disk: selected(AudioLayer::Disk),
            cpu: ambient && selected(AudioLayer::Cpu),
            network: ambient && selected(AudioLayer::Network),
            disk_gain: if ambient { 0.24 } else { 1.0 },
            volume: f32::from(args.audio_volume) / 100.0,
            cpu_hold: interval.map_or(REPLAY_CPU_HOLD, |interval| interval + MAX_AGE * 2),
        }
    }
}

struct Mixer {
    config: MixConfig,
    disk: Synth,
    ambient: Ambient,
}

impl Mixer {
    fn new(config: MixConfig) -> Self {
        Self {
            config,
            disk: Synth::new(100),
            ambient: Ambient::default(),
        }
    }

    fn observe(&mut self, activity: Activity, cpu_at: Option<Instant>) {
        if self.config.disk {
            self.disk.enqueue(activity);
        }
        if self.config.cpu {
            if let (Some(cpu), Some(at)) = (activity.cpu, cpu_at) {
                self.ambient.observe_cpu(cpu, at + self.config.cpu_hold);
            }
        }
        if self.config.network {
            self.ambient.network(activity.rx, activity.tx);
        }
    }

    fn clear(&mut self) {
        self.disk.clear();
        self.ambient.clear();
    }

    fn sample(&mut self) -> i16 {
        let disk = f32::from(self.disk.sample()) / f32::from(i16::MAX);
        let mixed = disk * self.config.disk_gain + self.ambient.sample();
        (mixed.clamp(-0.9, 0.9) * self.config.volume * f32::from(i16::MAX)) as i16
    }
}

pub(crate) struct Packet {
    at: Instant,
    epoch: u64,
    bytes: Activity,
}

impl Packet {
    pub(crate) fn observe(&mut self, event: &NormalizedEvent) {
        self.bytes.observe(event);
    }
}

#[derive(Clone)]
pub(crate) struct Input {
    queue: Sender<Packet>,
    epoch: Arc<AtomicU64>,
}

impl Input {
    pub(crate) fn batch(&self) -> Packet {
        Packet {
            at: Instant::now(),
            epoch: self.epoch.load(Relaxed),
            bytes: Activity::default(),
        }
    }

    pub(crate) fn submit(&self, packet: Packet) {
        if packet.epoch % 2 == 0 && !packet.bytes.is_empty() {
            let _ = self.queue.try_send(packet);
        }
    }
}

pub(crate) struct Audio {
    input: Input,
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    preset: AudioPreset,
    worker: Option<JoinHandle<()>>,
}

impl Audio {
    pub(crate) fn start(args: &AudioArgs, preset: AudioPreset, interval: Option<Duration>) -> Self {
        let config = MixConfig::new(args, preset, interval);
        let (queue, rx) = bounded(8);
        let epoch = Arc::new(AtomicU64::new(0));
        let input = Input {
            queue,
            epoch: Arc::clone(&epoch),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker_ready = Arc::clone(&ready);
        let error = Arc::new(Mutex::new(None));
        let worker_error = Arc::clone(&error);
        let worker = thread::Builder::new()
            .name("synesthesia-audio".into())
            .spawn(move || {
                if let Err(error) = playback(config, &rx, &epoch, &worker_stop, &worker_ready) {
                    *worker_error.lock().unwrap() = Some(error.to_string());
                }
                worker_ready.store(false, Relaxed);
            })
            .map_err(|start_error| {
                *error.lock().unwrap() = Some(start_error.to_string());
            })
            .ok();
        Self {
            input,
            stop,
            ready,
            error,
            preset,
            worker,
        }
    }

    pub(crate) fn input(&self) -> Input {
        self.input.clone()
    }

    pub(crate) fn toggle_mute(&self) {
        self.input.epoch.fetch_add(1, Relaxed);
    }

    pub(crate) fn ready(&self) -> bool {
        self.ready.load(Relaxed)
    }

    fn unavailable(&self) -> bool {
        self.worker
            .as_ref()
            .is_none_or(|worker| worker.is_finished())
    }

    pub(crate) fn check(&self) -> anyhow::Result<()> {
        if self.unavailable() {
            let error = self.error.lock().unwrap();
            anyhow::bail!(
                "audio unavailable on the default ALSA device: {}",
                error.as_deref().unwrap_or("playback worker exited"),
            );
        }
        Ok(())
    }

    pub(crate) fn status(&self) -> &'static str {
        match (
            self.preset,
            self.unavailable(),
            self.ready(),
            self.input.epoch.load(Relaxed) % 2 != 0,
        ) {
            (AudioPreset::Scsi, true, _, _) => "SCSI unavailable",
            (AudioPreset::Scsi, _, false, _) => "SCSI starting",
            (AudioPreset::Scsi, _, _, true) => "SCSI muted (m)",
            (AudioPreset::Scsi, _, _, false) => "SCSI on (m mute)",
            (AudioPreset::Ambient, true, _, _) => "Ambient unavailable",
            (AudioPreset::Ambient, _, false, _) => "Ambient starting",
            (AudioPreset::Ambient, _, _, true) => "Ambient muted (m)",
            (AudioPreset::Ambient, _, _, false) => "Ambient on (m mute)",
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn collect(rx: &Receiver<Packet>, epoch: u64, now: Instant, mixer: &mut Mixer) {
    let mut bytes = Activity::default();
    let mut cpu_at = None;
    for packet in rx.try_iter().take(8) {
        if epoch % 2 == 0
            && epoch == packet.epoch
            && now.saturating_duration_since(packet.at) <= MAX_AGE
        {
            bytes.read += packet.bytes.read;
            bytes.write += packet.bytes.write;
            bytes.rx += packet.bytes.rx;
            bytes.tx += packet.bytes.tx;
            if packet.bytes.cpu.is_some() {
                bytes.cpu = packet.bytes.cpu;
                cpu_at = Some(packet.at);
            }
        }
    }
    mixer.observe(bytes, cpu_at);
}

fn playback(
    config: MixConfig,
    rx: &Receiver<Packet>,
    epoch: &AtomicU64,
    stop: &AtomicBool,
    ready: &AtomicBool,
) -> anyhow::Result<()> {
    let pcm = PCM::new("default", Direction::Playback, true)?;
    {
        let params = HwParams::any(&pcm)?;
        params.set_channels(1)?;
        params.set_rate(RATE, ValueOr::Nearest)?;
        params.set_format(Format::s16())?;
        params.set_access(Access::RWInterleaved)?;
        params.set_period_size_near(BLOCK as i64, ValueOr::Nearest)?;
        params.set_buffer_size_max(8 * BLOCK as i64)?;
        let buffer = params.set_buffer_size_near(4 * BLOCK as i64)?;
        pcm.hw_params(&params)?;
        let software = pcm.sw_params_current()?;
        software.set_start_threshold(buffer.min(2 * BLOCK as i64))?;
        pcm.sw_params(&software)?;
    }
    let io = pcm.io_i16()?;
    ready.store(true, Relaxed);

    let mut mixer = Mixer::new(config);
    let mut seen_epoch = 0;
    while !stop.load(Relaxed) {
        let now = Instant::now();
        let current_epoch = epoch.load(Relaxed);
        let changed = current_epoch != seen_epoch;
        if changed {
            mixer.disk.pending = 0;
        }
        let mut samples = [0; BLOCK];
        if changed && current_epoch % 2 != 0 {
            // Fade the active strike in five milliseconds, then retire it.
            for (index, sample) in samples[..BLOCK / 2].iter_mut().enumerate() {
                *sample =
                    (f32::from(mixer.sample()) * (1.0 - index as f32 / (BLOCK / 2) as f32)) as i16;
            }
            mixer.clear();
        } else {
            if changed {
                mixer.clear();
            }
            collect(rx, current_epoch, now, &mut mixer);
            mixer.ambient.start_block(now);
            samples.fill_with(|| mixer.sample());
        }
        seen_epoch = current_epoch;
        let mut remaining = &samples[..];
        let wait_started = Instant::now();
        while !remaining.is_empty() && !stop.load(Relaxed) {
            if wait_started.elapsed() > MAX_AGE {
                anyhow::bail!("ALSA playback stopped consuming samples");
            }
            match io.writei(remaining) {
                Ok(written) if written > 0 => {
                    remaining = &remaining[written..];
                    continue;
                }
                Ok(_) => {}
                Err(error) if pcm.state() == State::XRun => {
                    pcm.prepare().map_err(|_| error)?;
                    continue;
                }
                Err(error)
                    if std::io::Error::from_raw_os_error(error.errno()).kind()
                        == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
            if epoch.load(Relaxed) != seen_epoch {
                break;
            }
            match pcm.wait(Some(10)) {
                Ok(_) => {}
                Err(error) if pcm.state() == State::XRun => {
                    pcm.prepare().map_err(|_| error)?;
                }
                Err(error) => return Err(error.into()),
            }
        }
        // A virtual sink such as ALSA null can consume samples ahead of wall time.
        if pcm.delay().is_ok_and(|delay| delay == 0) {
            thread::sleep(TICK);
        }
    }
    Ok(pcm.drop()?)
}
