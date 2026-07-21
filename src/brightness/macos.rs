use std::ffi::{CStr, c_char, c_int, c_void};

type DisplayId = u32;
type GetBrightnessFn = unsafe extern "C" fn(DisplayId, *mut f32) -> i32;
type SetBrightnessFn = unsafe extern "C" fn(DisplayId, f32) -> i32;

const DISPLAY_LIMIT: usize = 16;
const RTLD_LAZY: c_int = 0x1;
const RTLD_LOCAL: c_int = 0x4;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGGetActiveDisplayList(
        max_displays: u32,
        active_displays: *mut DisplayId,
        display_count: *mut u32,
    ) -> i32;
    fn CGDisplayIsBuiltin(display: DisplayId) -> u32;
}

#[link(name = "System")]
unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
    fn dlerror() -> *const c_char;
}

pub struct DisplayBrightness {
    library: *mut c_void,
    display: DisplayId,
    get_brightness: GetBrightnessFn,
    set_brightness: SetBrightnessFn,
}

impl DisplayBrightness {
    pub fn open() -> Result<Self, String> {
        unsafe {
            let library = dlopen(
                c"/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices"
                    .as_ptr(),
                RTLD_LAZY | RTLD_LOCAL,
            );
            if library.is_null() {
                return Err(format!(
                    "не удалось загрузить системное управление яркостью: {}",
                    dynamic_loader_error()
                ));
            }

            let get_symbol = dlsym(library, c"DisplayServicesGetBrightness".as_ptr());
            let set_symbol = dlsym(library, c"DisplayServicesSetBrightness".as_ptr());
            if get_symbol.is_null() || set_symbol.is_null() {
                let error = dynamic_loader_error();
                let _ = dlclose(library);
                return Err(format!(
                    "macOS не предоставила функции управления яркостью: {error}"
                ));
            }
            let get_brightness: GetBrightnessFn = std::mem::transmute(get_symbol);
            let set_brightness: SetBrightnessFn = std::mem::transmute(set_symbol);

            let mut displays = [0; DISPLAY_LIMIT];
            let mut count = 0_u32;
            let result =
                CGGetActiveDisplayList(displays.len() as u32, displays.as_mut_ptr(), &mut count);
            if result != 0 {
                let _ = dlclose(library);
                return Err(format!(
                    "не удалось получить список экранов: CGError {result}"
                ));
            }

            for display in displays.into_iter().take(count as usize) {
                if CGDisplayIsBuiltin(display) == 0 {
                    continue;
                }
                let backend = Self {
                    library,
                    display,
                    get_brightness,
                    set_brightness,
                };
                if backend.get().is_ok() {
                    return Ok(backend);
                }
                drop(backend);
                return Err("встроенный экран найден, но macOS не разрешила читать яркость".into());
            }

            let _ = dlclose(library);
            Err("активный встроенный экран не найден; откройте крышку и повторите".into())
        }
    }

    pub fn get(&self) -> Result<f32, String> {
        let mut value = 0.0_f32;
        let result = unsafe { (self.get_brightness)(self.display, &mut value) };
        if result != 0 {
            return Err(format!(
                "не удалось прочитать яркость: DisplayServices error {result}"
            ));
        }
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(format!("дисплей вернул некорректную яркость: {value}"));
        }
        Ok(value)
    }

    pub fn set(&self, value: f32) -> Result<(), String> {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err("яркость должна быть числом от 0 до 1".into());
        }
        let result = unsafe { (self.set_brightness)(self.display, value) };
        if result != 0 {
            return Err(format!(
                "не удалось изменить яркость: DisplayServices error {result}"
            ));
        }
        Ok(())
    }
}

impl Drop for DisplayBrightness {
    fn drop(&mut self) {
        unsafe {
            let _ = dlclose(self.library);
        }
    }
}

unsafe fn dynamic_loader_error() -> String {
    let error = unsafe { dlerror() };
    if error.is_null() {
        "неизвестная ошибка dynamic loader".into()
    } else {
        unsafe { CStr::from_ptr(error) }
            .to_string_lossy()
            .into_owned()
    }
}
