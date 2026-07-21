#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::LidSensor;

#[cfg(not(target_os = "macos"))]
pub struct LidSensor;

#[cfg(not(target_os = "macos"))]
impl LidSensor {
    pub fn open() -> Result<Self, String> {
        Err("чтение угла крышки пока реализовано только для macOS".into())
    }

    pub fn angle(&self) -> Result<f64, String> {
        Err("чтение угла крышки пока реализовано только для macOS".into())
    }
}
