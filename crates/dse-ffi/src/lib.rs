//! Drop-in C-ABI compatibility shim matching the verified `DSE3.dll` (PE32 / x86) ABI.
//!
//! See `docs/reverse-engineering/01-dse3-abi.md` for the full specification of the
//! 16-slot integer handle table, state machine, and `cdecl` calling conventions.

#![allow(non_snake_case, clippy::missing_safety_doc)]

use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use v3_core::DSE_FRAME_SAMPLES;
use v3_daisy::DseMidiPacket;
use v3_dse::{DSE_ENGINE_VERSION_TOKEN, StreamingSmsEngine};

/// Maximum simultaneous engine instances supported by original `DSE3.dll`.
pub const DSE_MAX_INSTANCES: usize = 16;

/// Magic token required by `DSECreate` and `DSESetVVoiceTable` (`318767618`).
pub const DSE_API_MAGIC: c_int = 0x1300_0202;

/// Return codes observed in `DSE3.dll`.
pub const DSE_OK: c_int = 0;
pub const DSE_ERR_STATE: c_int = -1;
pub const DSE_ERR_INVALID_HANDLE: c_int = -2;
pub const DSE_ERR_DBM_PATH: c_int = -100;

/// Slot lifecycle states matching `dword_10365198[16]` in `DSE3.dll`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum SlotState {
    Deleted = 1,
    Created = 2,
    Configured = 3,
    Started = 4,
}

/// 28-byte (7-DWORD) static setting passed by value to [`DSESetStaticSetting`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DseStaticSetting {
    pub sample_rate: u32,
    pub frame_samples: u32,
    pub dbm_path: *const c_char,
    pub field3: u32,
    pub field4: u32,
    pub field5: u32,
    pub out_voice_table: *mut *mut c_void,
}

/// Output PCM buffer descriptor passed to [`DSEDoStepSynthesis`] and [`DSETalkDoStepSynthesis`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DseAudioBuffer {
    pub sample_count: u32,
    pub samples: *mut i16,
}

/// Output voice-table descriptor written to `*setting.out_voice_table` in `DSESetStaticSetting`.
///
/// Verified via `DSCL3.dll` `CRtSynthesis::OpenSynthesizer` (`0x1002f220`): caller immediately
/// dereferences `count = *(i32*)table` and copies `count * 146` bytes from `entries`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DseOutVoiceTable {
    pub count: i32,
    pub entries: usize,
}

/// Input virtual-voice table passed to `DSESetVVoiceTable(magic, table_ptr)`.
///
/// Verified via `DSCL3.dll` `CRtSynthesis::SendVVoiceTableToDse` (`0x1002e410`) and
/// `DSE3.dll` `sub_100795B0`: `entries` holds `count` tightly packed 64-byte records.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DseVVoiceTableInput {
    pub count: i32,
    pub entries: *const u8,
}

struct InstanceSlot {
    state: SlotState,
    engine: Option<Box<StreamingSmsEngine>>,
    sample_rate: u32,
    dbm_path: String,
    scratch_i16: Vec<i16>,
    out_voice_table: Box<DseOutVoiceTable>,
}

impl Default for InstanceSlot {
    fn default() -> Self {
        Self {
            state: SlotState::Deleted,
            engine: None,
            sample_rate: 44_100,
            dbm_path: String::new(),
            scratch_i16: vec![0i16; DSE_FRAME_SAMPLES],
            out_voice_table: Box::new(DseOutVoiceTable {
                count: 0,
                entries: 0,
            }),
        }
    }
}

struct GlobalRuntime {
    version_init_count: u32,
    last_magic: c_int,
    compat_dbm_path: String,
    vvoice_routes: Vec<(u8, u8, String)>,
    slots: [InstanceSlot; DSE_MAX_INSTANCES],
}

impl GlobalRuntime {
    fn new() -> Self {
        Self {
            version_init_count: 0,
            last_magic: 0,
            compat_dbm_path: String::new(),
            vvoice_routes: Vec::new(),
            slots: std::array::from_fn(|_| InstanceSlot::default()),
        }
    }

    fn slot_mut(&mut self, handle: u32) -> Option<&mut InstanceSlot> {
        let idx = usize::try_from(handle).ok()?;
        let slot = self.slots.get_mut(idx)?;
        if slot.engine.is_some() {
            Some(slot)
        } else {
            None
        }
    }
}

fn runtime() -> &'static Mutex<GlobalRuntime> {
    static RUNTIME: OnceLock<Mutex<GlobalRuntime>> = OnceLock::new();
    RUNTIME.get_or_init(|| Mutex::new(GlobalRuntime::new()))
}

/// Verify engine version token (`20012012.0`) and write version tuple `(2, 2, 0, 19)`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSEGetVersion(
    major: *mut u8,
    minor: *mut u8,
    patch: *mut u8,
    build: *mut u8,
    token: *const f64,
) -> c_int {
    if token.is_null() {
        return DSE_ERR_STATE;
    }
    let val = unsafe { *token };
    if val.is_nan() || (val - DSE_ENGINE_VERSION_TOKEN).abs() > 1e-5 {
        return DSE_ERR_STATE;
    }
    unsafe {
        if !major.is_null() {
            *major = 2;
        }
        if !minor.is_null() {
            *minor = 2;
        }
        if !patch.is_null() {
            *patch = 0;
        }
        if !build.is_null() {
            *build = 19;
        }
    }
    if let Ok(mut rt) = runtime().lock() {
        rt.version_init_count = rt.version_init_count.saturating_add(1);
    }
    DSE_OK
}

/// Allocate a synthesis slot (`0..=15`). Requires `DSEGetVersion` and `magic == 0x13000202`.
#[unsafe(no_mangle)]
pub extern "C" fn DSECreate(magic: c_int) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    if rt.version_init_count == 0 {
        return DSE_ERR_STATE;
    }
    rt.last_magic = magic;
    if magic != DSE_API_MAGIC {
        return DSE_ERR_STATE;
    }
    for (idx, slot) in rt.slots.iter_mut().enumerate() {
        if slot.engine.is_none() {
            slot.engine = Some(Box::new(StreamingSmsEngine::new(44_100)));
            slot.state = SlotState::Created;
            return idx as c_int;
        }
    }
    DSE_ERR_STATE
}

/// Destroy an instance slot (`0..=15`), automatically stopping it if running.
#[unsafe(no_mangle)]
pub extern "C" fn DSEDelete(handle: u32) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    let Some(slot) = rt.slot_mut(handle) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    if slot.state == SlotState::Deleted {
        return DSE_ERR_STATE;
    }
    slot.engine = None;
    slot.state = SlotState::Deleted;
    slot.dbm_path.clear();
    DSE_OK
}

/// Configure global database search path (clean-room: accepts non-null paths without registry checks).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetDBMPath(
    reg_key_fmt: *const c_char,
    compat_path: *const c_char,
) -> c_int {
    if reg_key_fmt.is_null() || compat_path.is_null() {
        return DSE_ERR_DBM_PATH;
    }
    if let Ok(mut rt) = runtime().lock() {
        rt.compat_dbm_path = unsafe { CStr::from_ptr(compat_path) }
            .to_string_lossy()
            .into_owned();
    }
    DSE_OK
}

/// Extract a 16-character uppercase alphanumeric CompID (e.g. `BLRGDDR4M3WM2LC6`) from a 64-byte
/// `tagDSEVVoiceSetting` record, if present.
fn extract_comp_id_from_vvoice_entry(entry: &[u8; 64]) -> Option<String> {
    for win in entry.windows(16) {
        if win.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            && win.iter().any(|b| b.is_ascii_uppercase())
            && win.iter().any(|b| b.is_ascii_digit())
        {
            return String::from_utf8(win.to_vec()).ok();
        }
    }
    None
}

/// Register virtual voice settings table (`count` * 64-byte entries). Requires `magic == 0x13000202`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetVVoiceTable(magic: c_int, vvoice_table: *const c_void) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    if rt.version_init_count == 0 {
        return DSE_ERR_STATE;
    }
    rt.last_magic = magic;
    if magic != DSE_API_MAGIC {
        return DSE_ERR_STATE;
    }
    rt.vvoice_routes.clear();
    if !vvoice_table.is_null() {
        let tbl = unsafe { &*vvoice_table.cast::<DseVVoiceTableInput>() };
        if tbl.count > 0 && !tbl.entries.is_null() {
            let count = (tbl.count as usize).min(256);
            let raw = unsafe { std::slice::from_raw_parts(tbl.entries, count * 64) };
            for i in 0..count {
                let rec: &[u8; 64] = raw[i * 64..(i + 1) * 64].try_into().expect("64 bytes");
                let bs = rec[0] & 0x7F;
                let pc = rec[4] & 0x7F;
                if let Some(comp_id) = extract_comp_id_from_vvoice_entry(rec) {
                    rt.vvoice_routes.push((bs, pc, comp_id));
                }
            }
        }
    }
    let routes = rt.vvoice_routes.clone();
    for slot in &mut rt.slots {
        if let Some(engine) = slot.engine.as_mut() {
            for (bs, pc, comp_id) in &routes {
                engine.register_comp_id_route(*bs, *pc, comp_id.clone());
            }
        }
    }
    DSE_OK
}

/// Configure static engine parameters (by-value 28-byte struct). Transitions state `2|3 -> 3`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetStaticSetting(handle: u32, setting: DseStaticSetting) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    if rt.version_init_count == 0 || rt.last_magic != DSE_API_MAGIC {
        return DSE_ERR_STATE;
    }
    let compat_path = rt.compat_dbm_path.clone();
    let routes = rt.vvoice_routes.clone();
    let Some(slot) = rt.slot_mut(handle) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    if !matches!(slot.state, SlotState::Created | SlotState::Configured) {
        return DSE_ERR_STATE;
    }
    if !matches!(setting.sample_rate, 44_100 | 48_000 | 96_000)
        || setting.frame_samples != DSE_FRAME_SAMPLES as u32
    {
        slot.state = SlotState::Created;
        return DSE_ERR_STATE;
    }

    slot.sample_rate = setting.sample_rate;
    if !setting.dbm_path.is_null() {
        slot.dbm_path = unsafe { CStr::from_ptr(setting.dbm_path) }
            .to_string_lossy()
            .into_owned();
    }
    if let Some(engine) = slot.engine.as_mut() {
        engine.set_sample_rate(setting.sample_rate);
        for (bs, pc, comp_id) in &routes {
            engine.register_comp_id_route(*bs, *pc, comp_id.clone());
        }
        if !compat_path.is_empty() {
            engine.add_voice_search_root(Path::new(&compat_path).to_path_buf());
        }
        let mut loaded = false;
        if !slot.dbm_path.is_empty() {
            loaded = engine.try_load_voice_from_path(Path::new(&slot.dbm_path));
        }
        if !loaded && !compat_path.is_empty() {
            loaded = engine.try_load_voice_from_path(Path::new(&compat_path));
        }
        if !loaded
            && let Some((_, _, first_cid)) = routes.first()
        {
            let _ = engine.try_load_voice_by_comp_id(first_cid);
        }
    }
    if !setting.out_voice_table.is_null() {
        // Must point to a valid `{ count, entries }` header because DSCL3.dll
        // `CRtSynthesis::OpenSynthesizer` dereferences `*out_voice_table` unconditionally!
        let tbl_ptr = (&*slot.out_voice_table as *const DseOutVoiceTable)
            .cast_mut()
            .cast::<c_void>();
        unsafe {
            *setting.out_voice_table = tbl_ptr;
        }
    }
    slot.state = SlotState::Configured;
    DSE_OK
}

/// Apply dynamic runtime parameters while started (`state == 4`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSESetDynamicSetting(handle: u32, _setting: *const c_void) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    let Some(slot) = rt.slot_mut(handle) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    if slot.state != SlotState::Started {
        return DSE_ERR_STATE;
    }
    DSE_OK
}

/// Start synthesis (`state == 3 -> 4`).
#[unsafe(no_mangle)]
pub extern "C" fn DSEStart(handle: u32) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    if rt.version_init_count == 0 || rt.last_magic != DSE_API_MAGIC {
        return DSE_ERR_STATE;
    }
    let Some(slot) = rt.slot_mut(handle) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    if slot.state != SlotState::Configured {
        return DSE_ERR_STATE;
    }
    slot.state = SlotState::Started;
    DSE_OK
}

/// Stop synthesis (`state == 4 -> 3`, idempotent if already `3`).
#[unsafe(no_mangle)]
pub extern "C" fn DSEStop(handle: u32) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    let Some(slot) = rt.slot_mut(handle) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    match slot.state {
        SlotState::Configured => DSE_OK,
        SlotState::Started => {
            slot.state = SlotState::Configured;
            DSE_OK
        }
        _ => DSE_ERR_STATE,
    }
}

/// Reset synthesis stream (`state == 4 -> 4`).
#[unsafe(no_mangle)]
pub extern "C" fn DSEReset(handle: u32, _full_reinit: i8) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    let Some(slot) = rt.slot_mut(handle) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    if slot.state != SlotState::Started {
        return DSE_ERR_STATE;
    }
    if let Some(engine) = slot.engine.as_mut() {
        engine.reset();
    }
    DSE_OK
}

/// Render one step (256 samples at 44.1 kHz) into caller-owned mono `i16` PCM buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSEDoStepSynthesis(
    handle: u32,
    event_count: i32,
    events: *const c_void,
    out_buf: *mut DseAudioBuffer,
) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    let Some(slot) = rt.slot_mut(handle) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    if slot.state != SlotState::Started || out_buf.is_null() {
        return DSE_ERR_STATE;
    }

    let out = unsafe { &mut *out_buf };
    if event_count <= -1 {
        // Flush tail (at 44.1 kHz original DSE writes 0 samples and returns OK).
        out.sample_count = 0;
        return DSE_OK;
    }

    let min_cap = match slot.sample_rate {
        44_100 => {
            if out.sample_count != DSE_FRAME_SAMPLES as u32 {
                return DSE_ERR_STATE;
            }
            DSE_FRAME_SAMPLES
        }
        48_000 => {
            if out.sample_count < 441 {
                return DSE_ERR_STATE;
            }
            DSE_FRAME_SAMPLES
        }
        96_000 => {
            if out.sample_count < 558 {
                return DSE_ERR_STATE;
            }
            DSE_FRAME_SAMPLES
        }
        _ => return DSE_ERR_STATE,
    };

    if out.samples.is_null() {
        return DSE_ERR_STATE;
    }

    slot.scratch_i16.resize(min_cap, 0);
    if let Some(engine) = slot.engine.as_mut() {
        if event_count > 0 && !events.is_null() {
            let pkts = unsafe {
                std::slice::from_raw_parts(events.cast::<DseMidiPacket>(), event_count as usize)
            };
            engine.feed_packets(pkts);
        }
        engine.step_frame_i16(&mut slot.scratch_i16[..min_cap]);
    }
    let dst = unsafe { std::slice::from_raw_parts_mut(out.samples, min_cap) };
    dst.copy_from_slice(&slot.scratch_i16[..min_cap]);
    out.sample_count = min_cap as u32;
    DSE_OK
}

#[unsafe(no_mangle)]
pub extern "C" fn DSEBeginExport(
    handle: u32,
    _mode: i32,
    _a3: f32,
    _a4: i8,
    _a5: f32,
    _a6: f32,
) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    if rt.slot_mut(handle).is_none() {
        return DSE_ERR_INVALID_HANDLE;
    }
    DSE_OK
}

#[unsafe(no_mangle)]
pub extern "C" fn DSEEndExport(handle: u32) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    if rt.slot_mut(handle).is_none() {
        return DSE_ERR_INVALID_HANDLE;
    }
    DSE_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSEGetPreSynthTime(handle: u32, out_ms: *mut u32) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    if rt.slot_mut(handle).is_none() {
        return DSE_ERR_INVALID_HANDLE;
    }
    if !out_ms.is_null() {
        unsafe {
            *out_ms = 0;
        }
    }
    DSE_OK
}

#[unsafe(no_mangle)]
pub extern "C" fn DSESetPreSynthTime(handle: u32) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    let Some(slot) = rt.slot_mut(handle) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    if matches!(slot.state, SlotState::Created | SlotState::Configured) {
        DSE_OK
    } else {
        DSE_ERR_STATE
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DSEPutPhoneticSymbols(
    handle: u32,
    _a2: i32,
    _a3: i32,
    _a4: i32,
    _a5: i32,
) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    let Some(slot) = rt.slot_mut(handle) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    if matches!(slot.state, SlotState::Configured | SlotState::Started) {
        DSE_OK
    } else {
        DSE_ERR_STATE
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DSERealtimeSynthesisSetting(handle: u32, _a2: i32, _a3: i8) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    if rt.slot_mut(handle).is_none() {
        return DSE_ERR_INVALID_HANDLE;
    }
    DSE_OK
}

#[unsafe(no_mangle)]
pub extern "C" fn DSESetRealtimeSynthesisCounter(handle: u32, _counter: i32) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    if rt.slot_mut(handle).is_none() {
        return DSE_ERR_INVALID_HANDLE;
    }
    DSE_OK
}

#[unsafe(no_mangle)]
pub extern "C" fn DSESetRealtimeSynthesisMemoryMode(handle: u32, _mode: i32) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    let Some(slot) = rt.slot_mut(handle) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    if matches!(slot.state, SlotState::Configured | SlotState::Started) {
        DSE_OK
    } else {
        DSE_ERR_STATE
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DSESetRealtimeSynthesisPortamentoTiming(handle: u32, _timing: f32) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    let Some(slot) = rt.slot_mut(handle) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    if slot.state == SlotState::Started {
        DSE_OK
    } else {
        DSE_ERR_STATE
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DSESetRealtimeSynthesisQualityMode(handle: u32, _mode: i32) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    let Some(slot) = rt.slot_mut(handle) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    if matches!(slot.state, SlotState::Configured | SlotState::Started) {
        DSE_OK
    } else {
        DSE_ERR_STATE
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DSESetRealtimeSynthesisType(handle: u32, _kind: i32) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    if rt.slot_mut(handle).is_none() {
        return DSE_ERR_INVALID_HANDLE;
    }
    DSE_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSETalkDoStepSynthesis(
    handle: u32,
    out_buf: *mut DseAudioBuffer,
) -> c_int {
    unsafe { DSEDoStepSynthesis(handle, 0, std::ptr::null(), out_buf) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DSETalkPutAllEvents(handle: u32, hdr: *const u32) -> c_int {
    let Ok(mut rt) = runtime().lock() else {
        return DSE_ERR_STATE;
    };
    let Some(slot) = rt.slot_mut(handle) else {
        return DSE_ERR_INVALID_HANDLE;
    };
    if slot.state != SlotState::Configured || hdr.is_null() {
        return DSE_ERR_STATE;
    }
    let words = unsafe { std::slice::from_raw_parts(hdr, 2) };
    if words[0] == 36 && words[1] == 22_002 {
        DSE_OK
    } else {
        DSE_ERR_STATE
    }
}

// --- COM server registration stubs exported by original DSE3.dll ---

#[unsafe(no_mangle)]
pub extern "C" fn DllCanUnloadNow() -> c_int {
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn DllGetClassObject(
    _rclsid: *const c_void,
    _riid: *const c_void,
    _ppv: *mut *mut c_void,
) -> c_int {
    -2147221231 // CLASS_E_CLASSNOTAVAILABLE
}

#[unsafe(no_mangle)]
pub extern "C" fn DllRegisterServer() -> c_int {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::ptr;

    #[test]
    fn verified_dse3_slot_state_machine_lifecycle() {
        let mut maj = 0u8;
        let mut min = 0u8;
        let mut patch = 0u8;
        let mut build = 0u8;
        let bad_token = 1.0_f64;
        let good_token = DSE_ENGINE_VERSION_TOKEN;

        unsafe {
            assert_eq!(
                DSEGetVersion(&mut maj, &mut min, &mut patch, &mut build, &bad_token),
                DSE_ERR_STATE
            );
            assert_eq!(
                DSEGetVersion(&mut maj, &mut min, &mut patch, &mut build, &good_token),
                DSE_OK
            );
            assert_eq!((maj, min, patch, build), (2, 2, 0, 19));
        }

        // Wrong magic fails; exact 0x13000202 returns a valid slot 0..15.
        assert_eq!(DSECreate(0x1234), DSE_ERR_STATE);
        let slot = DSECreate(DSE_API_MAGIC);
        assert!((0..DSE_MAX_INSTANCES as c_int).contains(&slot));
        let handle = slot as u32;

        // Starting before DSESetStaticSetting must fail.
        assert_eq!(DSEStart(handle), DSE_ERR_STATE);

        let path = CString::new("D:\\Vocaloid\\VoiceDB").unwrap();
        let mut out_vt: *mut c_void = ptr::null_mut();
        let setting = DseStaticSetting {
            sample_rate: 44_100,
            frame_samples: 256,
            dbm_path: path.as_ptr(),
            field3: 0,
            field4: 0,
            field5: 0,
            out_voice_table: &mut out_vt,
        };
        unsafe {
            assert_eq!(DSESetStaticSetting(handle, setting), DSE_OK);
        }
        assert_eq!(DSEStart(handle), DSE_OK);

        let mut pcm = [123i16; 256];
        let mut audio_buf = DseAudioBuffer {
            sample_count: 256,
            samples: pcm.as_mut_ptr(),
        };
        unsafe {
            assert_eq!(
                DSEDoStepSynthesis(handle, 0, ptr::null(), &mut audio_buf),
                DSE_OK
            );
            assert_eq!(audio_buf.sample_count, 256);
            assert!(pcm.iter().all(|&s| s == 0));

            // Negative event count flushes 44.1 kHz stream to 0 samples.
            assert_eq!(
                DSEDoStepSynthesis(handle, -1, ptr::null(), &mut audio_buf),
                DSE_OK
            );
            assert_eq!(audio_buf.sample_count, 0);
        }

        assert_eq!(DSEReset(handle, 0), DSE_OK);

        // Feed a real VOCALOID3 NRPN note packet and verify DSEDoStepSynthesis outputs audio!
        let pkts = v3_daisy::encode_event_to_nrpn(
            &v3_daisy::DaisyEvent::NoteOn {
                time_ms: 0.0,
                duration_ms: 200.0,
                note: v3_core::MidiNote(69),
                velocity: 100,
                phonemes: "a".into(),
                style: v3_core::NoteStyle::default(),
            },
            0,
        );
        let mut peak = 0u16;
        for step_idx in 0..8 {
            audio_buf.sample_count = 256;
            let (cnt, ptr) = if step_idx == 0 {
                (pkts.len() as i32, pkts.as_ptr().cast::<c_void>())
            } else {
                (0, ptr::null())
            };
            unsafe {
                assert_eq!(DSEDoStepSynthesis(handle, cnt, ptr, &mut audio_buf), DSE_OK);
            }
            for &s in &pcm {
                peak = peak.max(s.unsigned_abs());
            }
        }
        assert!(peak > 500, "expected audible PCM from NRPN note, got peak={peak}");

        assert_eq!(DSEStop(handle), DSE_OK);
        assert_eq!(DSEDelete(handle), DSE_OK);
        assert_eq!(DSEDelete(handle), DSE_ERR_INVALID_HANDLE);
    }
}
