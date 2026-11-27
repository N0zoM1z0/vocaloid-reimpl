# DSE3.dll C ABI Specification

Clean-room specification derived from headless IDA Pro 9.3 analysis of pinned
`DSE3.dll` (PE32 / x86, SHA-256 `f251e7105eee2c8ceb8e632bf22ff50655cb7b87b7e892b6116b3b17c6a4ee5f`).

All 24 synthesis functions use the x86 **`__cdecl`** calling convention and are exported
without C++ name decoration.

---

## 1. Handle Model & State Machine

- **Handles are small integer slot indices `0..=15` (`unsigned int`), NOT heap pointers.**
  The engine maintains a fixed table of 16 instance slots.
- **Error return conventions:**
  - `0`: success (`DSE_OK`)
  - `-1`: invalid state, missing initialization handshake, or unsupported parameter
  - `-2`: invalid or unallocated handle (`handle > 15` or empty slot)
  - `-100`: database/registry path initialization failure (`DSESetDBMPath`)

### Per-Slot State Machine

| State ID | Meaning | Valid Transitions |
| :---: | --- | --- |
| `1` | Unallocated / Deleted | `DSECreate` → `2` |
| `2` | Created (unconfigured) | `DSESetStaticSetting` → `3`, `DSEDelete` → `1` |
| `3` | Configured / Stopped | `DSEStart` → `4`, `DSESetStaticSetting` → `3`, `DSEDelete` → `1` |
| `4` | Started / Running | `DSEDoStepSynthesis`, `DSESetDynamicSetting`, `DSEStop` → `3`, `DSEReset` → `4`, `DSEDelete` → `1` (auto-stops) |
| `5` / `6` | Busy / Error | Rejects `DSEDelete` (`5`) and `DSEReset` (`5`, `6`) |

---

## 2. Global Initialization Handshake

Before creating an instance, callers (`DSCL3.dll` / `CRtSynthesis`) execute:

1. `DSEGetVersion(&major, &minor, &patch, &build, &token)` where `*token == 20012012.0` (`|x - 20012012.0| <= 1e-5`).
   - Outputs version bytes `2, 2, 0, 19`.
   - Increments the global initialization counter (required by `DSECreate`, `DSESetVVoiceTable`, and `DSESetStaticSetting`).
2. `DSESetVVoiceTable(0x13000202, table_ptr)` — checks magic token `0x13000202` (`318767618`).
3. `DSECreate(0x13000202)` — checks initialization counter and magic token `0x13000202`, allocates the lowest free slot `0..=15`, sets state `2`, and returns the slot index (`0..=15`) or `-1`.

---

## 3. Core Data Structures (x86 32-bit Layout)

### `DseStaticSetting` (28 bytes / 7 DWORDs, passed **by value** to `DSESetStaticSetting`)

```c
typedef struct DseStaticSetting {
    uint32_t sample_rate;      // 44100, 48000, or 96000
    uint32_t frame_samples;    // Must be 256
    const char *dbm_path;      // C string copied into 260-byte slot buffer
    uint32_t field3;           // Stored in slot metadata
    uint32_t field4;           // Stored in slot metadata
    uint32_t field5;           // Passed to internal engine init
    void **out_voice_table;    // Optional out pointer receiving internal voice list
} DseStaticSetting;
```

### `DseAudioBuffer` (8 bytes, passed by pointer to `DSEDoStepSynthesis`)

```c
typedef struct DseAudioBuffer {
    uint32_t sample_count;     // Input: buffer capacity (256 @ 44.1 kHz, >=441 @ 48 kHz, >=558 @ 96 kHz)
                               // Output: actual mono i16 samples written
    int16_t *samples;          // Caller-owned mono 16-bit signed PCM buffer
} DseAudioBuffer;
```

---

## 4. Complete Export Table (24 C Exports + 3 COM Stubs)

| Export | Exact `__cdecl` Signature | State Requirement |
| --- | --- | --- |
| `DSEGetVersion` | `int (uint8_t *maj, uint8_t *min, uint8_t *patch, uint8_t *build, double *token)` | Global |
| `DSECreate` | `int (int magic)` (`0x13000202`) | Global (`DSEGetVersion` called) |
| `DSEDelete` | `int (uint32_t handle)` | `state != 1 && state != 5` |
| `DSESetDBMPath` | `int (const char *reg_key_fmt, const char *compat_path)` | Global |
| `DSESetVVoiceTable` | `int (int magic, const void *table)` | Global (`0x13000202`) |
| `DSESetStaticSetting` | `int (uint32_t handle, DseStaticSetting setting)` | `state == 2 \|\| state == 3` → `3` |
| `DSESetDynamicSetting` | `int (uint32_t handle, ...)` | `state == 4` |
| `DSEStart` | `int (uint32_t handle)` | `state == 3` → `4` |
| `DSEStop` | `int (uint32_t handle)` | `state == 3 \|\| state == 4` → `3` |
| `DSEReset` | `int (uint32_t handle, int8_t full_reinit)` | `state == 4` → `4` |
| `DSEDoStepSynthesis` | `int (uint32_t handle, int32_t event_count, const void *events, DseAudioBuffer *out)` | `state == 4` |
| `DSEBeginExport` | `int (uint32_t handle, int32_t mode, float a3, int8_t a4, float a5, float a6)` | Valid slot |
| `DSEEndExport` | `int (uint32_t handle)` | Valid slot |
| `DSEGetPreSynthTime` | `int (uint32_t handle, uint32_t *out_ms)` | Valid slot (writes `0`) |
| `DSESetPreSynthTime` | `int (uint32_t handle)` | `state == 2 \|\| state == 3` |
| `DSEPutPhoneticSymbols` | `int (uint32_t handle, int32_t a2, int32_t a3, int32_t a4, int32_t a5)` | `state == 3 \|\| state == 4` |
| `DSERealtimeSynthesisSetting` | `int (uint32_t handle, int32_t a2, int8_t a3)` | Valid slot |
| `DSESetRealtimeSynthesisCounter` | `int (uint32_t handle, int32_t counter)` | Valid slot |
| `DSESetRealtimeSynthesisMemoryMode` | `int (uint32_t handle, int32_t mode)` | `state == 3 \|\| state == 4` |
| `DSESetRealtimeSynthesisPortamentoTiming` | `int (uint32_t handle, float timing)` | `state == 4` |
| `DSESetRealtimeSynthesisQualityMode` | `int (uint32_t handle, int32_t mode)` | `state == 3 \|\| state == 4` |
| `DSESetRealtimeSynthesisType` | `int (uint32_t handle, int32_t kind)` | Valid slot |
| `DSETalkDoStepSynthesis` | `int (uint32_t handle, DseAudioBuffer *out)` | `state == 4` |
| `DSETalkPutAllEvents` | `int (uint32_t handle, const uint32_t *hdr)` (`hdr[0]==36 && hdr[1]==22002`) | `state == 3` |
| `DllCanUnloadNow` | `int (void)` | COM stub |
| `DllGetClassObject` | `int (const void *clsid, const void *iid, void **ppv)` | COM stub |
| `DllRegisterServer` | `int (void)` | COM stub |

### Resampler Buffer Requirements in `DSEDoStepSynthesis`

- At **44,100 Hz**: `out->sample_count` must equal `256`. When `event_count <= -1`, flushes immediately by setting `out->sample_count = 0` and returning `0`.
- At **48,000 Hz**: `out->sample_count` must be `>= 441` (internal 44.1 → 48 kHz resampler output headroom).
- At **96,000 Hz**: `out->sample_count` must be `>= 558` (internal 44.1 → 96 kHz resampler output headroom).
