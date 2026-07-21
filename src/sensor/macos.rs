use std::ffi::{c_char, c_void};
use std::ptr::{null, null_mut};

type CFIndex = isize;
type CFTypeRef = *const c_void;
type CFSetRef = *const c_void;
type CFMutableDictionaryRef = *mut c_void;
type IOHIDManagerRef = *mut c_void;
type IOHIDDeviceRef = *mut c_void;
type IOReturn = i32;
type IOOptionBits = u32;

const K_IO_RETURN_SUCCESS: IOReturn = 0;
const K_IO_HID_REPORT_TYPE_FEATURE: i32 = 2;
const APPLE_VENDOR_ID: i32 = 0x05ac;
const APPLE_SPU_PRODUCT_ID: i32 = 0x8104;
const SENSOR_USAGE_PAGE: u32 = 0x20;
const DEVICE_ORIENTATION_USAGE: u32 = 0x8a;
const K_CF_NUMBER_SINT32_TYPE: isize = 3;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

#[repr(C)]
struct CFDictionaryKeyCallBacks {
    words: [usize; 6],
}

#[repr(C)]
struct CFDictionaryValueCallBacks {
    words: [usize; 5],
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDManagerCreate(allocator: *const c_void, options: IOOptionBits) -> IOHIDManagerRef;
    fn IOHIDManagerOpen(manager: IOHIDManagerRef, options: IOOptionBits) -> IOReturn;
    fn IOHIDManagerClose(manager: IOHIDManagerRef, options: IOOptionBits) -> IOReturn;
    fn IOHIDManagerSetDeviceMatching(manager: IOHIDManagerRef, matching: *const c_void);
    fn IOHIDManagerCopyDevices(manager: IOHIDManagerRef) -> CFSetRef;

    fn IOHIDDeviceConformsTo(device: IOHIDDeviceRef, usage_page: u32, usage: u32) -> u8;
    fn IOHIDDeviceGetReport(
        device: IOHIDDeviceRef,
        report_type: i32,
        report_id: CFIndex,
        report: *mut u8,
        report_length: *mut CFIndex,
    ) -> IOReturn;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: CFDictionaryKeyCallBacks;
    static kCFTypeDictionaryValueCallBacks: CFDictionaryValueCallBacks;

    fn CFDictionaryCreateMutable(
        allocator: *const c_void,
        capacity: CFIndex,
        key_callbacks: *const CFDictionaryKeyCallBacks,
        value_callbacks: *const CFDictionaryValueCallBacks,
    ) -> CFMutableDictionaryRef;
    fn CFDictionarySetValue(
        dictionary: CFMutableDictionaryRef,
        key: *const c_void,
        value: *const c_void,
    );
    fn CFStringCreateWithCString(
        allocator: *const c_void,
        string: *const c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFNumberCreate(
        allocator: *const c_void,
        number_type: CFIndex,
        value: *const c_void,
    ) -> *const c_void;
    fn CFSetGetCount(set: CFSetRef) -> CFIndex;
    fn CFSetGetValues(set: CFSetRef, values: *mut *const c_void);
    fn CFRelease(value: CFTypeRef);
}

pub struct LidSensor {
    manager: IOHIDManagerRef,
    device: IOHIDDeviceRef,
}

impl LidSensor {
    pub fn open() -> Result<Self, String> {
        // All calls below are synchronous CoreFoundation/IOKit calls. The manager remains
        // alive for at least as long as `device`, which keeps the borrowed device valid.
        unsafe {
            let manager = IOHIDManagerCreate(null(), 0);
            if manager.is_null() {
                return Err("IOKit не смог создать HID manager".into());
            }

            // Opening an unfiltered manager can fail on modern macOS because motion sensors
            // are privacy-restricted. Match only the standard Device Orientation usage.
            let matching = match create_matching_dictionary() {
                Ok(matching) => matching,
                Err(error) => {
                    CFRelease(manager.cast_const());
                    return Err(error);
                }
            };
            IOHIDManagerSetDeviceMatching(manager, matching);
            CFRelease(matching);

            let result = IOHIDManagerOpen(manager, 0);
            if result != K_IO_RETURN_SUCCESS {
                CFRelease(manager.cast_const());
                return Err(format_io_error("не удалось открыть датчик HID", result));
            }

            let devices = IOHIDManagerCopyDevices(manager);
            if devices.is_null() {
                close_manager(manager);
                return Err("IOKit не вернул список HID-устройств".into());
            }

            let count = CFSetGetCount(devices);
            let mut device = null_mut();
            let mut read_error = None;
            if count > 0 {
                let mut values = vec![null(); count as usize];
                CFSetGetValues(devices, values.as_mut_ptr());

                for value in values {
                    let candidate = value.cast_mut();
                    if IOHIDDeviceConformsTo(candidate, SENSOR_USAGE_PAGE, DEVICE_ORIENTATION_USAGE)
                        == 0
                    {
                        continue;
                    }

                    match read_angle(candidate) {
                        Ok(_) => {
                            device = candidate;
                            break;
                        }
                        Err(error) => read_error = Some(error),
                    }
                }
            }
            CFRelease(devices);

            if device.is_null() {
                close_manager(manager);
                if let Some(error) = read_error {
                    return Err(format!("датчик найден, но его чтение не удалось: {error}"));
                }
                return Err("датчик угла крышки не найден (ожидался HID sensor 0x20/0x8A)".into());
            }

            Ok(Self { manager, device })
        }
    }

    pub fn angle(&self) -> Result<f64, String> {
        // The device is opened in `open` and is only closed from Drop.
        unsafe { read_angle(self.device).map(f64::from) }
    }
}

impl Drop for LidSensor {
    fn drop(&mut self) {
        unsafe {
            close_manager(self.manager);
        }
    }
}

unsafe fn read_angle(device: IOHIDDeviceRef) -> Result<u16, String> {
    let mut report = [0_u8; 8];
    report[0] = 1;
    let mut length = report.len() as CFIndex;
    // Feature report 1 is `[report_id, angle_low_byte, angle_high_byte]`.
    let result = unsafe {
        IOHIDDeviceGetReport(
            device,
            K_IO_HID_REPORT_TYPE_FEATURE,
            1,
            report.as_mut_ptr(),
            &mut length,
        )
    };
    if result != K_IO_RETURN_SUCCESS {
        return Err(format_io_error("не удалось прочитать датчик", result));
    }
    let returned_length = (length.max(0) as usize).min(report.len());
    decode_report(&report[..returned_length])
}

unsafe fn create_matching_dictionary() -> Result<CFMutableDictionaryRef, String> {
    let dictionary = unsafe {
        CFDictionaryCreateMutable(
            null(),
            4,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    };
    if dictionary.is_null() {
        return Err("CoreFoundation не смог создать HID matching dictionary".into());
    }

    for (key, value) in [
        (b"VendorID\0".as_slice(), APPLE_VENDOR_ID),
        (b"ProductID\0".as_slice(), APPLE_SPU_PRODUCT_ID),
        (b"DeviceUsagePage\0".as_slice(), SENSOR_USAGE_PAGE as i32),
        (b"DeviceUsage\0".as_slice(), DEVICE_ORIENTATION_USAGE as i32),
    ] {
        if let Err(error) = unsafe { insert_number(dictionary, key, value) } {
            unsafe { CFRelease(dictionary) };
            return Err(error);
        }
    }
    Ok(dictionary)
}

unsafe fn insert_number(
    dictionary: CFMutableDictionaryRef,
    key: &[u8],
    value: i32,
) -> Result<(), String> {
    let key_ref = unsafe {
        CFStringCreateWithCString(
            null(),
            key.as_ptr().cast::<c_char>(),
            K_CF_STRING_ENCODING_UTF8,
        )
    };
    if key_ref.is_null() {
        return Err("CoreFoundation не смог создать строку matching key".into());
    }

    let number_ref = unsafe {
        CFNumberCreate(
            null(),
            K_CF_NUMBER_SINT32_TYPE,
            (&raw const value).cast::<c_void>(),
        )
    };
    if number_ref.is_null() {
        unsafe { CFRelease(key_ref) };
        return Err("CoreFoundation не смог создать число matching value".into());
    }

    unsafe {
        CFDictionarySetValue(dictionary, key_ref, number_ref);
        CFRelease(key_ref);
        CFRelease(number_ref);
    }
    Ok(())
}

fn decode_report(report: &[u8]) -> Result<u16, String> {
    if report.len() < 3 {
        return Err(format!(
            "датчик вернул короткий HID report: {} байт",
            report.len()
        ));
    }
    let angle = u16::from_le_bytes([report[1], report[2]]);
    if angle > 360 {
        return Err(format!("датчик вернул некорректный угол: {angle}°"));
    }
    Ok(angle)
}

unsafe fn close_manager(manager: IOHIDManagerRef) {
    unsafe {
        let _ = IOHIDManagerClose(manager, 0);
        CFRelease(manager.cast_const());
    }
}

fn format_io_error(context: &str, code: IOReturn) -> String {
    format!("{context}: IOReturn 0x{:08x}", code as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_little_endian_feature_report() {
        assert_eq!(decode_report(&[1, 123, 0]).unwrap(), 123);
        assert_eq!(decode_report(&[1, 44, 1]).unwrap(), 300);
    }

    #[test]
    fn rejects_short_and_implausible_reports() {
        assert!(decode_report(&[1, 90]).is_err());
        assert!(decode_report(&[1, 0xff, 0xff]).is_err());
    }
}
