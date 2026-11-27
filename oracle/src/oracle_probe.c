#ifndef UNICODE
#define UNICODE
#endif
#ifndef _UNICODE
#define _UNICODE
#endif

#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <wchar.h>

#if !defined(__i386__)
#error oracle_probe.c must be compiled as 32-bit x86 (i686-w64-mingw32-gcc).
#endif

typedef const char *(__cdecl *G2paGetVersionStringFn)(void);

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

int wmain(int argc, wchar_t **argv) {
    SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);

    if (argc < 2) {
        fprintf(stderr, "Usage: oracle_probe.exe <Vocaloid3FE-dir>\n");
        return 2;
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
