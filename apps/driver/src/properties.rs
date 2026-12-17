//! One property table serves all four HAL introspection calls. A query about
//! size or existence never creates a CFString or dereferences its UID argument.
#![allow(non_upper_case_globals)]

use crate::{DEVICE, INPUT, OUTPUT, PERIOD, PLUGIN, RATE, io, plugin};
use objc2_core_audio::{AudioObjectPropertyAddress as Address, *};
use objc2_core_audio_types::{
    AudioStreamBasicDescription, AudioValueRange, kAudioFormatFlagsNativeFloatPacked,
    kAudioFormatLinearPCM,
};
use objc2_core_foundation::{CFRetained, CFString};
use std::{ffi::c_void, ptr, sync::atomic::Ordering};

const UID: &str = "io.insen.microphone";
const RANGE: AudioValueRange = AudioValueRange {
    mMinimum: RATE,
    mMaximum: RATE,
};
const FORMAT: AudioStreamBasicDescription = AudioStreamBasicDescription {
    mSampleRate: RATE,
    mFormatID: kAudioFormatLinearPCM,
    mFormatFlags: kAudioFormatFlagsNativeFloatPacked,
    mBytesPerPacket: 8,
    mFramesPerPacket: 1,
    mBytesPerFrame: 8,
    mChannelsPerFrame: 2,
    mBitsPerChannel: 32,
    mReserved: 0,
};

enum Value {
    Number(u32),
    String(&'static str),
    Objects(&'static [u32]),
    LookupUid,
    Rate,
    Range,
    Format,
    Formats,
    Stereo,
}

fn streams(scope: u32) -> &'static [u32] {
    match scope {
        kAudioObjectPropertyScopeInput => &[INPUT],
        kAudioObjectPropertyScopeOutput => &[OUTPUT],
        kAudioObjectPropertyScopeGlobal => &[INPUT, OUTPUT],
        _ => &[],
    }
}

fn class(id: u32) -> Result<u32, i32> {
    match id {
        PLUGIN => Ok(kAudioPlugInClassID),
        DEVICE => Ok(kAudioDeviceClassID),
        INPUT | OUTPUT => Ok(kAudioStreamClassID),
        _ => Err(kAudioHardwareBadObjectError),
    }
}

fn property(id: u32, a: &Address) -> Result<Value, i32> {
    use Value::*;
    let class = class(id)?;
    if a.mElement != kAudioObjectPropertyElementMain {
        return Err(kAudioHardwareUnknownPropertyError);
    }
    let scope = a.mScope;
    Ok(match (id, a.mSelector) {
        (_, kAudioObjectPropertyBaseClass) => Number(kAudioObjectClassID),
        (_, kAudioObjectPropertyClass) => Number(class),
        (_, kAudioObjectPropertyOwner) => Number(match id {
            PLUGIN => kAudioObjectUnknown,
            DEVICE => PLUGIN,
            _ => DEVICE,
        }),
        (_, kAudioObjectPropertyName) => String(match id {
            INPUT => "Insen Input",
            OUTPUT => "Insen Output",
            _ => "应声 Insen",
        }),
        (_, kAudioObjectPropertyManufacturer) => String("Insen"),
        (_, kAudioObjectPropertyCustomPropertyInfoList) => Objects(&[]),
        (PLUGIN, kAudioObjectPropertyOwnedObjects | kAudioPlugInPropertyDeviceList) => {
            Objects(&[DEVICE])
        }
        (PLUGIN, kAudioPlugInPropertyBundleID) => String("io.insen.driver"),
        (PLUGIN, kAudioPlugInPropertyResourceBundle) => String(""),
        (PLUGIN, kAudioPlugInPropertyTranslateUIDToDevice) => LookupUid,
        (PLUGIN, kAudioPlugInPropertyBoxList | kAudioPlugInPropertyClockDeviceList) => Objects(&[]),
        (
            PLUGIN,
            kAudioPlugInPropertyTranslateUIDToBox | kAudioPlugInPropertyTranslateUIDToClockDevice,
        ) => Number(kAudioObjectUnknown),

        (DEVICE, kAudioDevicePropertyDeviceUID) => String(UID),
        (DEVICE, kAudioDevicePropertyModelUID) => String("io.insen.microphone.v1"),
        (DEVICE, kAudioDevicePropertyTransportType) => Number(kAudioDeviceTransportTypeVirtual),
        (DEVICE, kAudioDevicePropertyRelatedDevices) => Objects(&[DEVICE]),
        (DEVICE, kAudioDevicePropertyDeviceIsAlive | kAudioDevicePropertyClockIsStable) => {
            Number(1)
        }
        (DEVICE, kAudioDevicePropertyDeviceIsRunning) => Number(io::running().into()),
        (DEVICE, kAudioDevicePropertyDeviceCanBeDefaultDevice) => {
            Number((scope == kAudioObjectPropertyScopeInput).into())
        }
        (
            DEVICE,
            kAudioDevicePropertyDeviceCanBeDefaultSystemDevice
            | kAudioDevicePropertyClockDomain
            | kAudioDevicePropertyLatency
            | kAudioDevicePropertySafetyOffset
            | kAudioDevicePropertyIsHidden
            | kAudioDevicePropertyWantsStreamFormatsRestored,
        ) => Number(0),
        (DEVICE, kAudioObjectPropertyOwnedObjects | kAudioDevicePropertyStreams) => {
            Objects(streams(scope))
        }
        (DEVICE, kAudioObjectPropertyControlList) => Objects(&[]),
        (DEVICE, kAudioDevicePropertyNominalSampleRate) => Rate,
        (DEVICE, kAudioDevicePropertyAvailableNominalSampleRates) => Range,
        (DEVICE, kAudioDevicePropertyPreferredChannelsForStereo) => Stereo,
        (DEVICE, kAudioDevicePropertyZeroTimeStampPeriod) => Number(PERIOD),
        (DEVICE, kAudioDevicePropertyClockAlgorithm) => {
            Number(AudioDeviceClockAlgorithmSelector::AlgorithmRaw.0)
        }

        (INPUT | OUTPUT, kAudioObjectPropertyOwnedObjects) => Objects(&[]),
        (INPUT | OUTPUT, kAudioStreamPropertyIsActive) => {
            Number(io::active(id).load(Ordering::Acquire).into())
        }
        (INPUT | OUTPUT, kAudioStreamPropertyDirection) => Number((id == INPUT).into()),
        (INPUT, kAudioStreamPropertyTerminalType) => Number(kAudioStreamTerminalTypeMicrophone),
        (OUTPUT, kAudioStreamPropertyTerminalType) => Number(kAudioStreamTerminalTypeLine),
        (INPUT | OUTPUT, kAudioStreamPropertyStartingChannel) => Number(1),
        (INPUT | OUTPUT, kAudioStreamPropertyLatency) => Number(0),
        (
            INPUT | OUTPUT,
            kAudioStreamPropertyPhysicalFormat | kAudioStreamPropertyVirtualFormat,
        ) => Format,
        (
            INPUT | OUTPUT,
            kAudioStreamPropertyAvailablePhysicalFormats
            | kAudioStreamPropertyAvailableVirtualFormats,
        ) => Formats,
        _ => return Err(kAudioHardwareUnknownPropertyError),
    })
}

impl Value {
    fn len(&self) -> u32 {
        (match self {
            Self::Number(_) | Self::LookupUid => size_of::<u32>(),
            Self::String(_) => size_of::<*const CFString>(),
            Self::Objects(ids) => size_of_val(*ids),
            Self::Rate => size_of::<f64>(),
            Self::Range => size_of::<AudioValueRange>(),
            Self::Format => size_of::<AudioStreamBasicDescription>(),
            Self::Formats => size_of::<AudioStreamRangedDescription>(),
            Self::Stereo => size_of::<[u32; 2]>(),
        }) as u32
    }
}

// HAL passes a list of requested class IDs for OwnedObjects. Each owner in
// this plugin has children of only one class, so no new list is needed.
unsafe fn qualified(
    id: u32,
    addr: *const Address,
    qsize: u32,
    q: *const c_void,
) -> Result<Value, i32> {
    let a = unsafe { addr.as_ref() }.ok_or(kAudioHardwareIllegalOperationError)?;
    let value = property(id, a)?;
    if a.mSelector == kAudioObjectPropertyOwnedObjects && qsize != 0 {
        if q.is_null() || !qsize.is_multiple_of(4) {
            return Err(kAudioHardwareBadPropertySizeError);
        }
        let child = if id == PLUGIN {
            kAudioDeviceClassID
        } else {
            kAudioStreamClassID
        };
        if !(0..qsize as usize / 4).any(|index| {
            let wanted = unsafe { q.cast::<u32>().add(index).read_unaligned() };
            wanted == kAudioObjectClassID || wanted == child
        }) {
            return Ok(Value::Objects(&[]));
        }
    }
    Ok(value)
}

pub(crate) unsafe extern "C" fn has(_: *mut c_void, id: u32, _: i32, addr: *const Address) -> u8 {
    unsafe { addr.as_ref() }
        .is_some_and(|a| property(id, a).is_ok())
        .into()
}

pub(crate) unsafe extern "C" fn settable(
    _: *mut c_void,
    id: u32,
    _: i32,
    addr: *const Address,
    out: *mut u8,
) -> i32 {
    let (Some(a), Some(out)) = (unsafe { addr.as_ref() }, unsafe { out.as_mut() }) else {
        return kAudioHardwareIllegalOperationError;
    };
    if let Err(e) = property(id, a) {
        return e;
    }
    *out = (a.mSelector == kAudioStreamPropertyIsActive).into();
    0
}

pub(crate) unsafe extern "C" fn size(
    _: *mut c_void,
    id: u32,
    _: i32,
    addr: *const Address,
    qsize: u32,
    q: *const c_void,
    out: *mut u32,
) -> i32 {
    let Some(out) = (unsafe { out.as_mut() }) else {
        return kAudioHardwareIllegalOperationError;
    };
    match unsafe { qualified(id, addr, qsize, q) } {
        Ok(value) => {
            *out = value.len();
            0
        }
        Err(e) => e,
    }
}

pub(crate) unsafe extern "C" fn get(
    _: *mut c_void,
    id: u32,
    _: i32,
    addr: *const Address,
    qsize: u32,
    q: *const c_void,
    capacity: u32,
    used: *mut u32,
    out: *mut c_void,
) -> i32 {
    let Some(used) = (unsafe { used.as_mut() }) else {
        return kAudioHardwareIllegalOperationError;
    };
    *used = 0;
    let value = match unsafe { qualified(id, addr, qsize, q) } {
        Ok(v) => v,
        Err(e) => return e,
    };
    let len = value.len();
    if let Value::Objects(ids) = value {
        let count = ids.len().min(capacity as usize / 4);
        if count > 0 {
            if out.is_null() {
                return kAudioHardwareIllegalOperationError;
            }
            unsafe { ptr::copy_nonoverlapping(ids.as_ptr().cast::<u8>(), out.cast(), count * 4) };
            *used = count as u32 * 4;
        }
        return 0;
    }
    if capacity < len {
        return kAudioHardwareBadPropertySizeError;
    }
    if out.is_null() {
        return kAudioHardwareIllegalOperationError;
    }
    // Only the HAL-owned destination is touched. String ownership transfers
    // to the host under the Core Audio property contract.
    unsafe {
        match value {
            Value::Number(n) => ptr::write_unaligned(out.cast(), n),
            Value::String(text) => ptr::write_unaligned(
                out.cast(),
                CFRetained::into_raw(CFString::from_str(text)).as_ptr(),
            ),
            Value::LookupUid => {
                if qsize as usize != size_of::<*const CFString>() || q.is_null() {
                    return kAudioHardwareBadPropertySizeError;
                }
                let uid = q.cast::<*const CFString>().read_unaligned();
                let found = uid.as_ref().is_some_and(|s| s == &*CFString::from_str(UID));
                ptr::write_unaligned(out.cast(), if found { DEVICE } else { kAudioObjectUnknown });
            }
            Value::Rate => ptr::write_unaligned(out.cast(), RATE),
            Value::Range => ptr::write_unaligned(out.cast(), RANGE),
            Value::Format => ptr::write_unaligned(out.cast(), FORMAT),
            Value::Formats => ptr::write_unaligned(
                out.cast(),
                AudioStreamRangedDescription {
                    mFormat: FORMAT,
                    mSampleRateRange: RANGE,
                },
            ),
            Value::Stereo => ptr::write_unaligned(out.cast(), [1u32, 2]),
            Value::Objects(_) => return kAudioHardwareIllegalOperationError,
        }
    }
    *used = len;
    0
}

pub(crate) unsafe extern "C" fn set(
    _: *mut c_void,
    id: u32,
    _: i32,
    addr: *const Address,
    _: u32,
    _: *const c_void,
    len: u32,
    data: *const c_void,
) -> i32 {
    let Some(a) = (unsafe { addr.as_ref() }) else {
        return kAudioHardwareIllegalOperationError;
    };
    if let Err(e) = property(id, a) {
        return e;
    }
    if a.mSelector != kAudioStreamPropertyIsActive {
        return kAudioHardwareIllegalOperationError;
    }
    if len != 4 || data.is_null() {
        return kAudioHardwareBadPropertySizeError;
    }
    let enabled = unsafe { data.cast::<u32>().read_unaligned() } != 0;
    if io::active(id).swap(enabled, Ordering::AcqRel) != enabled {
        plugin::notify(id, a);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(selector: u32, scope: u32) -> Address {
        Address {
            mSelector: selector,
            mScope: scope,
            mElement: kAudioObjectPropertyElementMain,
        }
    }

    #[test]
    fn only_input_can_be_a_default() {
        for scope in [
            kAudioObjectPropertyScopeGlobal,
            kAudioObjectPropertyScopeInput,
            kAudioObjectPropertyScopeOutput,
        ] {
            let a = address(kAudioDevicePropertyDeviceCanBeDefaultDevice, scope);
            assert!(
                matches!(property(DEVICE, &a), Ok(Value::Number(n)) if n == u32::from(scope == kAudioObjectPropertyScopeInput))
            );
            let a = address(kAudioDevicePropertyDeviceCanBeDefaultSystemDevice, scope);
            assert!(matches!(property(DEVICE, &a), Ok(Value::Number(0))));
        }
    }

    #[test]
    fn owned_objects_respect_class_and_scope() {
        let mut a = address(
            kAudioObjectPropertyOwnedObjects,
            kAudioObjectPropertyScopeGlobal,
        );
        let bytes = |addr: &Address, kind: u32| {
            unsafe { qualified(DEVICE, addr, 4, ptr::from_ref(&kind).cast()) }
                .unwrap()
                .len()
        };
        assert_eq!(bytes(&a, kAudioObjectClassID), 8);
        assert_eq!(bytes(&a, kAudioDeviceClassID), 0);
        a.mScope = kAudioObjectPropertyScopeInput;
        assert_eq!(bytes(&a, kAudioStreamClassID), 4);
        a.mElement = 43;
        assert!(matches!(
            property(DEVICE, &a),
            Err(kAudioHardwareUnknownPropertyError)
        ));
        assert!(matches!(property(0, &a), Err(kAudioHardwareBadObjectError)));
    }

    #[test]
    fn small_buffer_is_untouched() {
        let a = address(
            kAudioDevicePropertyNominalSampleRate,
            kAudioObjectPropertyScopeGlobal,
        );
        let mut data: u32 = 0xdddddddd;
        let mut used = 10;
        let status = unsafe {
            get(
                ptr::null_mut(),
                DEVICE,
                0,
                &a,
                0,
                ptr::null(),
                4,
                &mut used,
                ptr::from_mut(&mut data).cast(),
            )
        };
        assert_eq!(status, kAudioHardwareBadPropertySizeError);
        assert_eq!(data, 0xdddddddd);
        assert_eq!(used, 0);
    }
}
