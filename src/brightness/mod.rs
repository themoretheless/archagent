#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::{DisplayBrightness, KeyboardBrightness};

const DEFAULT_DISPLAY_STEP: f32 = 10.0;
const DEFAULT_KEYBOARD_STEPS: u8 = 1;

pub fn run(args: &[String]) -> Result<(), String> {
    match args {
        [target, action] if target == "screen" && action == "get" => {
            let value = DisplayBrightness::open()?.get()?;
            println!("{:.0}%", value * 100.0);
            Ok(())
        }
        [target, action, value] if target == "screen" && action == "set" => {
            set_screen(parse_percent(value)?)
        }
        [target, action] if target == "screen" && matches!(action.as_str(), "up" | "down") => {
            adjust_screen(action, DEFAULT_DISPLAY_STEP)
        }
        [target, action, step]
            if target == "screen" && matches!(action.as_str(), "up" | "down") =>
        {
            adjust_screen(action, parse_percent(step)?)
        }
        [target, action] if target == "keyboard" && matches!(action.as_str(), "up" | "down") => {
            adjust_keyboard(action, DEFAULT_KEYBOARD_STEPS)
        }
        [target, action, value] if target == "keyboard" && action == "set" => {
            set_keyboard(parse_percent(value)?)
        }
        [target, action, steps]
            if target == "keyboard" && matches!(action.as_str(), "up" | "down") =>
        {
            adjust_keyboard(action, parse_steps(steps)?)
        }
        _ => Err(usage().into()),
    }
}

fn set_screen(percent: f32) -> Result<(), String> {
    let display = DisplayBrightness::open()?;
    display.set(percent / 100.0)?;
    println!("Яркость экрана: {percent:.0}%");
    Ok(())
}

fn adjust_screen(action: &str, step: f32) -> Result<(), String> {
    let display = DisplayBrightness::open()?;
    let current = display.get()?;
    let direction = if action == "up" { 1.0 } else { -1.0 };
    let next = (current + direction * step / 100.0).clamp(0.0, 1.0);
    display.set(next)?;
    println!("Яркость экрана: {:.0}%", next * 100.0);
    Ok(())
}

fn adjust_keyboard(action: &str, steps: u8) -> Result<(), String> {
    let keyboard = KeyboardBrightness::open()?;
    keyboard.adjust(action == "up", steps)?;
    println!(
        "Яркость клавиатуры изменена на {steps} {}.",
        if steps == 1 {
            "шаг"
        } else {
            "шага(ов)"
        }
    );
    Ok(())
}

fn set_keyboard(percent: f32) -> Result<(), String> {
    let keyboard = KeyboardBrightness::open()?;
    keyboard.set(percent / 100.0)?;
    println!("Яркость клавиатуры: {percent:.0}%");
    Ok(())
}

fn parse_percent(value: &str) -> Result<f32, String> {
    let percent = value
        .parse::<f32>()
        .map_err(|_| "яркость и шаг экрана должны быть числом от 0 до 100".to_string())?;
    if !percent.is_finite() || !(0.0..=100.0).contains(&percent) {
        return Err("яркость и шаг экрана должны быть числом от 0 до 100".into());
    }
    Ok(percent)
}

fn parse_steps(value: &str) -> Result<u8, String> {
    let steps = value
        .parse::<u8>()
        .map_err(|_| "число шагов клавиатуры должно быть от 1 до 16".to_string())?;
    if !(1..=16).contains(&steps) {
        return Err("число шагов клавиатуры должно быть от 1 до 16".into());
    }
    Ok(steps)
}

fn usage() -> &'static str {
    "использование:\n  archagent brightness screen get\n  archagent brightness screen set PERCENT\n  archagent brightness screen up|down [PERCENT]\n  archagent brightness keyboard set PERCENT\n  archagent brightness keyboard up|down [STEPS]"
}

#[cfg(not(target_os = "macos"))]
pub struct DisplayBrightness;

#[cfg(not(target_os = "macos"))]
pub struct KeyboardBrightness;

#[cfg(not(target_os = "macos"))]
impl DisplayBrightness {
    pub fn open() -> Result<Self, String> {
        Err("управление яркостью пока реализовано только для macOS".into())
    }

    pub fn get(&self) -> Result<f32, String> {
        Err("управление яркостью пока реализовано только для macOS".into())
    }

    pub fn set(&self, _value: f32) -> Result<(), String> {
        Err("управление яркостью пока реализовано только для macOS".into())
    }
}

#[cfg(not(target_os = "macos"))]
impl KeyboardBrightness {
    pub fn open() -> Result<Self, String> {
        Err("управление яркостью клавиатуры пока реализовано только для macOS".into())
    }

    pub fn adjust(&self, _increase: bool, _steps: u8) -> Result<(), String> {
        Err("управление яркостью клавиатуры пока реализовано только для macOS".into())
    }

    pub fn set(&self, _value: f32) -> Result<(), String> {
        Err("управление яркостью клавиатуры пока реализовано только для macOS".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_percent() {
        assert_eq!(parse_percent("12.5"), Ok(12.5));
        assert!(parse_percent("-1").is_err());
        assert!(parse_percent("101").is_err());
        assert!(parse_percent("NaN").is_err());
    }

    #[test]
    fn validates_keyboard_steps() {
        assert_eq!(parse_steps("1"), Ok(1));
        assert_eq!(parse_steps("16"), Ok(16));
        assert!(parse_steps("0").is_err());
        assert!(parse_steps("17").is_err());
    }
}
