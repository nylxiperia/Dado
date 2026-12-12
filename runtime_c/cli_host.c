/* ============================================================================
 * cli_host.c — Internal C99 Host Bridge for Pure-Dado CLI & Interpreter
 * ============================================================================
 * Strict ISO C99, zero third-party dependencies, Win32 + POSIX dual support.
 * Compiles cleanly under:
 *   clang -std=c99 -O2 -Wall -Wextra -Werror -c cli_host.c
 *
 * All exported symbols use the `dcli_*` prefix (compliant with SPEC EXT003)
 * and strictly obey the `dado_extern.h` ownership contract:
 *   - Incoming `DadoVal` arguments are BORROWED (never released here).
 *   - Returned `DadoVal` values are OWNED (transferred to Dado caller).
 * ============================================================================ */

#ifndef _CRT_SECURE_NO_WARNINGS
#define _CRT_SECURE_NO_WARNINGS
#endif

#if defined(__APPLE__) && !defined(_DARWIN_C_SOURCE)
#define _DARWIN_C_SOURCE
#endif
#if !defined(_WIN32) && !defined(_XOPEN_SOURCE)
#define _XOPEN_SOURCE 700
#endif
#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif

#include "dado_extern.h"

#include <errno.h>
#include <limits.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#if !defined(_WIN32_WINNT) || _WIN32_WINNT < 0x0600
#undef _WIN32_WINNT
#define _WIN32_WINNT 0x0600
#endif
#include <fcntl.h>
#include <io.h>
#include <windows.h>
#else
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#endif

/* Exported by runtime_c/parts/07_cli_extern.h under DADO_ENABLE_EXTERN */
extern bool dado_ext_is_err(DadoVal v);

/* Embedded runtime headers (linked from generated embedded_rt.c) */
extern const unsigned char dcli_emb_rt_h_data[];
extern const size_t        dcli_emb_rt_h_len;
extern const unsigned char dcli_emb_extern_h_data[];
extern const size_t        dcli_emb_extern_h_len;

/* Public `dcli_*` prototypes */
DadoVal dcli_read_stdin(void);
DadoVal dcli_write_stdout(DadoVal text);
DadoVal dcli_write_stderr(DadoVal text);
DadoVal dcli_realpath(DadoVal path);
DadoVal dcli_temp_dir(void);
DadoVal dcli_pch_cache_dir(void);
DadoVal dcli_pid(void);
DadoVal dcli_atomic_write(DadoVal path, DadoVal data, DadoVal executable);
DadoVal dcli_hard_link(DadoVal src, DadoVal dst);
DadoVal dcli_embedded_rt_h(void);
DadoVal dcli_embedded_extern_h(void);
DadoVal dcli_type_tag(DadoVal v);
DadoVal dcli_sidecar_open(DadoVal bin, DadoVal args, DadoVal cwd);
DadoVal dcli_sidecar_rpc(DadoVal h, DadoVal req_line, DadoVal timeout_ms);
DadoVal dcli_sidecar_close(DadoVal h);
DadoVal dcli_gzip_compress(DadoVal data);
DadoVal dcli_gzip_decompress(DadoVal data, DadoVal max_bytes);
DadoVal dcli_exec_batch(DadoVal jobs, DadoVal max_parallel);

/* ============================================================================
 * Internal Utilities (UTF-16 Win32 helpers, dynamic byte buffer, mkdir -p)
 * ============================================================================ */

typedef struct DcliBuf {
    uint8_t* data;
    size_t len;
    size_t cap;
} DcliBuf;

static void dcli_buf_init(DcliBuf* b) {
    b->data = NULL;
    b->len = 0u;
    b->cap = 0u;
}

static void dcli_buf_free(DcliBuf* b) {
    free(b->data);
    b->data = NULL;
    b->len = 0u;
    b->cap = 0u;
}

static bool dcli_buf_reserve(DcliBuf* b, size_t extra) {
    if (extra > SIZE_MAX - b->len) return false;
    size_t need = b->len + extra;
    if (need <= b->cap) return true;
    size_t ncap = b->cap ? b->cap : 256u;
    while (ncap < need) {
        if (ncap > SIZE_MAX / 2u) {
            ncap = need;
            break;
        }
        ncap *= 2u;
    }
    uint8_t* nd = (uint8_t*)realloc(b->data, ncap);
    if (!nd) return false;
    b->data = nd;
    b->cap = ncap;
    return true;
}

static bool dcli_buf_push_bytes(DcliBuf* b, const void* src, size_t n) {
    if (n == 0u) return true;
    if (!dcli_buf_reserve(b, n)) return false;
    memcpy(b->data + b->len, src, n);
    b->len += n;
    return true;
}

static bool dcli_buf_push_byte(DcliBuf* b, uint8_t c) {
    if (b->len + 1u > b->cap) {
        if (!dcli_buf_reserve(b, 1u)) return false;
    }
    b->data[b->len++] = c;
    return true;
}

#ifdef _WIN32
static wchar_t* dcli_utf8_to_wide(const char* s, size_t len) {
    if (!s) return NULL;
    if (len == 0u) {
        wchar_t* w = (wchar_t*)malloc(sizeof(wchar_t));
        if (w) w[0] = L'\0';
        return w;
    }
    if (len > (size_t)INT_MAX) return NULL;
    int need = MultiByteToWideChar(CP_UTF8, 0, s, (int)len, NULL, 0);
    if (need <= 0) return NULL;
    wchar_t* w = (wchar_t*)malloc(((size_t)need + 1u) * sizeof(wchar_t));
    if (!w) return NULL;
    int written = MultiByteToWideChar(CP_UTF8, 0, s, (int)len, w, need);
    if (written <= 0) {
        free(w);
        return NULL;
    }
    w[written] = L'\0';
    return w;
}

static char* dcli_wide_to_utf8(const wchar_t* w, size_t* out_len) {
    if (!w) return NULL;
    int need = WideCharToMultiByte(CP_UTF8, 0, w, -1, NULL, 0, NULL, NULL);
    if (need <= 0) return NULL;
    char* s = (char*)malloc((size_t)need);
    if (!s) return NULL;
    int written = WideCharToMultiByte(CP_UTF8, 0, w, -1, s, need, NULL, NULL);
    if (written <= 0) {
        free(s);
        return NULL;
    }
    if (out_len) *out_len = (size_t)(written - 1);
    return s;
}

static void dcli_win_mkdir_p(const wchar_t* path) {
    if (!path || !path[0]) return;
    size_t n = wcslen(path);
    wchar_t* tmp = (wchar_t*)malloc((n + 1u) * sizeof(wchar_t));
    if (!tmp) return;
    memcpy(tmp, path, (n + 1u) * sizeof(wchar_t));
    for (size_t i = 0; i < n; i++) {
        if (tmp[i] == L'/' || tmp[i] == L'\\') {
            if (i == 0u || (i == 2u && tmp[1] == L':')) continue;
            wchar_t saved = tmp[i];
            tmp[i] = L'\0';
            (void)CreateDirectoryW(tmp, NULL);
            tmp[i] = saved;
        }
    }
    (void)CreateDirectoryW(tmp, NULL);
    free(tmp);
}
#else
static bool dcli_posix_mkdir_p_mode(const char* path, mode_t mode) {
    if (!path || !path[0]) return false;
    size_t n = strlen(path);
    char* tmp = (char*)malloc(n + 1u);
    if (!tmp) return false;
    memcpy(tmp, path, n + 1u);
    for (size_t i = 1u; i < n; i++) {
        if (tmp[i] == '/') {
            tmp[i] = '\0';
            if (mkdir(tmp, mode) != 0 && errno != EEXIST) {
                free(tmp);
                return false;
            }
            tmp[i] = '/';
        }
    }
    if (mkdir(tmp, mode) != 0 && errno != EEXIST) {
        free(tmp);
        return false;
    }
    free(tmp);
    return true;
}

static uint64_t dcli_monotonic_ms(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return 0ULL;
    return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000L);
}
#endif

static uint64_t dcli_next_seq(void) {
    static uint64_t seq = 0ULL;
    return ++seq;
}

/* ============================================================================
 * 1. Standard I/O: dcli_read_stdin / dcli_write_stdout / dcli_write_stderr
 * ============================================================================ */

DadoVal dcli_read_stdin(void) {
    DcliBuf b;
    dcli_buf_init(&b);
    uint8_t chunk[8192];
    for (;;) {
        size_t n = fread(chunk, 1u, sizeof(chunk), stdin);
        if (n > 0u) {
            if (!dcli_buf_push_bytes(&b, chunk, n)) {
                dcli_buf_free(&b);
                return dado_ext_hard_err("VM_OOM", "out of memory reading stdin");
            }
        }
        if (n < sizeof(chunk)) {
            if (ferror(stdin)) {
                dcli_buf_free(&b);
                return dado_ext_err("IO_ERR", "failed to read stdin");
            }
            break;
        }
    }
    DadoVal out = dado_ext_str(b.data ? (const char*)b.data : "", b.len);
    dcli_buf_free(&b);
    return dado_ext_ok(out);
}

DadoVal dcli_write_stdout(DadoVal text) {
    if (!dado_ext_is_str(text)) return dado_ext_bool(false);
    size_t len = 0u;
    const char* s = dado_ext_as_str(text, &len);
    bool ok = true;
    if (len > 0u && s) {
        ok = (fwrite(s, 1u, len, stdout) == len);
    }
    if (fflush(stdout) != 0) ok = false;
    return dado_ext_bool(ok);
}

DadoVal dcli_write_stderr(DadoVal text) {
    if (!dado_ext_is_str(text)) return dado_ext_bool(false);
    size_t len = 0u;
    const char* s = dado_ext_as_str(text, &len);
    bool ok = true;
    if (len > 0u && s) {
        ok = (fwrite(s, 1u, len, stderr) == len);
    }
    if (fflush(stderr) != 0) ok = false;
    return dado_ext_bool(ok);
}

/* ============================================================================
 * 2. Paths, Temp/PCH Cache Dirs & PID
 * ============================================================================ */

DadoVal dcli_realpath(DadoVal path) {
    if (!dado_ext_is_str(path)) {
        return dado_ext_err("ARG_ERR", "dcli_realpath expects str");
    }
    size_t plen = 0u;
    const char* ps = dado_ext_as_str(path, &plen);
    if (!ps || plen == 0u) {
        return dado_ext_err("IO_ERR", "empty path");
    }
#ifdef _WIN32
    wchar_t* wpath = dcli_utf8_to_wide(ps, plen);
    if (!wpath) return dado_ext_err("IO_ERR", "invalid UTF-8 path");
    HANDLE h = CreateFileW(
        wpath,
        0,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        NULL,
        OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS,
        NULL
    );
    free(wpath);
    if (h == INVALID_HANDLE_VALUE) {
        char ebuf[128];
        snprintf(ebuf, sizeof(ebuf), "realpath failed (win32 err %lu)", (unsigned long)GetLastError());
        return dado_ext_err("IO_ERR", ebuf);
    }
    DWORD need = GetFinalPathNameByHandleW(h, NULL, 0, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS);
    if (need == 0u) {
        DWORD err = GetLastError();
        CloseHandle(h);
        char ebuf[128];
        snprintf(ebuf, sizeof(ebuf), "GetFinalPathNameByHandleW failed (err %lu)", (unsigned long)err);
        return dado_ext_err("IO_ERR", ebuf);
    }
    wchar_t* wres = (wchar_t*)malloc(((size_t)need + 2u) * sizeof(wchar_t));
    if (!wres) {
        CloseHandle(h);
        return dado_ext_hard_err("VM_OOM", "out of memory");
    }
    DWORD got = GetFinalPathNameByHandleW(h, wres, need + 1u, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS);
    CloseHandle(h);
    if (got == 0u || got > need) {
        free(wres);
        return dado_ext_err("IO_ERR", "GetFinalPathNameByHandleW failed");
    }
    wres[got] = L'\0';
    size_t u8_len = 0u;
    char* u8 = dcli_wide_to_utf8(wres, &u8_len);
    free(wres);
    if (!u8) return dado_ext_err("IO_ERR", "UTF-16 to UTF-8 conversion failed");
    DadoVal out = dado_ext_none();
    if (u8_len >= 8u && memcmp(u8, "\\\\?\\UNC\\", 8u) == 0) {
        char* unc = (char*)malloc(u8_len - 5u);
        if (!unc) {
            free(u8);
            return dado_ext_hard_err("VM_OOM", "out of memory");
        }
        unc[0] = '\\';
        unc[1] = '\\';
        memcpy(unc + 2u, u8 + 8u, u8_len - 8u);
        out = dado_ext_str(unc, u8_len - 6u);
        free(unc);
    } else if (u8_len >= 6u && memcmp(u8, "\\\\?\\", 4u) == 0 && u8[5] == ':') {
        out = dado_ext_str(u8 + 4u, u8_len - 4u);
    } else {
        out = dado_ext_str(u8, u8_len);
    }
    free(u8);
    return dado_ext_ok(out);
#else
    char* resolved = realpath(ps, NULL);
    if (!resolved) {
        return dado_ext_err("IO_ERR", strerror(errno));
    }
    DadoVal out = dado_ext_cstr(resolved);
    free(resolved);
    return dado_ext_ok(out);
#endif
}

static void dcli_trim_trailing_seps(char* s, size_t* len_io) {
    size_t len = *len_io;
    while (len > 1u && (s[len - 1u] == '/' || s[len - 1u] == '\\')) {
#ifdef _WIN32
        if (len == 3u && s[1] == ':') break;
#endif
        len--;
    }
    s[len] = '\0';
    *len_io = len;
}

DadoVal dcli_temp_dir(void) {
#ifdef _WIN32
    const wchar_t* wenv = _wgetenv(L"TEMP");
    if (!wenv || !wenv[0]) wenv = _wgetenv(L"TMP");
    wchar_t wbuf[MAX_PATH + 4];
    if (!wenv || !wenv[0]) {
        DWORD n = GetTempPathW((DWORD)(sizeof(wbuf) / sizeof(wbuf[0])), wbuf);
        if (n > 0u && n < (DWORD)(sizeof(wbuf) / sizeof(wbuf[0]))) {
            wenv = wbuf;
        }
    }
    if (!wenv || !wenv[0]) return dado_ext_cstr(".");
    size_t len = 0u;
    char* u8 = dcli_wide_to_utf8(wenv, &len);
    if (!u8) return dado_ext_cstr(".");
    dcli_trim_trailing_seps(u8, &len);
    DadoVal out = dado_ext_str(u8, len);
    free(u8);
    return out;
#else
    const char* env = getenv("TMPDIR");
    const char* base = (env && env[0]) ? env : "/tmp";
    size_t len = strlen(base);
    char* copy = (char*)malloc(len + 1u);
    if (!copy) return dado_ext_cstr("/tmp");
    memcpy(copy, base, len + 1u);
    dcli_trim_trailing_seps(copy, &len);
    DadoVal out = dado_ext_str(copy, len);
    free(copy);
    return out;
#endif
}

DadoVal dcli_pch_cache_dir(void) {
#ifdef _WIN32
    const wchar_t* base = _wgetenv(L"LOCALAPPDATA");
    if (!base || !base[0]) base = _wgetenv(L"TEMP");
    if (!base || !base[0]) base = _wgetenv(L"TMP");
    wchar_t wtmp[MAX_PATH + 4];
    if (!base || !base[0]) {
        DWORD n = GetTempPathW((DWORD)(sizeof(wtmp) / sizeof(wtmp[0])), wtmp);
        base = (n > 0u && n < (DWORD)(sizeof(wtmp) / sizeof(wtmp[0]))) ? wtmp : L".";
    }
    size_t blen = wcslen(base);
    while (blen > 1u && (base[blen - 1u] == L'\\' || base[blen - 1u] == L'/')) {
        if (blen == 3u && base[1] == L':') break;
        blen--;
    }
    const wchar_t* suffix = L"\\dado\\pch";
    size_t slen = wcslen(suffix);
    wchar_t* full = (wchar_t*)malloc((blen + slen + 1u) * sizeof(wchar_t));
    if (!full) return dado_ext_cstr(".");
    memcpy(full, base, blen * sizeof(wchar_t));
    memcpy(full + blen, suffix, (slen + 1u) * sizeof(wchar_t));
    dcli_win_mkdir_p(full);
    size_t u8_len = 0u;
    char* u8 = dcli_wide_to_utf8(full, &u8_len);
    free(full);
    if (!u8) return dado_ext_cstr(".");
    DadoVal out = dado_ext_str(u8, u8_len);
    free(u8);
    return out;
#else
    char path_buf[4096];
    const char* xdg = getenv("XDG_CACHE_HOME");
    const char* home = getenv("HOME");
    uid_t uid = getuid();
    if (xdg && xdg[0]) {
        size_t xl = strlen(xdg);
        while (xl > 1u && xdg[xl - 1u] == '/') xl--;
        snprintf(path_buf, sizeof(path_buf), "%.*s/dado/pch", (int)xl, xdg);
        (void)dcli_posix_mkdir_p_mode(path_buf, 0700);
        struct stat st;
        if (lstat(path_buf, &st) == 0 && S_ISDIR(st.st_mode) && !S_ISLNK(st.st_mode) && st.st_uid == uid) {
            (void)chmod(path_buf, 0700);
            return dado_ext_cstr(path_buf);
        }
    } else if (home && home[0]) {
        size_t hl = strlen(home);
        while (hl > 1u && home[hl - 1u] == '/') hl--;
        snprintf(path_buf, sizeof(path_buf), "%.*s/.cache/dado/pch", (int)hl, home);
        (void)dcli_posix_mkdir_p_mode(path_buf, 0700);
        struct stat st;
        if (lstat(path_buf, &st) == 0 && S_ISDIR(st.st_mode) && !S_ISLNK(st.st_mode) && st.st_uid == uid) {
            (void)chmod(path_buf, 0700);
            return dado_ext_cstr(path_buf);
        }
    }
    /* Anti-poisoning fallback: atomic unpredictable 0700 directory in /tmp */
    char tmpl[] = "/tmp/dado_pch_cache_XXXXXX";
    char* created = mkdtemp(tmpl);
    if (created) {
        return dado_ext_cstr(created);
    }
    return dado_ext_cstr(".");
#endif
}

DadoVal dcli_pid(void) {
#ifdef _WIN32
    return dado_ext_int((int64_t)GetCurrentProcessId());
#else
    return dado_ext_int((int64_t)getpid());
#endif
}

/* ============================================================================
 * 3. Atomic Write & Hard Link
 * ============================================================================ */

DadoVal dcli_atomic_write(DadoVal path, DadoVal data, DadoVal executable) {
    if (!dado_ext_is_str(path) || !dado_ext_is_bytes(data) || !dado_ext_is_bool(executable)) {
        return dado_ext_err("ARG_ERR", "dcli_atomic_write expects (str, bytes, bool)");
    }
    size_t plen = 0u;
    const char* ps = dado_ext_as_str(path, &plen);
    if (!ps || plen == 0u) return dado_ext_err("IO_ERR", "empty target path");
    size_t dlen = 0u;
    const uint8_t* dp = dado_ext_as_bytes(data, &dlen);
    bool exec_flag = dado_ext_as_bool(executable);

#ifdef _WIN32
    (void)exec_flag;
    wchar_t* wdst = dcli_utf8_to_wide(ps, plen);
    if (!wdst) return dado_ext_err("IO_ERR", "invalid UTF-8 path");
    size_t wlen = wcslen(wdst);
    wchar_t* wtmp = (wchar_t*)malloc((wlen + 64u) * sizeof(wchar_t));
    if (!wtmp) {
        free(wdst);
        return dado_ext_hard_err("VM_OOM", "out of memory");
    }
    HANDLE fh = INVALID_HANDLE_VALUE;
    DWORD pid = GetCurrentProcessId();
    for (int attempt = 0; attempt < 64; attempt++) {
        uint64_t seq = dcli_next_seq();
        swprintf(wtmp, wlen + 64u, L"%ls.dado_tmp.%lu.%llu",
                 wdst, (unsigned long)pid, (unsigned long long)seq);
        fh = CreateFileW(wtmp, GENERIC_WRITE, 0, NULL, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
        if (fh != INVALID_HANDLE_VALUE) break;
        if (GetLastError() != ERROR_FILE_EXISTS) break;
    }
    if (fh == INVALID_HANDLE_VALUE) {
        DWORD err = GetLastError();
        free(wtmp);
        free(wdst);
        char ebuf[128];
        snprintf(ebuf, sizeof(ebuf), "failed to create temp file (err %lu)", (unsigned long)err);
        return dado_ext_err("IO_ERR", ebuf);
    }
    size_t off = 0u;
    bool write_ok = true;
    while (off < dlen) {
        size_t rem = dlen - off;
        DWORD chunk = rem > 0x10000000u ? 0x10000000u : (DWORD)rem;
        DWORD written = 0u;
        if (!WriteFile(fh, dp + off, chunk, &written, NULL) || written == 0u) {
            write_ok = false;
            break;
        }
        off += (size_t)written;
    }
    if (write_ok) (void)FlushFileBuffers(fh);
    CloseHandle(fh);
    if (!write_ok) {
        DeleteFileW(wtmp);
        free(wtmp);
        free(wdst);
        return dado_ext_err("IO_ERR", "failed to write temp file");
    }
    BOOL moved = MoveFileExW(wtmp, wdst, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH);
    if (!moved) {
        moved = MoveFileExW(wtmp, wdst, MOVEFILE_REPLACE_EXISTING);
    }
    if (!moved) {
        DWORD err = GetLastError();
        DeleteFileW(wtmp);
        free(wtmp);
        free(wdst);
        char ebuf[128];
        snprintf(ebuf, sizeof(ebuf), "atomic replace failed (err %lu)", (unsigned long)err);
        return dado_ext_err("IO_ERR", ebuf);
    }
    free(wtmp);
    free(wdst);
    return dado_ext_ok(dado_ext_bool(true));
#else
    char* tmp = (char*)malloc(plen + 64u);
    if (!tmp) return dado_ext_hard_err("VM_OOM", "out of memory");
    int fd = -1;
    pid_t pid = getpid();
    mode_t mode = exec_flag ? 0755 : 0644;
    for (int attempt = 0; attempt < 64; attempt++) {
        uint64_t seq = dcli_next_seq();
        snprintf(tmp, plen + 64u, "%.*s.dado_tmp.%lu.%llu",
                 (int)plen, ps, (unsigned long)pid, (unsigned long long)seq);
        fd = open(tmp, O_WRONLY | O_CREAT | O_EXCL, mode);
        if (fd >= 0) break;
        if (errno != EEXIST) break;
    }
    if (fd < 0) {
        int e = errno;
        free(tmp);
        return dado_ext_err("IO_ERR", strerror(e));
    }
    size_t off = 0u;
    bool write_ok = true;
    while (off < dlen) {
        ssize_t n = write(fd, dp + off, dlen - off);
        if (n < 0) {
            if (errno == EINTR) continue;
            write_ok = false;
            break;
        }
        if (n == 0) {
            write_ok = false;
            break;
        }
        off += (size_t)n;
    }
    if (write_ok && exec_flag) {
        if (fchmod(fd, 0755) != 0) write_ok = false;
    }
    if (write_ok && fsync(fd) != 0) {
        write_ok = false;
    }
    if (close(fd) != 0) write_ok = false;
    if (!write_ok) {
        int e = errno;
        unlink(tmp);
        free(tmp);
        return dado_ext_err("IO_ERR", strerror(e));
    }
    if (rename(tmp, ps) != 0) {
        int e = errno;
        unlink(tmp);
        free(tmp);
        return dado_ext_err("IO_ERR", strerror(e));
    }
    free(tmp);
    return dado_ext_ok(dado_ext_bool(true));
#endif
}

DadoVal dcli_hard_link(DadoVal src, DadoVal dst) {
    if (!dado_ext_is_str(src) || !dado_ext_is_str(dst)) {
        return dado_ext_err("ARG_ERR", "dcli_hard_link expects (str, str)");
    }
    size_t slen = 0u, dlen = 0u;
    const char* ss = dado_ext_as_str(src, &slen);
    const char* ds = dado_ext_as_str(dst, &dlen);
    if (!ss || slen == 0u || !ds || dlen == 0u) {
        return dado_ext_err("IO_ERR", "empty path for hard link");
    }
#ifdef _WIN32
    wchar_t* wsrc = dcli_utf8_to_wide(ss, slen);
    wchar_t* wdst = dcli_utf8_to_wide(ds, dlen);
    if (!wsrc || !wdst) {
        free(wsrc);
        free(wdst);
        return dado_ext_err("IO_ERR", "invalid UTF-8 path");
    }
    BOOL ok = CreateHardLinkW(wdst, wsrc, NULL);
    DWORD err = ok ? 0u : GetLastError();
    free(wsrc);
    free(wdst);
    if (ok) return dado_ext_ok(dado_ext_bool(true));
    if (err == ERROR_ALREADY_EXISTS || err == ERROR_FILE_EXISTS) {
        return dado_ext_ok(dado_ext_bool(false));
    }
    char ebuf[128];
    snprintf(ebuf, sizeof(ebuf), "CreateHardLinkW failed (err %lu)", (unsigned long)err);
    return dado_ext_err("IO_ERR", ebuf);
#else
    if (link(ss, ds) == 0) {
        return dado_ext_ok(dado_ext_bool(true));
    }
    if (errno == EEXIST) {
        return dado_ext_ok(dado_ext_bool(false));
    }
    return dado_ext_err("IO_ERR", strerror(errno));
#endif
}

/* ============================================================================
 * 4. Embedded Runtime Headers & O(1) Dynamic Type Tag
 * ============================================================================ */

DadoVal dcli_embedded_rt_h(void) {
    return dado_ext_str((const char*)dcli_emb_rt_h_data, dcli_emb_rt_h_len);
}

DadoVal dcli_embedded_extern_h(void) {
    return dado_ext_str((const char*)dcli_emb_extern_h_data, dcli_emb_extern_h_len);
}

DadoVal dcli_type_tag(DadoVal v) {
    if (dado_ext_is_none(v))  return dado_ext_cstr("none");
    if (dado_ext_is_bool(v))  return dado_ext_cstr("bool");
    if (dado_ext_is_int(v))   return dado_ext_cstr("int");
    if (dado_ext_is_float(v)) return dado_ext_cstr("float");
    if (dado_ext_is_str(v))   return dado_ext_cstr("str");
    if (dado_ext_is_bytes(v)) return dado_ext_cstr("bytes");
    if (dado_ext_is_list(v))  return dado_ext_cstr("list");
    if (dado_ext_is_rec(v))   return dado_ext_cstr("record");
    if (dado_ext_is_err(v))   return dado_ext_cstr("err");
    return dado_ext_cstr("other");
}

/* ============================================================================
 * 5. Persistent Stdio JSON-RPC Sidecar (`handle<SidecarProc>`)
 * ============================================================================ */

typedef struct DcliSidecarProc {
#ifdef _WIN32
    HANDLE h_proc;
    HANDLE h_thread;
    HANDLE h_stdin_w;
    HANDLE h_stdout_r;
    HANDLE h_read_ev;
#else
    pid_t pid;
    int stdin_fd;
    int stdout_fd;
#endif
    char* rbuf;
    size_t rlen;
    size_t rcap;
} DcliSidecarProc;

static void dcli_sidecar_dtor(void* ptr) {
    DcliSidecarProc* st = (DcliSidecarProc*)ptr;
    if (!st) return;
#ifdef _WIN32
    if (st->h_stdin_w && st->h_stdin_w != INVALID_HANDLE_VALUE) {
        CloseHandle(st->h_stdin_w);
        st->h_stdin_w = NULL;
    }
    if (st->h_stdout_r && st->h_stdout_r != INVALID_HANDLE_VALUE) {
        CloseHandle(st->h_stdout_r);
        st->h_stdout_r = NULL;
    }
    if (st->h_read_ev) {
        CloseHandle(st->h_read_ev);
        st->h_read_ev = NULL;
    }
    if (st->h_proc) {
        if (WaitForSingleObject(st->h_proc, 50u) == WAIT_TIMEOUT) {
            TerminateProcess(st->h_proc, 1u);
            WaitForSingleObject(st->h_proc, 2000u);
        }
        CloseHandle(st->h_proc);
        st->h_proc = NULL;
    }
    if (st->h_thread) {
        CloseHandle(st->h_thread);
        st->h_thread = NULL;
    }
#else
    if (st->stdin_fd >= 0) {
        close(st->stdin_fd);
        st->stdin_fd = -1;
    }
    if (st->stdout_fd >= 0) {
        close(st->stdout_fd);
        st->stdout_fd = -1;
    }
    if (st->pid > 0) {
        int status = 0;
        pid_t r;
        do {
            r = waitpid(st->pid, &status, WNOHANG);
        } while (r < 0 && errno == EINTR);
        if (r == 0) {
            kill(st->pid, SIGTERM);
            for (int i = 0; i < 10; i++) {
                do {
                    r = waitpid(st->pid, &status, WNOHANG);
                } while (r < 0 && errno == EINTR);
                if (r != 0) break;
                struct timespec ts;
                ts.tv_sec = 0;
                ts.tv_nsec = 5000000L; /* 5 ms */
                nanosleep(&ts, NULL);
            }
            if (r == 0) {
                kill(st->pid, SIGKILL);
                do {
                    r = waitpid(st->pid, &status, 0);
                } while (r < 0 && errno == EINTR);
            }
        }
        st->pid = -1;
    }
#endif
    free(st->rbuf);
    free(st);
}

#define DCLI_SIDECAR_MAX_BUF_BYTES ((size_t)(16u * 1024u * 1024u))

static bool dcli_sidecar_append_rbuf(DcliSidecarProc* st, const char* data, size_t n) {
    if (n == 0u) return true;
    if (n > DCLI_SIDECAR_MAX_BUF_BYTES || st->rlen > DCLI_SIDECAR_MAX_BUF_BYTES - n) return false;
    size_t need = st->rlen + n;
    if (need > st->rcap) {
        size_t ncap = st->rcap ? st->rcap : 4096u;
        while (ncap < need) {
            if (ncap > SIZE_MAX / 2u) { ncap = need; break; }
            ncap *= 2u;
        }
        char* nb = (char*)realloc(st->rbuf, ncap);
        if (!nb) return false;
        st->rbuf = nb;
        st->rcap = ncap;
    }
    memcpy(st->rbuf + st->rlen, data, n);
    st->rlen += n;
    return true;
}

static bool dcli_sidecar_take_line(DcliSidecarProc* st, DadoVal* out_str) {
    if (!st->rbuf || st->rlen == 0u) return false;
    const char* nl = (const char*)memchr(st->rbuf, '\n', st->rlen);
    if (!nl) return false;
    size_t nl_idx = (size_t)(nl - st->rbuf);
    size_t line_len = nl_idx;
    if (line_len > 0u && st->rbuf[line_len - 1u] == '\r') {
        line_len--;
    }
    *out_str = dado_ext_str(st->rbuf, line_len);
    size_t consumed = nl_idx + 1u;
    size_t rem = st->rlen - consumed;
    if (rem > 0u) {
        memmove(st->rbuf, st->rbuf + consumed, rem);
    }
    st->rlen = rem;
    return true;
}

#ifdef _WIN32
static bool dcli_win_append_quoted_arg(DcliBuf* cmd, const char* arg, size_t len) {
    bool need_q = (len == 0u);
    for (size_t i = 0u; i < len && !need_q; i++) {
        if (arg[i] == ' ' || arg[i] == '\t' || arg[i] == '"' || arg[i] == '\n' || arg[i] == '\v') {
            need_q = true;
        }
    }
    if (!need_q) return dcli_buf_push_bytes(cmd, arg, len);
    if (!dcli_buf_push_byte(cmd, '"')) return false;
    size_t bs = 0u;
    for (size_t i = 0u; i < len; i++) {
        if (arg[i] == '\\') {
            bs++;
        } else if (arg[i] == '"') {
            for (size_t k = 0u; k < bs * 2u + 1u; k++) {
                if (!dcli_buf_push_byte(cmd, '\\')) return false;
            }
            if (!dcli_buf_push_byte(cmd, '"')) return false;
            bs = 0u;
        } else {
            for (size_t k = 0u; k < bs; k++) {
                if (!dcli_buf_push_byte(cmd, '\\')) return false;
            }
            if (!dcli_buf_push_byte(cmd, (uint8_t)arg[i])) return false;
            bs = 0u;
        }
    }
    for (size_t k = 0u; k < bs * 2u; k++) {
        if (!dcli_buf_push_byte(cmd, '\\')) return false;
    }
    return dcli_buf_push_byte(cmd, '"');
}
#endif

DadoVal dcli_sidecar_open(DadoVal bin, DadoVal args, DadoVal cwd) {
    if (!dado_ext_is_str(bin) || !dado_ext_is_list(args) ||
        (!dado_ext_is_none(cwd) && !dado_ext_is_str(cwd))) {
        return dado_ext_err("ARG_ERR", "dcli_sidecar_open expects (str, list<str>, str?)");
    }
    size_t bin_len = 0u;
    const char* bin_s = dado_ext_as_str(bin, &bin_len);
    if (!bin_s || bin_len == 0u) return dado_ext_err("ARG_ERR", "empty sidecar bin");

    size_t cwd_len = 0u;
    const char* cwd_s = dado_ext_is_str(cwd) ? dado_ext_as_str(cwd, &cwd_len) : NULL;
    if (cwd_s && cwd_len == 0u) cwd_s = NULL;

    size_t nargs = dado_ext_list_len(args);
    for (size_t i = 0u; i < nargs; i++) {
        if (!dado_ext_is_str(dado_ext_list_get(args, i))) {
            return dado_ext_err("ARG_ERR", "dcli_sidecar_open args must all be str");
        }
    }

#ifdef _WIN32
    DcliBuf cmd;
    dcli_buf_init(&cmd);
    bool ok_cmd = dcli_win_append_quoted_arg(&cmd, bin_s, bin_len);
    for (size_t i = 0u; i < nargs && ok_cmd; i++) {
        size_t alen = 0u;
        const char* as = dado_ext_as_str(dado_ext_list_get(args, i), &alen);
        ok_cmd = dcli_buf_push_byte(&cmd, ' ') && dcli_win_append_quoted_arg(&cmd, as ? as : "", alen);
    }
    if (!ok_cmd || !dcli_buf_push_byte(&cmd, 0u)) {
        dcli_buf_free(&cmd);
        return dado_ext_hard_err("VM_OOM", "out of memory");
    }
    wchar_t* wcmd = dcli_utf8_to_wide((const char*)cmd.data, cmd.len - 1u);
    dcli_buf_free(&cmd);
    wchar_t* wcwd = cwd_s ? dcli_utf8_to_wide(cwd_s, cwd_len) : NULL;
    if (!wcmd || (cwd_s && !wcwd)) {
        free(wcmd);
        free(wcwd);
        return dado_ext_err("SIDECAR_IO", "invalid UTF-8 in sidecar command");
    }

    SECURITY_ATTRIBUTES sa_inh;
    sa_inh.nLength = sizeof(sa_inh);
    sa_inh.lpSecurityDescriptor = NULL;
    sa_inh.bInheritHandle = TRUE;

    HANDLE in_r = NULL, in_w = NULL;
    if (!CreatePipe(&in_r, &in_w, &sa_inh, 0u)) {
        free(wcmd);
        free(wcwd);
        return dado_ext_err("SIDECAR_IO", "failed to create stdin pipe");
    }
    SetHandleInformation(in_w, HANDLE_FLAG_INHERIT, 0u);

    /* Overlapped named pipe for stdout so dcli_sidecar_rpc has exact kernel timeout */
    wchar_t pipe_name[128];
    swprintf(pipe_name, 128u, L"\\\\.\\pipe\\dado_sidecar_%lu_%llu",
             (unsigned long)GetCurrentProcessId(), (unsigned long long)dcli_next_seq());
    HANDLE out_r = CreateNamedPipeW(
        pipe_name,
        PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
        1u,
        65536u,
        65536u,
        0u,
        NULL
    );
    if (out_r == INVALID_HANDLE_VALUE) {
        CloseHandle(in_r);
        CloseHandle(in_w);
        free(wcmd);
        free(wcwd);
        return dado_ext_err("SIDECAR_IO", "failed to create stdout named pipe");
    }
    HANDLE out_w = CreateFileW(
        pipe_name,
        GENERIC_WRITE,
        0u,
        &sa_inh,
        OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL,
        NULL
    );
    if (out_w == INVALID_HANDLE_VALUE) {
        CloseHandle(out_r);
        CloseHandle(in_r);
        CloseHandle(in_w);
        free(wcmd);
        free(wcwd);
        return dado_ext_err("SIDECAR_IO", "failed to connect stdout pipe client end");
    }
    HANDLE err_nul = CreateFileW(
        L"NUL",
        GENERIC_WRITE,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        &sa_inh,
        OPEN_EXISTING,
        0u,
        NULL
    );
    HANDLE read_ev = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (!read_ev) {
        if (err_nul != INVALID_HANDLE_VALUE) CloseHandle(err_nul);
        CloseHandle(out_w);
        CloseHandle(out_r);
        CloseHandle(in_r);
        CloseHandle(in_w);
        free(wcmd);
        free(wcwd);
        return dado_ext_err("SIDECAR_IO", "failed to create read event");
    }

    STARTUPINFOW si;
    ZeroMemory(&si, sizeof(si));
    si.cb = sizeof(si);
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdInput = in_r;
    si.hStdOutput = out_w;
    si.hStdError = (err_nul != INVALID_HANDLE_VALUE) ? err_nul : GetStdHandle(STD_ERROR_HANDLE);

    PROCESS_INFORMATION pi;
    ZeroMemory(&pi, sizeof(pi));
    BOOL ok = CreateProcessW(NULL, wcmd, NULL, NULL, TRUE, 0u, NULL, wcwd, &si, &pi);
    DWORD spawn_err = ok ? 0u : GetLastError();

    CloseHandle(in_r);
    CloseHandle(out_w);
    if (err_nul != INVALID_HANDLE_VALUE) CloseHandle(err_nul);
    free(wcmd);
    free(wcwd);

    if (!ok) {
        CloseHandle(read_ev);
        CloseHandle(out_r);
        CloseHandle(in_w);
        char ebuf[160];
        snprintf(ebuf, sizeof(ebuf), "CreateProcessW failed for '%.*s' (err %lu)",
                 (int)(bin_len > 80u ? 80u : bin_len), bin_s, (unsigned long)spawn_err);
        return dado_ext_err("SIDECAR_SPAWN", ebuf);
    }

    DcliSidecarProc* st = (DcliSidecarProc*)calloc(1u, sizeof(DcliSidecarProc));
    if (!st) {
        TerminateProcess(pi.hProcess, 1u);
        WaitForSingleObject(pi.hProcess, 1000u);
        CloseHandle(pi.hProcess);
        CloseHandle(pi.hThread);
        CloseHandle(read_ev);
        CloseHandle(out_r);
        CloseHandle(in_w);
        return dado_ext_hard_err("VM_OOM", "out of memory");
    }
    st->h_proc = pi.hProcess;
    st->h_thread = pi.hThread;
    st->h_stdin_w = in_w;
    st->h_stdout_r = out_r;
    st->h_read_ev = read_ev;
    return dado_ext_ok(dado_ext_handle_new("SidecarProc", st, dcli_sidecar_dtor));
#else
    int in_p[2] = {-1, -1};
    int out_p[2] = {-1, -1};
    if (pipe(in_p) != 0) {
        return dado_ext_err("SIDECAR_IO", strerror(errno));
    }
    if (pipe(out_p) != 0) {
        close(in_p[0]);
        close(in_p[1]);
        return dado_ext_err("SIDECAR_IO", strerror(errno));
    }
    (void)fcntl(in_p[1], F_SETFD, FD_CLOEXEC);
    (void)fcntl(out_p[0], F_SETFD, FD_CLOEXEC);

    char** argv_c = (char**)malloc((nargs + 2u) * sizeof(char*));
    if (!argv_c) {
        close(in_p[0]); close(in_p[1]); close(out_p[0]); close(out_p[1]);
        return dado_ext_hard_err("VM_OOM", "out of memory");
    }
    argv_c[0] = (char*)bin_s;
    for (size_t i = 0u; i < nargs; i++) {
        size_t alen = 0u;
        const char* as = dado_ext_as_str(dado_ext_list_get(args, i), &alen);
        argv_c[i + 1u] = (char*)(as ? as : "");
    }
    argv_c[nargs + 1u] = NULL;

    pid_t pid = fork();
    if (pid < 0) {
        int e = errno;
        free(argv_c);
        close(in_p[0]); close(in_p[1]); close(out_p[0]); close(out_p[1]);
        return dado_ext_err("SIDECAR_SPAWN", strerror(e));
    }
    if (pid == 0) {
        close(in_p[1]);
        close(out_p[0]);
        if (out_p[1] == STDIN_FILENO) {
            int moved = dup(out_p[1]);
            if (moved >= 0) {
                close(out_p[1]);
                out_p[1] = moved;
            }
        }
        if (in_p[0] != STDIN_FILENO) {
            dup2(in_p[0], STDIN_FILENO);
            close(in_p[0]);
        }
        if (out_p[1] != STDOUT_FILENO) {
            dup2(out_p[1], STDOUT_FILENO);
            close(out_p[1]);
        }
        int devnull = open("/dev/null", O_WRONLY);
        if (devnull >= 0) {
            if (devnull != STDERR_FILENO) {
                dup2(devnull, STDERR_FILENO);
                close(devnull);
            }
        }
        if (cwd_s) {
            if (chdir(cwd_s) != 0) _exit(127);
        }
        execvp(argv_c[0], argv_c);
        _exit(127);
    }
    free(argv_c);
    close(in_p[0]);
    close(out_p[1]);
    int fl_out = fcntl(out_p[0], F_GETFL, 0);
    if (fl_out >= 0) (void)fcntl(out_p[0], F_SETFL, fl_out | O_NONBLOCK);
    int fl_in = fcntl(in_p[1], F_GETFL, 0);
    if (fl_in >= 0) (void)fcntl(in_p[1], F_SETFL, fl_in | O_NONBLOCK);

    DcliSidecarProc* st = (DcliSidecarProc*)calloc(1u, sizeof(DcliSidecarProc));
    if (!st) {
        close(in_p[1]);
        close(out_p[0]);
        kill(pid, SIGKILL);
        while (waitpid(pid, NULL, 0) < 0 && errno == EINTR) {}
        return dado_ext_hard_err("VM_OOM", "out of memory");
    }
    st->pid = pid;
    st->stdin_fd = in_p[1];
    st->stdout_fd = out_p[0];
    return dado_ext_ok(dado_ext_handle_new("SidecarProc", st, dcli_sidecar_dtor));
#endif
}

DadoVal dcli_sidecar_rpc(DadoVal h, DadoVal req_line, DadoVal timeout_ms) {
    if (!dado_ext_is_handle(h, "SidecarProc") || dado_ext_handle_is_closed(h)) {
        return dado_ext_hard_err("EXT002", "use-after-close on handle 'SidecarProc'");
    }
    DcliSidecarProc* st = (DcliSidecarProc*)dado_ext_handle_get(h, "SidecarProc");
    if (!st) {
        return dado_ext_hard_err("EXT002", "null SidecarProc handle");
    }
    if (!dado_ext_is_str(req_line) || !dado_ext_is_int(timeout_ms)) {
        return dado_ext_err("ARG_ERR", "dcli_sidecar_rpc expects (handle<SidecarProc>, str, int)");
    }

    size_t req_len = 0u;
    const char* req_s = dado_ext_as_str(req_line, &req_len);
    int64_t t_raw = dado_ext_as_int(timeout_ms);
    uint64_t t_ms = (t_raw <= 0) ? 30000ULL : (uint64_t)t_raw;
    if (t_ms > 600000ULL) t_ms = 600000ULL;

    bool need_nl = (req_len == 0u || req_s[req_len - 1u] != '\n');
    size_t send_len = req_len + (need_nl ? 1u : 0u);
    char* send_buf = (char*)malloc(send_len);
    if (!send_buf) return dado_ext_hard_err("VM_OOM", "out of memory");
    if (req_len > 0u) memcpy(send_buf, req_s, req_len);
    if (need_nl) send_buf[req_len] = '\n';

#ifdef _WIN32
    size_t woff = 0u;
    while (woff < send_len) {
        size_t rem = send_len - woff;
        DWORD chunk = rem > 0x10000000u ? 0x10000000u : (DWORD)rem;
        DWORD written = 0u;
        if (!WriteFile(st->h_stdin_w, send_buf + woff, chunk, &written, NULL) || written == 0u) {
            DWORD err = GetLastError();
            free(send_buf);
            char ebuf[128];
            snprintf(ebuf, sizeof(ebuf), "sidecar write failed (err %lu)", (unsigned long)err);
            return dado_ext_err("SIDECAR_IO", ebuf);
        }
        woff += (size_t)written;
    }
    free(send_buf);

    uint64_t deadline = GetTickCount64() + t_ms;
    for (;;) {
        DadoVal line_val = dado_ext_none();
        if (dcli_sidecar_take_line(st, &line_val)) {
            return dado_ext_ok(line_val);
        }
        uint64_t now = GetTickCount64();
        if (now >= deadline) {
            return dado_ext_err("SIDECAR_TIMEOUT", "sidecar rpc timed out");
        }
        uint64_t rem_ms = deadline - now;
        DWORD wait_ms = rem_ms > 0xFFFFFFFEULL ? 0xFFFFFFFEu : (DWORD)rem_ms;

        char tmp[4096];
        OVERLAPPED ov;
        ZeroMemory(&ov, sizeof(ov));
        ResetEvent(st->h_read_ev);
        ov.hEvent = st->h_read_ev;
        DWORD got = 0u;
        BOOL ok = ReadFile(st->h_stdout_r, tmp, (DWORD)sizeof(tmp), &got, &ov);
        if (!ok) {
            DWORD err = GetLastError();
            if (err == ERROR_IO_PENDING) {
                DWORD wr = WaitForSingleObject(st->h_read_ev, wait_ms);
                if (wr == WAIT_TIMEOUT) {
                    (void)CancelIoEx(st->h_stdout_r, &ov);
                    DWORD dummy = 0u;
                    (void)GetOverlappedResult(st->h_stdout_r, &ov, &dummy, TRUE);
                    return dado_ext_err("SIDECAR_TIMEOUT", "sidecar rpc timed out");
                }
                if (wr != WAIT_OBJECT_0) {
                    (void)CancelIoEx(st->h_stdout_r, &ov);
                    DWORD dummy = 0u;
                    (void)GetOverlappedResult(st->h_stdout_r, &ov, &dummy, TRUE);
                    return dado_ext_err("SIDECAR_IO", "WaitForSingleObject failed on sidecar pipe");
                }
                if (!GetOverlappedResult(st->h_stdout_r, &ov, &got, FALSE)) {
                    DWORD oerr = GetLastError();
                    if (oerr == ERROR_BROKEN_PIPE || oerr == ERROR_HANDLE_EOF) {
                        return dado_ext_err("SIDECAR_EOF", "sidecar closed stdout before response");
                    }
                    char ebuf[128];
                    snprintf(ebuf, sizeof(ebuf), "sidecar read failed (err %lu)", (unsigned long)oerr);
                    return dado_ext_err("SIDECAR_IO", ebuf);
                }
            } else if (err == ERROR_BROKEN_PIPE || err == ERROR_HANDLE_EOF) {
                return dado_ext_err("SIDECAR_EOF", "sidecar closed stdout before response");
            } else {
                char ebuf[128];
                snprintf(ebuf, sizeof(ebuf), "sidecar read failed (err %lu)", (unsigned long)err);
                return dado_ext_err("SIDECAR_IO", ebuf);
            }
        }
        if (got == 0u) {
            return dado_ext_err("SIDECAR_EOF", "sidecar closed stdout before response");
        }
        if (!dcli_sidecar_append_rbuf(st, tmp, (size_t)got)) {
            return dado_ext_hard_err("VM_OOM", "out of memory reading sidecar response");
        }
    }
#else
    uint64_t deadline = dcli_monotonic_ms() + t_ms;
    void (*old_sigpipe)(int) = signal(SIGPIPE, SIG_IGN);
    size_t woff = 0u;
    bool write_err = false;
    int write_errno = 0;
    while (woff < send_len) {
        uint64_t now = dcli_monotonic_ms();
        if (now >= deadline) {
            signal(SIGPIPE, old_sigpipe);
            free(send_buf);
            return dado_ext_err("SIDECAR_TIMEOUT", "sidecar write timed out");
        }
        struct pollfd wpfd;
        wpfd.fd = st->stdin_fd;
        wpfd.events = POLLOUT;
        wpfd.revents = 0;
        int wrem = (int)((deadline - now) > (uint64_t)INT_MAX ? (uint64_t)INT_MAX : (deadline - now));
        int pr = poll(&wpfd, 1, wrem);
        if (pr < 0) {
            if (errno == EINTR) continue;
            write_err = true;
            write_errno = errno;
            break;
        }
        if (pr == 0) {
            signal(SIGPIPE, old_sigpipe);
            free(send_buf);
            return dado_ext_err("SIDECAR_TIMEOUT", "sidecar write timed out");
        }
        ssize_t n = write(st->stdin_fd, send_buf + woff, send_len - woff);
        if (n < 0) {
            if (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK) continue;
            write_err = true;
            write_errno = errno;
            break;
        }
        if (n == 0) {
            write_err = true;
            write_errno = EPIPE;
            break;
        }
        woff += (size_t)n;
    }
    signal(SIGPIPE, old_sigpipe);
    free(send_buf);
    if (write_err) {
        return dado_ext_err("SIDECAR_IO", strerror(write_errno));
    }

    for (;;) {
        DadoVal line_val = dado_ext_none();
        if (dcli_sidecar_take_line(st, &line_val)) {
            return dado_ext_ok(line_val);
        }
        uint64_t now = dcli_monotonic_ms();
        if (now >= deadline) {
            return dado_ext_err("SIDECAR_TIMEOUT", "sidecar rpc timed out");
        }
        struct pollfd rpfd;
        rpfd.fd = st->stdout_fd;
        rpfd.events = POLLIN;
        rpfd.revents = 0;
        int rrem = (int)((deadline - now) > (uint64_t)INT_MAX ? (uint64_t)INT_MAX : (deadline - now));
        int pr = poll(&rpfd, 1, rrem);
        if (pr < 0) {
            if (errno == EINTR) continue;
            return dado_ext_err("SIDECAR_IO", strerror(errno));
        }
        if (pr == 0) {
            return dado_ext_err("SIDECAR_TIMEOUT", "sidecar rpc timed out");
        }
        char tmp[4096];
        ssize_t n = read(st->stdout_fd, tmp, sizeof(tmp));
        if (n < 0) {
            if (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK) continue;
            return dado_ext_err("SIDECAR_IO", strerror(errno));
        }
        if (n == 0) {
            return dado_ext_err("SIDECAR_EOF", "sidecar closed stdout before response");
        }
        if (!dcli_sidecar_append_rbuf(st, tmp, (size_t)n)) {
            return dado_ext_hard_err("VM_OOM", "out of memory reading sidecar response");
        }
    }
#endif
}

DadoVal dcli_sidecar_close(DadoVal h) {
    return dado_ext_bool(dado_ext_handle_close(h, "SidecarProc"));
}

/* ============================================================================
 * 6. Zero-Dependency ISO C99 Gzip (RFC 1952 + RFC 1951 Inflate & Deflate)
 * ============================================================================ */

static uint32_t dcli_crc32_table[256];
static bool dcli_crc32_inited = false;

static void dcli_crc32_init(void) {
    if (dcli_crc32_inited) return;
    for (uint32_t i = 0u; i < 256u; i++) {
        uint32_t c = i;
        for (int k = 0; k < 8; k++) {
            c = (c & 1u) ? (0xEDB88320u ^ (c >> 1)) : (c >> 1);
        }
        dcli_crc32_table[i] = c;
    }
    dcli_crc32_inited = true;
}

static uint32_t dcli_crc32_compute(const uint8_t* data, size_t len) {
    dcli_crc32_init();
    uint32_t crc = 0xFFFFFFFFu;
    for (size_t i = 0u; i < len; i++) {
        crc = dcli_crc32_table[(crc ^ data[i]) & 0xFFu] ^ (crc >> 8);
    }
    return crc ^ 0xFFFFFFFFu;
}

static const uint16_t k_deflate_len_base[29] = {
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31,
    35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258
};
static const uint8_t k_deflate_len_extra[29] = {
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2,
    3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0
};
static const uint16_t k_deflate_dist_base[30] = {
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193,
    257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577
};
static const uint8_t k_deflate_dist_extra[30] = {
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6,
    7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13
};
static const uint8_t k_deflate_cl_order[19] = {
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15
};

/* --- RFC 1951 Inflate --- */

typedef struct DcliBitReader {
    const uint8_t* src;
    size_t pos;
    size_t len;
    uint32_t bitbuf;
    int bitcnt;
} DcliBitReader;

static bool dcli_br_read_bits(DcliBitReader* br, int n, uint32_t* out) {
    while (br->bitcnt < n) {
        if (br->pos >= br->len) return false;
        br->bitbuf |= ((uint32_t)br->src[br->pos++]) << br->bitcnt;
        br->bitcnt += 8;
    }
    *out = br->bitbuf & ((1u << n) - 1u);
    br->bitbuf >>= n;
    br->bitcnt -= n;
    return true;
}

static void dcli_br_align_byte(DcliBitReader* br) {
    int whole_bytes = br->bitcnt / 8;
    br->pos -= (size_t)whole_bytes;
    br->bitbuf = 0u;
    br->bitcnt = 0;
}

typedef struct DcliHuff {
    uint16_t count[16];
    uint16_t symbol[288];
} DcliHuff;

static bool dcli_huff_build(DcliHuff* h, const uint8_t* lengths, int num_syms) {
    memset(h->count, 0, sizeof(h->count));
    for (int i = 0; i < num_syms; i++) {
        if (lengths[i] > 15u) return false;
        h->count[lengths[i]]++;
    }
    if (h->count[0] == (uint16_t)num_syms) {
        /* All lengths zero (valid for unused distance tree in literal-only block) */
        return true;
    }
    int left = 1;
    for (int len = 1; len <= 15; len++) {
        left <<= 1;
        left -= (int)h->count[len];
        if (left < 0) return false; /* over-subscribed */
    }
    uint16_t offs[16];
    offs[1] = 0u;
    for (int len = 1; len < 15; len++) {
        offs[len + 1] = (uint16_t)(offs[len] + h->count[len]);
    }
    for (int sym = 0; sym < num_syms; sym++) {
        uint8_t l = lengths[sym];
        if (l != 0u) {
            h->symbol[offs[l]++] = (uint16_t)sym;
        }
    }
    return true;
}

static int dcli_huff_decode(DcliBitReader* br, const DcliHuff* h) {
    int code = 0;
    int first = 0;
    int index = 0;
    for (int len = 1; len <= 15; len++) {
        if (br->bitcnt == 0) {
            if (br->pos >= br->len) return -1;
            br->bitbuf = br->src[br->pos++];
            br->bitcnt = 8;
        }
        code |= (int)(br->bitbuf & 1u);
        br->bitbuf >>= 1;
        br->bitcnt--;
        int cnt = (int)h->count[len];
        if (code - cnt < first) {
            return (int)h->symbol[index + (code - first)];
        }
        index += cnt;
        first += cnt;
        first <<= 1;
        code <<= 1;
    }
    return -1;
}

static bool dcli_inflate_codes(
    DcliBitReader* br,
    const DcliHuff* lit_h,
    const DcliHuff* dist_h,
    DcliBuf* out,
    size_t member_start,
    size_t max_bytes,
    const char** err_code,
    const char** err_msg
) {
    for (;;) {
        int sym = dcli_huff_decode(br, lit_h);
        if (sym < 0) {
            *err_code = "GZIP_CORRUPT";
            *err_msg = "invalid literal/length Huffman code";
            return false;
        }
        if (sym < 256) {
            if (out->len + 1u > max_bytes) {
                *err_code = "GZIP_LIMIT";
                *err_msg = "decompressed size exceeds max_bytes";
                return false;
            }
            if (!dcli_buf_push_byte(out, (uint8_t)sym)) {
                *err_code = "VM_OOM";
                *err_msg = "out of memory during gzip inflate";
                return false;
            }
        } else if (sym == 256) {
            return true;
        } else if (sym <= 285) {
            int li = sym - 257;
            uint32_t extra = 0u;
            if (k_deflate_len_extra[li] > 0u) {
                if (!dcli_br_read_bits(br, (int)k_deflate_len_extra[li], &extra)) {
                    *err_code = "GZIP_CORRUPT";
                    *err_msg = "truncated length extra bits";
                    return false;
                }
            }
            size_t match_len = (size_t)k_deflate_len_base[li] + (size_t)extra;
            int dsym = dcli_huff_decode(br, dist_h);
            if (dsym < 0 || dsym >= 30) {
                *err_code = "GZIP_CORRUPT";
                *err_msg = "invalid distance Huffman code";
                return false;
            }
            uint32_t dextra = 0u;
            if (k_deflate_dist_extra[dsym] > 0u) {
                if (!dcli_br_read_bits(br, (int)k_deflate_dist_extra[dsym], &dextra)) {
                    *err_code = "GZIP_CORRUPT";
                    *err_msg = "truncated distance extra bits";
                    return false;
                }
            }
            size_t dist = (size_t)k_deflate_dist_base[dsym] + (size_t)dextra;
            size_t member_out = out->len - member_start;
            if (dist == 0u || dist > member_out) {
                *err_code = "GZIP_CORRUPT";
                *err_msg = "invalid back-reference distance";
                return false;
            }
            if (match_len > max_bytes || out->len > max_bytes - match_len) {
                *err_code = "GZIP_LIMIT";
                *err_msg = "decompressed size exceeds max_bytes";
                return false;
            }
            if (!dcli_buf_reserve(out, match_len)) {
                *err_code = "VM_OOM";
                *err_msg = "out of memory during gzip inflate";
                return false;
            }
            size_t dst_pos = out->len;
            size_t src_pos = dst_pos - dist;
            for (size_t k = 0u; k < match_len; k++) {
                out->data[dst_pos + k] = out->data[src_pos + k];
            }
            out->len += match_len;
        } else {
            *err_code = "GZIP_CORRUPT";
            *err_msg = "reserved literal/length symbol";
            return false;
        }
    }
}

static bool dcli_inflate_stream(
    DcliBitReader* br,
    DcliBuf* out,
    size_t member_start,
    size_t max_bytes,
    const char** err_code,
    const char** err_msg
) {
    DcliHuff fixed_lit, fixed_dist;
    bool fixed_built = false;

    for (;;) {
        uint32_t bfinal = 0u, btype = 0u;
        if (!dcli_br_read_bits(br, 1, &bfinal) || !dcli_br_read_bits(br, 2, &btype)) {
            *err_code = "GZIP_CORRUPT";
            *err_msg = "truncated DEFLATE block header";
            return false;
        }
        if (btype == 0u) {
            /* Stored (uncompressed) block */
            dcli_br_align_byte(br);
            if (br->pos + 4u > br->len) {
                *err_code = "GZIP_CORRUPT";
                *err_msg = "truncated stored block header";
                return false;
            }
            uint16_t blen = (uint16_t)((uint16_t)br->src[br->pos] | ((uint16_t)br->src[br->pos + 1u] << 8));
            uint16_t nlen = (uint16_t)((uint16_t)br->src[br->pos + 2u] | ((uint16_t)br->src[br->pos + 3u] << 8));
            br->pos += 4u;
            if (((uint32_t)blen ^ (uint32_t)nlen) != 0xFFFFu) {
                *err_code = "GZIP_CORRUPT";
                *err_msg = "stored block length complement mismatch";
                return false;
            }
            if (br->pos + (size_t)blen > br->len) {
                *err_code = "GZIP_CORRUPT";
                *err_msg = "truncated stored block payload";
                return false;
            }
            if ((size_t)blen > max_bytes || out->len > max_bytes - (size_t)blen) {
                *err_code = "GZIP_LIMIT";
                *err_msg = "decompressed size exceeds max_bytes";
                return false;
            }
            if (!dcli_buf_push_bytes(out, br->src + br->pos, (size_t)blen)) {
                *err_code = "VM_OOM";
                *err_msg = "out of memory during gzip inflate";
                return false;
            }
            br->pos += (size_t)blen;
        } else if (btype == 1u) {
            /* Fixed Huffman block */
            if (!fixed_built) {
                uint8_t lens[288];
                for (int i = 0; i <= 143; i++) lens[i] = 8u;
                for (int i = 144; i <= 255; i++) lens[i] = 9u;
                for (int i = 256; i <= 279; i++) lens[i] = 7u;
                for (int i = 280; i <= 287; i++) lens[i] = 8u;
                (void)dcli_huff_build(&fixed_lit, lens, 288);
                uint8_t dlens[32];
                for (int i = 0; i < 32; i++) dlens[i] = 5u;
                (void)dcli_huff_build(&fixed_dist, dlens, 32);
                fixed_built = true;
            }
            if (!dcli_inflate_codes(br, &fixed_lit, &fixed_dist, out, member_start, max_bytes, err_code, err_msg)) {
                return false;
            }
        } else if (btype == 2u) {
            /* Dynamic Huffman block */
            uint32_t hlit_r = 0u, hdist_r = 0u, hclen_r = 0u;
            if (!dcli_br_read_bits(br, 5, &hlit_r) ||
                !dcli_br_read_bits(br, 5, &hdist_r) ||
                !dcli_br_read_bits(br, 4, &hclen_r)) {
                *err_code = "GZIP_CORRUPT";
                *err_msg = "truncated dynamic Huffman header";
                return false;
            }
            int hlit = (int)hlit_r + 257;
            int hdist = (int)hdist_r + 1;
            int hclen = (int)hclen_r + 4;
            if (hlit > 286 || hdist > 32) {
                *err_code = "GZIP_CORRUPT";
                *err_msg = "invalid dynamic Huffman table counts";
                return false;
            }
            uint8_t cl_lens[19];
            memset(cl_lens, 0, sizeof(cl_lens));
            for (int i = 0; i < hclen; i++) {
                uint32_t v = 0u;
                if (!dcli_br_read_bits(br, 3, &v)) {
                    *err_code = "GZIP_CORRUPT";
                    *err_msg = "truncated code-length alphabet";
                    return false;
                }
                cl_lens[k_deflate_cl_order[i]] = (uint8_t)v;
            }
            DcliHuff cl_h;
            if (!dcli_huff_build(&cl_h, cl_lens, 19)) {
                *err_code = "GZIP_CORRUPT";
                *err_msg = "invalid code-length Huffman tree";
                return false;
            }
            uint8_t lengths[286 + 32];
            int total = hlit + hdist;
            int idx = 0;
            while (idx < total) {
                int sym = dcli_huff_decode(br, &cl_h);
                if (sym < 0) {
                    *err_code = "GZIP_CORRUPT";
                    *err_msg = "invalid dynamic code length symbol";
                    return false;
                }
                if (sym < 16) {
                    lengths[idx++] = (uint8_t)sym;
                } else {
                    uint8_t repeat_val = 0u;
                    int repeat_cnt = 0;
                    uint32_t extra = 0u;
                    if (sym == 16) {
                        if (idx == 0) {
                            *err_code = "GZIP_CORRUPT";
                            *err_msg = "repeat code 16 with no previous length";
                            return false;
                        }
                        if (!dcli_br_read_bits(br, 2, &extra)) {
                            *err_code = "GZIP_CORRUPT";
                            *err_msg = "truncated repeat-16 bits";
                            return false;
                        }
                        repeat_val = lengths[idx - 1];
                        repeat_cnt = 3 + (int)extra;
                    } else if (sym == 17) {
                        if (!dcli_br_read_bits(br, 3, &extra)) {
                            *err_code = "GZIP_CORRUPT";
                            *err_msg = "truncated repeat-17 bits";
                            return false;
                        }
                        repeat_val = 0u;
                        repeat_cnt = 3 + (int)extra;
                    } else if (sym == 18) {
                        if (!dcli_br_read_bits(br, 7, &extra)) {
                            *err_code = "GZIP_CORRUPT";
                            *err_msg = "truncated repeat-18 bits";
                            return false;
                        }
                        repeat_val = 0u;
                        repeat_cnt = 11 + (int)extra;
                    } else {
                        *err_code = "GZIP_CORRUPT";
                        *err_msg = "invalid code-length symbol";
                        return false;
                    }
                    if (idx + repeat_cnt > total) {
                        *err_code = "GZIP_CORRUPT";
                        *err_msg = "code-length repeat overflows table";
                        return false;
                    }
                    for (int k = 0; k < repeat_cnt; k++) {
                        lengths[idx++] = repeat_val;
                    }
                }
            }
            if (lengths[256] == 0u) {
                *err_code = "GZIP_CORRUPT";
                *err_msg = "dynamic block missing end-of-block symbol";
                return false;
            }
            DcliHuff dyn_lit, dyn_dist;
            if (!dcli_huff_build(&dyn_lit, lengths, hlit) ||
                !dcli_huff_build(&dyn_dist, lengths + hlit, hdist)) {
                *err_code = "GZIP_CORRUPT";
                *err_msg = "invalid dynamic literal/distance Huffman tree";
                return false;
            }
            if (!dcli_inflate_codes(br, &dyn_lit, &dyn_dist, out, member_start, max_bytes, err_code, err_msg)) {
                return false;
            }
        } else {
            *err_code = "GZIP_CORRUPT";
            *err_msg = "reserved DEFLATE block type 3";
            return false;
        }
        if (bfinal) break;
    }
    return true;
}

DadoVal dcli_gzip_decompress(DadoVal data, DadoVal max_bytes_v) {
    if (!dado_ext_is_bytes(data) || !dado_ext_is_int(max_bytes_v)) {
        return dado_ext_err("ARG_ERR", "dcli_gzip_decompress expects (bytes, int)");
    }
    int64_t max_i = dado_ext_as_int(max_bytes_v);
    if (max_i <= 0 || (uint64_t)max_i > (uint64_t)SIZE_MAX) {
        return dado_ext_err("ARG_ERR", "max_bytes out of range");
    }
    size_t max_bytes = (size_t)max_i;
    size_t in_len = 0u;
    const uint8_t* in = dado_ext_as_bytes(data, &in_len);
    if (!in || in_len < 18u) {
        return dado_ext_err("GZIP_CORRUPT", "input too short for gzip");
    }

    DcliBuf out;
    dcli_buf_init(&out);
    size_t pos = 0u;
    const char* err_code = "GZIP_CORRUPT";
    const char* err_msg = "invalid gzip stream";

    while (pos < in_len) {
        if (pos + 18u > in_len) {
            err_code = "GZIP_CORRUPT";
            err_msg = "truncated gzip header";
            goto fail;
        }
        if (in[pos] != 0x1Fu || in[pos + 1u] != 0x8Bu) {
            err_code = "GZIP_CORRUPT";
            err_msg = "invalid gzip magic";
            goto fail;
        }
        if (in[pos + 2u] != 8u) {
            err_code = "GZIP_CORRUPT";
            err_msg = "unsupported gzip compression method";
            goto fail;
        }
        uint8_t flg = in[pos + 3u];
        if ((flg & 0xE0u) != 0u) {
            err_code = "GZIP_CORRUPT";
            err_msg = "reserved gzip header flags set";
            goto fail;
        }
        pos += 10u; /* skip ID1, ID2, CM, FLG, MTIME(4), XFL, OS */
        if (flg & 0x04u) { /* FEXTRA */
            if (pos + 2u > in_len) { err_msg = "truncated FEXTRA length"; goto fail; }
            size_t xlen = (size_t)in[pos] | ((size_t)in[pos + 1u] << 8);
            pos += 2u;
            if (pos + xlen > in_len) { err_msg = "truncated FEXTRA data"; goto fail; }
            pos += xlen;
        }
        if (flg & 0x08u) { /* FNAME */
            while (pos < in_len && in[pos] != 0u) pos++;
            if (pos >= in_len) { err_msg = "unterminated FNAME"; goto fail; }
            pos++;
        }
        if (flg & 0x10u) { /* FCOMMENT */
            while (pos < in_len && in[pos] != 0u) pos++;
            if (pos >= in_len) { err_msg = "unterminated FCOMMENT"; goto fail; }
            pos++;
        }
        if (flg & 0x02u) { /* FHCRC */
            if (pos + 2u > in_len) { err_msg = "truncated FHCRC"; goto fail; }
            pos += 2u;
        }

        size_t member_start = out.len;
        DcliBitReader br;
        br.src = in;
        br.pos = pos;
        br.len = in_len;
        br.bitbuf = 0u;
        br.bitcnt = 0;

        if (!dcli_inflate_stream(&br, &out, member_start, max_bytes, &err_code, &err_msg)) {
            goto fail;
        }
        dcli_br_align_byte(&br);
        pos = br.pos;
        if (pos + 8u > in_len) {
            err_code = "GZIP_CORRUPT";
            err_msg = "truncated gzip trailer";
            goto fail;
        }
        uint32_t expected_crc =
            (uint32_t)in[pos] |
            ((uint32_t)in[pos + 1u] << 8) |
            ((uint32_t)in[pos + 2u] << 16) |
            ((uint32_t)in[pos + 3u] << 24);
        uint32_t expected_isize =
            (uint32_t)in[pos + 4u] |
            ((uint32_t)in[pos + 5u] << 8) |
            ((uint32_t)in[pos + 6u] << 16) |
            ((uint32_t)in[pos + 7u] << 24);
        pos += 8u;

        size_t member_len = out.len - member_start;
        uint32_t actual_crc = dcli_crc32_compute(
            member_len > 0u ? (out.data + member_start) : (const uint8_t*)"",
            member_len
        );
        if (actual_crc != expected_crc) {
            err_code = "GZIP_CORRUPT";
            err_msg = "gzip CRC32 mismatch";
            goto fail;
        }
        if ((uint32_t)(member_len & 0xFFFFFFFFu) != expected_isize) {
            err_code = "GZIP_CORRUPT";
            err_msg = "gzip ISIZE mismatch";
            goto fail;
        }
    }

    DadoVal res = dado_ext_bytes(out.data ? out.data : (const uint8_t*)"", out.len);
    dcli_buf_free(&out);
    return dado_ext_ok(res);

fail:
    dcli_buf_free(&out);
    if (strcmp(err_code, "VM_OOM") == 0) {
        return dado_ext_hard_err("VM_OOM", err_msg);
    }
    return dado_ext_err(err_code, err_msg);
}

/* --- RFC 1951 Deflate (LZ77 hash-chain + lazy match + Fixed Huffman) --- */

typedef struct DcliBitWriter {
    DcliBuf* out;
    uint32_t bitbuf;
    int bitcnt;
    bool oom;
} DcliBitWriter;

static void dcli_bw_put_bits(DcliBitWriter* bw, uint32_t val, int n) {
    if (bw->oom) return;
    bw->bitbuf |= (val << bw->bitcnt);
    bw->bitcnt += n;
    while (bw->bitcnt >= 8) {
        if (!dcli_buf_push_byte(bw->out, (uint8_t)(bw->bitbuf & 0xFFu))) {
            bw->oom = true;
            return;
        }
        bw->bitbuf >>= 8;
        bw->bitcnt -= 8;
    }
}

static uint32_t dcli_rev_bits(uint32_t code, int n) {
    uint32_t r = 0u;
    for (int i = 0; i < n; i++) {
        r = (r << 1) | (code & 1u);
        code >>= 1;
    }
    return r;
}

static void dcli_bw_put_fixed_lit(DcliBitWriter* bw, uint32_t sym) {
    if (sym <= 143u) {
        dcli_bw_put_bits(bw, dcli_rev_bits(0x30u + sym, 8), 8);
    } else if (sym <= 255u) {
        dcli_bw_put_bits(bw, dcli_rev_bits(0x190u + (sym - 144u), 9), 9);
    } else if (sym <= 279u) {
        dcli_bw_put_bits(bw, dcli_rev_bits(sym - 256u, 7), 7);
    } else {
        dcli_bw_put_bits(bw, dcli_rev_bits(0xC0u + (sym - 280u), 8), 8);
    }
}

static void dcli_bw_put_fixed_match(DcliBitWriter* bw, size_t mlen, size_t dist) {
    int li = 28;
    if (mlen < 258u) {
        for (int i = 0; i < 28; i++) {
            if (mlen < (size_t)k_deflate_len_base[i + 1]) {
                li = i;
                break;
            }
        }
    }
    dcli_bw_put_fixed_lit(bw, (uint32_t)(257 + li));
    if (k_deflate_len_extra[li] > 0u) {
        dcli_bw_put_bits(bw, (uint32_t)(mlen - (size_t)k_deflate_len_base[li]), (int)k_deflate_len_extra[li]);
    }
    int di = 29;
    for (int i = 0; i < 29; i++) {
        if (dist < (size_t)k_deflate_dist_base[i + 1]) {
            di = i;
            break;
        }
    }
    dcli_bw_put_bits(bw, dcli_rev_bits((uint32_t)di, 5), 5);
    if (k_deflate_dist_extra[di] > 0u) {
        dcli_bw_put_bits(bw, (uint32_t)(dist - (size_t)k_deflate_dist_base[di]), (int)k_deflate_dist_extra[di]);
    }
}

static void dcli_bw_flush(DcliBitWriter* bw) {
    if (bw->oom) return;
    if (bw->bitcnt > 0) {
        if (!dcli_buf_push_byte(bw->out, (uint8_t)(bw->bitbuf & 0xFFu))) {
            bw->oom = true;
        }
        bw->bitbuf = 0u;
        bw->bitcnt = 0;
    }
}

enum {
    DCLI_LZ_WIN_SIZE = 32768,
    DCLI_LZ_WIN_MASK = 32767,
    DCLI_LZ_HASH_SIZE = 32768,
    DCLI_LZ_HASH_MASK = 32767,
    DCLI_LZ_MAX_CHAIN = 48
};

static inline uint32_t dcli_lz_hash3(const uint8_t* p) {
    return (((uint32_t)p[0] << 10) ^ ((uint32_t)p[1] << 5) ^ (uint32_t)p[2]) & (uint32_t)DCLI_LZ_HASH_MASK;
}

static size_t dcli_lz_find_match(
    const uint8_t* in,
    size_t in_len,
    size_t pos,
    int32_t cand,
    const int32_t* prev,
    size_t* out_dist
) {
    size_t max_len = in_len - pos;
    if (max_len > 258u) max_len = 258u;
    if (max_len < 3u) return 0u;
    size_t best_len = 2u;
    size_t best_dist = 0u;
    int steps = 0;
    uint8_t b0 = in[pos];
    uint8_t b1 = in[pos + 1u];
    uint8_t b2 = in[pos + 2u];
    while (cand >= 0 && steps < DCLI_LZ_MAX_CHAIN) {
        size_t cpos = (size_t)cand;
        if (pos <= cpos) break;
        size_t dist = pos - cpos;
        if (dist > (size_t)DCLI_LZ_WIN_SIZE) break;
        if (in[cpos + best_len] == in[pos + best_len] &&
            in[cpos] == b0 && in[cpos + 1u] == b1 && in[cpos + 2u] == b2) {
            size_t mlen = 3u;
            while (mlen < max_len && in[cpos + mlen] == in[pos + mlen]) {
                mlen++;
            }
            if (mlen > best_len) {
                best_len = mlen;
                best_dist = dist;
                if (best_len >= max_len) break;
            }
        }
        int32_t next_c = prev[cpos & (size_t)DCLI_LZ_WIN_MASK];
        if (next_c >= cand) break;
        cand = next_c;
        steps++;
    }
    if (best_len >= 3u) {
        *out_dist = best_dist;
        return best_len;
    }
    return 0u;
}

DadoVal dcli_gzip_compress(DadoVal data) {
    if (!dado_ext_is_bytes(data)) {
        return dado_ext_err("ARG_ERR", "dcli_gzip_compress expects bytes");
    }
    size_t in_len = 0u;
    const uint8_t* in = dado_ext_as_bytes(data, &in_len);

    DcliBuf out;
    dcli_buf_init(&out);
    if (!dcli_buf_reserve(&out, 32u + (in_len / 2u))) {
        return dado_ext_hard_err("VM_OOM", "out of memory");
    }

    /* RFC 1952 10-byte deterministic header (MTIME=0, OS=255) */
    static const uint8_t gz_hdr[10] = {
        0x1Fu, 0x8Bu, 0x08u, 0x00u, 0x00u, 0x00u, 0x00u, 0x00u, 0x00u, 0xFFu
    };
    if (!dcli_buf_push_bytes(&out, gz_hdr, sizeof(gz_hdr))) {
        dcli_buf_free(&out);
        return dado_ext_hard_err("VM_OOM", "out of memory");
    }

    DcliBitWriter bw;
    bw.out = &out;
    bw.bitbuf = 0u;
    bw.bitcnt = 0;
    bw.oom = false;

    /* Single final fixed-Huffman DEFLATE block: BFINAL=1, BTYPE=01 */
    dcli_bw_put_bits(&bw, 1u, 1);
    dcli_bw_put_bits(&bw, 1u, 2);

    if (in_len >= 3u) {
        int32_t* head = (int32_t*)malloc((size_t)DCLI_LZ_HASH_SIZE * sizeof(int32_t));
        int32_t* prev = (int32_t*)malloc((size_t)DCLI_LZ_WIN_SIZE * sizeof(int32_t));
        if (!head || !prev) {
            free(head);
            free(prev);
            dcli_buf_free(&out);
            return dado_ext_hard_err("VM_OOM", "out of memory");
        }
        for (size_t i = 0u; i < (size_t)DCLI_LZ_HASH_SIZE; i++) head[i] = -1;
        for (size_t i = 0u; i < (size_t)DCLI_LZ_WIN_SIZE; i++) prev[i] = -1;

        size_t pos = 0u;
        while (pos < in_len && !bw.oom) {
            if (pos + 2u < in_len) {
                uint32_t h = dcli_lz_hash3(in + pos);
                int32_t cand = head[h];
                prev[pos & (size_t)DCLI_LZ_WIN_MASK] = cand;
                head[h] = (int32_t)pos;

                size_t best_dist = 0u;
                size_t best_len = dcli_lz_find_match(in, in_len, pos, cand, prev, &best_dist);
                /* 1-byte lazy match check for better ratio */
                if (best_len >= 3u && best_len < 64u && pos + 3u < in_len) {
                    uint32_t nh = dcli_lz_hash3(in + pos + 1u);
                    size_t next_dist = 0u;
                    size_t next_len = dcli_lz_find_match(in, in_len, pos + 1u, head[nh], prev, &next_dist);
                    if (next_len > best_len + 1u) {
                        dcli_bw_put_fixed_lit(&bw, (uint32_t)in[pos]);
                        pos++;
                        continue;
                    }
                }
                if (best_len >= 3u) {
                    dcli_bw_put_fixed_match(&bw, best_len, best_dist);
                    for (size_t k = 1u; k < best_len; k++) {
                        size_t p = pos + k;
                        if (p + 2u < in_len) {
                            uint32_t kh = dcli_lz_hash3(in + p);
                            prev[p & (size_t)DCLI_LZ_WIN_MASK] = head[kh];
                            head[kh] = (int32_t)p;
                        }
                    }
                    pos += best_len;
                    continue;
                }
            }
            dcli_bw_put_fixed_lit(&bw, (uint32_t)in[pos]);
            pos++;
        }
        free(head);
        free(prev);
    } else {
        for (size_t i = 0u; i < in_len && !bw.oom; i++) {
            dcli_bw_put_fixed_lit(&bw, (uint32_t)in[i]);
        }
    }

    /* End-of-block symbol (256) + flush */
    dcli_bw_put_fixed_lit(&bw, 256u);
    dcli_bw_flush(&bw);
    if (bw.oom) {
        dcli_buf_free(&out);
        return dado_ext_hard_err("VM_OOM", "out of memory");
    }

    /* 8-byte RFC 1952 trailer: CRC32 + ISIZE */
    uint32_t crc = dcli_crc32_compute(in ? in : (const uint8_t*)"", in_len);
    uint32_t isize = (uint32_t)(in_len & 0xFFFFFFFFu);
    uint8_t trailer[8];
    trailer[0] = (uint8_t)(crc & 0xFFu);
    trailer[1] = (uint8_t)((crc >> 8) & 0xFFu);
    trailer[2] = (uint8_t)((crc >> 16) & 0xFFu);
    trailer[3] = (uint8_t)((crc >> 24) & 0xFFu);
    trailer[4] = (uint8_t)(isize & 0xFFu);
    trailer[5] = (uint8_t)((isize >> 8) & 0xFFu);
    trailer[6] = (uint8_t)((isize >> 16) & 0xFFu);
    trailer[7] = (uint8_t)((isize >> 24) & 0xFFu);
    if (!dcli_buf_push_bytes(&out, trailer, sizeof(trailer))) {
        dcli_buf_free(&out);
        return dado_ext_hard_err("VM_OOM", "out of memory");
    }

    DadoVal res = dado_ext_bytes(out.data, out.len);
    dcli_buf_free(&out);
    return dado_ext_ok(res);
}

/* ============================================================================
 * 7. Parallel Process Batch Runner (`dcli_exec_batch`)
 * ============================================================================ */

#define DCLI_BATCH_MAX_CAPTURE ((size_t)(16u * 1024u * 1024u))

typedef struct DcliBatchJob {
#ifdef _WIN32
    wchar_t* wcmd;
    wchar_t* wcwd;
#else
    char** argv;
    size_t argc;
    char* cwd;
#endif
    int exit_code;
    DcliBuf out_buf;
    DcliBuf err_buf;
} DcliBatchJob;

static void dcli_batch_buf_append_capped(DcliBuf* b, const uint8_t* data, size_t n) {
    if (n == 0u || b->len >= DCLI_BATCH_MAX_CAPTURE) return;
    size_t avail = DCLI_BATCH_MAX_CAPTURE - b->len;
    size_t take = n < avail ? n : avail;
    (void)dcli_buf_push_bytes(b, data, take);
}

static void dcli_batch_free_jobs(DcliBatchJob* jobs, size_t count) {
    if (!jobs) return;
    for (size_t i = 0u; i < count; i++) {
#ifdef _WIN32
        free(jobs[i].wcmd);
        free(jobs[i].wcwd);
#else
        if (jobs[i].argv) {
            for (size_t a = 0u; a < jobs[i].argc; a++) {
                free(jobs[i].argv[a]);
            }
            free(jobs[i].argv);
        }
        free(jobs[i].cwd);
#endif
        dcli_buf_free(&jobs[i].out_buf);
        dcli_buf_free(&jobs[i].err_buf);
    }
    free(jobs);
}

#ifdef _WIN32
typedef struct DcliWinPipeDrain {
    HANDLE h_pipe;
    DcliBuf* buf;
} DcliWinPipeDrain;

static void dcli_win_drain_pipe_sync(HANDLE h_pipe, DcliBuf* buf) {
    uint8_t chunk[8192];
    for (;;) {
        DWORD got = 0u;
        BOOL ok = ReadFile(h_pipe, chunk, (DWORD)sizeof(chunk), &got, NULL);
        if (!ok || got == 0u) break;
        dcli_batch_buf_append_capped(buf, chunk, (size_t)got);
    }
}

/* Fallback when the stderr drain thread cannot be created: alternately polls BOTH
 * pipes with PeekNamedPipe and only reads bytes already available, so a child that
 * fills one pipe while we wait on the other can never deadlock. A pipe is finished
 * once PeekNamedPipe/ReadFile fails (ERROR_BROKEN_PIPE: all write ends closed and
 * the buffer fully drained). */
static void dcli_win_drain_two_pipes_polled(HANDLE h_out, DcliBuf* out_buf, HANDLE h_err, DcliBuf* err_buf) {
    HANDLE hs[2];
    DcliBuf* bufs[2];
    bool open_p[2] = { true, true };
    uint8_t chunk[8192];
    hs[0] = h_out; hs[1] = h_err;
    bufs[0] = out_buf; bufs[1] = err_buf;
    while (open_p[0] || open_p[1]) {
        bool progressed = false;
        for (int k = 0; k < 2; k++) {
            if (!open_p[k]) continue;
            DWORD avail = 0u;
            if (!PeekNamedPipe(hs[k], NULL, 0u, NULL, &avail, NULL)) {
                open_p[k] = false;
                continue;
            }
            if (avail == 0u) continue;
            DWORD want = (avail < (DWORD)sizeof(chunk)) ? avail : (DWORD)sizeof(chunk);
            DWORD got = 0u;
            if (!ReadFile(hs[k], chunk, want, &got, NULL) || got == 0u) {
                open_p[k] = false;
                continue;
            }
            dcli_batch_buf_append_capped(bufs[k], chunk, (size_t)got);
            progressed = true;
        }
        if (!progressed && (open_p[0] || open_p[1])) Sleep(1u);
    }
}

static DWORD WINAPI dcli_win_drain_pipe_thread(LPVOID raw_arg) {
    DcliWinPipeDrain* arg = (DcliWinPipeDrain*)raw_arg;
    dcli_win_drain_pipe_sync(arg->h_pipe, arg->buf);
    return 0u;
}

typedef struct DcliWinBatchCtx {
    DcliBatchJob* jobs;
    size_t njobs;
    volatile LONG next_idx;
    CRITICAL_SECTION spawn_lock;
} DcliWinBatchCtx;

static DWORD WINAPI dcli_win_batch_worker(LPVOID raw_ctx) {
    DcliWinBatchCtx* ctx = (DcliWinBatchCtx*)raw_ctx;
    for (;;) {
        LONG raw_i = InterlockedIncrement(&ctx->next_idx) - 1;
        if (raw_i < 0 || (size_t)raw_i >= ctx->njobs) break;
        DcliBatchJob* job = &ctx->jobs[(size_t)raw_i];

        HANDLE out_r = NULL, out_w = NULL;
        HANDLE err_r = NULL, err_w = NULL;
        HANDLE in_nul = INVALID_HANDLE_VALUE;
        PROCESS_INFORMATION pi;
        ZeroMemory(&pi, sizeof(pi));
        BOOL spawned = FALSE;
        DWORD spawn_err = 0u;

        /* Serialize pipe creation + CreateProcessW + child-end close so concurrent
         * workers never leak inheritable write-end handles into sibling processes. */
        EnterCriticalSection(&ctx->spawn_lock);
        SECURITY_ATTRIBUTES sa_inh;
        sa_inh.nLength = sizeof(sa_inh);
        sa_inh.lpSecurityDescriptor = NULL;
        sa_inh.bInheritHandle = TRUE;

        bool pipes_ok = CreatePipe(&out_r, &out_w, &sa_inh, 0u) &&
                        CreatePipe(&err_r, &err_w, &sa_inh, 0u);
        if (pipes_ok) {
            SetHandleInformation(out_r, HANDLE_FLAG_INHERIT, 0u);
            SetHandleInformation(err_r, HANDLE_FLAG_INHERIT, 0u);
            in_nul = CreateFileW(
                L"NUL",
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                &sa_inh,
                OPEN_EXISTING,
                0u,
                NULL
            );
            STARTUPINFOW si;
            ZeroMemory(&si, sizeof(si));
            si.cb = sizeof(si);
            si.dwFlags = STARTF_USESTDHANDLES;
            si.hStdInput = (in_nul != INVALID_HANDLE_VALUE) ? in_nul : GetStdHandle(STD_INPUT_HANDLE);
            si.hStdOutput = out_w;
            si.hStdError = err_w;

            spawned = CreateProcessW(
                NULL,
                job->wcmd,
                NULL,
                NULL,
                TRUE,
                0u,
                NULL,
                job->wcwd,
                &si,
                &pi
            );
            if (!spawned) spawn_err = GetLastError();
        } else {
            spawn_err = GetLastError();
        }
        if (out_w) CloseHandle(out_w);
        if (err_w) CloseHandle(err_w);
        if (in_nul != INVALID_HANDLE_VALUE) CloseHandle(in_nul);
        LeaveCriticalSection(&ctx->spawn_lock);

        if (!pipes_ok || !spawned) {
            if (out_r) CloseHandle(out_r);
            if (err_r) CloseHandle(err_r);
            job->exit_code = -1;
            char ebuf[160];
            int n = snprintf(ebuf, sizeof(ebuf), "dcli_exec_batch: spawn failed (win32 err %lu)", (unsigned long)spawn_err);
            if (n > 0) dcli_batch_buf_append_capped(&job->err_buf, (const uint8_t*)ebuf, (size_t)n);
            continue;
        }

        DcliWinPipeDrain err_arg;
        err_arg.h_pipe = err_r;
        err_arg.buf = &job->err_buf;
        HANDLE h_err_thr = CreateThread(NULL, 0u, dcli_win_drain_pipe_thread, &err_arg, 0u, NULL);

        if (h_err_thr) {
            dcli_win_drain_pipe_sync(out_r, &job->out_buf);
            WaitForSingleObject(h_err_thr, INFINITE);
            CloseHandle(h_err_thr);
        } else {
            /* Never serially block on one pipe: poll both until EOF. */
            dcli_win_drain_two_pipes_polled(out_r, &job->out_buf, err_r, &job->err_buf);
        }
        CloseHandle(out_r);
        CloseHandle(err_r);

        WaitForSingleObject(pi.hProcess, INFINITE);
        DWORD ec = 1u;
        if (GetExitCodeProcess(pi.hProcess, &ec)) {
            job->exit_code = (int)ec;
        } else {
            job->exit_code = -1;
        }
        CloseHandle(pi.hProcess);
        CloseHandle(pi.hThread);
    }
    return 0u;
}
#else
typedef struct DcliPosixBatchCtx {
    DcliBatchJob* jobs;
    size_t njobs;
    size_t next_idx;
    pthread_mutex_t idx_lock;
    pthread_mutex_t spawn_lock;
} DcliPosixBatchCtx;

static void* dcli_posix_batch_worker(void* raw_ctx) {
    DcliPosixBatchCtx* ctx = (DcliPosixBatchCtx*)raw_ctx;
    for (;;) {
        pthread_mutex_lock(&ctx->idx_lock);
        size_t idx = ctx->next_idx;
        if (idx < ctx->njobs) ctx->next_idx++;
        pthread_mutex_unlock(&ctx->idx_lock);
        if (idx >= ctx->njobs) break;

        DcliBatchJob* job = &ctx->jobs[idx];
        int out_p[2] = {-1, -1};
        int err_p[2] = {-1, -1};
        pid_t pid = -1;
        int spawn_errno = 0;

        pthread_mutex_lock(&ctx->spawn_lock);
        bool pipes_ok = (pipe(out_p) == 0) && (pipe(err_p) == 0);
        if (pipes_ok) {
            (void)fcntl(out_p[0], F_SETFD, FD_CLOEXEC);
            (void)fcntl(err_p[0], F_SETFD, FD_CLOEXEC);
            pid = fork();
            if (pid < 0) {
                spawn_errno = errno;
            } else if (pid == 0) {
                close(out_p[0]);
                close(err_p[0]);
                int devnull = open("/dev/null", O_RDONLY);
                if (devnull >= 0) {
                    if (devnull != STDIN_FILENO) {
                        dup2(devnull, STDIN_FILENO);
                        close(devnull);
                    }
                }
                if (out_p[1] == STDERR_FILENO) {
                    int moved = dup(out_p[1]);
                    if (moved >= 0) {
                        close(out_p[1]);
                        out_p[1] = moved;
                    }
                }
                if (err_p[1] == STDOUT_FILENO) {
                    int moved = dup(err_p[1]);
                    if (moved >= 0) {
                        close(err_p[1]);
                        err_p[1] = moved;
                    }
                }
                if (out_p[1] != STDOUT_FILENO) {
                    dup2(out_p[1], STDOUT_FILENO);
                    close(out_p[1]);
                }
                if (err_p[1] != STDERR_FILENO) {
                    dup2(err_p[1], STDERR_FILENO);
                    close(err_p[1]);
                }
                if (job->cwd && job->cwd[0]) {
                    if (chdir(job->cwd) != 0) _exit(127);
                }
                execvp(job->argv[0], job->argv);
                _exit(127);
            }
        } else {
            spawn_errno = errno;
        }
        if (out_p[1] >= 0) close(out_p[1]);
        if (err_p[1] >= 0) close(err_p[1]);
        pthread_mutex_unlock(&ctx->spawn_lock);

        if (!pipes_ok || pid < 0) {
            if (out_p[0] >= 0) close(out_p[0]);
            if (err_p[0] >= 0) close(err_p[0]);
            job->exit_code = -1;
            const char* em = strerror(spawn_errno);
            if (em) dcli_batch_buf_append_capped(&job->err_buf, (const uint8_t*)em, strlen(em));
            continue;
        }

        int fl0 = fcntl(out_p[0], F_GETFL, 0);
        if (fl0 >= 0) (void)fcntl(out_p[0], F_SETFL, fl0 | O_NONBLOCK);
        int fl1 = fcntl(err_p[0], F_GETFL, 0);
        if (fl1 >= 0) (void)fcntl(err_p[0], F_SETFL, fl1 | O_NONBLOCK);

        int open_fds = 2;
        struct pollfd pfds[2];
        pfds[0].fd = out_p[0];
        pfds[0].events = POLLIN;
        pfds[1].fd = err_p[0];
        pfds[1].events = POLLIN;

        uint8_t chunk[8192];
        while (open_fds > 0) {
            int pr = poll(pfds, 2u, -1);
            if (pr < 0) {
                if (errno == EINTR) continue;
                break;
            }
            for (int k = 0; k < 2; k++) {
                if (pfds[k].fd < 0) continue;
                if (pfds[k].revents & POLLNVAL) {
                    /* fd is not open: never poll it again (avoids a 100% CPU spin). */
                    pfds[k].fd = -1;
                    open_fds--;
                    continue;
                }
                if (pfds[k].revents & (POLLIN | POLLHUP | POLLERR)) {
                    for (;;) {
                        ssize_t n = read(pfds[k].fd, chunk, sizeof(chunk));
                        if (n > 0) {
                            dcli_batch_buf_append_capped(k == 0 ? &job->out_buf : &job->err_buf, chunk, (size_t)n);
                        } else if (n == 0) {
                            close(pfds[k].fd);
                            pfds[k].fd = -1;
                            open_fds--;
                            break;
                        } else {
                            if (errno == EINTR) continue;
                            if (errno == EAGAIN || errno == EWOULDBLOCK) break;
                            close(pfds[k].fd);
                            pfds[k].fd = -1;
                            open_fds--;
                            break;
                        }
                    }
                }
            }
        }
        if (pfds[0].fd >= 0) close(pfds[0].fd);
        if (pfds[1].fd >= 0) close(pfds[1].fd);

        int status = 0;
        pid_t wr;
        do {
            wr = waitpid(pid, &status, 0);
        } while (wr < 0 && errno == EINTR);
        if (wr < 0) {
            job->exit_code = -1;
        } else if (WIFEXITED(status)) {
            job->exit_code = WEXITSTATUS(status);
        } else if (WIFSIGNALED(status)) {
            job->exit_code = 128 + WTERMSIG(status);
        } else {
            job->exit_code = -1;
        }
    }
    return NULL;
}
#endif

static int dcli_detect_default_parallel(void) {
    int cores = 4;
#ifdef _WIN32
    SYSTEM_INFO sysi;
    GetSystemInfo(&sysi);
    if (sysi.dwNumberOfProcessors > 0u) {
        cores = (int)sysi.dwNumberOfProcessors;
    }
#else
    long n = sysconf(_SC_NPROCESSORS_ONLN);
    if (n > 0) {
        cores = (n > 16L) ? 16 : (int)n;
    }
#endif
    if (cores < 1) cores = 1;
    if (cores > 16) cores = 16;
    return cores;
}

DadoVal dcli_exec_batch(DadoVal jobs, DadoVal max_parallel) {
    if (!dado_ext_is_list(jobs) || !dado_ext_is_int(max_parallel)) {
        return dado_ext_err("ARG_ERR", "dcli_exec_batch expects (list<{ bin, args, cwd }>, int)");
    }
    size_t njobs = dado_ext_list_len(jobs);
    if (njobs == 0u) {
        return dado_ext_ok(dado_ext_list_new(0u));
    }

    int64_t mp_raw = dado_ext_as_int(max_parallel);
    int mp = (mp_raw <= 0) ? dcli_detect_default_parallel()
                           : (mp_raw > 16 ? 16 : (int)mp_raw);
    if (mp < 1) mp = 1;
    if ((size_t)mp > njobs) mp = (int)njobs;

    DcliBatchJob* cjobs = (DcliBatchJob*)calloc(njobs, sizeof(DcliBatchJob));
    if (!cjobs) {
        return dado_ext_hard_err("VM_OOM", "out of memory allocating batch jobs");
    }

    for (size_t i = 0u; i < njobs; i++) {
        cjobs[i].exit_code = -1;
        dcli_buf_init(&cjobs[i].out_buf);
        dcli_buf_init(&cjobs[i].err_buf);

        DadoVal jrec = dado_ext_list_get(jobs, i);
        if (!dado_ext_is_rec(jrec)) {
            dcli_batch_free_jobs(cjobs, njobs);
            return dado_ext_err("ARG_ERR", "dcli_exec_batch job item must be a record");
        }
        DadoVal v_bin = dado_ext_rec_get(jrec, "bin");
        DadoVal v_args = dado_ext_rec_get(jrec, "args");
        DadoVal v_cwd = dado_ext_rec_get(jrec, "cwd");
        if (!dado_ext_is_str(v_bin) || !dado_ext_is_list(v_args) ||
            (!dado_ext_is_none(v_cwd) && !dado_ext_is_str(v_cwd))) {
            dcli_batch_free_jobs(cjobs, njobs);
            return dado_ext_err("ARG_ERR", "dcli_exec_batch job requires { bin: str, args: list<str>, cwd: str? }");
        }
        size_t bin_len = 0u;
        const char* bin_s = dado_ext_as_str(v_bin, &bin_len);
        if (!bin_s || bin_len == 0u) {
            dcli_batch_free_jobs(cjobs, njobs);
            return dado_ext_err("ARG_ERR", "dcli_exec_batch job has empty bin");
        }
        size_t cwd_len = 0u;
        const char* cwd_s = dado_ext_is_str(v_cwd) ? dado_ext_as_str(v_cwd, &cwd_len) : NULL;
        if (cwd_s && cwd_len == 0u) cwd_s = NULL;

        size_t nargs = dado_ext_list_len(v_args);
        for (size_t a = 0u; a < nargs; a++) {
            if (!dado_ext_is_str(dado_ext_list_get(v_args, a))) {
                dcli_batch_free_jobs(cjobs, njobs);
                return dado_ext_err("ARG_ERR", "dcli_exec_batch job args must all be str");
            }
        }

#ifdef _WIN32
        DcliBuf cmd;
        dcli_buf_init(&cmd);
        bool ok_cmd = dcli_win_append_quoted_arg(&cmd, bin_s, bin_len);
        for (size_t a = 0u; a < nargs && ok_cmd; a++) {
            size_t alen = 0u;
            const char* as = dado_ext_as_str(dado_ext_list_get(v_args, a), &alen);
            ok_cmd = dcli_buf_push_byte(&cmd, ' ') && dcli_win_append_quoted_arg(&cmd, as ? as : "", alen);
        }
        if (!ok_cmd || !dcli_buf_push_byte(&cmd, 0u)) {
            dcli_buf_free(&cmd);
            dcli_batch_free_jobs(cjobs, njobs);
            return dado_ext_hard_err("VM_OOM", "out of memory");
        }
        cjobs[i].wcmd = dcli_utf8_to_wide((const char*)cmd.data, cmd.len - 1u);
        dcli_buf_free(&cmd);
        cjobs[i].wcwd = cwd_s ? dcli_utf8_to_wide(cwd_s, cwd_len) : NULL;
        if (!cjobs[i].wcmd || (cwd_s && !cjobs[i].wcwd)) {
            dcli_batch_free_jobs(cjobs, njobs);
            return dado_ext_err("ARG_ERR", "dcli_exec_batch invalid UTF-8 in command or cwd");
        }
#else
        char** argv_c = (char**)calloc(nargs + 2u, sizeof(char*));
        if (!argv_c) {
            dcli_batch_free_jobs(cjobs, njobs);
            return dado_ext_hard_err("VM_OOM", "out of memory");
        }
        cjobs[i].argv = argv_c;
        cjobs[i].argc = nargs + 1u;

        argv_c[0] = (char*)malloc(bin_len + 1u);
        if (!argv_c[0]) {
            dcli_batch_free_jobs(cjobs, njobs);
            return dado_ext_hard_err("VM_OOM", "out of memory");
        }
        memcpy(argv_c[0], bin_s, bin_len);
        argv_c[0][bin_len] = '\0';

        for (size_t a = 0u; a < nargs; a++) {
            size_t alen = 0u;
            const char* as = dado_ext_as_str(dado_ext_list_get(v_args, a), &alen);
            argv_c[a + 1u] = (char*)malloc(alen + 1u);
            if (!argv_c[a + 1u]) {
                dcli_batch_free_jobs(cjobs, njobs);
                return dado_ext_hard_err("VM_OOM", "out of memory");
            }
            if (alen > 0u && as) memcpy(argv_c[a + 1u], as, alen);
            argv_c[a + 1u][alen] = '\0';
        }
        argv_c[nargs + 1u] = NULL;

        if (cwd_s) {
            cjobs[i].cwd = (char*)malloc(cwd_len + 1u);
            if (!cjobs[i].cwd) {
                dcli_batch_free_jobs(cjobs, njobs);
                return dado_ext_hard_err("VM_OOM", "out of memory");
            }
            memcpy(cjobs[i].cwd, cwd_s, cwd_len);
            cjobs[i].cwd[cwd_len] = '\0';
        }
#endif
    }

#ifdef _WIN32
    DcliWinBatchCtx ctx;
    ctx.jobs = cjobs;
    ctx.njobs = njobs;
    ctx.next_idx = 0;
    InitializeCriticalSection(&ctx.spawn_lock);

    HANDLE threads[16];
    int created = 0;
    if (mp == 1) {
        (void)dcli_win_batch_worker(&ctx);
    } else {
        for (int w = 0; w < mp; w++) {
            HANDLE th = CreateThread(NULL, 0u, dcli_win_batch_worker, &ctx, 0u, NULL);
            if (th) {
                threads[created++] = th;
            }
        }
        if (created == 0) {
            (void)dcli_win_batch_worker(&ctx);
        } else {
            WaitForMultipleObjects((DWORD)created, threads, TRUE, INFINITE);
            for (int w = 0; w < created; w++) {
                CloseHandle(threads[w]);
            }
        }
    }
    DeleteCriticalSection(&ctx.spawn_lock);
#else
    DcliPosixBatchCtx ctx;
    ctx.jobs = cjobs;
    ctx.njobs = njobs;
    ctx.next_idx = 0u;
    pthread_mutex_init(&ctx.idx_lock, NULL);
    pthread_mutex_init(&ctx.spawn_lock, NULL);

    pthread_t threads[16];
    int created = 0;
    if (mp == 1) {
        (void)dcli_posix_batch_worker(&ctx);
    } else {
        for (int w = 0; w < mp; w++) {
            if (pthread_create(&threads[created], NULL, dcli_posix_batch_worker, &ctx) == 0) {
                created++;
            }
        }
        if (created == 0) {
            (void)dcli_posix_batch_worker(&ctx);
        } else {
            for (int w = 0; w < created; w++) {
                (void)pthread_join(threads[w], NULL);
            }
        }
    }
    pthread_mutex_destroy(&ctx.idx_lock);
    pthread_mutex_destroy(&ctx.spawn_lock);
#endif

    DadoVal res_list = dado_ext_list_new(njobs);
    for (size_t i = 0u; i < njobs; i++) {
        DadoVal rec = dado_ext_rec_new();
        dado_ext_rec_set(&rec, "code", dado_ext_int((int64_t)cjobs[i].exit_code));
        dado_ext_rec_set(&rec, "stdout",
            dado_ext_str(cjobs[i].out_buf.data ? (const char*)cjobs[i].out_buf.data : "",
                         cjobs[i].out_buf.len));
        dado_ext_rec_set(&rec, "stderr",
            dado_ext_str(cjobs[i].err_buf.data ? (const char*)cjobs[i].err_buf.data : "",
                         cjobs[i].err_buf.len));
        dado_ext_list_push(&res_list, rec);
    }
    dcli_batch_free_jobs(cjobs, njobs);
    return dado_ext_ok(res_list);
}
