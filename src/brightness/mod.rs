#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::DisplayBrightness;

#[cfg(not(target_os = "macos"))]
pub struct DisplayBrightness;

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
