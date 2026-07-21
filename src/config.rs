use serde::Deserialize;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_poll_interval_ms")]
    pub poll_interval_ms: u64,
    #[serde(default, rename = "rule")]
    pub rules: Vec<RuleConfig>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleConfig {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub min_angle: Option<f64>,
    pub max_angle: Option<f64>,
    #[serde(default = "default_hold_ms")]
    pub hold_ms: u64,
    #[serde(default = "default_hysteresis_deg")]
    pub hysteresis_deg: f64,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
}

fn default_poll_interval_ms() -> u64 {
    100
}

fn default_hold_ms() -> u64 {
    400
}

fn default_hysteresis_deg() -> f64 {
    5.0
}

fn default_true() -> bool {
    true
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let source = fs::read_to_string(path)
            .map_err(|error| format!("не удалось прочитать {}: {error}", path.display()))?;
        let config: Self = toml::from_str(&source)
            .map_err(|error| format!("ошибка в {}: {error}", path.display()))?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(20..=60_000).contains(&self.poll_interval_ms) {
            return Err("poll_interval_ms должен быть от 20 до 60000".into());
        }
        if self.rules.is_empty() {
            return Err("конфигурация должна содержать хотя бы один [[rule]]".into());
        }

        let mut names = HashSet::new();
        for rule in &self.rules {
            rule.validate()?;
            if !names.insert(rule.name.as_str()) {
                return Err(format!("имя правила повторяется: {:?}", rule.name));
            }
        }
        Ok(())
    }
}

impl RuleConfig {
    fn validate(&self) -> Result<(), String> {
        let prefix = || format!("правило {:?}", self.name);

        if self.name.trim().is_empty() {
            return Err("имя правила не может быть пустым".into());
        }
        if self.min_angle.is_none() && self.max_angle.is_none() {
            return Err(format!(
                "{}: задайте min_angle, max_angle или обе границы",
                prefix()
            ));
        }
        for (field, value) in [("min_angle", self.min_angle), ("max_angle", self.max_angle)] {
            if let Some(value) = value
                && (!value.is_finite() || !(0.0..=360.0).contains(&value))
            {
                return Err(format!(
                    "{}: {field} должен быть конечным числом от 0 до 360",
                    prefix()
                ));
            }
        }
        if let (Some(min), Some(max)) = (self.min_angle, self.max_angle)
            && min > max
        {
            return Err(format!(
                "{}: min_angle не может быть больше max_angle",
                prefix()
            ));
        }
        if !self.hysteresis_deg.is_finite() || !(0.0..=90.0).contains(&self.hysteresis_deg) {
            return Err(format!(
                "{}: hysteresis_deg должен быть от 0 до 90",
                prefix()
            ));
        }
        if self.hold_ms > 600_000 {
            return Err(format!("{}: hold_ms слишком велик", prefix()));
        }
        if self.program.trim().is_empty() {
            return Err(format!("{}: program не может быть пустым", prefix()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_validates_config() {
        let config: Config = toml::from_str(
            r#"
                poll_interval_ms = 80

                [[rule]]
                name = "near-closed"
                max_angle = 25
                program = "/usr/bin/true"
            "#,
        )
        .unwrap();

        config.validate().unwrap();
        assert_eq!(config.rules[0].hold_ms, 400);
        assert_eq!(config.rules[0].hysteresis_deg, 5.0);
    }

    #[test]
    fn rejects_rule_without_angle_boundary() {
        let config: Config = toml::from_str(
            r#"
                [[rule]]
                name = "bad"
                program = "/usr/bin/true"
            "#,
        )
        .unwrap();

        assert!(config.validate().unwrap_err().contains("min_angle"));
    }
}
