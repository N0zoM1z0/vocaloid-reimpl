# Target Binary Inventory

All reverse-engineering observations are pinned to the exact PE32 (x86 / MSVC 2008)
binaries in the developer's local `Vocaloid3FE - for - reimpl` reference installation.
No vendor binaries are stored in this repository.

## Core Target Fingerprints

| Binary | Arch | Size (bytes) | Exports | SHA-256 | Existing `.i64` | RE Status |
| --- | --- | ---: | ---: | --- | :---: | --- |
| `Vsq3.dll` | PE32 x86 | 675,168 | C++ | `236b4be5c09d17f77e5f9c9a7455817edba01664e760908635157eef2dce7256` | Yes | Tree layout & loader mapped |
| `DSCL3.dll` | PE32 x86 | 429,920 | 1,573 (C++) | `9bcdc8b8424849f18975af47ceaad984222239ddad57d1554e75b2478fb5f789` | Yes | `CRtSynthesis` & `CxDaisyMidiFile` entrypoints mapped |
| `dbm3.dll` | PE32 x86 | 144,224 | 28 (C) | `df840773d8199a5f3d35d4bfe99c581a6c013b211a7ba403ddf70ebb70f9a52c` | Pending | Scheduled (Phase 2) |
| `DSE3.dll` | PE32 x86 | 7,970,144 | 27 (24 C + 3 COM) | `f251e7105eee2c8ceb8e632bf22ff50655cb7b87b7e892b6116b3b17c6a4ee5f` | Yes | Exports & DBM registry entrypoints mapped |
| `DSE3_DFT.dll` | PE32 x86 | 24,235,880 | 14 (MKL DFTI) | `0a259821e7a64cd7fac596b460eee91e838bb29ca2d699f26ce4de983665afb6` | Not needed | Identified as standard Intel MKL DFTI |
| `g2pa3_JPN.dll` | PE32 x86 | 124,776 | 10 (C) | `ac0a3fccb74a500640670a13be9c20904162b41309087358e8cb6fed609ebaa9` | Pending | Scheduled (Phase 1) |
| `VOCALOID3.exe` | PE32 x86 | 725,864 | — | `da625070e93b069ba0d991db22810287114aad8d736ed1d69e7740fb7bc3067b` | Yes | Reference only (GUI out of scope) |

## Key Export Surfaces

### `DSE3.dll` (24 C exports + 3 COM stubs)
- Lifecycle: `DSEGetVersion`, `DSECreate`, `DSEDelete`, `DSEStart`, `DSEStop`, `DSEReset`
- Configuration: `DSESetDBMPath`, `DSESetVVoiceTable`, `DSESetStaticSetting`, `DSESetDynamicSetting`, `DSEGetPreSynthTime`, `DSESetPreSynthTime`
- Synthesis & Export: `DSEDoStepSynthesis`, `DSEBeginExport`, `DSEEndExport`, `DSEPutPhoneticSymbols`
- Realtime & Talk extensions: `DSERealtimeSynthesisSetting`, `DSESetRealtimeSynthesisCounter`, `DSESetRealtimeSynthesisMemoryMode`, `DSESetRealtimeSynthesisPortamentoTiming`, `DSESetRealtimeSynthesisQualityMode`, `DSESetRealtimeSynthesisType`, `DSETalkDoStepSynthesis`, `DSETalkPutAllEvents`
- COM stubs: `DllCanUnloadNow`, `DllGetClassObject`, `DllRegisterServer`

### `DSE3_DFT.dll` (14 Intel MKL DFTI exports)
- `DftiCreateDescriptor`, `DftiCreateDescriptor_s_1d`, `DftiCreateDescriptor_s_md`, `DftiCreateDescriptor_d_1d`, `DftiCreateDescriptor_d_md`, `DftiCommitDescriptor`, `DftiCopyDescriptor`, `DftiFreeDescriptor`, `DftiComputeForward`, `DftiComputeBackward`, `DftiGetValue`, `DftiSetValue`, `DftiErrorClass`, `DftiErrorMessage`
- **Implication:** Contains no proprietary singing DSP; fully replaceable by standard Rust FFT (`realfft`/`rustfft`).

### `dbm3.dll` (28 C exports)
- `DBM_Init`, `DBM_Delete`, `DBM_GetLibraryVersion`, `DBM_GetVersionString`, `DBM_GetAllVoice`, `DBM_GetVoice`, `DBM_GetVoiceParameters`, `DBM_GetExpDB`, plus virtual-voice and editor metadata helpers.

### `g2pa3_JPN.dll` (10 C exports)
- `g2paCreate`, `g2paCreateWithoutUDC`, `g2paDelete`, `g2paInit`, `g2paPut`, `g2paGet`, `g2paGetSyllable`, `g2paGetDefaultLyric`, `g2paGetDefaultPhoneme`, `g2paGetVersionString`.
