//! CoreAudio default-device properties and IOKit display brightness.
//! All functions are thread-safe; writes return whether a device was found.

pub use imp::*;

#[cfg(target_os = "macos")]
mod imp {
    use super::super::VolumeRead;
    use objc2_core_audio::{
        kAudioDevicePropertyMute, kAudioDevicePropertyVolumeScalar, kAudioHardwarePropertyDefaultInputDevice,
        kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyScopeInput, kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject, kAudioObjectUnknown,
        AudioObjectGetPropertyData, AudioObjectID, AudioObjectPropertyAddress, AudioObjectPropertyScope,
        AudioObjectPropertySelector, AudioObjectSetPropertyData,
    };
    use objc2_core_foundation::{CFDictionary, CFRetained, CFString};
    use objc2_io_kit::{
        io_iterator_t, io_service_t, kIOMainPortDefault, IODisplayGetFloatParameter, IODisplaySetFloatParameter,
        IOIteratorNext, IOObjectRelease, IOServiceGetMatchingServices, IOServiceMatching,
    };
    use std::ffi::c_void;
    use std::ptr::{self, NonNull};

    fn address(selector: AudioObjectPropertySelector, scope: AudioObjectPropertyScope) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress { mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain }
    }

    fn get<T: Copy + Default>(object: AudioObjectID, addr: AudioObjectPropertyAddress) -> Option<T> {
        let mut value = T::default();
        let mut size = std::mem::size_of::<T>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                object,
                NonNull::from(&addr),
                0,
                ptr::null(),
                NonNull::from(&mut size),
                NonNull::from(&mut value).cast::<c_void>(),
            )
        };
        (status == 0).then_some(value)
    }

    fn set<T: Copy>(object: AudioObjectID, addr: AudioObjectPropertyAddress, value: T) {
        let mut value = value;
        unsafe {
            AudioObjectSetPropertyData(
                object,
                NonNull::from(&addr),
                0,
                ptr::null(),
                std::mem::size_of::<T>() as u32,
                NonNull::from(&mut value).cast::<c_void>(),
            );
        }
    }

    fn default_device(input: bool) -> Option<AudioObjectID> {
        let selector =
            if input { kAudioHardwarePropertyDefaultInputDevice } else { kAudioHardwarePropertyDefaultOutputDevice };
        get::<AudioObjectID>(
            kAudioObjectSystemObject as AudioObjectID,
            address(selector, kAudioObjectPropertyScopeGlobal),
        )
        .filter(|&id| id != kAudioObjectUnknown)
    }

    pub fn read_volume() -> VolumeRead {
        let dev = default_device(false)?;
        let level = get::<f32>(dev, address(kAudioDevicePropertyVolumeScalar, kAudioObjectPropertyScopeOutput));
        let muted = get::<u32>(dev, address(kAudioDevicePropertyMute, kAudioObjectPropertyScopeOutput));
        Some((level, muted.map(|m| m != 0)))
    }

    pub fn set_volume(level: f32) -> bool {
        let Some(dev) = default_device(false) else { return false };
        set(dev, address(kAudioDevicePropertyVolumeScalar, kAudioObjectPropertyScopeOutput), level.clamp(0.0, 1.0));
        true
    }

    pub fn set_output_mute(muted: bool) -> bool {
        let Some(dev) = default_device(false) else { return false };
        set(dev, address(kAudioDevicePropertyMute, kAudioObjectPropertyScopeOutput), muted as u32);
        true
    }

    /// `None` without an input device; `Some(None)` when the mute read failed.
    pub fn read_input_mute() -> Option<Option<bool>> {
        let dev = default_device(true)?;
        Some(get::<u32>(dev, address(kAudioDevicePropertyMute, kAudioObjectPropertyScopeInput)).map(|m| m != 0))
    }

    pub fn set_input_mute(muted: bool) -> bool {
        let Some(dev) = default_device(true) else { return false };
        set(dev, address(kAudioDevicePropertyMute, kAudioObjectPropertyScopeInput), muted as u32);
        true
    }

    /// Calls `f` for every `IODisplayConnect` service; `false` if matching failed.
    fn for_each_display(mut f: impl FnMut(io_service_t)) -> bool {
        unsafe {
            let Some(matching) = IOServiceMatching(c"IODisplayConnect".as_ptr()) else { return false };
            let matching: CFRetained<CFDictionary> = CFRetained::cast_unchecked(matching);
            let mut iterator: io_iterator_t = 0;
            if IOServiceGetMatchingServices(kIOMainPortDefault, Some(matching), &mut iterator) != 0 {
                return false;
            }
            loop {
                let service = IOIteratorNext(iterator);
                if service == 0 {
                    break;
                }
                f(service);
                IOObjectRelease(service);
            }
            IOObjectRelease(iterator);
        }
        true
    }

    /// Last display that answered wins; 1.0 when none did (Apple Silicon
    /// exposes no `IODisplayConnect`, same as the Swift app).
    pub fn read_brightness() -> Option<f32> {
        let key = CFString::from_static_str("brightness");
        let mut brightness = 1.0f32;
        let ok = for_each_display(|service| {
            let mut level = 0.0f32;
            if unsafe { IODisplayGetFloatParameter(service, 0, Some(&key), &mut level) } == 0 {
                brightness = level;
            }
        });
        ok.then_some(brightness)
    }

    pub fn set_brightness(level: f32) -> bool {
        let key = CFString::from_static_str("brightness");
        let level = level.clamp(0.0, 1.0);
        for_each_display(|service| unsafe {
            IODisplaySetFloatParameter(service, 0, Some(&key), level);
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::super::VolumeRead;

    pub fn read_volume() -> VolumeRead {
        None
    }

    pub fn set_volume(_level: f32) -> bool {
        false
    }

    pub fn set_output_mute(_muted: bool) -> bool {
        false
    }

    pub fn read_input_mute() -> Option<Option<bool>> {
        None
    }

    pub fn set_input_mute(_muted: bool) -> bool {
        false
    }

    pub fn read_brightness() -> Option<f32> {
        None
    }

    pub fn set_brightness(_level: f32) -> bool {
        false
    }
}
