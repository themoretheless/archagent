use crate::sensor::LidSensor;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const DEFAULT_INTERVAL_MS: u64 = 40;
const DEFAULT_VOLUME: f32 = 0.35;
const VELOCITY_WINDOW: Duration = Duration::from_millis(650);
const DRAWER_IMPACT_ANGLE: f32 = 16.0;
const DRAWER_REARM_ANGLE: f32 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SoundPreset {
    Groan,
    Drawer,
}

impl SoundPreset {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "groan" => Ok(Self::Groan),
            "drawer" => Ok(Self::Drawer),
            _ => Err("--sound должен быть groan или drawer".into()),
        }
    }

    fn russian_name(self) -> &'static str {
        match self {
            Self::Groan => "кряхтение",
            Self::Drawer => "захлопывание ящика",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Options {
    interval_ms: u64,
    volume: f32,
    preview: bool,
    sound: SoundPreset,
}

pub fn run(args: &[String]) -> Result<(), String> {
    let options = parse_args(args)?;
    let audio = CreakAudio::start(options.volume, options.sound)?;

    if options.preview {
        return preview(&audio, options.sound);
    }

    follow_lid(&audio, options.interval_ms, options.sound)
}

fn follow_lid(audio: &CreakAudio, interval_ms: u64, sound: SoundPreset) -> Result<(), String> {
    let sensor = LidSensor::open()?;
    let initial_angle = sensor.angle()? as f32;
    audio.set_motion(initial_angle, 0.0);

    println!(
        "Звук «{}» включён, начальный угол {:.0}°. Двигайте крышку; остановка — Ctrl+C.",
        sound.russian_name(),
        initial_angle,
    );

    let interval = Duration::from_millis(interval_ms);
    let max_sample_gap = interval.saturating_mul(3);
    let mut last_angle = initial_angle;
    let mut velocity = 0.0_f32;
    let mut last_sample = Instant::now();
    let mut last_movement = last_sample;
    let mut history = VecDeque::from([(last_sample, initial_angle)]);
    let mut sensor_failed = false;

    loop {
        thread::sleep(interval);
        let angle = match sensor.angle() {
            Ok(angle) => angle as f32,
            Err(error) => {
                audio.silence();
                velocity = 0.0;
                if !sensor_failed {
                    eprintln!("Звук приостановлен: {error}");
                    sensor_failed = true;
                }
                continue;
            }
        };

        let now = Instant::now();
        let elapsed = now.saturating_duration_since(last_sample);
        if sensor_failed || elapsed > max_sample_gap {
            velocity = 0.0;
            last_angle = angle;
            last_movement = now;
            history.clear();
            sensor_failed = false;
        }

        history.push_back((now, angle));
        while history.len() > 2
            && now.saturating_duration_since(history.front().unwrap().0) > VELOCITY_WINDOW
        {
            history.pop_front();
        }

        if angle != last_angle {
            last_movement = now;
        }
        if let Some(&(oldest_time, oldest_angle)) = history.front() {
            let window = now.saturating_duration_since(oldest_time).as_secs_f32();
            let measured = if window > 0.08 {
                ((angle - oldest_angle) / window).clamp(-240.0, 240.0)
            } else {
                0.0
            };
            if measured.abs() >= 0.2 {
                velocity = velocity * 0.68 + measured * 0.32;
            } else if now.saturating_duration_since(last_movement) > VELOCITY_WINDOW {
                velocity *= 0.72;
                if velocity.abs() < 0.2 {
                    velocity = 0.0;
                }
            }
        }

        audio.set_motion(angle, velocity);
        if angle != last_angle {
            print!("\rУгол: {:>3.0}°  скорость: {:>6.1}°/с   ", angle, velocity);
            io::stdout()
                .flush()
                .map_err(|error| format!("ошибка вывода: {error}"))?;
        }
        last_angle = angle;
        last_sample = now;
    }
}

fn preview(audio: &CreakAudio, sound: SoundPreset) -> Result<(), String> {
    println!("Воспроизвожу короткий пример: {}...", sound.russian_name());
    let frame = Duration::from_millis(20);

    let frames = match sound {
        SoundPreset::Groan => 135,
        SoundPreset::Drawer => 105,
    };
    for step in 0..frames {
        let time = step as f32 * frame.as_secs_f32();
        let (angle, velocity) = preview_motion(sound, time);
        audio.set_motion(angle, velocity);
        thread::sleep(frame);
    }

    audio.silence();
    thread::sleep(Duration::from_millis(250));
    println!("Готово.");
    Ok(())
}

fn preview_motion(sound: SoundPreset, time: f32) -> (f32, f32) {
    match sound {
        SoundPreset::Groan if time < 1.15 => (35.0 + time * 58.0, 58.0),
        SoundPreset::Groan if time < 1.35 => (102.0, 0.0),
        SoundPreset::Groan if time < 2.5 => {
            let closing_time = time - 1.35;
            (102.0 - closing_time * 52.0, -52.0)
        }
        SoundPreset::Groan => (42.0, 0.0),
        SoundPreset::Drawer if time < 0.25 => (92.0, 0.0),
        SoundPreset::Drawer if time < 1.65 => {
            let closing_time = time - 0.25;
            (92.0 - closing_time * 65.0, -65.0)
        }
        SoundPreset::Drawer => (0.0, 0.0),
    }
}

fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        interval_ms: DEFAULT_INTERVAL_MS,
        volume: DEFAULT_VOLUME,
        preview: false,
        sound: SoundPreset::Groan,
    };
    let mut sound_seen = false;
    let mut index = 0;

    while index < args.len() {
        match args[index].as_str() {
            "--preview" => {
                if options.preview {
                    return Err("--preview указан дважды".into());
                }
                options.preview = true;
                index += 1;
            }
            "--interval-ms" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "после --interval-ms нужно число".to_string())?;
                options.interval_ms = parse_interval(value)?;
                index += 2;
            }
            "--volume" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "после --volume нужно число от 0 до 1".to_string())?;
                options.volume = value
                    .parse::<f32>()
                    .map_err(|_| "--volume должен быть числом от 0 до 1".to_string())?;
                if !options.volume.is_finite() || !(0.0..=1.0).contains(&options.volume) {
                    return Err("--volume должен быть числом от 0 до 1".into());
                }
                index += 2;
            }
            "--sound" => {
                if sound_seen {
                    return Err("--sound указан дважды".into());
                }
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "после --sound нужно указать groan или drawer".to_string())?;
                options.sound = SoundPreset::parse(value)?;
                sound_seen = true;
                index += 2;
            }
            unknown => return Err(format!("неизвестный параметр creak: {unknown:?}")),
        }
    }

    Ok(options)
}

fn parse_interval(value: &str) -> Result<u64, String> {
    let value = value
        .parse::<u64>()
        .map_err(|_| "--interval-ms должен быть целым числом".to_string())?;
    if !(20..=1_000).contains(&value) {
        return Err("--interval-ms должен быть от 20 до 1000".into());
    }
    Ok(value)
}

struct MotionState {
    angle: AtomicU32,
    velocity: AtomicU32,
}

impl MotionState {
    fn new() -> Self {
        Self {
            angle: AtomicU32::new(90.0_f32.to_bits()),
            velocity: AtomicU32::new(0.0_f32.to_bits()),
        }
    }

    fn set(&self, angle: f32, velocity: f32) {
        self.angle.store(angle.to_bits(), Ordering::Relaxed);
        self.velocity.store(velocity.to_bits(), Ordering::Relaxed);
    }

    fn get(&self) -> (f32, f32) {
        (
            f32::from_bits(self.angle.load(Ordering::Relaxed)),
            f32::from_bits(self.velocity.load(Ordering::Relaxed)),
        )
    }
}

struct CreakAudio {
    motion: Arc<MotionState>,
    _stream: cpal::Stream,
}

impl CreakAudio {
    fn start(volume: f32, sound: SoundPreset) -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| "аудиовыход не найден".to_string())?;
        let supported = device
            .default_output_config()
            .map_err(|error| format!("не удалось получить формат аудиовыхода: {error}"))?;

        let sample_format = supported.sample_format();
        let config = supported.config();
        let channels = usize::from(config.channels);
        if channels == 0 {
            return Err("аудиовыход сообщил нулевое число каналов".into());
        }

        let motion = Arc::new(MotionState::new());
        let stream = match sample_format {
            SampleFormat::F32 => {
                build_stream::<f32>(&device, config, Arc::clone(&motion), volume, sound)
            }
            SampleFormat::I16 => {
                build_stream::<i16>(&device, config, Arc::clone(&motion), volume, sound)
            }
            SampleFormat::U16 => {
                build_stream::<u16>(&device, config, Arc::clone(&motion), volume, sound)
            }
            other => Err(format!(
                "аудиовыход использует неподдерживаемый формат {other:?}"
            )),
        }?;
        stream
            .play()
            .map_err(|error| format!("не удалось запустить аудиопоток: {error}"))?;

        Ok(Self {
            motion,
            _stream: stream,
        })
    }

    fn set_motion(&self, angle: f32, velocity: f32) {
        self.motion.set(angle, velocity);
    }

    fn silence(&self) {
        let (angle, _) = self.motion.get();
        self.motion.set(angle, 0.0);
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    motion: Arc<MotionState>,
    volume: f32,
    sound: SoundPreset,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    let mut synth = CreakSynth::new(config.sample_rate as f32, volume, sound);
    device
        .build_output_stream(
            config,
            move |output: &mut [T], _| {
                let (angle, velocity) = motion.get();
                synth.set_motion(angle, velocity);
                for frame in output.chunks_mut(channels) {
                    let value = synth.next_sample();
                    for sample in frame {
                        *sample = T::from_sample(value);
                    }
                }
            },
            |error| eprintln!("Ошибка аудиопотока: {error}"),
            Some(Duration::from_secs(2)),
        )
        .map_err(|error| format!("не удалось создать аудиопоток: {error}"))
}

#[derive(Debug)]
struct CreakSynth {
    sound: SoundPreset,
    sample_rate: f32,
    gain: f32,
    amplitude: f32,
    target_amplitude: f32,
    slip_rate: f32,
    slip_countdown: f32,
    mode_phases: [f32; 3],
    mode_steps: [f32; 3],
    mode_amplitudes: [f32; 3],
    mode_decays: [f32; 3],
    burst_phase: f32,
    burst_step: f32,
    burst_amplitude: f32,
    burst_decay: f32,
    attack_coefficient: f32,
    release_coefficient: f32,
    last_angle: Option<f32>,
    drawer_armed: bool,
    impact_phase: f32,
    impact_step: f32,
    impact_amplitude: f32,
    impact_decay: f32,
    impact_click_phase: f32,
    impact_click_step: f32,
    impact_click_amplitude: f32,
    impact_click_decay: f32,
    random_seed: u32,
}

impl CreakSynth {
    fn new(sample_rate: f32, gain: f32, sound: SoundPreset) -> Self {
        let (mode_times, burst_time) = match sound {
            SoundPreset::Groan => ([0.34, 0.22, 0.13], 0.024),
            SoundPreset::Drawer => ([0.075, 0.045, 0.026], 0.014),
        };
        Self {
            sound,
            sample_rate,
            gain,
            amplitude: 0.0,
            target_amplitude: 0.0,
            slip_rate: 1.5,
            slip_countdown: 0.0,
            mode_phases: [0.0; 3],
            mode_steps: [0.0; 3],
            mode_amplitudes: [0.0; 3],
            mode_decays: [
                (-1.0 / (sample_rate * mode_times[0])).exp(),
                (-1.0 / (sample_rate * mode_times[1])).exp(),
                (-1.0 / (sample_rate * mode_times[2])).exp(),
            ],
            burst_phase: 0.0,
            burst_step: TAU * 440.0 / sample_rate,
            burst_amplitude: 0.0,
            burst_decay: (-1.0 / (sample_rate * burst_time)).exp(),
            attack_coefficient: 1.0 - (-1.0 / (sample_rate * 0.012)).exp(),
            release_coefficient: 1.0 - (-1.0 / (sample_rate * 0.11)).exp(),
            last_angle: None,
            drawer_armed: false,
            impact_phase: 0.0,
            impact_step: TAU * 105.0 / sample_rate,
            impact_amplitude: 0.0,
            impact_decay: (-1.0 / (sample_rate * 0.11)).exp(),
            impact_click_phase: 0.0,
            impact_click_step: TAU * 1_150.0 / sample_rate,
            impact_click_amplitude: 0.0,
            impact_click_decay: (-1.0 / (sample_rate * 0.012)).exp(),
            random_seed: 0x6d2b_79f5,
        }
    }

    fn set_motion(&mut self, angle: f32, velocity: f32) {
        if !angle.is_finite() || !velocity.is_finite() {
            self.target_amplitude = 0.0;
            return;
        }

        let angle = angle.clamp(0.0, 180.0);
        let velocity = velocity.clamp(-240.0, 240.0);
        let speed = velocity.abs();
        let direction = velocity.signum();
        let frequencies = match self.sound {
            SoundPreset::Groan => {
                self.target_amplitude = motion_amplitude(speed, 24.0);
                self.slip_rate = (0.65 + speed * 0.055).clamp(0.65, 7.0);
                self.burst_step = TAU * (360.0 + angle * 0.75 + speed * 0.55) / self.sample_rate;
                [
                    68.0 + angle * 0.14 + direction * 2.0,
                    126.0 + angle * 0.25 - direction * 3.0,
                    230.0 + angle * 0.46 + direction * 5.0,
                ]
            }
            SoundPreset::Drawer => {
                self.target_amplitude = motion_amplitude(speed, 42.0);
                self.slip_rate = (3.8 + speed * 0.15).clamp(3.8, 24.0);
                self.burst_step = TAU * (920.0 + angle * 1.8 + speed * 1.6) / self.sample_rate;
                if angle >= DRAWER_REARM_ANGLE {
                    self.drawer_armed = true;
                }
                if self.drawer_armed
                    && self
                        .last_angle
                        .is_some_and(|previous| previous > DRAWER_IMPACT_ANGLE)
                    && angle <= DRAWER_IMPACT_ANGLE
                    && velocity < -2.0
                {
                    self.trigger_drawer_impact();
                    self.drawer_armed = false;
                }
                [
                    330.0 + angle * 0.28 + direction * 12.0,
                    930.0 + angle * 0.82 - direction * 28.0,
                    2_050.0 + angle * 1.65 + direction * 45.0,
                ]
            }
        };
        for (step, frequency) in self.mode_steps.iter_mut().zip(frequencies) {
            *step = TAU * frequency / self.sample_rate;
        }
        self.last_angle = Some(angle);
    }

    fn next_sample(&mut self) -> f32 {
        let smoothing = if self.target_amplitude > self.amplitude {
            self.attack_coefficient
        } else {
            self.release_coefficient
        };
        self.amplitude += (self.target_amplitude - self.amplitude) * smoothing;

        if self.target_amplitude > 0.001 {
            self.slip_countdown -= 1.0;
            if self.slip_countdown <= 0.0 {
                self.trigger_slip();
            }
        } else {
            self.slip_countdown = 0.0;
        }

        let mut resonance = 0.0;
        for index in 0..self.mode_phases.len() {
            self.mode_phases[index] = wrap_phase(self.mode_phases[index] + self.mode_steps[index]);
            resonance += self.mode_phases[index].sin() * self.mode_amplitudes[index];
            self.mode_amplitudes[index] *= self.mode_decays[index];
        }

        self.burst_phase = wrap_phase(self.burst_phase + self.burst_step);
        let slip_transient = (self.burst_phase.sin()
            + (self.burst_phase * 2.0).sin() * 0.28
            + (self.burst_phase * 3.0).sin() * 0.12)
            * self.burst_amplitude;
        self.burst_amplitude *= self.burst_decay;

        self.impact_phase = wrap_phase(self.impact_phase + self.impact_step);
        let impact_tone = (self.impact_phase.sin() + (self.impact_phase * 2.0).sin() * 0.34)
            * self.impact_amplitude;
        self.impact_amplitude *= self.impact_decay;

        self.impact_click_phase = wrap_phase(self.impact_click_phase + self.impact_click_step);
        let impact_click = (self.impact_click_phase.sin()
            + (self.impact_click_phase * 2.0).sin() * 0.26)
            * self.impact_click_amplitude;
        self.impact_click_amplitude *= self.impact_click_decay;

        let raw = match self.sound {
            SoundPreset::Groan => resonance * 0.72 + slip_transient * 0.09,
            SoundPreset::Drawer => {
                resonance * 0.38 + slip_transient * 0.19 + impact_tone * 0.82 + impact_click * 0.32
            }
        } * self.gain;
        (raw / (1.0 + raw.abs())) * 0.72
    }

    fn trigger_slip(&mut self) {
        let interval_random = match self.sound {
            SoundPreset::Groan => 0.35 + self.next_random_unit() * 1.8,
            SoundPreset::Drawer => 0.45 + self.next_random_unit() * 0.8,
        };
        self.slip_countdown = self.sample_rate * interval_random / self.slip_rate;

        let (base_energy, motion_energy, weights) = match self.sound {
            SoundPreset::Groan => (0.12, 0.55, [0.9, 0.52, 0.24]),
            SoundPreset::Drawer => (0.16, 0.62, [0.34, 0.51, 0.42]),
        };
        let energy = (base_energy + self.amplitude * motion_energy)
            * (0.68 + self.next_random_unit() * 0.46);
        for (amplitude, weight) in self.mode_amplitudes.iter_mut().zip(weights) {
            *amplitude = (*amplitude + energy * weight).min(1.4);
        }
        let burst_weight = match self.sound {
            SoundPreset::Groan => 0.55,
            SoundPreset::Drawer => 0.82,
        };
        self.burst_phase = 0.0;
        self.burst_amplitude = (self.burst_amplitude + energy * burst_weight).min(1.2);
    }

    fn trigger_drawer_impact(&mut self) {
        self.impact_phase = 0.0;
        self.impact_amplitude = 1.0;
        self.impact_click_phase = 0.0;
        self.impact_click_amplitude = 1.0;
        for (amplitude, addition) in self.mode_amplitudes.iter_mut().zip([0.85, 0.65, 0.42]) {
            *amplitude = (*amplitude + addition).min(1.4);
        }
        self.burst_phase = 0.0;
        self.burst_amplitude = 1.1;
    }

    fn next_random_signed(&mut self) -> f32 {
        let mut value = self.random_seed;
        value ^= value << 13;
        value ^= value >> 17;
        value ^= value << 5;
        self.random_seed = value;
        (value as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    fn next_random_unit(&mut self) -> f32 {
        self.next_random_signed() * 0.5 + 0.5
    }
}

fn motion_amplitude(speed: f32, full_scale_speed: f32) -> f32 {
    if speed <= 0.2 {
        0.0
    } else {
        ((speed - 0.2) / full_scale_speed).sqrt().clamp(0.0, 1.0)
    }
}

fn wrap_phase(phase: f32) -> f32 {
    if phase >= TAU { phase - TAU } else { phase }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_creak_options() {
        let options = parse_args(&[
            "--preview".into(),
            "--sound".into(),
            "drawer".into(),
            "--volume".into(),
            "0.6".into(),
            "--interval-ms".into(),
            "50".into(),
        ])
        .unwrap();

        assert_eq!(
            options,
            Options {
                interval_ms: 50,
                volume: 0.6,
                preview: true,
                sound: SoundPreset::Drawer,
            }
        );
    }

    #[test]
    fn rejects_invalid_volume() {
        assert!(parse_args(&["--volume".into(), "2".into()]).is_err());
    }

    #[test]
    fn rejects_unknown_or_repeated_sound() {
        assert!(parse_args(&["--sound".into(), "bell".into()]).is_err());
        assert!(
            parse_args(&[
                "--sound".into(),
                "groan".into(),
                "--sound".into(),
                "drawer".into(),
            ])
            .is_err()
        );
    }

    #[test]
    fn synth_is_finite_bounded_and_fades() {
        let mut synth = CreakSynth::new(48_000.0, 0.35, SoundPreset::Groan);
        synth.set_motion(90.0, 45.0);
        let mut peak = 0.0_f32;
        for _ in 0..48_000 {
            let sample = synth.next_sample();
            assert!(sample.is_finite());
            peak = peak.max(sample.abs());
        }
        assert!(peak > 0.02 && peak <= 0.72);

        synth.set_motion(90.0, 0.0);
        let mut tail_peak = 0.0_f32;
        for _ in 0..48_000 {
            tail_peak = tail_peak.max(synth.next_sample().abs());
        }
        assert!(synth.amplitude < 0.01);
        assert!(tail_peak.is_finite());
    }

    #[test]
    fn synth_handles_slow_motion_and_invalid_input() {
        let mut synth = CreakSynth::new(44_100.0, 0.35, SoundPreset::Groan);
        synth.set_motion(80.0, 1.0);
        let slow_peak = (0..88_200)
            .map(|_| synth.next_sample().abs())
            .fold(0.0_f32, f32::max);
        assert!(slow_peak > 0.005);

        synth.set_motion(f32::NAN, f32::INFINITY);
        for _ in 0..44_100 {
            assert!(synth.next_sample().is_finite());
        }
    }

    #[test]
    fn stationary_synth_has_no_noise_floor() {
        for sound in [SoundPreset::Groan, SoundPreset::Drawer] {
            let mut synth = CreakSynth::new(48_000.0, 0.35, sound);
            synth.set_motion(90.0, 0.0);
            for _ in 0..48_000 {
                assert_eq!(synth.next_sample(), 0.0);
            }
        }
    }

    #[test]
    fn drawer_impact_triggers_once_near_closed_and_rearms() {
        let mut synth = CreakSynth::new(48_000.0, 0.35, SoundPreset::Drawer);
        synth.set_motion(4.0, -45.0);
        assert_eq!(synth.impact_amplitude, 0.0);
        assert!(!synth.drawer_armed);

        synth.set_motion(40.0, -45.0);
        assert_eq!(synth.impact_amplitude, 0.0);

        synth.set_motion(12.0, -45.0);
        assert!(!synth.drawer_armed);
        assert_eq!(synth.impact_amplitude, 1.0);
        let peak = (0..24_000)
            .map(|_| synth.next_sample().abs())
            .fold(0.0_f32, f32::max);
        assert!(peak > 0.05 && peak <= 0.72);

        let decayed = synth.impact_amplitude;
        synth.set_motion(10.0, -45.0);
        assert_eq!(synth.impact_amplitude, decayed);

        synth.set_motion(35.0, 20.0);
        assert!(synth.drawer_armed);
    }

    #[test]
    fn drawer_preview_crosses_impact_angle() {
        let (before, _) = preview_motion(SoundPreset::Drawer, 1.40);
        let (after, velocity) = preview_motion(SoundPreset::Drawer, 1.50);
        assert!(before > DRAWER_IMPACT_ANGLE);
        assert!(after <= DRAWER_IMPACT_ANGLE);
        assert!(velocity < 0.0);
    }
}
