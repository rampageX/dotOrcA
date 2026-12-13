/* Native shell input. Included only by bridge.c; all state belongs to the UI
   thread. Windows copies WM_COPYDATA synchronously; we retain our own buffer
   and admit paths on the next ordinary frame (never inside a window callback). */
#include <shellapi.h>
#define SHELL_MAX_UNITS (512u * 1024u)
#define SHELL_COPY_TAG ((ULONG_PTR)0x4F524341u)
static HANDLE shell_mutex;
static wchar_t shell_property[64];
static wchar_t *shell_pending;
static size_t shell_pending_units;

static void shell_stop(void) {
    free(shell_pending);
    shell_pending = NULL;
    shell_pending_units = 0;
    if (shell_mutex) {
        ReleaseMutex(shell_mutex);
        CloseHandle(shell_mutex);
        shell_mutex = NULL;
    }
}

/* Per portable directory and interactive session, not a machine-wide lock.
   Use the loaded module path rather than the sender's working directory. */
static int shell_names(wchar_t *mutex_name, size_t capacity) {
    wchar_t *path = malloc(32768u * sizeof(wchar_t));
    if (!path) return 0;
    DWORD n = GetModuleFileNameW(NULL, path, 32768);
    if (!n || n >= 32768) { free(path); return 0; }
    wchar_t *last = wcsrchr(path, L'\\');
    if (!last) { free(path); return 0; }
    size_t len = (size_t)(last - path);
    CharUpperBuffW(path, (DWORD)len);
    uint64_t hash = UINT64_C(14695981039346656037);
    for (size_t i = 0; i < len; ++i) {
        hash ^= (uint16_t)path[i];
        hash *= UINT64_C(1099511628211);
    }
    free(path);
    if (swprintf_s(shell_property, 64, L"dotOrcA.ShellInput.%016llX",
                   (unsigned long long)hash) < 0) return 0;
    return swprintf_s(mutex_name, capacity, L"Local\\%ls", shell_property) >= 0;
}

/* Each argument is an independent Windows path; never split or unquote it
   again. Resolve relative paths in the launching process before forwarding. */
static wchar_t *shell_pack(int argc, wchar_t **argv, int first, size_t *units) {
    wchar_t *out = calloc(2, sizeof(wchar_t));
    if (!out) return NULL;
    size_t used = 0;
    for (int i = first; i < argc; ++i) {
        if (!argv[i][0]) { free(out); return NULL; }
        DWORD need = GetFullPathNameW(argv[i], 0, NULL, NULL);
        if (!need || need > 32768 || used + need + 1 > SHELL_MAX_UNITS) {
            free(out); return NULL;
        }
        wchar_t *next = realloc(out, (used + need + 1) * sizeof(wchar_t));
        if (!next) { free(out); return NULL; }
        out = next;
        DWORD got = GetFullPathNameW(argv[i], need, out + used, NULL);
        if (!got || got >= need) { free(out); return NULL; }
        used += (size_t)got + 1;
    }
    out[used] = 0;
    *units = used ? used + 1 : 2;
    return out;
}

/* Validate the whole double-NUL terminated UTF-16 batch before copying it.
   Keep the pending list bounded, and reject malformed/oversized IPC. */
static int shell_append(const wchar_t *data, size_t units) {
    if (!data || units < 2 || units > SHELL_MAX_UNITS ||
        data[units-1] != 0 || data[units-2] != 0) return 0;
    if (units == 2 && data[0] == 0) return 1;
    size_t pos = 0;
    while (pos < units-1) {
        size_t start = pos;
        while (pos < units-1 && data[pos]) ++pos;
        if (pos == start || pos >= units-1 || pos-start >= 32768 ||
            !WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, data+start,
                                 (int)(pos-start), NULL, 0, NULL, NULL)) return 0;
        ++pos;
    }
    size_t add = units-1;
    if (shell_pending_units + add > SHELL_MAX_UNITS) return 0;
    wchar_t *next = realloc(shell_pending, (shell_pending_units + add) * sizeof(wchar_t));
    if (!next) return 0;
    shell_pending = next;
    memcpy(shell_pending + shell_pending_units, data, add * sizeof(wchar_t));
    shell_pending_units += add;
    return 1;
}

static int shell_receive(const COPYDATASTRUCT *copy) {
    if (!copy || copy->dwData != SHELL_COPY_TAG || !copy->lpData ||
        copy->cbData % sizeof(wchar_t)) return 0;
    return shell_append((const wchar_t *)copy->lpData, copy->cbData / sizeof(wchar_t));
}

static void shell_drain(window_state *window) {
    if (!shell_pending_units) return;
    wchar_t *data = shell_pending;
    size_t units = shell_pending_units;
    shell_pending = NULL;
    shell_pending_units = 0;
    for (size_t i = 0; i < units;) {
        size_t n = wcslen(data+i);
        int bytes = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, data+i,
                                        (int)n, NULL, 0, NULL, NULL);
        char *utf8 = bytes > 0 ? malloc((size_t)bytes) : NULL;
        if (!utf8 || WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, data+i,
                (int)n, utf8, bytes, NULL, NULL) != bytes ||
                orca_add_path(utf8, (size_t)bytes) < 0) window->callback_error = 1;
        free(utf8);
        i += n+1;
    }
    free(data);
}

static BOOL CALLBACK shell_find(HWND hwnd, LPARAM arg) {
    if (!GetPropW(hwnd, shell_property)) return TRUE;
    *(HWND *)arg = hwnd;
    return FALSE;
}

/* Returns 1 to run the primary, 0 if forwarded, -1 on an explicit failure.
   Wait only for startup/shutdown races, never start a second queue while
   another process owns the mutex. No blocking waits in the receiving UI. */
static int shell_start(int first) {
    int argc = 0;
    wchar_t **argv = CommandLineToArgvW(GetCommandLineW(), &argc);
    size_t units = 0;
    wchar_t *data = argv ? shell_pack(argc, argv, first, &units) : NULL;
    if (argv) LocalFree(argv);
    if (!data) return -1;
    wchar_t name[80];
    if (!shell_names(name, 80)) { free(data); return -1; }
    HANDLE mutex = CreateMutexW(NULL, FALSE, name);
    if (!mutex) { free(data); return -1; }
    int result = -1;
    ULONGLONG start = GetTickCount64();
    do {
        DWORD wait = WaitForSingleObject(mutex, 0);
        if (wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED) {
            shell_mutex = mutex;
            if (shell_append(data, units)) result = 1;
            else shell_stop();
            mutex = NULL;
            break;
        }
        if (wait != WAIT_TIMEOUT) break;
        HWND hwnd = NULL;
        EnumWindows(shell_find, (LPARAM)&hwnd);
        if (hwnd) {
            DWORD pid = 0;
            GetWindowThreadProcessId(hwnd, &pid);
            if (pid) AllowSetForegroundWindow(pid);
            COPYDATASTRUCT copy = { SHELL_COPY_TAG, (DWORD)(units*sizeof(wchar_t)), data };
            DWORD_PTR accepted = 0;
            if (SendMessageTimeoutW(hwnd, WM_COPYDATA, 0, (LPARAM)&copy,
                   SMTO_BLOCK | SMTO_ABORTIFHUNG, 5000, &accepted) && accepted == 1) {
                result = 0; break;
            }
            /* If the receiver is shutting down, retry discovery; otherwise
               fail visibly rather than pretending the batch was delivered. */
            if (IsWindow(hwnd) && GetPropW(hwnd, shell_property)) break;
        }
        Sleep(50);
    } while (GetTickCount64()-start < 10000);
    if (mutex) CloseHandle(mutex);
    free(data);
    return result;
}

static int shell_mark(HWND hwnd) {
    return SetPropW(hwnd, shell_property, (HANDLE)(uintptr_t)1) != 0;
}

static void shell_error(void) {
    const int zh = PRIMARYLANGID(GetUserDefaultUILanguage()) == LANG_CHINESE;
    MessageBoxW(NULL, zh ? L"无法导入文件或联系已运行的 dotOrcA。请检查程序是否响应后重试。"
                        : L"Could not import files or reach the running dotOrcA. Check that it is responding and try again.",
                L"dotOrcA", MB_OK | MB_ICONERROR);
}

/* Launch the actual GUI EXE again with Unicode arguments. The child must
   forward to our window and terminate; a second GUI would time out. */
static int shell_test_child(HWND hwnd) {
    wchar_t exe[32768];
    DWORD len = GetModuleFileNameW(NULL, exe, 32768);
    if (!len || len >= 32768) return 0;
    wchar_t *cmd = malloc(65536u * sizeof(wchar_t));
    if (!cmd) return 0;
    int n = swprintf_s(cmd, 65536,
        L"\"%ls\" \"C:\\Test & ( ) ^ %% !\\转发 鹅腿 & (黑洞) ^ %% !.avi\" \"C:\\Test\\-forward \xD83C" L"\xDFAC.mp4\"", exe);
    STARTUPINFOW si = {0}; si.cb = sizeof(si);
    PROCESS_INFORMATION pi = {0};
    BOOL ok = n > 0 && CreateProcessW(exe, cmd, NULL, NULL, FALSE, 0, NULL, NULL, &si, &pi);
    free(cmd);
    if (!ok) return 0;
    CloseHandle(pi.hThread);
    ULONGLONG start = GetTickCount64();
    DWORD wait;
    do {
        MSG msg;
        while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE)) {
            TranslateMessage(&msg); DispatchMessageW(&msg);
        }
        wait = WaitForSingleObject(pi.hProcess, 10);
    } while (wait == WAIT_TIMEOUT && GetTickCount64()-start < 15000);
    DWORD code = 1;
    if (wait == WAIT_OBJECT_0) GetExitCodeProcess(pi.hProcess, &code);
    else { TerminateProcess(pi.hProcess, 1); WaitForSingleObject(pi.hProcess, 1000); }
    CloseHandle(pi.hProcess);
    return code == 0 && IsWindow(hwnd);
}
