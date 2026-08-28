use crate::{
    cli::{DisplayMode, MeterScale, ViewKind},
    event::Direction,
    flight_recorder::{FlightState, FlightStatus},
    model::{Activity, ModelSnapshot, Particle, ParticleStyle, ProcMetrics, TcpMetrics},
    render::{Cell, RenderFrame},
    source::stable_hash,
};

const ASCII_DENSITY: &[u8] = b" .:-=+*#%@";
const ANSI_DENSITY: &[char] = &[' ', '·', '░', '▒', '▓', '█'];

/// Fixed scheduler-rate compression: the same observed semantic-event rate
/// always maps to the same intensity. The knee is global per event class, not
/// per-class normalization, so rare migrations remain smaller than switches.
const SCHEDULER_RATE_KNEE_PER_SECOND: f64 = 8_000.0;

#[derive(Clone, Debug)]
pub struct ViewOptions {
    pub mode: DisplayMode,
    pub view: ViewKind,
    pub meter_scale: MeterScale,
    pub gain: f32,
    pub paused: bool,
    pub malformed: u64,
    pub dropped: u64,
    pub kernel_dropped: u64,
    pub collector_dropped: u64,
    pub ipc_dropped: u64,
    pub flight: Option<FlightStatus>,
    pub proc: Option<ProcSourceStatus>,
    pub particles: bool,
    pub help: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProcSourceStatus {
    pub target_interval_ms: u64,
    pub observed_interval_ms: u64,
    pub max_interval_ms: u64,
    pub missed_intervals: u64,
    pub tracked: u64,
    pub unreadable: u64,
    pub vanished: u64,
    pub source_dropped: u64,
}

pub fn compose(
    snapshot: &ModelSnapshot,
    width: u16,
    height: u16,
    options: &ViewOptions,
) -> RenderFrame {
    let mut frame = RenderFrame::new(width, height);
    let field_height = height.saturating_sub(1);
    if width > 0 && field_height > 0 {
        match options.view {
            ViewKind::Weather => weather(snapshot, &mut frame, field_height, options),
            ViewKind::Waterfall => waterfall(snapshot, &mut frame, field_height, options),
            ViewKind::Meter => meter(snapshot, &mut frame, field_height, options),
        }
        if options.particles {
            particle_overlay(snapshot, &mut frame, field_height, options);
        }
    }
    let mut status = if options.help {
        if options.flight.is_some() {
            " t trigger  x cancel  q/esc cancel-or-finalize  space pause  1/2/3 view  a mode  c theme  p particles "
                .to_owned()
        } else {
            " q/esc quit  space pause  1 weather  2 waterfall  3 meter  a ascii/ansi  c theme  p particles  +/- gain  [] decay "
                .to_owned()
        }
    } else if let Some(tcp) = &snapshot.metrics.tcp {
        tcp_status(snapshot, tcp, width, options)
    } else if let Some(scheduler) = &snapshot.metrics.scheduler {
        scheduler_status(snapshot, scheduler, width, options)
    } else if let Some(proc) = &snapshot.metrics.proc {
        proc_status(snapshot, proc, width, options)
    } else if options.proc.is_some() {
        proc_status(snapshot, &ProcMetrics::default(), width, options)
    } else {
        format!(
            " {:>5.1} evt/s  {:>7}/s  {:>3} flows  bad {} drop {}  {:?}/{:?}{}",
            clean_zero(snapshot.metrics.events_per_second),
            compact_magnitude(snapshot.metrics.magnitude_per_second),
            snapshot.metrics.active_flows,
            options.malformed,
            options.dropped,
            options.view,
            options.mode,
            if options.paused { " PAUSED" } else { "" }
        )
        .to_lowercase()
    };
    if options.view == ViewKind::Meter && !options.help {
        // Name the rate-lane projection so a bar height is never mistaken
        // for a calibrated linear reading; add the gain only when it is not
        // neutral.
        status.push_str(match options.meter_scale {
            MeterScale::Perceptual => " rate sqrt",
            MeterScale::Linear => " rate lin",
        });
        if (options.gain - 1.0).abs() > 0.01 {
            status.push_str(&format!(" x{:.1}", options.gain));
        }
    }
    if let Some(flight) = &options.flight {
        status = format!(" {} |{}", flight_status(flight), status);
    } else if let Some(flight) = &snapshot.metrics.flight {
        status = format!(
            " replay {} {} {} loss {}/{}/{}/{}/{} |{}",
            flight.phase.to_uppercase(),
            flight.source.as_deref().unwrap_or("incident"),
            flight.trigger_kind.as_deref().unwrap_or("armed"),
            flight.losses.kernel_ring,
            flight.losses.collector,
            flight.losses.ipc,
            flight.losses.renderer_channel,
            flight.losses.writer,
            status
        );
    }
    frame.write_status(&status);
    frame
}

fn proc_status(
    snapshot: &ModelSnapshot,
    proc: &ProcMetrics,
    width: u16,
    options: &ViewOptions,
) -> String {
    let state = if options.paused { " pause" } else { "" };
    let source = options.proc.unwrap_or_default();
    let cadence = options.proc.map_or_else(
        || "replay".to_owned(),
        |status| {
            format!(
                "cad {}/{}ms max{} miss{}",
                status.target_interval_ms,
                status.observed_interval_ms,
                status.max_interval_ms,
                status.missed_intervals
            )
        },
    );
    if width < 110 {
        format!(
            " {} evt/s cpu {} io {} +/- {}/{} tracked {} {} unread/vanish {}/{} refused/user {}/{} {}/{}{}",
            compact_magnitude(snapshot.metrics.events_per_second),
            compact_magnitude(proc.cpu_events_per_second),
            compact_magnitude(proc.io_events_per_second),
            compact_magnitude(proc.starts_per_second),
            compact_magnitude(proc.exits_per_second),
            source.tracked.max(proc.active_processes as u64),
            cadence,
            source.unreadable,
            source.vanished,
            source.source_dropped,
            options.dropped,
            short_view(options.view),
            short_mode(options.mode),
            state,
        )
    } else {
        format!(
            " {} proc evt/s  {} cpu  {} io  start/exit {}/{}  {} tracked  {}  unread/vanish {}/{}  refused/user {}/{}  {:?}/{:?}{}",
            compact_magnitude(snapshot.metrics.events_per_second),
            compact_magnitude(proc.cpu_events_per_second),
            compact_magnitude(proc.io_events_per_second),
            compact_magnitude(proc.starts_per_second),
            compact_magnitude(proc.exits_per_second),
            source.tracked.max(proc.active_processes as u64),
            cadence,
            source.unreadable,
            source.vanished,
            source.source_dropped,
            options.dropped,
            options.view,
            options.mode,
            state,
        )
        .to_lowercase()
    }
}

fn particle_overlay(
    snapshot: &ModelSnapshot,
    frame: &mut RenderFrame,
    field_height: u16,
    options: &ViewOptions,
) {
    let width = f64::from(frame.width.saturating_sub(1));
    let height = f64::from(field_height.saturating_sub(1));
    for particle in &snapshot.particles {
        let age = (snapshot.now - particle.born).max(0.0);
        if age > particle.lifetime {
            continue;
        }
        let life = (1.0 - age / particle.lifetime).clamp(0.0, 1.0);
        let x = particle.origin_x + particle.velocity_x * age;
        let y = (particle.origin_y + particle.velocity_y * age).rem_euclid(1.0);
        let intensity = (particle.energy * (life * life) as f32 * options.gain).clamp(0.04, 0.92);
        frame.put_overlay(
            (x * width).round() as i32,
            (y * height).round() as i32,
            particle_cell(particle, intensity, options.mode),
        );
    }
}

fn particle_cell(particle: &Particle, intensity: f32, mode: DisplayMode) -> Cell {
    let phase = ((particle.seed >> 17) & 3) as usize;
    let glyph = match (mode, particle.style) {
        (DisplayMode::Ascii, ParticleStyle::Ember) => ['.', ',', '\'', '`'][phase],
        (DisplayMode::Ascii, ParticleStyle::Fracture) => ['/', '\\', '*', '+'][phase],
        (DisplayMode::Ascii, ParticleStyle::Impact) => ['x', '*', '+', 'x'][phase],
        (DisplayMode::Ascii, ParticleStyle::Migration) => match particle.direction {
            Direction::Inbound => '<',
            Direction::Outbound => '>',
            Direction::Neutral | Direction::Unknown => '+',
        },
        (DisplayMode::Ansi, ParticleStyle::Ember) => ['·', '∙', '•', '✦'][phase],
        (DisplayMode::Ansi, ParticleStyle::Fracture) => ['╱', '╲', '✦', '∗'][phase],
        (DisplayMode::Ansi, ParticleStyle::Impact) => ['◆', '✕', '✦', '◇'][phase],
        (DisplayMode::Ansi, ParticleStyle::Migration) => match particle.direction {
            Direction::Inbound => '◂',
            Direction::Outbound => '▸',
            Direction::Neutral | Direction::Unknown => '◆',
        },
    };
    Cell {
        glyph,
        intensity,
        category: particle.category,
        direction: particle.direction,
    }
}

fn clean_zero(value: f64) -> f64 {
    if value.abs() < 0.05 { 0.0 } else { value }
}

fn flight_status(status: &FlightStatus) -> String {
    match status.state {
        FlightState::Disarmed => "rec off".to_owned(),
        FlightState::Armed => format!(
            "rec armed pre {:.1}s evict {}",
            status.retained_duration, status.pre_trigger_evictions
        ),
        FlightState::CapturingTail => format!(
            "rec triggered {} tail {:.1}/{:.1}s",
            status.trigger_kind.as_deref().unwrap_or("unknown"),
            status.tail_elapsed.min(status.tail_duration),
            status.tail_duration
        ),
        FlightState::Complete => format!("rec saved {}", short_path(&status.output)),
        FlightState::Cancelled => "rec cancelled".to_owned(),
        FlightState::Failed => "rec failed".to_owned(),
    }
}

fn short_path(path: &std::path::Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("incident.ndjson")
        .chars()
        .take(28)
        .collect()
}

fn tcp_status(
    snapshot: &ModelSnapshot,
    tcp: &TcpMetrics,
    width: u16,
    options: &ViewOptions,
) -> String {
    let state = if options.paused { " pause" } else { "" };
    if width < 110 {
        format!(
            " {} tcp/s rt {} tx/rx {}/{} flow {} loss {}/{}/{}/{} {}/{}{}",
            compact_magnitude(snapshot.metrics.events_per_second),
            compact_magnitude(tcp.retransmits_per_second),
            compact_magnitude(tcp.resets_sent_per_second),
            compact_magnitude(tcp.resets_received_per_second),
            tcp.active_pathological_flows,
            options.kernel_dropped,
            options.collector_dropped,
            options.ipc_dropped,
            options.dropped,
            short_view(options.view),
            short_mode(options.mode),
            state,
        )
    } else {
        format!(
            " {} tcp/s  {} retransmit  reset tx/rx {}/{}  {} flows  loss k/c/i/u {}/{}/{}/{}  {:?}/{:?}{}",
            compact_magnitude(snapshot.metrics.events_per_second),
            compact_magnitude(tcp.retransmits_per_second),
            compact_magnitude(tcp.resets_sent_per_second),
            compact_magnitude(tcp.resets_received_per_second),
            tcp.active_pathological_flows,
            options.kernel_dropped,
            options.collector_dropped,
            options.ipc_dropped,
            options.dropped,
            options.view,
            options.mode,
            state,
        )
        .to_lowercase()
    }
}

fn scheduler_status(
    snapshot: &ModelSnapshot,
    scheduler: &crate::model::SchedulerMetrics,
    width: u16,
    options: &ViewOptions,
) -> String {
    let state = if options.paused { " pause" } else { "" };
    if width < 100 {
        format!(
            " {} sched/s sw {} wk {} mg {} cpu {} loss {}/{}/{} scale k8k {}/{}{}",
            compact_magnitude(snapshot.metrics.events_per_second),
            compact_magnitude(scheduler.switches_per_second),
            compact_magnitude(scheduler.wakeups_per_second),
            compact_magnitude(scheduler.migrations_per_second),
            scheduler.active_cpus,
            options.kernel_dropped,
            options.collector_dropped,
            options.dropped,
            short_view(options.view),
            short_mode(options.mode),
            state,
        )
    } else {
        format!(
            " {} sched/s  {} switch  {} wake  {} migrate  {} cpu  loss k/c/u {}/{}/{}  scale knee8k fixed  {:?}/{:?}{}",
            compact_magnitude(snapshot.metrics.events_per_second),
            compact_magnitude(scheduler.switches_per_second),
            compact_magnitude(scheduler.wakeups_per_second),
            compact_magnitude(scheduler.migrations_per_second),
            scheduler.active_cpus,
            options.kernel_dropped,
            options.collector_dropped,
            options.dropped,
            options.view,
            options.mode,
            state,
        )
        .to_lowercase()
    }
}

fn short_view(view: ViewKind) -> &'static str {
    match view {
        ViewKind::Weather => "w",
        ViewKind::Waterfall => "f",
        ViewKind::Meter => "m",
    }
}

fn short_mode(mode: DisplayMode) -> &'static str {
    match mode {
        DisplayMode::Ansi => "ansi",
        DisplayMode::Ascii => "ascii",
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SchedulerVisual {
    Switch,
    Wake,
    Migrate,
}

fn scheduler_visual(category: u64) -> Option<SchedulerVisual> {
    if category == stable_hash(b"sched.switch") {
        Some(SchedulerVisual::Switch)
    } else if category == stable_hash(b"sched.wakeup") {
        Some(SchedulerVisual::Wake)
    } else if category == stable_hash(b"sched.migrate") {
        Some(SchedulerVisual::Migrate)
    } else {
        None
    }
}

fn scheduler_weight(snapshot: &ModelSnapshot, visual: SchedulerVisual) -> f64 {
    let Some(metrics) = &snapshot.metrics.scheduler else {
        return 0.08;
    };
    let rate = match visual {
        SchedulerVisual::Switch => metrics.switches_per_second,
        SchedulerVisual::Wake => metrics.wakeups_per_second,
        SchedulerVisual::Migrate => metrics.migrations_per_second,
    }
    .max(0.0);
    let compressed = rate / (rate + SCHEDULER_RATE_KNEE_PER_SECOND);
    compressed.sqrt().clamp(0.08, 0.98)
}

fn scheduler_cell(
    intensity: f32,
    activity: &Activity,
    visual: SchedulerVisual,
    mode: DisplayMode,
) -> Cell {
    if visual == SchedulerVisual::Switch {
        return visual_cell(intensity, activity.category, activity.direction, mode);
    }
    let glyph = match (mode, visual, activity.direction) {
        (DisplayMode::Ascii, SchedulerVisual::Wake, _) => '!',
        (DisplayMode::Ansi, SchedulerVisual::Wake, _) => '◉',
        (DisplayMode::Ascii, SchedulerVisual::Migrate, Direction::Inbound) => '<',
        (DisplayMode::Ascii, SchedulerVisual::Migrate, _) => '>',
        (DisplayMode::Ansi, SchedulerVisual::Migrate, Direction::Inbound) => '←',
        (DisplayMode::Ansi, SchedulerVisual::Migrate, _) => '→',
        (_, SchedulerVisual::Switch, _) => unreachable!(),
    };
    Cell {
        glyph,
        intensity: intensity.clamp(0.0, 1.0),
        category: activity.category,
        direction: activity.direction,
    }
}

fn weather(
    snapshot: &ModelSnapshot,
    frame: &mut RenderFrame,
    field_height: u16,
    options: &ViewOptions,
) {
    let width = f64::from(frame.width);
    let height = f64::from(field_height);
    let time_tick = (snapshot.now * 8.0).floor() as u64;
    for y in 0..field_height {
        for x in 0..frame.width {
            let weather_hash = u64::from(x).wrapping_mul(0x9e37)
                ^ u64::from(y).wrapping_mul(0x85eb)
                ^ (time_tick / 3);
            if weather_hash % 113 == 0 {
                frame.put(
                    i32::from(x),
                    i32::from(y),
                    visual_cell(0.08, weather_hash, Direction::Neutral, options.mode),
                );
            }
        }
    }

    for activity in &snapshot.activity {
        let age = (snapshot.now - activity.born).max(0.0);
        let life = (1.0 - age / (snapshot.decay_seconds * 2.5)).clamp(0.0, 1.0);
        if life <= 0.0 {
            continue;
        }
        if activity.category == stable_hash(crate::flight_recorder::TRIGGER_CATEGORY.as_bytes()) {
            trigger_marker(frame, field_height, life as f32, options.mode);
            continue;
        }
        if let Some(pathology) = tcp_visual(activity.category) {
            tcp_weather(
                activity,
                pathology,
                age,
                life,
                snapshot,
                frame,
                field_height,
                options,
            );
            continue;
        }
        let category = activity.category;
        let scheduler = scheduler_visual(category);
        let weight = scheduler.map_or_else(
            || ((activity.magnitude + 1.0).log2() / 12.0).clamp(0.12, 1.35),
            |visual| scheduler_weight(snapshot, visual),
        );
        let intensity = (life * weight * f64::from(options.gain)).clamp(0.03, 1.0) as f32;
        let phase = age / snapshot.decay_seconds;
        let anchor = (activity.flow % 10_000) as f64 / 10_000.0;
        let drift = width * 0.48 * phase;
        let x = match activity.direction {
            Direction::Outbound => width * 0.08 + width * anchor * 0.28 + drift,
            Direction::Inbound => width * 0.92 - width * anchor * 0.28 - drift,
            Direction::Neutral => {
                width * (0.22 + anchor * 0.56) + (phase * 7.0 + anchor * 9.0).sin() * width * 0.06
            }
            Direction::Unknown => {
                width * anchor + (phase * 4.0 + anchor * 5.0).cos() * width * 0.04
            }
        };
        let lane = (activity.lane % u64::from(field_height)) as f64;
        let y = (lane + (phase * 5.5 + (activity.flow % 31) as f64).sin() * height * 0.08)
            .rem_euclid(height);
        let velocity = match activity.direction {
            Direction::Inbound => -1.0,
            Direction::Outbound => 1.0,
            Direction::Neutral | Direction::Unknown => 0.35,
        };
        let trail = (3.0 + weight * 7.0) as i32;
        for step in 0..trail {
            let fade = 1.0 - step as f32 / trail as f32;
            let trail_x = x - f64::from(step) * velocity;
            let trail_y = y + (f64::from(step) * 0.32 + anchor * 8.0).sin() * 0.7;
            let cell = if step == 0 {
                scheduler.map_or_else(
                    || visual_cell(intensity * fade, category, activity.direction, options.mode),
                    |visual| scheduler_cell(intensity * fade, activity, visual, options.mode),
                )
            } else {
                visual_cell(intensity * fade, category, activity.direction, options.mode)
            };
            frame.put(trail_x.round() as i32, trail_y.round() as i32, cell);
        }
        if scheduler.is_none() && activity.magnitude > 1_200.0 {
            for radius in 1..=((weight * 3.0) as i32) {
                let echo = intensity * (0.65 / radius as f32);
                for dy in [-radius, radius] {
                    frame.put(
                        x.round() as i32,
                        y.round() as i32 + dy,
                        visual_cell(echo, category, activity.direction, options.mode),
                    );
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TcpVisual {
    Retransmit,
    ResetSent,
    ResetReceived,
}

fn tcp_visual(category: u64) -> Option<TcpVisual> {
    if category == stable_hash(b"tcp.retransmit") {
        Some(TcpVisual::Retransmit)
    } else if category == stable_hash(b"tcp.reset.send") {
        Some(TcpVisual::ResetSent)
    } else if category == stable_hash(b"tcp.reset.receive") {
        Some(TcpVisual::ResetReceived)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn tcp_weather(
    activity: &Activity,
    pathology: TcpVisual,
    age: f64,
    life: f64,
    snapshot: &ModelSnapshot,
    frame: &mut RenderFrame,
    field_height: u16,
    options: &ViewOptions,
) {
    let width = f64::from(frame.width);
    let height = f64::from(field_height);
    let anchor = (activity.flow % 10_000) as f64 / 10_000.0;
    let phase = age / snapshot.decay_seconds;
    let direction = match activity.direction {
        Direction::Inbound => -1.0,
        _ => 1.0,
    };
    let center_x = width * (0.18 + anchor * 0.64) + direction * phase.min(1.5) * width * 0.08;
    let center_y = (activity.lane % u64::from(field_height)) as f64
        + (phase * 3.0 + anchor * 7.0).sin() * height * 0.025;
    let weight = ((activity.magnitude + 1.0).log2() / 14.0).clamp(0.55, 1.25);
    let intensity = (life * weight * f64::from(options.gain)).clamp(0.08, 1.0) as f32;

    match pathology {
        TcpVisual::Retransmit => {
            let length = (9.0 + weight * 15.0).round() as i32;
            let mut previous_y = center_y.round() as i32;
            for step in 0..length {
                let centered = step - length / 2;
                let x = center_x.round() as i32 + (f64::from(centered) * direction).round() as i32;
                let fracture = activity
                    .flow
                    .wrapping_add((step as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
                let y = center_y.round() as i32 + (fracture % 5) as i32 - 2;
                let fade = 1.0 - (centered.unsigned_abs() as f32 / length as f32) * 0.55;
                let glyph = if y > previous_y {
                    '\\'
                } else if y < previous_y {
                    '/'
                } else if step % 5 == 0 {
                    '*'
                } else {
                    '-'
                };
                let low = previous_y.min(y);
                let high = previous_y.max(y);
                for bridge_y in low..=high {
                    frame.put(
                        x,
                        bridge_y,
                        pathology_cell(
                            intensity * fade,
                            activity,
                            options.mode,
                            if bridge_y == y { glyph } else { '|' },
                        ),
                    );
                }
                previous_y = y;
            }
        }
        TcpVisual::ResetSent => {
            let radius = (3.0 + weight * 4.0).round() as i32;
            let x = center_x.round() as i32;
            let y = center_y.round() as i32;
            for offset in -radius..=radius {
                let fade = 1.0 - offset.unsigned_abs() as f32 / (radius + 1) as f32;
                frame.put(
                    x + offset,
                    y,
                    pathology_cell(
                        intensity * fade,
                        activity,
                        options.mode,
                        if offset == 0 { 'X' } else { '-' },
                    ),
                );
            }
            for offset in 1..=radius / 2 + 1 {
                frame.put(
                    x + offset,
                    y - offset,
                    pathology_cell(intensity * 0.72, activity, options.mode, '/'),
                );
                frame.put(
                    x + offset,
                    y + offset,
                    pathology_cell(intensity * 0.72, activity, options.mode, '\\'),
                );
            }
        }
        TcpVisual::ResetReceived => {
            let radius = (3.0 + weight * 4.0).round() as i32;
            let x = center_x.round() as i32;
            let y = center_y.round() as i32;
            for offset in -radius..=radius {
                let fade = 1.0 - offset.unsigned_abs() as f32 / (radius + 1) as f32;
                frame.put(
                    x,
                    y + offset,
                    pathology_cell(
                        intensity * fade,
                        activity,
                        options.mode,
                        if offset == 0 { '!' } else { '|' },
                    ),
                );
            }
            for offset in 1..=radius {
                frame.put(
                    x - offset,
                    y,
                    pathology_cell(intensity * 0.62, activity, options.mode, '<'),
                );
            }
        }
    }
}

fn pathology_cell(
    intensity: f32,
    activity: &Activity,
    mode: DisplayMode,
    ascii_glyph: char,
) -> Cell {
    let glyph = match mode {
        DisplayMode::Ascii => ascii_glyph,
        DisplayMode::Ansi => match ascii_glyph {
            '/' => '╱',
            '\\' => '╲',
            '-' => '━',
            '|' => '┃',
            'X' => '✕',
            '!' => '◆',
            '<' => '◀',
            other => other,
        },
    };
    Cell {
        glyph,
        intensity: intensity.clamp(0.0, 1.0),
        category: activity.category,
        direction: activity.direction,
    }
}

fn waterfall(
    snapshot: &ModelSnapshot,
    frame: &mut RenderFrame,
    field_height: u16,
    options: &ViewOptions,
) {
    let history = snapshot.decay_seconds * 2.5;
    for activity in &snapshot.activity {
        let age = (snapshot.now - activity.born).max(0.0);
        if age > history {
            continue;
        }
        if activity.category == stable_hash(crate::flight_recorder::TRIGGER_CATEGORY.as_bytes()) {
            let x = (f64::from(frame.width.saturating_sub(1))
                * (1.0 - age / history).clamp(0.0, 1.0))
            .round() as i32;
            for y in 0..field_height {
                frame.put(
                    x,
                    i32::from(y),
                    marker_cell((1.0 - age / history) as f32, options.mode),
                );
            }
            continue;
        }
        let category = activity.category;
        let flow_band = (activity.flow % u64::from(field_height)) as u16;
        let category_band = (category % u64::from(field_height)) as u16;
        let y = (category_band * 2 + flow_band) / 3;
        let x = (f64::from(frame.width.saturating_sub(1)) * (1.0 - age / history).clamp(0.0, 1.0))
            .round() as i32;
        let scheduler = scheduler_visual(category);
        let weight = scheduler.map_or_else(
            || ((activity.magnitude + 1.0).log2() / 11.0).clamp(0.08, 1.0),
            |visual| scheduler_weight(snapshot, visual),
        );
        let intensity =
            (weight * f64::from(options.gain) * (1.0 - age / history)).clamp(0.03, 1.0) as f32;
        let cell = scheduler.map_or_else(
            || visual_cell(intensity, category, activity.direction, options.mode),
            |visual| scheduler_cell(intensity, activity, visual, options.mode),
        );
        frame.put(x, i32::from(y), cell);
        if let Some(pathology) = tcp_visual(category) {
            match pathology {
                TcpVisual::Retransmit => {
                    let offset = (activity.flow % 3) as i32 - 1;
                    frame.put(
                        x.saturating_sub(1),
                        i32::from(y) + offset,
                        pathology_cell(intensity * 0.8, activity, options.mode, '/'),
                    );
                    frame.put(
                        x.saturating_add(1),
                        i32::from(y) - offset,
                        pathology_cell(intensity * 0.8, activity, options.mode, '\\'),
                    );
                }
                TcpVisual::ResetSent => {
                    for offset in -2..=2 {
                        frame.put(
                            x + offset,
                            i32::from(y),
                            pathology_cell(
                                intensity,
                                activity,
                                options.mode,
                                if offset == 0 { 'X' } else { '-' },
                            ),
                        );
                    }
                }
                TcpVisual::ResetReceived => {
                    for offset in -2..=2 {
                        frame.put(
                            x,
                            i32::from(y) + offset,
                            pathology_cell(
                                intensity,
                                activity,
                                options.mode,
                                if offset == 0 { '!' } else { '|' },
                            ),
                        );
                    }
                }
            }
        }
        if scheduler.is_none() && activity.magnitude > 900.0 {
            frame.put(
                x,
                i32::from(y).saturating_sub(1),
                visual_cell(intensity * 0.65, category, activity.direction, options.mode),
            );
        }
    }
}

/// Prototype lane contract for the meter view. The temporal model deliberately
/// retains category hashes, not strings, so interpretation (label, gauge vs
/// rate, full-scale ceiling) lives here with the consumer, keyed by stable
/// hash — the same move as `tcp_visual`. Gauges carry a 0..1 ratio in event
/// magnitude; rate lanes carry per-sample byte deltas and are normalized by a
/// fixed prototype ceiling (calibrated-ish; discovery/config comes later).
struct MeterLane {
    category: &'static str,
    label: &'static str,
    gauge: bool,
    ceiling: f64,
    direction: Direction,
}

const METER_LANES: &[MeterLane] = &[
    MeterLane {
        category: "host.cpu",
        label: "cpu",
        gauge: true,
        ceiling: 1.0,
        direction: Direction::Neutral,
    },
    MeterLane {
        category: "host.memory",
        label: "mem",
        gauge: true,
        ceiling: 1.0,
        direction: Direction::Neutral,
    },
    MeterLane {
        category: "host.net.rx",
        label: "net rx",
        gauge: false,
        ceiling: 125_000_000.0,
        direction: Direction::Inbound,
    },
    MeterLane {
        category: "host.net.tx",
        label: "net tx",
        gauge: false,
        ceiling: 125_000_000.0,
        direction: Direction::Outbound,
    },
    // Deliberately "proc", not "disk": these are summed per-process accounted
    // I/O deltas (bounded tracking, no kernel/unattributed I/O), not host
    // storage throughput. A /proc/diskstats lane would be a separate source.
    MeterLane {
        category: "proc.io.read",
        label: "proc r",
        gauge: false,
        ceiling: 512.0 * 1024.0 * 1024.0,
        direction: Direction::Inbound,
    },
    MeterLane {
        category: "proc.io.write",
        label: "proc w",
        gauge: false,
        ceiling: 512.0 * 1024.0 * 1024.0,
        direction: Direction::Outbound,
    },
];

const METER_GAUGE_RELEASE_SECONDS: f64 = 1.2;
/// Preferred recency horizon for rate lanes. A time preference only — never a
/// rate denominator; rates always divide by actually covered duration.
const METER_RATE_TARGET_SECONDS: f64 = 1.0;
/// Staleness deadline for a gauge with no observed sample cadence yet.
const METER_GAUGE_STALE_FLOOR_SECONDS: f64 = 1.0;

struct MeterBar {
    label: String,
    level: f64,
    peak: f64,
    clipped: bool,
    category: u64,
    direction: Direction,
}

fn meter(
    snapshot: &ModelSnapshot,
    frame: &mut RenderFrame,
    field_height: u16,
    options: &ViewOptions,
) {
    match meter_bars(snapshot, f64::from(options.gain), options.meter_scale) {
        Some(bars) => draw_bars(frame, field_height, &bars, options.mode),
        None => meter_generic(snapshot, frame, field_height, options),
    }
}

/// Compute the six contract-lane bars from snapshot history alone. Returns
/// None when no known lane has any retained sample, so the caller can fall
/// back to the generic relative view. All time bases are event timestamps;
/// the configured sampler interval is never used as a denominator.
///
/// `rate_gain` (the user's +/- control) scales rate-lane values before the
/// `scale` projection maps them to bar height: perceptual takes the square
/// root — 1% of ceiling reads as a 10% bar, 25% as half height, saturation as
/// saturation — while linear is literal. Both are fixed pure functions, so
/// the same rate always draws the same height. A bar past full scale is
/// flagged clipped; since sqrt(x) > 1 iff x > 1, clipped means the true rate
/// exceeded the real ceiling in either mode. Gauge lanes ignore both knobs.
fn meter_bars(
    snapshot: &ModelSnapshot,
    rate_gain: f64,
    scale: MeterScale,
) -> Option<Vec<MeterBar>> {
    let retention = snapshot.decay_seconds * 2.5;
    let hashes: Vec<u64> = METER_LANES
        .iter()
        .map(|lane| stable_hash(lane.category.as_bytes()))
        .collect();
    // Chronological (oldest-first) per-lane sample lists, bounded by the
    // model's own activity ring.
    let mut samples: Vec<Vec<(f64, f64)>> = vec![Vec::new(); METER_LANES.len()];
    for activity in &snapshot.activity {
        let age = (snapshot.now - activity.born).max(0.0);
        if age > retention {
            continue;
        }
        if let Some(index) = hashes.iter().position(|hash| *hash == activity.category) {
            samples[index].push((activity.born, activity.magnitude));
        }
    }
    if samples.iter().all(Vec::is_empty) {
        return None;
    }
    Some(
        METER_LANES
            .iter()
            .enumerate()
            .map(|(index, lane)| {
                let lane_samples = &samples[index];
                let (level, peak) = if lane.gauge {
                    (
                        gauge_level(lane_samples, snapshot.now) / lane.ceiling,
                        lane_samples
                            .iter()
                            .map(|(_, value)| value / lane.ceiling)
                            .fold(0.0, f64::max),
                    )
                } else {
                    let raw_level =
                        rate_level(lane_samples, snapshot.now) / lane.ceiling * rate_gain.max(0.0);
                    let raw_peak = rate_peak(lane_samples) / lane.ceiling * rate_gain.max(0.0);
                    match scale {
                        MeterScale::Perceptual => (raw_level.sqrt(), raw_peak.sqrt()),
                        MeterScale::Linear => (raw_level, raw_peak),
                    }
                };
                MeterBar {
                    label: lane.label.to_owned(),
                    level: level.clamp(0.0, 1.0),
                    peak: peak.clamp(0.0, 1.0),
                    clipped: !lane.gauge && level > 1.0,
                    category: hashes[index],
                    direction: lane.direction,
                }
            })
            .collect(),
    )
}

/// Sample-and-hold gauge semantics: the newest observation stands verbatim
/// until it is stale, then decays. Staleness is judged against the observed
/// sample cadence (gap between the two newest samples), never a configured
/// interval. No max-over-history: a genuine drop shows immediately.
fn gauge_level(samples: &[(f64, f64)], now: f64) -> f64 {
    let Some(&(newest_born, value)) = samples.last() else {
        return 0.0;
    };
    let observed_gap = if samples.len() >= 2 {
        (newest_born - samples[samples.len() - 2].0).max(0.0)
    } else {
        0.0
    };
    let deadline = (observed_gap * 2.5).max(METER_GAUGE_STALE_FLOOR_SECONDS);
    let age = (now - newest_born).max(0.0);
    if age <= deadline {
        value
    } else {
        value * (1.0 - (age - deadline) / METER_GAUGE_RELEASE_SECONDS).max(0.0)
    }
}

/// Rate from actually covered duration. Walk newest-to-oldest until at least
/// METER_RATE_TARGET_SECONDS of span is covered (or samples run out), then
/// divide the summed deltas by the real span plus the oldest included delta's
/// own inter-arrival coverage. A delta that arrives after a stall therefore
/// spreads over the stall it covered instead of spiking a nominal window.
fn rate_level(samples: &[(f64, f64)], _now: f64) -> f64 {
    let Some(&(newest_born, _)) = samples.last() else {
        return 0.0;
    };
    let mut sum = 0.0;
    let mut count = 0_usize;
    let mut oldest_index = samples.len() - 1;
    for (index, &(born, magnitude)) in samples.iter().enumerate().rev() {
        sum += magnitude;
        count += 1;
        oldest_index = index;
        if count >= 2 && newest_born - born >= METER_RATE_TARGET_SECONDS {
            break;
        }
    }
    let span = (newest_born - samples[oldest_index].0).max(0.0);
    let covered = if count >= 2 {
        let oldest_coverage = if oldest_index > 0 {
            (samples[oldest_index].0 - samples[oldest_index - 1].0).max(0.0)
        } else {
            span / (count as f64 - 1.0)
        };
        // Epsilon floor: identical timestamps must not divide by ~zero.
        (span + oldest_coverage).max(0.05)
    } else {
        METER_RATE_TARGET_SECONDS
    };
    sum / covered
}

/// Retention-bounded peak from per-delta instantaneous rates, each delta
/// divided by its own actual inter-arrival gap. The first retained sample has
/// no observed baseline and is excluded rather than guessed.
fn rate_peak(samples: &[(f64, f64)]) -> f64 {
    samples
        .windows(2)
        .filter_map(|pair| {
            let gap = pair[1].0 - pair[0].0;
            (gap > 0.0).then(|| pair[1].1 / gap)
        })
        .fold(0.0, f64::max)
}

/// Fallback for sources with no known meter lanes: relative "loudness" bars
/// bucketed by category hash, normalized to the loudest bucket. Explicitly a
/// music-visualizer scale, not a calibrated one.
fn meter_generic(
    snapshot: &ModelSnapshot,
    frame: &mut RenderFrame,
    field_height: u16,
    options: &ViewOptions,
) {
    let retention = snapshot.decay_seconds * 2.5;
    let window = 1.0_f64.min(retention.max(0.25));
    let buckets = usize::from((frame.width / 8).clamp(4, 16));
    let mut sums = vec![0.0_f64; buckets];
    // Distinct categories that alias into one bucket are summed together and
    // the last writer's category/direction colors the bucket — accepted for a
    // relative fallback. Option instead of a 0 sentinel so a genuine category
    // hash of 0 is not misread as an empty bucket.
    let mut categories: Vec<Option<u64>> = vec![None; buckets];
    let mut directions = vec![Direction::Unknown; buckets];
    for activity in &snapshot.activity {
        let age = (snapshot.now - activity.born).max(0.0);
        if age > window {
            continue;
        }
        let index = (activity.category % buckets as u64) as usize;
        sums[index] += activity.magnitude;
        categories[index] = Some(activity.category);
        directions[index] = activity.direction;
    }
    let loudest = sums.iter().cloned().fold(0.0_f64, f64::max);
    if loudest <= 0.0 {
        return;
    }
    let bars: Vec<MeterBar> = (0..buckets)
        .map(|index| MeterBar {
            label: format!("{index:x}"),
            level: ((sums[index] / loudest) * f64::from(options.gain)).clamp(0.0, 1.0),
            peak: 0.0,
            clipped: false,
            category: categories[index].unwrap_or(index as u64),
            direction: directions[index],
        })
        .collect();
    draw_bars(frame, field_height, &bars, options.mode);
}

fn draw_bars(frame: &mut RenderFrame, field_height: u16, bars: &[MeterBar], mode: DisplayMode) {
    if bars.is_empty() || frame.width == 0 || field_height == 0 {
        return;
    }
    let label_row = field_height >= 3;
    let bar_rows = if label_row {
        field_height - 1
    } else {
        field_height
    };
    let columns = bars.len() as u16;
    let column_width = (frame.width / columns).max(1);
    let start_x = (frame.width.saturating_sub(column_width * columns)) / 2;
    for (index, bar) in bars.iter().enumerate() {
        let column_x = i32::from(start_x) + i32::from(column_width) * index as i32;
        let bar_width = i32::from(column_width.saturating_sub(2).clamp(1, 8));
        let bar_x = column_x + (i32::from(column_width) - bar_width) / 2;
        let level_rows = (bar.level.clamp(0.0, 1.0) * f64::from(bar_rows)).round() as i32;
        for row in 0..level_rows {
            let y = i32::from(bar_rows) - 1 - row;
            let intensity = 0.3 + 0.65 * (row + 1) as f32 / f32::from(bar_rows);
            for x in bar_x..bar_x + bar_width {
                frame.put(
                    x,
                    y,
                    visual_cell(intensity, bar.category, bar.direction, mode),
                );
            }
        }
        if level_rows == 0 {
            for x in bar_x..bar_x + bar_width {
                frame.put(
                    x,
                    i32::from(bar_rows) - 1,
                    Cell {
                        glyph: match mode {
                            DisplayMode::Ascii => '.',
                            DisplayMode::Ansi => '·',
                        },
                        intensity: 0.15,
                        category: bar.category,
                        direction: bar.direction,
                    },
                );
            }
        }
        if bar.clipped {
            // The bar is pinned past the display ceiling; say so rather than
            // letting a full bar read as "exactly at ceiling".
            for x in bar_x..bar_x + bar_width {
                frame.put(
                    x,
                    0,
                    Cell {
                        glyph: match mode {
                            DisplayMode::Ascii => '^',
                            DisplayMode::Ansi => '▲',
                        },
                        intensity: 0.95,
                        category: bar.category,
                        direction: bar.direction,
                    },
                );
            }
        }
        let peak_rows = (bar.peak.clamp(0.0, 1.0) * f64::from(bar_rows)).round() as i32;
        if peak_rows > level_rows && peak_rows >= 1 {
            let y = i32::from(bar_rows) - peak_rows;
            for x in bar_x..bar_x + bar_width {
                frame.put(
                    x,
                    y,
                    Cell {
                        glyph: match mode {
                            DisplayMode::Ascii => '-',
                            DisplayMode::Ansi => '─',
                        },
                        intensity: 0.85,
                        category: bar.category,
                        direction: bar.direction,
                    },
                );
            }
        }
        if label_row {
            let label: String = bar.label.chars().take(usize::from(column_width)).collect();
            let label_x = column_x
                + (i32::from(column_width) - i32::try_from(label.chars().count()).unwrap_or(0)) / 2;
            for (offset, glyph) in label.chars().enumerate() {
                frame.put(
                    label_x + offset as i32,
                    i32::from(field_height) - 1,
                    Cell {
                        glyph,
                        intensity: 0.45,
                        category: bar.category,
                        direction: Direction::Neutral,
                    },
                );
            }
        }
    }
}

fn trigger_marker(frame: &mut RenderFrame, field_height: u16, intensity: f32, mode: DisplayMode) {
    let x = i32::from(frame.width / 2);
    for y in 0..field_height {
        frame.put(x, i32::from(y), marker_cell(intensity, mode));
    }
}

fn marker_cell(intensity: f32, mode: DisplayMode) -> Cell {
    Cell {
        glyph: match mode {
            DisplayMode::Ascii => '|',
            DisplayMode::Ansi => '│',
        },
        intensity: intensity.clamp(0.25, 1.0),
        category: stable_hash(crate::flight_recorder::TRIGGER_CATEGORY.as_bytes()),
        direction: Direction::Neutral,
    }
}

fn visual_cell(intensity: f32, category: u64, direction: Direction, mode: DisplayMode) -> Cell {
    let clamped = intensity.clamp(0.0, 1.0);
    let glyph = match mode {
        DisplayMode::Ascii => {
            let index = (clamped * (ASCII_DENSITY.len() - 1) as f32).round() as usize;
            let density = ASCII_DENSITY[index] as char;
            if clamped > 0.72 {
                match category % 5 {
                    0 => '*',
                    1 => '#',
                    2 => '@',
                    3 => '+',
                    _ => density,
                }
            } else {
                density
            }
        }
        DisplayMode::Ansi => {
            let index = (clamped * (ANSI_DENSITY.len() - 1) as f32).round() as usize;
            if clamped > 0.78 && category % 4 == 0 {
                '◆'
            } else {
                ANSI_DENSITY[index]
            }
        }
    };
    Cell {
        glyph,
        intensity: clamped,
        category,
        direction,
    }
}

fn compact_magnitude(value: f64) -> String {
    if value.abs() < 0.5 {
        "0".to_owned()
    } else if value >= 1_000_000.0 {
        format!("{:.1}m", value / 1_000_000.0)
    } else if value >= 1_000.0 {
        format!("{:.1}k", value / 1_000.0)
    } else {
        format!("{value:.0}")
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        cli::ViewKind, event::NormalizedEvent, model::TemporalModel, source::demo::DemoSource,
    };

    use super::*;

    fn snapshot() -> ModelSnapshot {
        let mut model = TemporalModel::default();
        for (index, event) in DemoSource::new(42).take(180).enumerate() {
            model.ingest(event, index as f64 * 0.035);
        }
        model.snapshot()
    }

    fn options(view: ViewKind, mode: DisplayMode) -> ViewOptions {
        ViewOptions {
            mode,
            view,
            meter_scale: MeterScale::Perceptual,
            gain: 1.0,
            paused: false,
            malformed: 0,
            dropped: 0,
            kernel_dropped: 0,
            collector_dropped: 0,
            ipc_dropped: 0,
            flight: None,
            proc: None,
            particles: true,
            help: false,
        }
    }

    #[test]
    fn ascii_snapshot_is_strict_plain_ascii_without_escapes() {
        let frame = compose(
            &snapshot(),
            100,
            30,
            &options(ViewKind::Weather, DisplayMode::Ascii),
        );
        let text = frame.plain_text();
        assert!(text.is_ascii());
        assert!(!text.contains('\x1b'));
        assert!(
            text.bytes()
                .all(|byte| byte == b'\n' || (b' '..=b'~').contains(&byte))
        );
    }

    #[test]
    fn weather_and_waterfall_are_observably_distinct() {
        let snapshot = snapshot();
        let weather = compose(
            &snapshot,
            80,
            24,
            &options(ViewKind::Weather, DisplayMode::Ascii),
        );
        let waterfall = compose(
            &snapshot,
            80,
            24,
            &options(ViewKind::Waterfall, DisplayMode::Ascii),
        );
        let differing = weather
            .cells
            .iter()
            .zip(&waterfall.cells)
            .filter(|(left, right)| left.glyph != right.glyph)
            .count();
        assert!(differing > 100);
    }

    #[test]
    fn terminal_size_edges_do_not_panic() {
        for (width, height) in [(1, 1), (2, 1), (1, 2), (10, 3)] {
            let frame = compose(
                &snapshot(),
                width,
                height,
                &options(ViewKind::Weather, DisplayMode::Ascii),
            );
            assert_eq!(frame.cells.len(), usize::from(width) * usize::from(height));
        }
    }

    #[test]
    fn magnitude_and_direction_change_weather_output() {
        let mut low_model = TemporalModel::default();
        let mut low = DemoSource::new(2).next().unwrap();
        low.magnitude = 2.0;
        low.direction = Direction::Inbound;
        low_model.ingest(low.clone(), 0.0);
        low_model.advance(0.5);

        let mut high_model = TemporalModel::default();
        low.magnitude = 8_000.0;
        low.direction = Direction::Outbound;
        high_model.ingest(low, 0.0);
        high_model.advance(0.5);

        let low_frame = compose(
            &low_model.snapshot(),
            80,
            24,
            &options(ViewKind::Weather, DisplayMode::Ascii),
        );
        let high_frame = compose(
            &high_model.snapshot(),
            80,
            24,
            &options(ViewKind::Weather, DisplayMode::Ascii),
        );
        assert_ne!(low_frame.plain_text(), high_frame.plain_text());
    }

    fn scheduler_snapshot() -> ModelSnapshot {
        let mut model = TemporalModel::default();
        for line in include_str!("../examples/scheduler.ndjson").lines() {
            let event: NormalizedEvent = serde_json::from_str(line).unwrap();
            let now = event.timestamp.unwrap();
            model.ingest(event, now);
        }
        model.snapshot()
    }

    fn scheduler_pulse(
        category: &str,
        cpu: u32,
        timestamp: f64,
        semantic_count: u32,
        magnitude: f64,
        direction: Direction,
    ) -> NormalizedEvent {
        NormalizedEvent {
            v: crate::event::SCHEMA_VERSION,
            timestamp: Some(timestamp),
            category: category.to_owned(),
            origin: Some(format!("cpu:{}", cpu)),
            target: Some(format!("task:{}", cpu + 100)),
            magnitude,
            direction,
            labels: std::collections::BTreeMap::from([
                ("cpu".to_owned(), cpu.to_string()),
                ("event_count".to_owned(), semantic_count.to_string()),
                ("scheduler_kind".to_owned(), category.to_owned()),
                (
                    "synesthesia.event_count".to_owned(),
                    semantic_count.to_string(),
                ),
                ("synesthesia.lane".to_owned(), format!("cpu:{}", cpu)),
            ]),
        }
    }

    fn stormglass_scheduler_snapshot(
        switches_per_cpu_window: u32,
        wakeups_per_cpu_window: u32,
        migrations_per_cpu_window: u32,
    ) -> ModelSnapshot {
        let mut model = TemporalModel::default();
        for window in 0..30 {
            let timestamp = f64::from(window) * 0.033;
            for cpu in 0..12 {
                if switches_per_cpu_window > 0 {
                    model.ingest(
                        scheduler_pulse(
                            "sched.switch",
                            cpu,
                            timestamp,
                            switches_per_cpu_window,
                            f64::from(switches_per_cpu_window) * 64.0,
                            Direction::Neutral,
                        ),
                        timestamp,
                    );
                }
                if wakeups_per_cpu_window > 0 {
                    model.ingest(
                        scheduler_pulse(
                            "sched.wakeup",
                            cpu,
                            timestamp,
                            wakeups_per_cpu_window,
                            f64::from(wakeups_per_cpu_window) * 192.0,
                            Direction::Inbound,
                        ),
                        timestamp,
                    );
                }
                if migrations_per_cpu_window > 0 {
                    model.ingest(
                        scheduler_pulse(
                            "sched.migrate",
                            cpu,
                            timestamp,
                            migrations_per_cpu_window,
                            f64::from(migrations_per_cpu_window) * 2_048.0,
                            Direction::Outbound,
                        ),
                        timestamp,
                    );
                    model.ingest(
                        scheduler_pulse(
                            "sched.migrate",
                            (cpu + 1) % 12,
                            timestamp,
                            0,
                            f64::from(migrations_per_cpu_window) * 1_536.0,
                            Direction::Inbound,
                        ),
                        timestamp,
                    );
                }
            }
        }
        model.snapshot()
    }

    #[test]
    fn stormglass_fixed_scheduler_scale_is_monotonic_across_low_medium_and_extreme_rates() {
        let low = stormglass_scheduler_snapshot(1, 0, 0);
        let medium = stormglass_scheduler_snapshot(8, 0, 0);
        let extreme = stormglass_scheduler_snapshot(50, 0, 0);
        let low_weight = scheduler_weight(&low, SchedulerVisual::Switch);
        let medium_weight = scheduler_weight(&medium, SchedulerVisual::Switch);
        let extreme_weight = scheduler_weight(&extreme, SchedulerVisual::Switch);

        assert!(low_weight < medium_weight);
        assert!(medium_weight < extreme_weight);
        assert!(extreme_weight < 1.0);
    }

    #[test]
    fn stormglass_asymmetric_14k_scheduler_distributions_remain_materially_distinct() {
        // 30 windows/s * 12 CPUs: approximately 9k switches, 5k wakes,
        // and 360 migrations per second, then the inverse switch/wake mix.
        let switch_heavy = stormglass_scheduler_snapshot(25, 14, 1);
        let wake_heavy = stormglass_scheduler_snapshot(14, 25, 1);
        let render = |snapshot: &ModelSnapshot| {
            compose(
                snapshot,
                100,
                30,
                &options(ViewKind::Weather, DisplayMode::Ascii),
            )
        };
        let first = render(&switch_heavy);
        let second = render(&wake_heavy);
        let differing = first
            .cells
            .iter()
            .zip(&second.cells)
            .filter(|(left, right)| {
                left.glyph != right.glyph
                    || (left.intensity - right.intensity).abs() > 0.08
                    || left.direction != right.direction
            })
            .count();

        assert!(differing > 150, "only {differing} cells differed");
        assert!(switch_heavy.particles.len() < crate::model::MAX_PARTICLES);
        assert!(wake_heavy.particles.len() < crate::model::MAX_PARTICLES);
    }

    #[test]
    fn stormglass_switch_wake_and_migration_adversarial_shapes_keep_their_hierarchy() {
        let switch_heavy = stormglass_scheduler_snapshot(25, 1, 0);
        let wake_heavy = stormglass_scheduler_snapshot(4, 25, 0);
        let migration_burst = stormglass_scheduler_snapshot(0, 0, 8);

        let switch_metrics = switch_heavy.metrics.scheduler.as_ref().unwrap();
        assert!(switch_metrics.switches_per_second > switch_metrics.wakeups_per_second);
        let wake_metrics = wake_heavy.metrics.scheduler.as_ref().unwrap();
        assert!(wake_metrics.wakeups_per_second > wake_metrics.switches_per_second);
        let migration_metrics = migration_burst.metrics.scheduler.as_ref().unwrap();
        assert!(migration_metrics.migrations_per_second > 2_000.0);

        let switch_frame = compose(
            &switch_heavy,
            100,
            30,
            &options(ViewKind::Weather, DisplayMode::Ascii),
        );
        let wake_frame = compose(
            &wake_heavy,
            100,
            30,
            &options(ViewKind::Weather, DisplayMode::Ascii),
        );
        let migration_frame = compose(
            &migration_burst,
            100,
            30,
            &options(ViewKind::Weather, DisplayMode::Ascii),
        );
        assert_ne!(switch_frame.plain_text(), wake_frame.plain_text());
        assert!(wake_frame.plain_text().contains("!"));
        assert!(
            migration_frame.plain_text().contains("<")
                || migration_frame.plain_text().contains(">")
        );
        assert!(migration_burst.particles.len() < crate::model::MAX_PARTICLES);
    }

    #[test]
    fn stormglass_scheduler_semantics_and_nonzero_loss_boundaries_are_visible() {
        let snapshot = stormglass_scheduler_snapshot(25, 14, 1);
        let mut render_options = options(ViewKind::Weather, DisplayMode::Ascii);
        render_options.kernel_dropped = 2;
        render_options.collector_dropped = 3;
        render_options.dropped = 5;
        let rendered = compose(&snapshot, 180, 30, &render_options).plain_text();
        let status = rendered.lines().last().unwrap();

        assert!(rendered.contains("!"));
        assert!(rendered.contains("<") || rendered.contains(">"));
        assert!(status.contains("loss k/c/u 2/3/5"));
        assert!(status.contains("scale knee8k fixed"));
    }

    #[test]
    fn scheduler_fixture_snapshot_is_deterministic_and_has_clean_status() {
        let render = || {
            compose(
                &scheduler_snapshot(),
                80,
                24,
                &options(ViewKind::Weather, DisplayMode::Ascii),
            )
            .plain_text()
        };
        let first = render();
        assert_eq!(first, render());
        let status = first.lines().last().unwrap();
        assert!(status.contains("sched/s"));
        assert!(status.contains("loss 0/0/0"));
        assert!(!status.contains('@'));
    }

    #[test]
    fn scheduler_fixture_is_visibly_distinct_from_generic_lines() {
        let scheduler = compose(
            &scheduler_snapshot(),
            80,
            24,
            &options(ViewKind::Weather, DisplayMode::Ascii),
        );
        let generic = compose(
            &snapshot(),
            80,
            24,
            &options(ViewKind::Weather, DisplayMode::Ascii),
        );
        let differing = scheduler
            .cells
            .iter()
            .zip(&generic.cells)
            .filter(|(left, right)| left.glyph != right.glyph)
            .count();
        assert!(differing > 150);
    }

    fn tcp_fixture_snapshot() -> ModelSnapshot {
        let mut model = TemporalModel::default();
        for line in include_str!("../tests/fixtures/tcp-pathology.ndjson").lines() {
            let event: NormalizedEvent = serde_json::from_str(line).unwrap();
            let now = event.timestamp.unwrap();
            model.ingest(event, now);
        }
        model.snapshot()
    }

    fn proc_fixture_snapshot() -> ModelSnapshot {
        let mut model = TemporalModel::default();
        for line in include_str!("../tests/fixtures/proc-activity.ndjson").lines() {
            let event: NormalizedEvent = serde_json::from_str(line).unwrap();
            model.ingest(event.clone(), event.timestamp.unwrap());
        }
        model.snapshot()
    }

    #[test]
    fn proc_fixture_snapshot_is_deterministic_with_compact_source_status() {
        let mut proc_options = options(ViewKind::Weather, DisplayMode::Ascii);
        proc_options.proc = Some(ProcSourceStatus {
            target_interval_ms: 250,
            observed_interval_ms: 263,
            max_interval_ms: 904,
            missed_intervals: 2,
            tracked: 4,
            unreadable: 2,
            vanished: 1,
            source_dropped: 3,
        });
        let render = || compose(&proc_fixture_snapshot(), 100, 30, &proc_options).plain_text();
        let first = render();
        assert_eq!(first, render());
        let status = first.lines().last().unwrap();
        assert!(status.contains("evt/s"));
        assert!(status.contains("cad 250/263ms max904 miss2"));
        assert!(status.contains("unread/vanish 2/1"));
        assert!(status.contains("refused/user 3/0"));
        assert!(!status.contains('@'));
    }

    #[test]
    fn proc_cpu_and_io_have_distinct_directional_weather() {
        let base: NormalizedEvent = serde_json::from_str(
            include_str!("../tests/fixtures/proc-activity.ndjson")
                .lines()
                .nth(2)
                .unwrap(),
        )
        .unwrap();
        let render = |category: &str, direction: Direction| {
            let mut event = base.clone();
            event.category = category.to_owned();
            event.direction = direction;
            let mut model = TemporalModel::default();
            model.ingest(event, 0.0);
            let mut render_options = options(ViewKind::Weather, DisplayMode::Ascii);
            render_options.particles = false;
            compose(&model.snapshot(), 80, 24, &render_options).plain_text()
        };
        let cpu = render("proc.cpu", Direction::Neutral);
        let read = render("proc.io.read", Direction::Inbound);
        let write = render("proc.io.write", Direction::Outbound);
        assert_ne!(cpu, read);
        assert_ne!(read, write);
    }

    #[test]
    fn tcp_fixture_snapshot_is_deterministic_with_clean_loss_status() {
        let mut tcp_options = options(ViewKind::Weather, DisplayMode::Ascii);
        tcp_options.kernel_dropped = 2;
        tcp_options.collector_dropped = 3;
        tcp_options.ipc_dropped = 4;
        tcp_options.dropped = 5;
        let render = || compose(&tcp_fixture_snapshot(), 100, 30, &tcp_options).plain_text();
        let first = render();
        assert_eq!(first, render());
        let status = first.lines().last().unwrap();
        assert!(status.contains("tcp/s"));
        assert!(status.contains("loss 2/3/4/5"));
        assert!(!status.contains('@'));
    }

    #[test]
    fn retransmit_and_resets_have_distinct_ascii_impact_grammar() {
        let base: NormalizedEvent = serde_json::from_str(
            include_str!("../tests/fixtures/tcp-pathology.ndjson")
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap();
        let render = |category: &str, direction: Direction| {
            let mut event = base.clone();
            event.category = category.to_owned();
            event.direction = direction;
            let mut model = TemporalModel::default();
            model.ingest(event, 0.0);
            compose(
                &model.snapshot(),
                80,
                24,
                &options(ViewKind::Weather, DisplayMode::Ascii),
            )
            .plain_text()
        };
        let retransmit = render("tcp.retransmit", Direction::Outbound);
        let sent = render("tcp.reset.send", Direction::Outbound);
        let received = render("tcp.reset.receive", Direction::Inbound);
        assert!(retransmit.contains('/') || retransmit.contains('\\'));
        assert!(sent.contains('X'));
        assert!(received.contains('!'));
        assert_ne!(retransmit, sent);
        assert_ne!(sent, received);
    }

    #[test]
    fn retransmit_strike_occupies_its_stable_flow_lane() {
        let event: NormalizedEvent = serde_json::from_str(
            include_str!("../tests/fixtures/tcp-pathology.ndjson")
                .lines()
                .nth(2)
                .unwrap(),
        )
        .unwrap();
        let mut model = TemporalModel::default();
        model.ingest(event, 0.0);
        let snapshot = model.snapshot();
        let expected_y = (snapshot.activity[0].lane % 23) as i32;
        let frame = compose(
            &snapshot,
            80,
            24,
            &options(ViewKind::Weather, DisplayMode::Ascii),
        );
        assert!(frame.cells.iter().enumerate().any(|(index, cell)| {
            let y = (index / usize::from(frame.width)) as i32;
            cell.intensity > 0.7 && (y - expected_y).abs() <= 3
        }));
    }

    #[test]
    fn tcp_burst_remains_bounded_and_settle_clears_the_field() {
        let event: NormalizedEvent = serde_json::from_str(
            include_str!("../tests/fixtures/tcp-pathology.ndjson")
                .lines()
                .nth(7)
                .unwrap(),
        )
        .unwrap();
        let mut model = TemporalModel::new(0.5);
        for _ in 0..5_000 {
            model.ingest(event.clone(), 0.0);
        }
        assert_eq!(model.snapshot().activity.len(), 4_096);
        model.advance(2.0);
        assert!(model.snapshot().activity.is_empty());
    }

    #[test]
    fn flight_status_is_restrained_and_precedes_source_metrics() {
        let mut flight_options = options(ViewKind::Weather, DisplayMode::Ascii);
        flight_options.flight = Some(FlightStatus {
            state: FlightState::Armed,
            retained_events: 40,
            retained_bytes: 8_000,
            retained_duration: 8.4,
            pre_trigger_evictions: 12,
            tail_elapsed: 0.0,
            tail_duration: 5.0,
            trigger_kind: None,
            output: std::path::PathBuf::from("incident.ndjson"),
        });
        let rendered = compose(&tcp_fixture_snapshot(), 100, 30, &flight_options).plain_text();
        let status = rendered.lines().last().unwrap();
        assert!(status.starts_with(" rec armed pre 8.4s evict 12 |"));
        assert!(status.contains("tcp/s"));
        assert!(!status.contains('@'));
        assert!(!status.contains("-0.0"));
    }

    #[test]
    fn replay_trigger_marker_is_visible_and_phase_is_named() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/tcp-flight-incident.ndjson");
        let mut replay = crate::recording::ReplaySource::open(&path, 1.0).unwrap();
        let mut model = crate::model::TemporalModel::default();
        let mut now = 0.0;
        while let Some((delay, event)) = replay.next_timed().unwrap() {
            now += delay.as_secs_f64();
            model.ingest(event, now);
        }
        let rendered = compose(
            &model.snapshot(),
            100,
            30,
            &options(ViewKind::Waterfall, DisplayMode::Ascii),
        )
        .plain_text();
        assert!(rendered.lines().last().unwrap().contains("replay POST tcp"));
        let rows: Vec<_> = rendered.lines().take(29).collect();
        assert!((0..100).any(|column| {
            rows.iter()
                .filter(|row| row.chars().nth(column) == Some('|'))
                .count()
                > 10
        }));
    }

    #[test]
    fn particle_layer_is_deterministic_and_can_be_disabled_without_touching_the_field() {
        let snapshot = tcp_fixture_snapshot();
        let with_particles = compose(
            &snapshot,
            100,
            30,
            &options(ViewKind::Weather, DisplayMode::Ascii),
        );
        let mut disabled = options(ViewKind::Weather, DisplayMode::Ascii);
        disabled.particles = false;
        let without_particles = compose(&snapshot, 100, 30, &disabled);
        assert_ne!(with_particles, without_particles);
        assert_eq!(
            with_particles,
            compose(
                &snapshot,
                100,
                30,
                &options(ViewKind::Weather, DisplayMode::Ascii)
            )
        );

        let mut no_particle_snapshot = snapshot.clone();
        no_particle_snapshot.particles.clear();
        assert_eq!(
            without_particles,
            compose(&no_particle_snapshot, 100, 30, &disabled)
        );
    }

    #[test]
    fn ascii_and_ansi_particles_use_materially_different_glyphs() {
        let mut snapshot = tcp_fixture_snapshot();
        snapshot.activity.clear();
        let ascii = compose(
            &snapshot,
            100,
            30,
            &options(ViewKind::Weather, DisplayMode::Ascii),
        );
        let ansi = compose(
            &snapshot,
            100,
            30,
            &options(ViewKind::Weather, DisplayMode::Ansi),
        );
        let differing = ascii
            .cells
            .iter()
            .zip(&ansi.cells)
            .filter(|(left, right)| left.glyph != right.glyph)
            .count();
        assert!(differing >= 8);
        assert!(ascii.plain_text().is_ascii());
        assert!(!ascii.plain_text().contains('\x1b'));
    }

    fn meter_event(category: &str, magnitude: f64, direction: Direction) -> NormalizedEvent {
        NormalizedEvent {
            v: 1,
            timestamp: None,
            category: category.to_owned(),
            origin: Some("host".to_owned()),
            target: None,
            magnitude,
            direction,
            labels: std::collections::BTreeMap::from([(
                "synesthesia.lane".to_owned(),
                category.to_owned(),
            )]),
        }
    }

    #[test]
    fn meter_lanes_render_labeled_calibrated_ascii_bars_deterministically() {
        let mut model = TemporalModel::default();
        model.ingest(meter_event("host.cpu", 0.8, Direction::Neutral), 0.1);
        model.ingest(meter_event("host.memory", 0.5, Direction::Neutral), 0.1);
        model.ingest(
            meter_event("host.net.rx", 20_000_000.0, Direction::Inbound),
            0.1,
        );
        model.advance(0.2);
        let snapshot = model.snapshot();
        let render = || {
            compose(
                &snapshot,
                100,
                30,
                &options(ViewKind::Meter, DisplayMode::Ascii),
            )
            .plain_text()
        };
        let first = render();
        assert_eq!(first, render());
        assert!(first.is_ascii());
        assert!(!first.contains('\x1b'));
        for label in ["cpu", "mem", "net rx", "net tx", "proc r", "proc w"] {
            assert!(first.contains(label), "missing lane label {label}");
        }

        let mut busier = TemporalModel::default();
        busier.ingest(meter_event("host.cpu", 0.2, Direction::Neutral), 0.1);
        busier.ingest(meter_event("host.memory", 0.5, Direction::Neutral), 0.1);
        busier.ingest(
            meter_event("host.net.rx", 20_000_000.0, Direction::Inbound),
            0.1,
        );
        busier.advance(0.2);
        let lower = compose(
            &busier.snapshot(),
            100,
            30,
            &options(ViewKind::Meter, DisplayMode::Ascii),
        )
        .plain_text();
        assert_ne!(first, lower);
    }

    #[test]
    fn meter_peak_cap_outlives_a_dropped_level_within_retention() {
        let mut spiked = TemporalModel::default();
        spiked.ingest(meter_event("host.cpu", 0.9, Direction::Neutral), 0.0);
        spiked.ingest(meter_event("host.cpu", 0.1, Direction::Neutral), 2.0);
        spiked.advance(2.5);

        let mut quiet = TemporalModel::default();
        quiet.ingest(meter_event("host.cpu", 0.1, Direction::Neutral), 2.0);
        quiet.advance(2.5);

        let mut view_options = options(ViewKind::Meter, DisplayMode::Ascii);
        view_options.particles = false;
        let with_peak = compose(&spiked.snapshot(), 100, 30, &view_options).plain_text();
        let without_peak = compose(&quiet.snapshot(), 100, 30, &view_options).plain_text();
        assert_ne!(with_peak, without_peak);
        // The spike sample is old enough that its level released, so the
        // difference above the resting bar can only be the peak cap marker.
        let upper_with: String = with_peak.lines().take(10).collect();
        let upper_without: String = without_peak.lines().take(10).collect();
        assert!(upper_with.contains('-'));
        assert!(!upper_without.contains('-'));
    }

    // Regression obligations from the 2026-07-31 external review of the
    // frozen meter prototype (meter-review-kimi.txt). Findings 1 and 2.

    #[test]
    fn gauge_shows_newest_observation_not_recent_maximum() {
        // Review finding 2: after a genuine drop the old high sample must not
        // dominate or fabricate a release glide.
        let samples = [(1.75, 0.9), (2.0, 0.1)];
        assert_eq!(gauge_level(&samples, 2.1), 0.1);

        // Steady value holds exactly, without inter-sample sawtooth.
        let steady = [(0.0, 0.5), (0.25, 0.5), (0.5, 0.5)];
        assert_eq!(gauge_level(&steady, 0.6), 0.5);
    }

    #[test]
    fn gauge_holds_while_fresh_and_decays_only_when_stale() {
        // A lone observation holds verbatim inside the staleness floor...
        let lone = [(0.0, 0.8)];
        assert_eq!(gauge_level(&lone, 0.5), 0.8);
        // ...and decays to zero once long stale, rather than claiming the
        // level persists without evidence.
        assert_eq!(gauge_level(&lone, 3.0), 0.0);

        // With an observed 5s cadence, the deadline scales: a 4s-old sample
        // is still fresh, not decayed.
        let slow = [(0.0, 0.7), (5.0, 0.7)];
        assert_eq!(gauge_level(&slow, 9.0), 0.7);
    }

    #[test]
    fn rate_spreads_a_stall_covering_delta_over_its_actual_duration() {
        // Review finding 1: a delta arriving after a 5s stall carries 5s of
        // traffic and must not read as a 1-second burst.
        let samples = [
            (0.0, 100.0),
            (0.25, 100.0),
            (0.5, 100.0),
            (0.75, 100.0),
            (1.0, 100.0),
            (6.0, 2_000.0),
        ];
        let rate = rate_level(&samples, 6.0);
        // True average over the covered span is ~400 units/s; the pre-repair
        // code reported 2000+.
        assert!(rate > 250.0 && rate < 600.0, "rate was {rate}");
    }

    #[test]
    fn rate_peak_divides_each_delta_by_its_own_gap() {
        let samples = [(0.0, 100.0), (0.25, 100.0), (5.25, 2_000.0)];
        let peak = rate_peak(&samples);
        // 100/0.25 = 400 and 2000/5 = 400: the stall delta must not be
        // divided by a configured 250ms interval into a 8000 phantom peak.
        assert!((peak - 400.0).abs() < 1.0, "peak was {peak}");
    }

    #[test]
    fn rate_of_steady_stream_matches_throughput() {
        let samples: Vec<(f64, f64)> = (0..12)
            .map(|index| (f64::from(index) * 0.25, 250.0))
            .collect();
        let rate = rate_level(&samples, 3.0);
        // 250 units per 0.25s -> 1000 units/s.
        assert!((rate - 1_000.0).abs() < 150.0, "rate was {rate}");
    }

    #[test]
    fn perceptual_projection_is_sqrt_linear_is_literal_and_both_share_clipping() {
        let mut model = TemporalModel::default();
        model.ingest(meter_event("host.cpu", 0.5, Direction::Neutral), 0.1);
        // One lone 31.25 MB sample reads as 31.25 MB/s: exactly 25% of the
        // 125 MB/s (1 Gbit/s) ceiling.
        model.ingest(
            meter_event("host.net.rx", 31_250_000.0, Direction::Inbound),
            0.1,
        );
        model.advance(0.2);
        let snapshot = model.snapshot();

        let perceptual = meter_bars(&snapshot, 1.0, MeterScale::Perceptual).unwrap();
        let linear = meter_bars(&snapshot, 1.0, MeterScale::Linear).unwrap();
        // 25% of ceiling: half-height bar perceptually, quarter-height linearly.
        assert!((perceptual[2].level - 0.5).abs() < 0.01);
        assert!((linear[2].level - 0.25).abs() < 0.01);
        assert!(!perceptual[2].clipped && !linear[2].clipped);

        // Gauges are always linear and ignore gain and scale mode alike.
        assert_eq!(perceptual[0].level, 0.5);
        assert_eq!(linear[0].level, 0.5);
        assert_eq!(
            meter_bars(&snapshot, 4.0, MeterScale::Perceptual).unwrap()[0].level,
            0.5
        );

        // Same rate, same height: the projection is a fixed pure function.
        assert_eq!(
            meter_bars(&snapshot, 1.0, MeterScale::Perceptual).unwrap()[2].level,
            perceptual[2].level
        );
    }

    #[test]
    fn clipping_means_the_true_rate_exceeded_the_real_ceiling_in_both_modes() {
        let mut model = TemporalModel::default();
        // 200 MB/s against a 125 MB/s ceiling: over capacity, both modes.
        model.ingest(
            meter_event("host.net.rx", 200_000_000.0, Direction::Inbound),
            0.1,
        );
        model.advance(0.2);
        let snapshot = model.snapshot();
        for scale in [MeterScale::Perceptual, MeterScale::Linear] {
            let bars = meter_bars(&snapshot, 1.0, scale).unwrap();
            assert!(bars[2].clipped, "{scale:?} should clip");
            assert_eq!(bars[2].level, 1.0);
        }
        // Under-ceiling traffic never clips perceptually even though sqrt
        // raises the bar height.
        let mut modest = TemporalModel::default();
        modest.ingest(
            meter_event("host.net.rx", 90_000_000.0, Direction::Inbound),
            0.1,
        );
        modest.advance(0.2);
        let bars = meter_bars(&modest.snapshot(), 1.0, MeterScale::Perceptual).unwrap();
        assert!(!bars[2].clipped);
        assert!(bars[2].level > 0.8 && bars[2].level < 1.0);

        // The clip marker is visible at the top of a pinned lane.
        let frame = compose(
            &snapshot,
            100,
            30,
            &options(ViewKind::Meter, DisplayMode::Ascii),
        )
        .plain_text();
        assert!(frame.lines().next().unwrap().contains('^'));
    }

    #[test]
    fn meter_status_names_projection_and_only_non_neutral_gain() {
        let mut model = TemporalModel::default();
        model.ingest(meter_event("host.cpu", 0.5, Direction::Neutral), 0.1);
        model.advance(0.2);
        let render = |scale: MeterScale, gain: f32, view: ViewKind| {
            let mut view_options = options(view, DisplayMode::Ascii);
            view_options.meter_scale = scale;
            view_options.gain = gain;
            compose(&model.snapshot(), 100, 30, &view_options)
                .plain_text()
                .lines()
                .last()
                .unwrap()
                .to_owned()
        };
        let neutral = render(MeterScale::Perceptual, 1.0, ViewKind::Meter);
        assert!(neutral.contains("rate sqrt"));
        assert!(!neutral.contains(" x1.0"));
        assert!(render(MeterScale::Linear, 1.0, ViewKind::Meter).contains("rate lin"));
        assert!(render(MeterScale::Perceptual, 2.0, ViewKind::Meter).contains("rate sqrt x2.0"));
        assert!(!render(MeterScale::Perceptual, 1.0, ViewKind::Weather).contains("rate sqrt"));
    }

    #[test]
    fn meter_falls_back_to_relative_bars_for_unknown_categories() {
        let snapshot = snapshot();
        let render = || {
            compose(
                &snapshot,
                100,
                30,
                &options(ViewKind::Meter, DisplayMode::Ascii),
            )
            .plain_text()
        };
        let first = render();
        assert_eq!(first, render());
        assert!(first.is_ascii());
        let field: String = first.lines().take(29).collect();
        assert!(field.chars().any(|glyph| glyph != ' '));
        let weather = compose(
            &snapshot,
            100,
            30,
            &options(ViewKind::Weather, DisplayMode::Ascii),
        )
        .plain_text();
        assert_ne!(first, weather);
    }

    #[test]
    fn meter_terminal_size_edges_do_not_panic() {
        let mut model = TemporalModel::default();
        model.ingest(meter_event("host.cpu", 0.8, Direction::Neutral), 0.1);
        model.advance(0.2);
        let snapshot = model.snapshot();
        for (width, height) in [(1, 1), (2, 1), (1, 2), (10, 3), (6, 2), (100, 30)] {
            let frame = compose(
                &snapshot,
                width,
                height,
                &options(ViewKind::Meter, DisplayMode::Ascii),
            );
            assert_eq!(frame.cells.len(), usize::from(width) * usize::from(height));
        }
    }

    #[test]
    fn composing_particles_does_not_mutate_model_state() {
        let model_snapshot = snapshot();
        let before = model_snapshot.clone();
        let _ = compose(
            &model_snapshot,
            80,
            24,
            &options(ViewKind::Waterfall, DisplayMode::Ascii),
        );
        assert_eq!(model_snapshot, before);
    }
}
