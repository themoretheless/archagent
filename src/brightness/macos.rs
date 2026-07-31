use std::ffi::{CStr, c_char, c_int, c_void};
use std::process::Command;
use std::ptr::null;

type DisplayId = u32;
type CFAllocatorRef = *const c_void;
type CFStringRef = *const c_void;
type CFTypeRef = *const c_void;
type IoIterator = u32;
type IoObject = u32;
type GetBrightnessFn = unsafe extern "C" fn(DisplayId, *mut f32) -> i32;
type SetBrightnessFn = unsafe extern "C" fn(DisplayId, f32) -> i32;

const DISPLAY_LIMIT: usize = 16;
const K_CF_NUMBER_SINT64_TYPE: isize = 4;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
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

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingServices(
        main_port: u32,
        matching: *mut c_void,
        existing: *mut IoIterator,
    ) -> i32;
    fn IOIteratorNext(iterator: IoIterator) -> IoObject;
    fn IORegistryEntryCreateCFProperty(
        entry: IoObject,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> CFTypeRef;
    fn IOObjectRelease(object: IoObject) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(
        allocator: CFAllocatorRef,
        string: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringGetCString(
        string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> u8;
    fn CFNumberGetValue(number: CFTypeRef, number_type: isize, value: *mut c_void) -> u8;
    fn CFRelease(value: CFTypeRef);
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_msgSend();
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

pub struct KeyboardBrightness {
    library: *mut c_void,
    client: *mut c_void,
    keyboard_id: u64,
}

impl KeyboardBrightness {
    pub fn open() -> Result<Self, String> {
        let keyboard_id = find_keyboard_backlight_id()?;
        unsafe {
            let library = dlopen(
                c"/System/Library/PrivateFrameworks/CoreBrightness.framework/CoreBrightness"
                    .as_ptr(),
                RTLD_LAZY | RTLD_LOCAL,
            );
            if library.is_null() {
                return Err(format!(
                    "не удалось загрузить CoreBrightness: {}",
                    dynamic_loader_error()
                ));
            }

            let class = objc_getClass(c"KeyboardBrightnessClient".as_ptr());
            if class.is_null() {
                let _ = dlclose(library);
                return Err("CoreBrightness не предоставил KeyboardBrightnessClient".into());
            }
            let send_object: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let allocated = send_object(class, sel_registerName(c"alloc".as_ptr()));
            let client = send_object(allocated, sel_registerName(c"init".as_ptr()));
            if client.is_null() {
                let _ = dlclose(library);
                return Err("CoreBrightness не смог создать клиент подсветки клавиатуры".into());
            }
            Ok(Self {
                library,
                client,
                keyboard_id,
            })
        }
    }

    pub fn adjust(&self, increase: bool, steps: u8) -> Result<(), String> {
        if !std::path::Path::new("/usr/bin/osascript").is_file() {
            return Err("системная команда osascript не найдена".into());
        }
        let key_code = if increase { 145 } else { 144 };
        let script = format!(
            "tell application \"System Events\"\nrepeat {steps} times\nkey code {key_code}\ndelay 0.03\nend repeat\nend tell"
        );
        let output = Command::new("/usr/bin/osascript")
            .args(["-e", &script])
            .output()
            .map_err(|error| format!("не удалось запустить osascript: {error}"))?;
        if output.status.success() {
            return Ok(());
        }

        let details = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "не удалось изменить яркость клавиатуры через System Events: {}. Разрешите Archagent управлять компьютером в «Системные настройки → Конфиденциальность и безопасность → Универсальный доступ»",
            details.trim()
        ))
    }

    pub fn set(&self, value: f32) -> Result<(), String> {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err("яркость клавиатуры должна быть числом от 0 до 1".into());
        }
        unsafe {
            let send_set: unsafe extern "C" fn(*mut c_void, *const c_void, f32, u64) -> i8 =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let success = send_set(
                self.client,
                sel_registerName(c"setBrightness:forKeyboard:".as_ptr()),
                value,
                self.keyboard_id,
            );
            if success == 0 {
                return Err("CoreBrightness отклонил изменение яркости клавиатуры".into());
            }
        }
        Ok(())
    }
}

impl Drop for KeyboardBrightness {
    fn drop(&mut self) {
        unsafe {
            let send_void: unsafe extern "C" fn(*mut c_void, *const c_void) =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            send_void(self.client, sel_registerName(c"release".as_ptr()));
            let _ = dlclose(self.library);
        }
    }
}

fn find_keyboard_backlight_id() -> Result<u64, String> {
    unsafe {
        let matching = IOServiceMatching(c"IOHIDUserDevice".as_ptr());
        if matching.is_null() {
            return Err("IOKit не смог создать запрос устройства подсветки".into());
        }
        let mut iterator = 0;
        let result = IOServiceGetMatchingServices(0, matching, &mut iterator);
        if result != 0 {
            return Err(format!(
                "IOKit не смог найти устройства подсветки: IOReturn 0x{:08x}",
                result as u32
            ));
        }

        let product_key = make_cf_string(c"Product")?;
        let id_key = make_cf_string(c"KeyboardUniqueID")?;
        let mut found = None;
        loop {
            let service = IOIteratorNext(iterator);
            if service == 0 {
                break;
            }
            let product = IORegistryEntryCreateCFProperty(service, product_key, null(), 0);
            if !product.is_null() && cf_string_equals(product, "Keyboard Backlight") {
                let id = IORegistryEntryCreateCFProperty(service, id_key, null(), 0);
                if !id.is_null() {
                    let mut value = 0_i64;
                    if CFNumberGetValue(
                        id,
                        K_CF_NUMBER_SINT64_TYPE,
                        (&mut value as *mut i64).cast(),
                    ) != 0
                        && value > 0
                    {
                        found = Some(value as u64);
                    }
                    CFRelease(id);
                }
            }
            if !product.is_null() {
                CFRelease(product);
            }
            let _ = IOObjectRelease(service);
            if found.is_some() {
                break;
            }
        }
        CFRelease(product_key);
        CFRelease(id_key);
        let _ = IOObjectRelease(iterator);
        found.ok_or_else(|| "встроенная подсветка клавиатуры не найдена".into())
    }
}

unsafe fn make_cf_string(value: &CStr) -> Result<CFStringRef, String> {
    let string =
        unsafe { CFStringCreateWithCString(null(), value.as_ptr(), K_CF_STRING_ENCODING_UTF8) };
    if string.is_null() {
        Err("CoreFoundation не смог создать строку".into())
    } else {
        Ok(string)
    }
}

unsafe fn cf_string_equals(value: CFTypeRef, expected: &str) -> bool {
    let mut buffer = [0_i8; 128];
    unsafe {
        CFStringGetCString(
            value,
            buffer.as_mut_ptr(),
            buffer.len() as isize,
            K_CF_STRING_ENCODING_UTF8,
        ) != 0
            && CStr::from_ptr(buffer.as_ptr()).to_bytes() == expected.as_bytes()
    }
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
