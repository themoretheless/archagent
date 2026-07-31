mod brightness;
mod config;
mod creak;
mod dim;
mod engine;
mod sensor;

use config::Config;
use engine::RuleEngine;
use sensor::LidSensor;
use std::env;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

const DEFAULT_CONFIG_PATH: &str = "archagent.toml";

fn main() {
    if let Err(error) = run_cli(env::args().skip(1).collect()) {
        eprintln!("Ошибка: {error}");
        std::process::exit(1);
    }
}

fn run_cli(args: Vec<String>) -> Result<(), String> {
    match args.first().map(String::as_str) {
        None | Some("help" | "--help" | "-h") => {
            print_help();
            Ok(())
        }
        Some("angle") if args.len() == 1 => print_angle(),
        Some("monitor") => monitor(&args[1..]),
        Some("creak") => creak::run(&args[1..]),
        Some("dim") => dim::run(&args[1..]),
        Some("brightness") => brightness::run(&args[1..]),
        Some("check") => check_config(&args[1..]),
        Some("run") => run_daemon(&args[1..]),
        Some(command) => Err(format!(
            "неизвестная команда {command:?}\n\n{}",
            short_usage()
        )),
    }
}

fn print_angle() -> Result<(), String> {
    let sensor = LidSensor::open()?;
    println!("{:.0}°", sensor.angle()?);
    Ok(())
}

fn monitor(args: &[String]) -> Result<(), String> {
    let interval_ms = parse_monitor_args(args)?;
    let sensor = LidSensor::open()?;
    println!("Датчик найден. Меняйте угол крышки; остановка — Ctrl+C.");

    let mut last_angle = None;
    loop {
        match sensor.angle() {
            Ok(angle) if last_angle != Some(angle) => {
                print!("\rУгол: {:>3.0}°   ", angle);
                io::stdout()
                    .flush()
                    .map_err(|error| format!("ошибка вывода: {error}"))?;
                last_angle = Some(angle);
            }
            Ok(_) => {}
            Err(error) => eprintln!("\nОшибка чтения: {error}"),
        }
        thread::sleep(Duration::from_millis(interval_ms));
    }
}

fn check_config(args: &[String]) -> Result<(), String> {
    let path = parse_config_path(args)?;
    let config = Config::load(&path)?;
    let enabled = config.rules.iter().filter(|rule| rule.enabled).count();
    println!(
        "Конфигурация корректна: {} правил, из них {} включено.",
        config.rules.len(),
        enabled
    );
    Ok(())
}

fn run_daemon(args: &[String]) -> Result<(), String> {
    let (path, dry_run) = parse_run_args(args)?;
    let config = Config::load(&path)?;
    let sensor = LidSensor::open()?;
    let mut engines: Vec<_> = config
        .rules
        .iter()
        .filter(|rule| rule.enabled)
        .cloned()
        .map(RuleEngine::new)
        .collect();

    if engines.is_empty() {
        return Err("в конфигурации нет включённых правил".into());
    }

    let initial_angle = sensor.angle()?;
    let now = Instant::now();
    for engine in &mut engines {
        engine.update(initial_angle, now);
    }

    println!(
        "Датчик найден, начальный угол {:.0}°. Запущено правил: {}{}.\nОстановка — Ctrl+C.",
        initial_angle,
        engines.len(),
        if dry_run { " (dry-run)" } else { "" }
    );

    let interval = Duration::from_millis(config.poll_interval_ms);
    let max_sample_gap = interval.saturating_mul(3);
    let mut last_sample_at = now;
    let mut last_sample_wall = SystemTime::now();
    let mut sensor_failed = false;
    loop {
        let angle = match sensor.angle() {
            Ok(angle) => {
                if sensor_failed {
                    eprintln!("Чтение датчика восстановлено.");
                    sensor_failed = false;
                }
                angle
            }
            Err(error) => {
                if !sensor_failed {
                    eprintln!("Чтение датчика приостановлено: {error}");
                    sensor_failed = true;
                }
                for engine in &mut engines {
                    engine.reset_after_sensor_gap();
                }
                thread::sleep(interval);
                continue;
            }
        };

        let now = Instant::now();
        let wall_now = SystemTime::now();
        let wall_gap = wall_now
            .duration_since(last_sample_wall)
            .unwrap_or_default();
        if now.saturating_duration_since(last_sample_at) > max_sample_gap
            || wall_gap > max_sample_gap
        {
            eprintln!("Обнаружен разрыв измерений; незавершённые срабатывания сброшены.");
            for engine in &mut engines {
                engine.reset_after_sensor_gap();
            }
        }
        last_sample_at = now;
        last_sample_wall = wall_now;
        for engine in &mut engines {
            if engine.update(angle, now) {
                trigger(engine, angle, dry_run);
            }
        }
        thread::sleep(interval);
    }
}

fn trigger(engine: &RuleEngine, angle: f64, dry_run: bool) {
    let rule = engine.rule();
    let rendered = std::iter::once(&rule.program)
        .chain(rule.args.iter())
        .map(|part| format!("{part:?}"))
        .collect::<Vec<_>>()
        .join(" ");

    if dry_run {
        println!(
            "[dry-run] правило {:?}, угол {:.0}° -> {rendered}",
            rule.name, angle
        );
        return;
    }

    println!("Правило {:?}, угол {:.0}° -> {rendered}", rule.name, angle);
    let name = rule.name.clone();
    let program = rule.program.clone();
    let args = rule.args.clone();
    thread::spawn(move || match Command::new(&program).args(&args).status() {
        Ok(status) if status.success() => {}
        Ok(status) => eprintln!("Действие правила {name:?} завершилось со статусом {status}"),
        Err(error) => eprintln!("Не удалось запустить действие правила {name:?}: {error}"),
    });
}

fn parse_monitor_args(args: &[String]) -> Result<u64, String> {
    match args {
        [] => Ok(100),
        [flag, value] if flag == "--interval-ms" => parse_interval(value),
        _ => Err("использование: archagent monitor [--interval-ms N]".into()),
    }
}

fn parse_interval(value: &str) -> Result<u64, String> {
    let value: u64 = value
        .parse()
        .map_err(|_| "--interval-ms должен быть целым числом".to_string())?;
    if !(20..=60_000).contains(&value) {
        return Err("--interval-ms должен быть от 20 до 60000".into());
    }
    Ok(value)
}

fn parse_config_path(args: &[String]) -> Result<PathBuf, String> {
    match args {
        [] => Ok(PathBuf::from(DEFAULT_CONFIG_PATH)),
        [path] => Ok(PathBuf::from(path)),
        _ => Err("использование: archagent check [CONFIG]".into()),
    }
}

fn parse_run_args(args: &[String]) -> Result<(PathBuf, bool), String> {
    let mut path = Path::new(DEFAULT_CONFIG_PATH).to_path_buf();
    let mut path_seen = false;
    let mut dry_run = false;

    for arg in args {
        if arg == "--dry-run" {
            if dry_run {
                return Err("--dry-run указан дважды".into());
            }
            dry_run = true;
        } else if arg.starts_with('-') {
            return Err(format!("неизвестный параметр {arg:?}"));
        } else if path_seen {
            return Err("можно указать только один путь к конфигурации".into());
        } else {
            path = PathBuf::from(arg);
            path_seen = true;
        }
    }
    Ok((path, dry_run))
}

fn print_help() {
    println!(
        "Archagent — действия по углу крышки MacBook\n\n{}\n\n\
         Команды:\n  \
           angle                         показать текущий угол\n  \
           monitor [--interval-ms N]     показывать угол в реальном времени\n  \
           creak [OPTIONS]               озвучивать движение крышки\n  \
           dim [OPTIONS]                 уменьшать яркость при закрытии\n  \
           brightness TARGET ACTION      изменить яркость экрана или клавиатуры\n  \
           check [CONFIG]                проверить TOML-конфигурацию\n  \
           run [CONFIG] [--dry-run]      следить за углом и запускать действия\n\n\
         Для creak: --sound groan|drawer, --preview, --volume 0..1.\n\
         Для dim: --start-angle 90, --dark-angle 15, --min-brightness 0.08.\n\
         Для brightness: screen get|set|up|down; keyboard set|up|down.\n\
         По умолчанию CONFIG — archagent.toml.",
        short_usage()
    );
}

fn short_usage() -> &'static str {
    "Использование: archagent <angle|monitor|creak|dim|brightness|check|run|help>"
}
