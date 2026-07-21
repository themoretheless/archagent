use crate::brightness::DisplayBrightness;
use crate::sensor::LidSensor;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const DEFAULT_START_ANGLE: f32 = 90.0;
const DEFAULT_DARK_ANGLE: f32 = 15.0;
const DEFAULT_MIN_BRIGHTNESS: f32 = 0.08;
const DEFAULT_INTERVAL_MS: u64 = 50;
const DEFAULT_FADE_MS: u64 = 150;
const DEFAULT_HYSTERESIS_DEG: f32 = 4.0;
const WRITE_EPSILON: f32 = 0.005;
const BASELINE_REFRESH: Duration = Duration::from_secs(1);

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Options {
    start_angle: f32,
    dark_angle: f32,
    min_brightness: f32,
    interval_ms: u64,
    fade_ms: u64,
    hysteresis_deg: f32,
    dry_run: bool,
}

pub fn run(args: &[String]) -> Result<(), String> {
    let options = parse_args(args)?;
    install_stop_handlers()?;

    let sensor = LidSensor::open()?;
    let display = DisplayBrightness::open()?;
    let mut session = BrightnessSession::new(display, options.dry_run)?;
    let initial_angle = sensor.angle()? as f32;
    let mut applied = session.baseline;
    let mut dimming = initial_angle <= options.start_angle;
    let interval = Duration::from_millis(options.interval_ms);
    let max_sample_gap = interval.saturating_mul(4).max(Duration::from_millis(500));
    let mut last_sample = Instant::now();
    let mut last_baseline_refresh = last_sample;
    let mut sensor_failed = false;
    let mut last_reported_angle = None;

    println!(
        "Плавная яркость включена: затемнение от {:.0}° до {:.0}°, минимум {:.0}%{}. Остановка — Ctrl+C.",
        options.start_angle,
        options.dark_angle,
        options.min_brightness * 100.0,
        if options.dry_run { " (dry-run)" } else { "" }
    );

    while !STOP_REQUESTED.load(Ordering::Relaxed) {
        thread::sleep(interval);
        if STOP_REQUESTED.load(Ordering::Relaxed) {
            break;
        }

        let angle = match sensor.angle() {
            Ok(angle) => angle as f32,
            Err(error) => {
                if !sensor_failed {
                    session.restore()?;
                    applied = session.baseline;
                    dimming = false;
                    eprintln!("\nЯркость восстановлена: датчик временно недоступен ({error})");
                    sensor_failed = true;
                }
                continue;
            }
        };

        let now = Instant::now();
        let elapsed = now.saturating_duration_since(last_sample);
        if sensor_failed || elapsed > max_sample_gap {
            session.restore()?;
            applied = session.baseline;
            dimming = false;
            if sensor_failed {
                eprintln!("Датчик снова доступен.");
            } else {
                eprintln!("\nПосле паузы яркость восстановлена.");
            }
            sensor_failed = false;
        }
        last_sample = now;

        if dimming && angle >= options.start_angle + options.hysteresis_deg {
            session.restore()?;
            applied = session.baseline;
            dimming = false;
            last_baseline_refresh = now;
        } else if !dimming && angle <= options.start_angle {
            session.capture_baseline()?;
            applied = session.baseline;
            dimming = true;
        }

        if !dimming {
            if now.saturating_duration_since(last_baseline_refresh) >= BASELINE_REFRESH {
                session.capture_baseline()?;
                applied = session.baseline;
                last_baseline_refresh = now;
            }
        } else {
            let target = brightness_for_angle(angle, session.baseline, &options);
            if (target - applied).abs() >= WRITE_EPSILON {
                let next = smooth_brightness(applied, target, elapsed, options.fade_ms);
                session.apply(next)?;
                applied = next;
            }
        }

        if last_reported_angle != Some(angle) {
            print!(
                "\rУгол: {:>3.0}°  яркость: {:>3.0}%   ",
                angle,
                applied * 100.0
            );
            io::stdout()
                .flush()
                .map_err(|error| format!("ошибка вывода: {error}"))?;
            last_reported_angle = Some(angle);
        }
    }

    session.restore()?;
    println!("\nИсходная яркость восстановлена.");
    Ok(())
}

struct BrightnessSession {
    display: DisplayBrightness,
    baseline: f32,
    dry_run: bool,
    modified: bool,
}

impl BrightnessSession {
    fn new(display: DisplayBrightness, dry_run: bool) -> Result<Self, String> {
        let baseline = display.get()?;
        Ok(Self {
            display,
            baseline,
            dry_run,
            modified: false,
        })
    }

    fn capture_baseline(&mut self) -> Result<(), String> {
        self.baseline = self.display.get()?;
        self.modified = false;
        Ok(())
    }

    fn apply(&mut self, value: f32) -> Result<(), String> {
        if !self.dry_run {
            self.display.set(value)?;
            self.modified = true;
        }
        Ok(())
    }

    fn restore(&mut self) -> Result<(), String> {
        if self.modified {
            self.display.set(self.baseline)?;
            self.modified = false;
        }
        Ok(())
    }
}

impl Drop for BrightnessSession {
    fn drop(&mut self) {
        if self.modified {
            let _ = self.display.set(self.baseline);
        }
    }
}

fn brightness_for_angle(angle: f32, baseline: f32, options: &Options) -> f32 {
    if !angle.is_finite() || !baseline.is_finite() {
        return baseline;
    }
    let floor = baseline.min(options.min_brightness);
    let openness =
        ((angle - options.dark_angle) / (options.start_angle - options.dark_angle)).clamp(0.0, 1.0);
    let eased = openness * openness * (3.0 - 2.0 * openness);
    floor + (baseline - floor) * eased
}

fn smooth_brightness(previous: f32, target: f32, elapsed: Duration, fade_ms: u64) -> f32 {
    if fade_ms == 0 {
        return target;
    }
    let alpha = 1.0 - (-elapsed.as_secs_f32() / (fade_ms as f32 / 1_000.0)).exp();
    previous + (target - previous) * alpha.clamp(0.0, 1.0)
}

fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        start_angle: DEFAULT_START_ANGLE,
        dark_angle: DEFAULT_DARK_ANGLE,
        min_brightness: DEFAULT_MIN_BRIGHTNESS,
        interval_ms: DEFAULT_INTERVAL_MS,
        fade_ms: DEFAULT_FADE_MS,
        hysteresis_deg: DEFAULT_HYSTERESIS_DEG,
        dry_run: false,
    };
    let mut index = 0;

    while index < args.len() {
        match args[index].as_str() {
            "--dry-run" => {
                options.dry_run = true;
                index += 1;
            }
            "--start-angle" => {
                options.start_angle = parse_number(args, index, "--start-angle")?;
                index += 2;
            }
            "--dark-angle" => {
                options.dark_angle = parse_number(args, index, "--dark-angle")?;
                index += 2;
            }
            "--min-brightness" => {
                options.min_brightness = parse_number(args, index, "--min-brightness")?;
                index += 2;
            }
            "--hysteresis-deg" => {
                options.hysteresis_deg = parse_number(args, index, "--hysteresis-deg")?;
                index += 2;
            }
            "--interval-ms" => {
                options.interval_ms = parse_integer(args, index, "--interval-ms")?;
                index += 2;
            }
            "--fade-ms" => {
                options.fade_ms = parse_integer(args, index, "--fade-ms")?;
                index += 2;
            }
            unknown => return Err(format!("неизвестный параметр dim: {unknown:?}")),
        }
    }

    validate_options(options)
}

fn parse_number(args: &[String], index: usize, flag: &str) -> Result<f32, String> {
    args.get(index + 1)
        .ok_or_else(|| format!("после {flag} нужно число"))?
        .parse::<f32>()
        .map_err(|_| format!("после {flag} нужно число"))
}

fn parse_integer(args: &[String], index: usize, flag: &str) -> Result<u64, String> {
    args.get(index + 1)
        .ok_or_else(|| format!("после {flag} нужно целое число"))?
        .parse::<u64>()
        .map_err(|_| format!("после {flag} нужно целое число"))
}

fn validate_options(options: Options) -> Result<Options, String> {
    if !options.start_angle.is_finite()
        || !options.dark_angle.is_finite()
        || !(0.0..=180.0).contains(&options.dark_angle)
        || !(0.0..=180.0).contains(&options.start_angle)
        || options.dark_angle >= options.start_angle
    {
        return Err("углы должны быть от 0 до 180, а --dark-angle меньше --start-angle".into());
    }
    if !options.min_brightness.is_finite() || !(0.0..=1.0).contains(&options.min_brightness) {
        return Err("--min-brightness должен быть числом от 0 до 1".into());
    }
    if !options.hysteresis_deg.is_finite()
        || !(0.0..=30.0).contains(&options.hysteresis_deg)
        || options.start_angle + options.hysteresis_deg > 180.0
    {
        return Err("--hysteresis-deg должен быть от 0 до 30 и не выходить за 180°".into());
    }
    if !(20..=1_000).contains(&options.interval_ms) {
        return Err("--interval-ms должен быть от 20 до 1000".into());
    }
    if options.fade_ms > 5_000 {
        return Err("--fade-ms должен быть от 0 до 5000".into());
    }
    Ok(options)
}

#[cfg(target_os = "macos")]
fn install_stop_handlers() -> Result<(), String> {
    use std::ffi::c_int;

    const SIGINT: c_int = 2;
    const SIGTERM: c_int = 15;
    const SIG_ERR: usize = usize::MAX;

    #[link(name = "System")]
    unsafe extern "C" {
        fn signal(signal: c_int, handler: usize) -> usize;
    }

    unsafe extern "C" fn request_stop(_signal: c_int) {
        STOP_REQUESTED.store(true, Ordering::Relaxed);
    }

    STOP_REQUESTED.store(false, Ordering::Relaxed);
    let handler = request_stop as *const () as usize;
    let interrupt_result = unsafe { signal(SIGINT, handler) };
    let terminate_result = unsafe { signal(SIGTERM, handler) };
    if interrupt_result == SIG_ERR || terminate_result == SIG_ERR {
        return Err("не удалось установить обработчик завершения".into());
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn install_stop_handlers() -> Result<(), String> {
    STOP_REQUESTED.store(false, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Options {
        Options {
            start_angle: 90.0,
            dark_angle: 15.0,
            min_brightness: 0.08,
            interval_ms: 50,
            fade_ms: 150,
            hysteresis_deg: 4.0,
            dry_run: false,
        }
    }

    #[test]
    fn brightness_curve_hits_boundaries_and_is_monotonic() {
        let options = options();
        assert_eq!(brightness_for_angle(15.0, 1.0, &options), 0.08);
        assert_eq!(brightness_for_angle(90.0, 1.0, &options), 1.0);

        let mut previous = 0.0;
        for angle in 0..=180 {
            let value = brightness_for_angle(angle as f32, 1.0, &options);
            assert!((0.08..=1.0).contains(&value));
            assert!(value >= previous);
            previous = value;
        }
    }

    #[test]
    fn brightness_curve_never_raises_a_low_baseline() {
        let options = options();
        for angle in 0..=180 {
            assert_eq!(brightness_for_angle(angle as f32, 0.04, &options), 0.04);
        }
    }

    #[test]
    fn parses_and_validates_options() {
        let parsed = parse_args(&[
            "--start-angle".into(),
            "80".into(),
            "--dark-angle".into(),
            "10".into(),
            "--min-brightness".into(),
            "0.1".into(),
            "--dry-run".into(),
        ])
        .unwrap();
        assert_eq!(parsed.start_angle, 80.0);
        assert_eq!(parsed.dark_angle, 10.0);
        assert_eq!(parsed.min_brightness, 0.1);
        assert!(parsed.dry_run);

        assert!(
            parse_args(&[
                "--start-angle".into(),
                "10".into(),
                "--dark-angle".into(),
                "20".into(),
            ])
            .is_err()
        );
    }

    #[test]
    fn smoothing_reaches_target_immediately_when_disabled() {
        assert_eq!(
            smooth_brightness(1.0, 0.2, Duration::from_millis(50), 0),
            0.2
        );
        let smoothed = smooth_brightness(1.0, 0.2, Duration::from_millis(50), 150);
        assert!(smoothed < 1.0 && smoothed > 0.2);
    }
}
