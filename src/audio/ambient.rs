use std::{
    f32::consts::TAU,
    time::{Duration, Instant},
};

use super::{BLOCK, RATE};

const NETWORK_PULSE: usize = RATE as usize / 10;
const NETWORK_GAP: usize = RATE as usize * 2 / 5;

#[derive(Default)]
pub(super) struct Ambient {
    cpu: Option<(f32, Instant)>,
    bed: f32,
    bed_step: f32,
    phase: f32,
    pulse: usize,
    frequency: f32,
    strength: f32,
}

impl Ambient {
    pub(super) fn observe_cpu(&mut self, utilization: f32, expires: Instant) {
        self.cpu = Some((utilization, expires));
    }

    pub(super) fn network(&mut self, rx: f64, tx: f64) {
        let bytes = rx + tx;
        if bytes < 16_384.0 || self.pulse > 0 {
            return;
        }
        self.frequency = if rx >= tx { 293.66 } else { 349.23 };
        self.strength = (bytes / 16_384.0).log2().clamp(1.0, 12.0) as f32 / 12.0;
        self.pulse = NETWORK_GAP;
    }

    pub(super) fn start_block(&mut self, now: Instant) {
        let utilization = self
            .cpu
            .filter(|(_, expires)| now < *expires)
            .map_or(0.0, |(util, _)| util);
        let target = ((utilization - 0.06) / 0.94).max(0.0).sqrt();
        // Approximately 350 ms attack and 550 ms release to reach 95%.
        let fraction = if target > self.bed { 0.08 } else { 0.055 };
        self.bed_step = (target - self.bed) * fraction / BLOCK as f32;
        if target == 0.0 && self.bed < 0.001 {
            self.bed = 0.0;
            self.bed_step = 0.0;
        }
    }

    pub(super) fn sample(&mut self) -> f32 {
        self.bed += self.bed_step;
        let mut result = 0.0;
        if self.bed > 0.0 {
            self.phase = (self.phase + TAU * 110.0 / RATE as f32) % TAU;
            result += self.bed
                * (0.14 * self.phase.sin()
                    + 0.045 * (self.phase * 2.0).sin()
                    + 0.018 * (self.phase * 3.0).sin());
        }
        if self.pulse > 0 {
            let age = NETWORK_GAP - self.pulse;
            self.pulse -= 1;
            if age < NETWORK_PULSE {
                let time = age as f32 / RATE as f32;
                let shape =
                    (time * 110.0).min(1.0) * (1.0 - age as f32 / NETWORK_PULSE as f32).powi(3);
                result += 0.19 * self.strength * shape * (time * self.frequency * TAU).sin();
            }
        }
        result
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

pub(super) const REPLAY_CPU_HOLD: Duration = Duration::from_millis(750);
