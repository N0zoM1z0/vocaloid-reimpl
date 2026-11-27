#ifndef UNICODE
#define UNICODE
#endif
#ifndef _UNICODE
#define _UNICODE
#endif

#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <wchar.h>

#if !defined(__i386__)
#error oracle_probe.c must be compiled as 32-bit x86 (i686-w64-mingw32-gcc).
#endif

typedef const char *(__cdecl *G2paGetVersionStringFn)(void);
typedef int (__cdecl *G2paCreateFn)(int);
typedef int (__cdecl *G2paDeleteFn)(int);
typedef int (__cdecl *G2paInitFn)(int);
typedef int (__cdecl *G2paPutFn)(int, const void *);
typedef int (__cdecl *G2paGetFn)(int, void *);

/* Verified g2pa3_JPN.dll input/output structs (sub_10001280, sub_100013E0, sub_10001320). */
typedef struct G2paInput {
    uint32_t field0;
    uint32_t field1;
    wchar_t lyric[32];
} G2paInput;

typedef struct G2paOutput {
    uint32_t count;
    wchar_t phonemes[32][8];   /* offset 4..515 (sub_100013E0: stride 16 bytes, max 7 wchars) */
    wchar_t lyrics[32][32];    /* offset 516..2563 (sub_10001320: stride 64 bytes, max 31 wchars) */
} G2paOutput;

/* Verified DSE3.dll C ABI (see docs/reverse-engineering/01-dse3-abi.md). */
typedef struct DseStaticSetting {
    uint32_t sample_rate;
    uint32_t frame_samples;
    const char *dbm_path;
    uint32_t field3;
    uint32_t field4;
    uint32_t field5;
    void **out_voice_table;
} DseStaticSetting;

typedef struct DseAudioBuffer {
    uint32_t sample_count;
    int16_t *samples;
} DseAudioBuffer;

typedef struct DseMidiPacket {
    uint32_t sample_offset;
    uint8_t status;
    uint8_t data1;
    uint8_t data2;
    uint8_t pad;
} DseMidiPacket;

typedef int (__cdecl *DseGetVersionFn)(uint8_t *, uint8_t *, uint8_t *, uint8_t *, double *);
typedef int (__cdecl *DseCreateFn)(int);
typedef int (__cdecl *DseDeleteFn)(uint32_t);
typedef int (__cdecl *DseSetStaticSettingFn)(uint32_t, DseStaticSetting);
typedef int (__cdecl *DseStartFn)(uint32_t);
typedef int (__cdecl *DseStopFn)(uint32_t);
typedef int (__cdecl *DseResetFn)(uint32_t, int8_t);
typedef int (__cdecl *DseDoStepSynthesisFn)(uint32_t, int32_t, const void *, DseAudioBuffer *);

static int append_nrpn_7(DseMidiPacket *buf, int n, uint8_t msb, uint8_t lsb, uint8_t val) {
    buf[n++] = (DseMidiPacket){0, 0xB0, 0x63, (uint8_t)(msb & 0x7F), 0};
    buf[n++] = (DseMidiPacket){0, 0xB0, 0x62, (uint8_t)(lsb & 0x7F), 0};
    buf[n++] = (DseMidiPacket){0, 0xB0, 0x06, (uint8_t)(val & 0x7F), 0};
    return n;
}

static int append_nrpn_14(DseMidiPacket *buf, int n, uint8_t msb, uint8_t lsb, uint16_t val14) {
    buf[n++] = (DseMidiPacket){0, 0xB0, 0x63, (uint8_t)(msb & 0x7F), 0};
    buf[n++] = (DseMidiPacket){0, 0xB0, 0x62, (uint8_t)(lsb & 0x7F), 0};
    buf[n++] = (DseMidiPacket){0, 0xB0, 0x06, (uint8_t)((val14 >> 7) & 0x7F), 0};
    buf[n++] = (DseMidiPacket){0, 0xB0, 0x26, (uint8_t)(val14 & 0x7F), 0};
    return n;
}

static int build_note_nrpn(DseMidiPacket *buf, uint16_t delay_ms, uint8_t midi_note, uint8_t vel,
                           uint16_t dur_ms, const char *phonemes) {
    int n = 0;
    n = append_nrpn_14(buf, n, 0x50, 0x01, delay_ms);
    n = append_nrpn_7(buf, n, 0x50, 0x02, midi_note);
    n = append_nrpn_7(buf, n, 0x50, 0x03, vel);
    n = append_nrpn_14(buf, n, 0x50, 0x04, dur_ms);
    int plen = 0;
    while (phonemes[plen] && plen < 32) ++plen;
    n = append_nrpn_7(buf, n, 0x50, 0x12, (uint8_t)plen);
    for (int i = 0; i < plen; ++i) {
        n = append_nrpn_7(buf, n, 0x50, (uint8_t)(0x13 + i), (uint8_t)phonemes[i]);
    }
    n = append_nrpn_7(buf, n, 0x50, 0x7F, 0x7F);
    return n;
}

static int write_mono_wav16(const wchar_t *path, const int16_t *pcm, uint32_t sample_count,
                            uint32_t sample_rate) {
    FILE *fp = _wfopen(path, L"wb");
    if (!fp) return 1;
    uint32_t data_bytes = sample_count * 2;
    uint32_t riff_size = 36 + data_bytes;
    uint16_t fmt = 1, ch = 1, bits = 16, align = 2;
    uint32_t fmt_size = 16, byte_rate = sample_rate * 2;
    fwrite("RIFF", 1, 4, fp);
    fwrite(&riff_size, 4, 1, fp);
    fwrite("WAVEfmt ", 1, 8, fp);
    fwrite(&fmt_size, 4, 1, fp);
    fwrite(&fmt, 2, 1, fp);
    fwrite(&ch, 2, 1, fp);
    fwrite(&sample_rate, 4, 1, fp);
    fwrite(&byte_rate, 4, 1, fp);
    fwrite(&align, 2, 1, fp);
    fwrite(&bits, 2, 1, fp);
    fwrite("data", 1, 4, fp);
    fwrite(&data_bytes, 4, 1, fp);
    fwrite(pcm, 2, sample_count, fp);
    fclose(fp);
    return 0;
}

static int probe_dll(const wchar_t *runtime_dir, const wchar_t *dll_name,
                     const char *export_name) {
    wchar_t full_path[MAX_PATH];
    _snwprintf(full_path, MAX_PATH, L"%ls\\%ls", runtime_dir, dll_name);

    HMODULE mod = LoadLibraryW(full_path);
    if (!mod) {
        fprintf(stderr, "[FAIL] LoadLibraryW(%ls) failed: win32=%lu\n",
                full_path, (unsigned long)GetLastError());
        return 1;
    }

    FARPROC proc = GetProcAddress(mod, export_name);
    if (!proc) {
        fprintf(stderr, "[WARN] %ls loaded at 0x%p, missing export %s\n",
                dll_name, (void *)mod, export_name);
        FreeLibrary(mod);
        return 1;
    }

    printf("[OK]   %ls loaded at 0x%p (%s=0x%p)\n",
           dll_name, (void *)mod, export_name, (void *)(uintptr_t)proc);

    if (wcscmp(dll_name, L"g2pa3_JPN.dll") == 0) {
        G2paGetVersionStringFn fn = (G2paGetVersionStringFn)(uintptr_t)proc;
        const char *ver = fn();
        printf("       g2paGetVersionString() = %s\n", ver ? ver : "<null>");
    }

    FreeLibrary(mod);
    return 0;
}

static int test_dse_abi(const wchar_t *dll_path, const char *voice_path,
                        const wchar_t *out_wav_path) {
    HMODULE mod = LoadLibraryW(dll_path);
    if (!mod) {
        fprintf(stderr, "[FAIL] LoadLibraryW(%ls) failed: win32=%lu\n",
                dll_path, (unsigned long)GetLastError());
        return 1;
    }

    DseGetVersionFn get_ver = (DseGetVersionFn)(uintptr_t)GetProcAddress(mod, "DSEGetVersion");
    DseCreateFn create = (DseCreateFn)(uintptr_t)GetProcAddress(mod, "DSECreate");
    DseDeleteFn del = (DseDeleteFn)(uintptr_t)GetProcAddress(mod, "DSEDelete");
    DseSetStaticSettingFn set_static = (DseSetStaticSettingFn)(uintptr_t)GetProcAddress(mod, "DSESetStaticSetting");
    DseStartFn start = (DseStartFn)(uintptr_t)GetProcAddress(mod, "DSEStart");
    DseStopFn stop = (DseStopFn)(uintptr_t)GetProcAddress(mod, "DSEStop");
    DseResetFn reset = (DseResetFn)(uintptr_t)GetProcAddress(mod, "DSEReset");
    DseDoStepSynthesisFn step = (DseDoStepSynthesisFn)(uintptr_t)GetProcAddress(mod, "DSEDoStepSynthesis");

    if (!get_ver || !create || !del || !set_static || !start || !stop || !reset || !step) {
        fprintf(stderr, "[FAIL] Missing one or more core DSE exports in %ls\n", dll_path);
        FreeLibrary(mod);
        return 1;
    }

    uint8_t maj = 0, min = 0, pat = 0, bld = 0;
    double token = 20012012.0;
    int rc = get_ver(&maj, &min, &pat, &bld, &token);
    printf("[DSE]  DSEGetVersion() -> rc=%d ver=%u.%u.%u.%u\n", rc, maj, min, pat, bld);
    if (rc != 0 || maj != 2 || min != 2 || pat != 0 || bld != 19) {
        FreeLibrary(mod);
        return 1;
    }

    int slot = create(0x13000202);
    printf("[DSE]  DSECreate(0x13000202) -> slot=%d\n", slot);
    if (slot < 0 || slot > 15) {
        FreeLibrary(mod);
        return 1;
    }

    void *out_vt = NULL;
    const char *dbm_dir = voice_path ? voice_path : "D:\\Vocaloid\\VoiceDB";
    DseStaticSetting st = { 44100, 256, dbm_dir, 0, 0, 0, &out_vt };
    rc = set_static((uint32_t)slot, st);
    printf("[DSE]  DSESetStaticSetting(slot=%d, path=%s) -> rc=%d\n", slot, dbm_dir, rc);
    if (rc != 0) {
        del((uint32_t)slot);
        FreeLibrary(mod);
        return 1;
    }

    rc = start((uint32_t)slot);
    printf("[DSE]  DSEStart(slot=%d) -> rc=%d\n", slot, rc);

    /* Render a 3-note singing phrase ("k a", "s a", "4 a") via live VOCALOID3 NRPN packets! */
    const int total_hops = 260; /* ~1.51 seconds */
    int16_t *all_pcm = (int16_t *)calloc((size_t)total_hops * 256, sizeof(int16_t));
    DseMidiPacket pkts[128];
    int step_rc = 0;
    int32_t peak = 0;
    for (int hop = 0; hop < total_hops; ++hop) {
        int n_pkts = 0;
        if (hop == 8) {
            n_pkts = build_note_nrpn(pkts, 0, 64, 90, 420, "k a");
        } else if (hop == 82) {
            n_pkts = build_note_nrpn(pkts, 0, 67, 92, 420, "s a");
        } else if (hop == 156) {
            n_pkts = build_note_nrpn(pkts, 0, 69, 96, 480, "4 a");
        }
        DseAudioBuffer abuf = { 256, all_pcm + hop * 256 };
        step_rc = step((uint32_t)slot, n_pkts, n_pkts > 0 ? pkts : NULL, &abuf);
        if (step_rc != 0 || abuf.sample_count != 256) break;
        for (int i = 0; i < 256; ++i) {
            int32_t v = all_pcm[hop * 256 + i];
            if (v < 0) v = -v;
            if (v > peak) peak = v;
        }
    }
    printf("[DSE]  DSEDoStepSynthesis(%d hops) -> rc=%d peak=%d\n", total_hops, step_rc, peak);

    if (out_wav_path && all_pcm && step_rc == 0) {
        int wrc = write_mono_wav16(out_wav_path, all_pcm, (uint32_t)(total_hops * 256), 44100);
        printf("[DSE]  Wrote WAV -> %ls (rc=%d)\n", out_wav_path, wrc);
    }
    free(all_pcm);

    int rst_rc = reset((uint32_t)slot, 0);
    int stp_rc = stop((uint32_t)slot);
    int del_rc = del((uint32_t)slot);
    printf("[DSE]  Reset=%d Stop=%d Delete=%d\n", rst_rc, stp_rc, del_rc);

    FreeLibrary(mod);
    return (rc == 0 && step_rc == 0 && peak > 1000 && rst_rc == 0 && stp_rc == 0 && del_rc == 0) ? 0 : 1;
}

typedef void (__attribute__((thiscall)) *RtSynthCtorFn)(void *);
typedef void (__attribute__((thiscall)) *RtSynthDtorFn)(void *);
typedef int (__attribute__((thiscall)) *RtSynthOpenFn)(void *, const wchar_t *, double);
typedef int (__attribute__((thiscall)) *RtSynthCloseFn)(void *);
typedef int (__attribute__((thiscall)) *RtSynthSetDbmFn)(void *, const char *, const char *);
typedef void (__attribute__((thiscall)) *MidiBufCtorFn)(void *);
typedef void (__attribute__((thiscall)) *MidiBufDtorFn)(void *);
typedef int (__attribute__((thiscall)) *MidiBufCreateFn)(void *, int, uint32_t, int);
typedef int (__attribute__((thiscall)) *MidiBufAddEventFn)(void *, uint32_t, uint8_t *, uint32_t, int32_t);
typedef void (__attribute__((thiscall)) *MidiBufSetEndMsFn)(void *, uint32_t);
typedef void (__attribute__((thiscall)) *WaveFileCtorFn)(void *, uint32_t);
typedef void (__attribute__((thiscall)) *WaveFileDtorFn)(void *);
typedef uint32_t (__attribute__((thiscall)) *WaveFileGetTotalFn)(void *);
typedef int (__attribute__((thiscall)) *WaveFileSeekFn)(void *, int32_t, int);
typedef uint32_t (__attribute__((thiscall)) *WaveFileGetDataFn)(void *, uint8_t *, uint32_t);
typedef void (__attribute__((thiscall)) *WaveFileFlushFn)(void *);
typedef int (__attribute__((thiscall)) *WaveFileReadSampleFn)(void *, uint32_t *, uint32_t *);
typedef int (__attribute__((thiscall)) *RtSynthDoSynthFn)(void *, void *, void *, uint32_t, uint32_t,
                                                          uint8_t, const char *, uint8_t, float, float);

static void push_note_to_midibuf(MidiBufAddEventFn mb_add, void *mbuf, uint32_t time_ms,
                                 uint16_t delay_ms, uint8_t midi_note, uint8_t vel, uint16_t dur_ms,
                                 const char *phonemes) {
    DseMidiPacket pkts[128];
    int n_pkts = build_note_nrpn(pkts, delay_ms, midi_note, vel, dur_ms, phonemes);
    uint8_t raw_midi[384];
    for (int i = 0; i < n_pkts; ++i) {
        raw_midi[i * 3 + 0] = pkts[i].status;
        raw_midi[i * 3 + 1] = pkts[i].data1;
        raw_midi[i * 3 + 2] = pkts[i].data2;
    }
    mb_add(mbuf, time_ms, raw_midi, (uint32_t)(n_pkts * 3), 0);
}

static int test_dscl_with_dropin_dse(const wchar_t *runtime_dir, const wchar_t *dse_dll_path,
                                     const char *voice_dir, const wchar_t *out_wav_path) {
    SetDllDirectoryW(runtime_dir);
    wchar_t dscl_path[MAX_PATH];
    _snwprintf(dscl_path, MAX_PATH, L"%ls\\DSCL3.dll", runtime_dir);

    HMODULE dscl = LoadLibraryW(dscl_path);
    if (!dscl) {
        fprintf(stderr, "[FAIL] LoadLibraryW(%ls) failed: win32=%lu\n",
                dscl_path, (unsigned long)GetLastError());
        return 1;
    }

    RtSynthCtorFn ctor = (RtSynthCtorFn)(uintptr_t)GetProcAddress(dscl, "??0CRtSynthesis@@QAE@XZ");
    RtSynthDtorFn dtor = (RtSynthDtorFn)(uintptr_t)GetProcAddress(dscl, "??1CRtSynthesis@@UAE@XZ");
    RtSynthOpenFn open_syn = (RtSynthOpenFn)(uintptr_t)GetProcAddress(dscl, "?OpenSynthesizer@CRtSynthesis@@QAEHPB_WN@Z");
    RtSynthCloseFn close_syn = (RtSynthCloseFn)(uintptr_t)GetProcAddress(dscl, "?CloseSynthesizer@CRtSynthesis@@QAEHXZ");
    RtSynthSetDbmFn set_dbm = (RtSynthSetDbmFn)(uintptr_t)GetProcAddress(dscl, "?SetDBMPath@CRtSynthesis@@QAEHPBD0@Z");
    MidiBufCtorFn mb_ctor = (MidiBufCtorFn)(uintptr_t)GetProcAddress(dscl, "??0CDaisyMidiBuffer@@QAE@XZ");
    MidiBufDtorFn mb_dtor = (MidiBufDtorFn)(uintptr_t)GetProcAddress(dscl, "??1CDaisyMidiBuffer@@UAE@XZ");
    MidiBufCreateFn mb_create = (MidiBufCreateFn)(uintptr_t)GetProcAddress(dscl, "?Create@CDaisyMidiBuffer@@QAEHHKH@Z");
    MidiBufAddEventFn mb_add = (MidiBufAddEventFn)(uintptr_t)GetProcAddress(dscl, "?AddEvent@CDaisyMidiBuffer@@IAEHKPAEKJ@Z");
    MidiBufSetEndMsFn mb_set_end = (MidiBufSetEndMsFn)(uintptr_t)GetProcAddress(dscl, "?SetMPEndTimePosition@CDaisyMidiBuffer@@QAEXK@Z");
    WaveFileCtorFn wf_ctor = (WaveFileCtorFn)(uintptr_t)GetProcAddress(dscl, "??0CWaveFile@@QAE@K@Z");
    WaveFileDtorFn wf_dtor = (WaveFileDtorFn)(uintptr_t)GetProcAddress(dscl, "??1CWaveFile@@UAE@XZ");
    WaveFileGetTotalFn wf_total = (WaveFileGetTotalFn)(uintptr_t)GetProcAddress(dscl, "?GetTotalSamples@CWaveFile@@QAEKXZ");
    WaveFileSeekFn wf_seek = (WaveFileSeekFn)(uintptr_t)GetProcAddress(dscl, "?SeekSample@CWaveFile@@QAEHJH@Z");
    WaveFileReadSampleFn wf_read = (WaveFileReadSampleFn)(uintptr_t)GetProcAddress(dscl, "?ReadSample@CWaveFile@@QAEHAAK0@Z");
    RtSynthDoSynthFn do_synth = (RtSynthDoSynthFn)(uintptr_t)GetProcAddress(dscl, "?DoSynthesis@CRtSynthesis@@QAEHPAVCDaisyMidiBuffer@@PAVCWaveFile@@KK_NPBD2MM@Z");

    if (!ctor || !dtor || !open_syn || !close_syn || !set_dbm) {
        fprintf(stderr, "[FAIL] Missing core CRtSynthesis exports in DSCL3.dll\n");
        FreeLibrary(dscl);
        return 1;
    }

    void *rts = calloc(1, 8192);
    ctor(rts);
    printf("[DSCL] CRtSynthesis constructed OK\n");

    int open_ok = open_syn(rts, dse_dll_path, 20008017.0);
    printf("[DSCL] OpenSynthesizer(%ls, 20008017.0) -> %d\n", dse_dll_path, open_ok);
    if (!open_ok) {
        dtor(rts);
        free(rts);
        FreeLibrary(dscl);
        return 1;
    }

    const char *vdir = voice_dir ? voice_dir : "D:\\Vocaloid\\VoiceDB";
    int dbm_rc = set_dbm(rts, "SOFTWARE\\VCLDASGN3\\%s", vdir);
    printf("[DSCL] SetDBMPath(%s) -> %d\n", vdir, dbm_rc);

    int synth_ok = 0;
    int32_t peak = 0;
    if (mb_ctor && mb_dtor && mb_create && mb_add && mb_set_end && wf_ctor && wf_dtor && do_synth) {
        void *mbuf = calloc(1, 1024);
        void *wfile = calloc(1, 4096);
        mb_ctor(mbuf);
        wf_ctor(wfile, 262144);
        if (mb_create(mbuf, 1, 50, 0)) {
            /* Push 3 real singing notes with VOCALOID3 NRPN presend delays (50, 520, 990 ms)! */
            push_note_to_midibuf(mb_add, mbuf, 50, 50, 64, 92, 420, "k a");
            push_note_to_midibuf(mb_add, mbuf, 50, 520, 67, 94, 420, "s a");
            push_note_to_midibuf(mb_add, mbuf, 50, 990, 69, 96, 460, "4 a");
            uint8_t end_cc[3] = { 0xB0, 0x7B, 0x00 };
            mb_add(mbuf, 1600, end_cc, 3, 0);
            mb_set_end(mbuf, 1600);
            /* CDaisyMidiBuffer::GetEndTimePosition() reads *((uint32_t*)mbuf + 15). */
            ((uint32_t *)mbuf)[15] = 1600;
            printf("[DSCL] Calling DoSynthesis...\n");
            fflush(stdout);
            synth_ok = do_synth(rts, mbuf, wfile, 44100, 1600, 0, NULL, 0, 0.0f, 0.0f);
            printf("[DSCL] CRtSynthesis::DoSynthesis(44100 Hz, 1600 ms) -> %d\n", synth_ok);
            fflush(stdout);
            if (synth_ok && wf_total && wf_seek && wf_read) {
                uint32_t total = wf_total(wfile);
                printf("[DSCL] CWaveFile GetTotalSamples() = %u\n", total);
                fflush(stdout);
                if (total > 0 && total < 2000000) {
                    int16_t *pcm = (int16_t *)calloc(total, sizeof(int16_t));
                    wf_seek(wfile, 0, 0);
                    uint32_t got = 0;
                    for (uint32_t i = 0; i < total; ++i) {
                        uint32_t sl = 0, sr_s = 0;
                        if (!wf_read(wfile, &sl, &sr_s)) break;
                        int16_t s = (int16_t)(sl & 0xFFFF);
                        pcm[i] = s;
                        int32_t v = s < 0 ? -s : s;
                        if (v > peak) peak = v;
                        ++got;
                    }
                    printf("[DSCL] CWaveFile total=%u read=%u peak=%d\n", total, got, peak);
                    fflush(stdout);
                    if (out_wav_path && got > 0) {
                        int wrc = write_mono_wav16(out_wav_path, pcm, got, 44100);
                        printf("[DSCL] Wrote WAV -> %ls (rc=%d)\n", out_wav_path, wrc);
                    }
                    free(pcm);
                }
            }
        }
        wf_dtor(wfile);
        mb_dtor(mbuf);
        free(wfile);
        free(mbuf);
    }

    int close_rc = close_syn(rts);
    printf("[DSCL] CloseSynthesizer() -> %d\n", close_rc);
    dtor(rts);
    free(rts);
    FreeLibrary(dscl);
    return (open_ok && dbm_rc == 0 && synth_ok && peak > 500) ? 0 : 1;
}

static int test_dscl_song(const wchar_t *runtime_dir, const wchar_t *dse_dll_path,
                          const char *voice_dir, const wchar_t *events_bin_path,
                          const wchar_t *out_wav_path) {
    FILE *efp = _wfopen(events_bin_path, L"rb");
    if (!efp) {
        fprintf(stderr, "[FAIL] Cannot open NRPN events file %ls\n", events_bin_path);
        return 1;
    }
    uint32_t hdr[3] = {0, 0, 0};
    if (fread(hdr, sizeof(uint32_t), 3, efp) != 3 || hdr[0] != 0x56334E52u) {
        fprintf(stderr, "[FAIL] Invalid NRPN events header (magic=0x%08x)\n", hdr[0]);
        fclose(efp);
        return 1;
    }
    uint32_t total_ms = hdr[1];
    uint32_t ev_count = hdr[2];
    printf("[DSCL-SONG] Loaded event header: total_ms=%u events=%u\n", total_ms, ev_count);
    fflush(stdout);

    SetDllDirectoryW(runtime_dir);
    wchar_t dscl_path[MAX_PATH];
    _snwprintf(dscl_path, MAX_PATH, L"%ls\\DSCL3.dll", runtime_dir);
    HMODULE dscl = LoadLibraryW(dscl_path);
    if (!dscl) {
        fprintf(stderr, "[FAIL] LoadLibraryW(%ls) failed: win32=%lu\n",
                dscl_path, (unsigned long)GetLastError());
        fclose(efp);
        return 1;
    }

    RtSynthCtorFn ctor = (RtSynthCtorFn)(uintptr_t)GetProcAddress(dscl, "??0CRtSynthesis@@QAE@XZ");
    RtSynthDtorFn dtor = (RtSynthDtorFn)(uintptr_t)GetProcAddress(dscl, "??1CRtSynthesis@@UAE@XZ");
    RtSynthOpenFn open_syn = (RtSynthOpenFn)(uintptr_t)GetProcAddress(dscl, "?OpenSynthesizer@CRtSynthesis@@QAEHPB_WN@Z");
    RtSynthCloseFn close_syn = (RtSynthCloseFn)(uintptr_t)GetProcAddress(dscl, "?CloseSynthesizer@CRtSynthesis@@QAEHXZ");
    RtSynthSetDbmFn set_dbm = (RtSynthSetDbmFn)(uintptr_t)GetProcAddress(dscl, "?SetDBMPath@CRtSynthesis@@QAEHPBD0@Z");
    MidiBufCtorFn mb_ctor = (MidiBufCtorFn)(uintptr_t)GetProcAddress(dscl, "??0CDaisyMidiBuffer@@QAE@XZ");
    MidiBufDtorFn mb_dtor = (MidiBufDtorFn)(uintptr_t)GetProcAddress(dscl, "??1CDaisyMidiBuffer@@UAE@XZ");
    MidiBufCreateFn mb_create = (MidiBufCreateFn)(uintptr_t)GetProcAddress(dscl, "?Create@CDaisyMidiBuffer@@QAEHHKH@Z");
    MidiBufAddEventFn mb_add = (MidiBufAddEventFn)(uintptr_t)GetProcAddress(dscl, "?AddEvent@CDaisyMidiBuffer@@IAEHKPAEKJ@Z");
    MidiBufSetEndMsFn mb_set_end = (MidiBufSetEndMsFn)(uintptr_t)GetProcAddress(dscl, "?SetMPEndTimePosition@CDaisyMidiBuffer@@QAEXK@Z");
    WaveFileCtorFn wf_ctor = (WaveFileCtorFn)(uintptr_t)GetProcAddress(dscl, "??0CWaveFile@@QAE@K@Z");
    WaveFileDtorFn wf_dtor = (WaveFileDtorFn)(uintptr_t)GetProcAddress(dscl, "??1CWaveFile@@UAE@XZ");
    WaveFileGetTotalFn wf_total = (WaveFileGetTotalFn)(uintptr_t)GetProcAddress(dscl, "?GetTotalSamples@CWaveFile@@QAEKXZ");
    WaveFileSeekFn wf_seek = (WaveFileSeekFn)(uintptr_t)GetProcAddress(dscl, "?SeekSample@CWaveFile@@QAEHJH@Z");
    WaveFileReadSampleFn wf_read = (WaveFileReadSampleFn)(uintptr_t)GetProcAddress(dscl, "?ReadSample@CWaveFile@@QAEHAAK0@Z");
    RtSynthDoSynthFn do_synth = (RtSynthDoSynthFn)(uintptr_t)GetProcAddress(dscl, "?DoSynthesis@CRtSynthesis@@QAEHPAVCDaisyMidiBuffer@@PAVCWaveFile@@KK_NPBD2MM@Z");

    if (!ctor || !dtor || !open_syn || !close_syn || !set_dbm || !mb_ctor || !mb_create || !mb_add || !mb_set_end || !wf_ctor || !do_synth) {
        fprintf(stderr, "[FAIL] Missing required DSCL3.dll exports\n");
        fclose(efp);
        FreeLibrary(dscl);
        return 1;
    }

    void *rts = calloc(1, 8192);
    ctor(rts);
    int open_ok = open_syn(rts, dse_dll_path, 20008017.0);
    printf("[DSCL-SONG] OpenSynthesizer(%ls) -> %d\n", dse_dll_path, open_ok);
    if (!open_ok) {
        fclose(efp);
        dtor(rts);
        free(rts);
        FreeLibrary(dscl);
        return 1;
    }
    const char *vdir = voice_dir ? voice_dir : "D:\\Vocaloid\\VoiceDB";
    int dbm_rc = set_dbm(rts, "SOFTWARE\\VCLDASGN3\\%s", vdir);
    printf("[DSCL-SONG] SetDBMPath(%s) -> %d\n", vdir, dbm_rc);

    void *mbuf = calloc(1, 1024);
    void *wfile = calloc(1, 4096);
    mb_ctor(mbuf);
    uint32_t cap_samples = (uint32_t)(((uint64_t)total_ms + 4000u) * 44100u / 1000u);
    if (cap_samples < 262144u) cap_samples = 262144u;
    wf_ctor(wfile, cap_samples);
    int synth_ok = 0;
    int32_t peak = 0;
    if (mb_create(mbuf, 1, 50, 0)) {
        /* Anchor buffer start at t=0 ms so CWaveFile output aligns from t=0 with reference WAV.
           CDaisyMidiBuffer::AddEvent(flags, data, len, time_ms): arg4 is the event timestamp in ms! */
        uint8_t start_cc[3] = { 0xB0, 0x07, 0x64 };
        mb_add(mbuf, 0, start_cc, 3, 0);
        uint8_t raw_buf[4096];
        uint32_t added = 0;
        for (uint32_t i = 0; i < ev_count; ++i) {
            uint32_t meta[2] = {0, 0};
            if (fread(meta, sizeof(uint32_t), 2, efp) != 2) break;
            uint32_t t_ms = meta[0];
            uint32_t blen = meta[1];
            if (blen == 0 || blen > sizeof(raw_buf)) {
                fseek(efp, (long)blen, SEEK_CUR);
                continue;
            }
            if (fread(raw_buf, 1, blen, efp) != blen) break;
            mb_add(mbuf, 0, raw_buf, blen, (int32_t)t_ms);
            ++added;
        }
        uint8_t end_cc[3] = { 0xB0, 0x7B, 0x00 };
        mb_add(mbuf, 0, end_cc, 3, (int32_t)total_ms);
        mb_set_end(mbuf, total_ms);
        ((uint32_t *)mbuf)[15] = total_ms;
        printf("[DSCL-SONG] Queued %u NRPN events; calling DoSynthesis(44100 Hz, %u ms)...\n", added, total_ms);
        fflush(stdout);
        synth_ok = do_synth(rts, mbuf, wfile, 44100, total_ms, 0, NULL, 0, 0.0f, 0.0f);
        printf("[DSCL-SONG] DoSynthesis -> %d\n", synth_ok);
        fflush(stdout);
        if (synth_ok && wf_total && wf_seek && wf_read) {
            uint32_t total = wf_total(wfile);
            printf("[DSCL-SONG] CWaveFile GetTotalSamples() = %u (%.2fs)\n", total, (double)total / 44100.0);
            fflush(stdout);
            if (total > 0 && total < 20000000u) {
                int16_t *pcm = (int16_t *)calloc(total, sizeof(int16_t));
                wf_seek(wfile, 0, 0);
                uint32_t got = 0;
                for (uint32_t i = 0; i < total; ++i) {
                    uint32_t sl = 0, sr_s = 0;
                    if (!wf_read(wfile, &sl, &sr_s)) break;
                    int16_t s = (int16_t)(sl & 0xFFFF);
                    pcm[i] = s;
                    int32_t v = s < 0 ? -s : s;
                    if (v > peak) peak = v;
                    ++got;
                }
                printf("[DSCL-SONG] Read %u samples, peak=%d\n", got, peak);
                fflush(stdout);
                if (out_wav_path && got > 0) {
                    int wrc = write_mono_wav16(out_wav_path, pcm, got, 44100);
                    printf("[DSCL-SONG] Wrote WAV -> %ls (rc=%d)\n", out_wav_path, wrc);
                }
                free(pcm);
            }
        }
    }
    fclose(efp);
    wf_dtor(wfile);
    mb_dtor(mbuf);
    free(wfile);
    free(mbuf);

    int close_rc = close_syn(rts);
    printf("[DSCL-SONG] CloseSynthesizer() -> %d\n", close_rc);
    dtor(rts);
    free(rts);
    FreeLibrary(dscl);
    return (open_ok && dbm_rc == 0 && synth_ok && peak > 500) ? 0 : 1;
}

static int test_g2p_corpus(const wchar_t *runtime_dir, const wchar_t *corpus_path) {
    SetDllDirectoryW(runtime_dir);
    wchar_t dll_path[MAX_PATH];
    _snwprintf(dll_path, MAX_PATH, L"%ls\\g2pa3_JPN.dll", runtime_dir);

    HMODULE mod = LoadLibraryW(dll_path);
    if (!mod) {
        fprintf(stderr, "[FAIL] LoadLibraryW(%ls) failed: win32=%lu\n",
                dll_path, (unsigned long)GetLastError());
        return 1;
    }

    G2paCreateFn create_fn = (G2paCreateFn)(uintptr_t)GetProcAddress(mod, "g2paCreate");
    G2paDeleteFn del_fn = (G2paDeleteFn)(uintptr_t)GetProcAddress(mod, "g2paDelete");
    G2paInitFn init_fn = (G2paInitFn)(uintptr_t)GetProcAddress(mod, "g2paInit");
    G2paPutFn put_fn = (G2paPutFn)(uintptr_t)GetProcAddress(mod, "g2paPut");
    G2paGetFn get_fn = (G2paGetFn)(uintptr_t)GetProcAddress(mod, "g2paGet");
    if (!create_fn || !del_fn || !init_fn || !put_fn || !get_fn) {
        fprintf(stderr, "[FAIL] Missing g2pa3_JPN.dll exports\n");
        FreeLibrary(mod);
        return 1;
    }

    int h = create_fn(0);
    if (h < 0) {
        fprintf(stderr, "[FAIL] g2paCreate(0) -> %d\n", h);
        FreeLibrary(mod);
        return 1;
    }

    FILE *fp = _wfopen(corpus_path, L"rb");
    if (!fp) {
        fprintf(stderr, "[FAIL] Cannot open corpus file %ls\n", corpus_path);
        del_fn(h);
        FreeLibrary(mod);
        return 1;
    }

    char line[256];
    while (fgets(line, sizeof(line), fp)) {
        size_t len = strlen(line);
        while (len > 0 && (line[len - 1] == '\n' || line[len - 1] == '\r')) {
            line[--len] = '\0';
        }
        if (len == 0) continue;

        G2paInput inp;
        memset(&inp, 0, sizeof(inp));
        MultiByteToWideChar(CP_UTF8, 0, line, -1, inp.lyric, 31);

        init_fn(h);
        put_fn(h, &inp);
        put_fn(h, NULL);

        G2paOutput out;
        memset(&out, 0, sizeof(out));
        int rc = get_fn(h, &out);
        if (rc == 0 && out.count > 0) {
            printf("%s\t", line);
            for (uint32_t i = 0; i < out.count && i < 32; ++i) {
                char ph_utf8[128] = {0};
                WideCharToMultiByte(CP_UTF8, 0, out.phonemes[i], -1, ph_utf8, sizeof(ph_utf8) - 1, NULL, NULL);
                if (i > 0) printf(" ");
                printf("%s", ph_utf8);
            }
            printf("\n");
        } else {
            printf("%s\t<ERR:%d>\n", line, rc);
        }
    }

    fclose(fp);
    del_fn(h);
    FreeLibrary(mod);
    return 0;
}

int wmain(int argc, wchar_t **argv) {
    SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);

    if (argc < 2) {
        fprintf(stderr, "Usage:\n  oracle_probe.exe <Vocaloid3FE-dir>\n  oracle_probe.exe --test-g2p <Vocaloid3FE-dir> <utf8-corpus.txt>\n  oracle_probe.exe --test-dse <path-to-DSE3.dll> [voicebank-dir] [out.wav]\n  oracle_probe.exe --test-dscl <Vocaloid3FE-dir> <path-to-DSE3.dll> [voicebank-dir] [out.wav]\n");
        return 2;
    }

    if (argc >= 4 && wcscmp(argv[1], L"--test-g2p") == 0) {
        int res = test_g2p_corpus(argv[2], argv[3]);
        fflush(stdout);
        return res;
    }

    if (argc >= 7 && wcscmp(argv[1], L"--test-dscl-song") == 0) {
        char voice_mb[MAX_PATH];
        WideCharToMultiByte(CP_ACP, 0, argv[4], -1, voice_mb, MAX_PATH, NULL, NULL);
        int res = test_dscl_song(argv[2], argv[3], voice_mb, argv[5], argv[6]);
        fflush(stdout);
        return res;
    }

    if (argc >= 4 && wcscmp(argv[1], L"--test-dscl") == 0) {
        char voice_mb[MAX_PATH];
        const char *voice_ptr = NULL;
        if (argc >= 5) {
            WideCharToMultiByte(CP_ACP, 0, argv[4], -1, voice_mb, MAX_PATH, NULL, NULL);
            voice_ptr = voice_mb;
        }
        const wchar_t *out_wav = (argc >= 6) ? argv[5] : NULL;
        int res = test_dscl_with_dropin_dse(argv[2], argv[3], voice_ptr, out_wav);
        fflush(stdout);
        return res;
    }

    if (argc >= 3 && wcscmp(argv[1], L"--test-dse") == 0) {
        char voice_mb[MAX_PATH];
        const char *voice_ptr = NULL;
        if (argc >= 4) {
            WideCharToMultiByte(CP_ACP, 0, argv[3], -1, voice_mb, MAX_PATH, NULL, NULL);
            voice_ptr = voice_mb;
        }
        const wchar_t *out_wav = (argc >= 5) ? argv[4] : NULL;
        int res = test_dse_abi(argv[2], voice_ptr, out_wav);
        fflush(stdout);
        return res;
    }

    const wchar_t *runtime_dir = argv[1];
    SetDllDirectoryW(runtime_dir);

    int failures = 0;
    failures += probe_dll(runtime_dir, L"dbm3.dll", "DBM_GetVersionString");
    failures += probe_dll(runtime_dir, L"g2pa3_JPN.dll", "g2paGetVersionString");
    failures += probe_dll(runtime_dir, L"DSE3.dll", "DSEGetVersion");
    fflush(stdout);
    return failures == 0 ? 0 : 1;
}
