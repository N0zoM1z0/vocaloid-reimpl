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

static int build_note_nrpn(DseMidiPacket *buf, uint8_t midi_note, uint8_t vel, uint16_t dur_ms,
                           const char *phonemes) {
    int n = 0;
    n = append_nrpn_14(buf, n, 0x50, 0x01, 0);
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
            n_pkts = build_note_nrpn(pkts, 64, 90, 420, "k a");
        } else if (hop == 82) {
            n_pkts = build_note_nrpn(pkts, 67, 92, 420, "s a");
        } else if (hop == 156) {
            n_pkts = build_note_nrpn(pkts, 69, 96, 480, "4 a");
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

int wmain(int argc, wchar_t **argv) {
    SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);

    if (argc < 2) {
        fprintf(stderr, "Usage:\n  oracle_probe.exe <Vocaloid3FE-dir>\n  oracle_probe.exe --test-dse <path-to-DSE3.dll> [voicebank-dir] [out.wav]\n");
        return 2;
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
