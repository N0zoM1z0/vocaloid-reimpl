//! C-ABI compatibility shim targeting drop-in `DSE3.dll` replacement.
//!
//! Export list matches the 27 PE exports observed in `DSE3.dll` (PE32 / x86).
//! Exact parameter layouts for individual functions will be locked down against
//! headless IDA Pro 9.3 decompilation and the 32-bit Windows oracle harness in
//! Phases 0 and 4.

#![allow(non_snake_case)]

use std::ffi::{c_char, c_int, c_void};
use v3_dse::{DSE_ENGINE_VERSION_TOKEN, DseEngine, DseStaticConfig, StepSynthesizer};

/// Opaque engine handle exchanged with `DSCL3.dll` and native hosts.
pub type DseHandle = *mut c_void;

/// Return value conventions observed in `DSCL3.dll` / `DSE3.dll` (0 = OK, negative = error).
pub const DSE_OK: c_int = 0;
pub const DSE_ERR_INVALID_HANDLE: c_int = -1;
pub const DSE_ERR_UNIMPLEMENTED: c_int = -999;

/// Query the DSE engine version token (`20012012.0` observed in `CRtSynthesis::CreateDSE`).
#[unsafe(no_mangle)]
pub extern "C" fn DSEGetVersion() -> f64 {
    DSE_ENGINE_VERSION_TOKEN
}

/// Allocate and initialize a new DSE engine instance.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSECreate(out_handle: *mut DseHandle) -> c_int {
    if out_handle.is_null() {
        return DSE_ERR_INVALID_HANDLE;
    }
    let engine = Box::new(DseEngine::new(DseStaticConfig::default()));
    unsafe {
        *out_handle = Box::into_raw(engine).cast::<c_void>();
    }
    DSE_OK
}

/// Destroy an engine instance created by [`DSECreate`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSEDelete(handle: DseHandle) -> c_int {
    if handle.is_null() {
        return DSE_ERR_INVALID_HANDLE;
    }
    unsafe {
        drop(Box::from_raw(handle.cast::<DseEngine>()));
    }
    DSE_OK
}

/// Begin synthesis playback/render state.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSEStart(handle: DseHandle) -> c_int {
    let Some(engine) = (unsafe { handle.cast::<DseEngine>().as_mut() }) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    engine.start();
    DSE_OK
}

/// Stop synthesis state.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSEStop(handle: DseHandle) -> c_int {
    let Some(engine) = (unsafe { handle.cast::<DseEngine>().as_mut() }) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    engine.stop();
    DSE_OK
}

/// Reset synthesis cursor and internal buffers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSEReset(handle: DseHandle) -> c_int {
    let Some(engine) = (unsafe { handle.cast::<DseEngine>().as_mut() }) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    engine.reset();
    DSE_OK
}

// --- Remaining DSE3.dll C exports (signatures to be finalized via Phase 0/4 RE) ---

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetDBMPath(_key_fmt: *const c_char, _compat_path: *const c_char) -> c_int {
    DSE_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetVVoiceTable(_version_token: u32, _table: *const c_void, _count: u32) -> c_int {
    DSE_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetStaticSetting(_handle: DseHandle, _setting: *const c_void) -> c_int {
    DSE_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetDynamicSetting(_handle: DseHandle, _setting: *const c_void) -> c_int {
    DSE_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSEDoStepSynthesis(
    handle: DseHandle,
    _events: *const c_void,
    _event_count: u32,
    out_samples: *mut f32,
    sample_count: u32,
) -> c_int {
    let Some(engine) = (unsafe { handle.cast::<DseEngine>().as_mut() }) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    if out_samples.is_null() {
        return DSE_ERR_INVALID_HANDLE;
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(out_samples, sample_count as usize) };
    engine.render_frame(slice);
    DSE_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSEBeginExport(_handle: DseHandle, _path: *const c_char, _fmt: *const c_char) -> c_int {
    DSE_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSEEndExport(_handle: DseHandle) -> c_int {
    DSE_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSEGetPreSynthTime(_handle: DseHandle) -> c_int {
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetPreSynthTime(_handle: DseHandle, _ms: c_int) -> c_int {
    DSE_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSEPutPhoneticSymbols(_handle: DseHandle, _symbols: *const c_void) -> c_int {
    DSE_ERR_UNIMPLEMENTED
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSERealtimeSynthesisSetting(_handle: DseHandle, _arg: *const c_void) -> c_int {
    DSE_ERR_UNIMPLEMENTED
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetRealtimeSynthesisCounter(_handle: DseHandle, _val: c_int) -> c_int {
    DSE_ERR_UNIMPLEMENTED
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetRealtimeSynthesisMemoryMode(_handle: DseHandle, _mode: c_int) -> c_int {
    DSE_ERR_UNIMPLEMENTED
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetRealtimeSynthesisPortamentoTiming(_handle: DseHandle, _val: c_int) -> c_int {
    DSE_ERR_UNIMPLEMENTED
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetRealtimeSynthesisQualityMode(_handle: DseHandle, _mode: c_int) -> c_int {
    DSE_ERR_UNIMPLEMENTED
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetRealtimeSynthesisType(_handle: DseHandle, _kind: c_int) -> c_int {
    DSE_ERR_UNIMPLEMENTED
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSETalkDoStepSynthesis(_handle: DseHandle, _arg: *const c_void) -> c_int {
    DSE_ERR_UNIMPLEMENTED
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSETalkPutAllEvents(_handle: DseHandle, _arg: *const c_void) -> c_int {
    DSE_ERR_UNIMPLEMENTED
}

// --- COM server registration stubs exported by original DSE3.dll ---

#[unsafe(no_mangle)]
pub extern "C" fn DllCanUnloadNow() -> c_int {
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DllGetClassObject(_rclsid: *const c_void, _riid: *const c_void, _ppv: *mut *mut c_void) -> c_int {
    -2147221231 // CLASS_E_CLASSNOTAVAILABLE
}

#[unsafe(no_mangle)]
pub extern "C" fn DllRegisterServer() -> c_int {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    #[test]
    fn create_step_delete_lifecycle() {
        assert!((DSEGetVersion() - DSE_ENGINE_VERSION_TOKEN).abs() < 1e-6);
        let mut handle: DseHandle = ptr::null_mut();
        unsafe {
            assert_eq!(DSECreate(&mut handle), DSE_OK);
            assert!(!handle.is_null());
            assert_eq!(DSEStart(handle), DSE_OK);
            let mut buf = [1.0_f32; 256];
            assert_eq!(
                DSEDoStepSynthesis(handle, ptr::null(), 0, buf.as_mut_ptr(), 256),
                DSE_OK
            );
            assert!(buf.iter().all(|&x| x == 0.0));
            assert_eq!(DSEStop(handle), DSE_OK);
            assert_eq!(DSEDelete(handle), DSE_OK);
        }
    }
}
