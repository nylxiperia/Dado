/* ============================================================================
 * dado_rt.h — Self-Contained C99 Single-Header Runtime for Dado Native AOT
 * ============================================================================
 * Zero third-party dependencies. Compiles cleanly under:
 *   clang -std=c99 -O2 -Wall -Wextra -Werror -Wno-unused-function
 *
 * OWNERSHIP & PERCEUS RC CONVENTIONS (for codegen_c.dado):
 * 1. All `DadoVal` arguments passed by value are CONSUMED (owned by callee),
 *    EXCEPT in `DadoClosureFn(const DadoVal* env, int argc, const DadoVal* argv)`
 *    where `env` and `argv` are BORROWED (callee must retain if storing/returning).
 * 2. All `DadoVal` return values are OWNED (caller must release or consume).
 * 3. `DadoVal* slot` parameters are IN-OUT slots updated in-place (Perceus COW:
 *    mutated in-place when rc == 1, cloned when rc > 1).
 * 4. `*_ref` functions (`dado_eq_ref`, `dado_cmp_ref`, `dado_rec_get_cstr`, ...)
 *    BORROW their `const DadoVal*` inputs and never release them.
 * 5. `dado_move(&slot)` transfers ownership with ZERO RC traffic and sets slot
 *    to `DADO_NONE`. `dado_retain(v)` increments RC; `dado_release(v)` frees at 0.
 * 6. Static/immortal strings (empty, 128 ASCII chars) have `rc == UINT32_MAX`.
 *
 * ABI QUICK-REFERENCE:
 * [Values & RC]
 *   dado_none(), dado_bool(b), dado_int(i), dado_float(f),
 *   dado_val_str(cstr), dado_val_str_len(ptr, len), dado_val_path(cstr),
 *   dado_val_list(cap), dado_val_rec(), dado_val_variant(tag, has_p, payload),
 *   dado_val_ok(val), dado_val_err(code, detail), dado_val_err_msg(code, msg),
 *   dado_hard_err(code, msg), dado_val_closure(fn, env_len, env_vals, has_try)
 *   dado_retain(v), dado_release(v), dado_move(&slot), dado_assign(&slot, v)
 * [Guards & Error Propagation]
 *   dado_rt_init(), dado_rt_reset_guards(),
 *   dado_enter_frame(), dado_leave_frame(), dado_depth_fault(),
 *   dado_step(), dado_step_fault(),
 *   dado_is_hard_fault_code(code), dado_is_err(v), dado_is_hard_err(v),
 *   dado_is_soft_err(v), dado_try(v, &err), dado_or_else(v, fallback),
 *   dado_unwrap_ok(v), dado_match_ok(v, &out), dado_match_err(v, &out),
 *   dado_match_variant(v, tag, has_p, &out), dado_coalesce(v, fallback),
 *   dado_cell_boundary_err(v)
 * [Containers & Mutable Paths]
 *   dado_list_push(&slot, v), dado_list_pop(&slot), dado_list_set(&slot, i, v),
 *   dado_list_concat(a, b), dado_rec_set(&slot, k, v), dado_rec_set_cstr(&slot, k, v),
 *   dado_rec_remove(&slot, k), dado_rec_spread(&slot, src),
 *   dado_mut_field(&slot, key, &err), dado_mut_index(&slot, idx, &err)
 * [Operators & Indexing]
 *   dado_add, dado_sub, dado_mul, dado_div, dado_mod, dado_neg, dado_not,
 *   dado_truthy, dado_expect_bool, dado_eq_ref, dado_eq, dado_neq,
 *   dado_cmp_ref, dado_lt, dado_le, dado_gt, dado_ge,
 *   dado_get_field(obj, key), dado_get_len(obj), dado_index(obj, idx),
 *   dado_slice(obj, has_s, s, has_e, e),
 *   dado_to_str(v), dado_to_int(v), dado_to_float(v), dado_to_bool(v),
 *   dado_to_path(v), dado_fmt_concat(n, ...), dado_fmt_concat_n(n, arr)
 * [Builtins & HOFs]
 *   dado_closure_call(cl, argc, argv), dado_closure_call_ref(cl, argc, argv),
 *   dado_bi_ok, dado_bi_err, dado_bi_str, dado_bi_int, dado_bi_float,
 *   dado_bi_map, dado_bi_flat_map, dado_bi_filter_map, dado_bi_filter,
 *   dado_bi_fold, dado_bi_any, dado_bi_all, dado_bi_find, dado_bi_group_by,
 *   dado_bi_take, dado_bi_skip, dado_bi_slice, dado_bi_sort_by, dado_bi_sum,
 *   dado_bi_unique, dado_bi_reverse, dado_bi_keys, dado_bi_values, dado_bi_entries,
 *   dado_bi_len, dado_bi_contains, dado_bi_range, dado_bi_sort, dado_bi_flatten,
 *   dado_bi_abs, dado_bi_min, dado_bi_max, dado_bi_round, dado_bi_floor,
 *   dado_bi_ceil, dado_bi_sqrt, dado_bi_pow, dado_bi_clamp, dado_bi_some,
 *   dado_bi_is_ok, dado_bi_is_err, dado_bi_is_some, dado_bi_is_none,
 *   dado_bi_unwrap_or, dado_bi_zip, dado_bi_enumerate, dado_bi_from_entries,
 *   dado_bi_merge, dado_bi_type_of, dado_bi_assert, dado_list_count
 * [7-Pack Standard Library]
 *   txt:  dado_txt_{contains,count,replace,split,join,trim,lower,upper,lines,
 *                   words,starts_with,ends_with,regex_find,regex_replace,chars,
 *                   slice,index_of,char_code,from_char_code}
 *   data: dado_data_{from_json,to_json,from_toml,to_toml,from_csv,to_csv,hash}
 *   path: dado_path_{join,dir,name,stem,ext,is_abs,normalize}
 *   fs:   dado_fs_{find,read,exists,stat,write,append,mkdir,move,del}
 *   env:  dado_env_{get,has,cwd,os,arch}
 *   time: dado_time_{now,unix_ms,sleep_ms}
 *   exec: dado_exec_run(bin, args, cwd, timeout_ms, env)
 * [CLI Synthesizer & Coercion]
 *   DadoParamSpec, DadoEntrySpec, dado_coerce_value(v, type_desc),
 *   dado_cli_run(argc, argv, &spec)
 * ============================================================================ */

#ifndef DADO_RT_H
#define DADO_RT_H

#ifndef _CRT_SECURE_NO_WARNINGS
#define _CRT_SECURE_NO_WARNINGS
#endif

#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif

#include <ctype.h>
#include <errno.h>
#include <limits.h>
#include <math.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#if !defined(_WIN32_WINNT) || _WIN32_WINNT < 0x0600
#undef _WIN32_WINNT
#define _WIN32_WINNT 0x0600
#endif
#include <direct.h>
#include <io.h>
#include <sys/stat.h>
#include <windows.h>
#else
#include <dirent.h>
#include <fcntl.h>
#include <signal.h>
#include <sys/select.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>
#endif

/* ============================================================================
 * SECTION 0: Safe Allocators, Debug Leak Tracking & Dynamic Byte Buffer
 * ============================================================================ */

#ifdef DADO_RT_DEBUG_ALLOC
static size_t dado_debug_live_allocs = 0;
#endif

static void dado_oom_abort(void) {
    fputs("{\"ok\":false,\"code\":\"VM_OOM\",\"msg\":\"out of memory\"}\n", stderr);
    abort();
}

static size_t dado_checked_add_sz(size_t a, size_t b) {
    if (a > SIZE_MAX - b) dado_oom_abort();
    return a + b;
}

static size_t dado_checked_mul_sz(size_t a, size_t b) {
    if (a != 0 && b > SIZE_MAX / a) dado_oom_abort();
    return a * b;
}

static void* dado_malloc(size_t n) {
    if (n == 0) n = 1;
    void* p = malloc(n);
    if (!p) dado_oom_abort();
#ifdef DADO_RT_DEBUG_ALLOC
    dado_debug_live_allocs++;
#endif
    return p;
}

static void* dado_calloc(size_t nmemb, size_t sz) {
    size_t total = dado_checked_mul_sz(nmemb, sz);
    if (total == 0) total = 1;
    void* p = calloc(1, total);
    if (!p) dado_oom_abort();
#ifdef DADO_RT_DEBUG_ALLOC
    dado_debug_live_allocs++;
#endif
    return p;
}

static void* dado_realloc(void* p, size_t n) {
    if (n == 0) n = 1;
    if (!p) return dado_malloc(n);
    void* q = realloc(p, n);
    if (!q) dado_oom_abort();
    return q;
}

static void dado_free(void* p) {
    if (!p) return;
#ifdef DADO_RT_DEBUG_ALLOC
    if (dado_debug_live_allocs > 0) dado_debug_live_allocs--;
#endif
    free(p);
}

static inline void dado_safe_memcpy(void* dst, const void* src, size_t n) {
    if (n > 0) memcpy(dst, src, n);
}

static inline void dado_safe_memmove(void* dst, const void* src, size_t n) {
    if (n > 0) memmove(dst, src, n);
}

static inline int dado_safe_memcmp(const void* a, const void* b, size_t n) {
    if (n == 0) return 0;
    return memcmp(a, b, n);
}

/* Dynamic byte buffer */
typedef struct DadoBuf {
    char* data;
    size_t len;
    size_t cap;
} DadoBuf;

static void dado_buf_init(DadoBuf* b) {
    b->data = NULL;
    b->len = 0;
    b->cap = 0;
}

static void dado_buf_free(DadoBuf* b) {
    dado_free(b->data);
    b->data = NULL;
    b->len = 0;
    b->cap = 0;
}

static void dado_buf_reserve(DadoBuf* b, size_t extra) {
    size_t need = dado_checked_add_sz(dado_checked_add_sz(b->len, extra), 1);
    if (need <= b->cap) return;
    size_t new_cap = b->cap ? b->cap : 64;
    while (new_cap < need) {
        if (new_cap > SIZE_MAX / 2) {
            new_cap = need;
            break;
        }
        new_cap *= 2;
    }
    b->data = (char*)dado_realloc(b->data, new_cap);
    b->cap = new_cap;
}

static void dado_buf_push_char(DadoBuf* b, char c) {
    dado_buf_reserve(b, 1);
    b->data[b->len++] = c;
    b->data[b->len] = '\0';
}

static void dado_buf_push_mem(DadoBuf* b, const char* s, size_t n) {
    if (n == 0) return;
    dado_buf_reserve(b, n);
    dado_safe_memcpy(b->data + b->len, s, n);
    b->len += n;
    b->data[b->len] = '\0';
}

static void dado_buf_push_cstr(DadoBuf* b, const char* s) {
    if (!s) return;
    dado_buf_push_mem(b, s, strlen(s));
}

static void dado_buf_printf(DadoBuf* b, const char* fmt, ...) {
    va_list ap, ap2;
    va_start(ap, fmt);
    va_copy(ap2, ap);
    int need = vsnprintf(NULL, 0, fmt, ap);
    va_end(ap);
    if (need > 0) {
        dado_buf_reserve(b, (size_t)need);
        vsnprintf(b->data + b->len, (size_t)need + 1, fmt, ap2);
        b->len += (size_t)need;
    }
    va_end(ap2);
}

/* ============================================================================
 * SECTION 1: Core Value Model, UTF-8, Static Strings, Perceus RC & Guards
 * ============================================================================ */

typedef struct DadoStr DadoStr;
typedef struct DadoList DadoList;
typedef struct DadoRec DadoRec;
typedef struct DadoVar DadoVar;
typedef struct DadoBox DadoBox;
typedef struct DadoErr DadoErr;
typedef struct DadoClosure DadoClosure;

typedef enum DadoTag {
    DADO_NONE = 0,
    DADO_BOOL,
    DADO_INT,
    DADO_FLOAT,
    DADO_STR,
    DADO_PATH,
    DADO_LIST,
    DADO_REC,
    DADO_VARIANT,
    DADO_OK,
    DADO_ERR,
    DADO_CLOSURE
} DadoTag;

typedef struct DadoVal {
    DadoTag tag;
    union {
        bool b;
        int64_t i;
        double f;
        DadoStr* s;
        DadoList* l;
        DadoRec* r;
        DadoVar* v;
        DadoBox* ok;
        DadoErr* err;
        DadoClosure* cl;
    } as;
} DadoVal;

/* Compile-time size guarantee: DadoVal <= 24 bytes (16 bytes on 64-bit) */
typedef char dado_static_assert_val_size[(sizeof(DadoVal) <= 24) ? 1 : -1];

struct DadoStr {
    uint32_t rc;      /* UINT32_MAX => static immortal string */
    uint32_t len;     /* UTF-8 byte length */
    uint32_t hash;    /* FNV-1a 32-bit hash */
    uint8_t is_ascii; /* 1 if all bytes < 0x80 */
    const char* data; /* NUL-terminated UTF-8 payload (inline trailing bytes or static literal) */
};

struct DadoList {
    uint32_t rc;
    uint32_t len;
    uint32_t cap;
    DadoVal* items;
};

typedef struct DadoRecEntry {
    DadoStr* key;
    DadoVal val;
} DadoRecEntry;

struct DadoRec {
    uint32_t rc;
    uint32_t len;
    uint32_t cap;
    DadoRecEntry* entries;
    uint32_t bucket_cap; /* 0 when len <= 8 (linear scan); power of 2 when > 8 */
    int32_t* buckets;    /* -1 = empty; >= 0 = index into entries */
};

struct DadoVar {
    uint32_t rc;
    DadoStr* tag;
    uint8_t has_payload;
    DadoVal payload;
};

struct DadoBox {
    uint32_t rc;
    DadoVal val;
};

struct DadoErr {
    uint32_t rc;
    DadoStr* code;
    DadoStr* msg;
    DadoVal detail;
    uint8_t is_hard;
};

typedef DadoVal (*DadoClosureFn)(const DadoVal* env, int argc, const DadoVal* argv);

struct DadoClosure {
    uint32_t rc;
    DadoClosureFn fn;
    uint32_t env_len;
    uint8_t has_try;
    DadoVal* env;
};

/* Static immortal empty string, 128 ASCII single-char strings, and compile-time string pool */
static DadoStr dado_str_empty_obj = {
    UINT32_MAX, 0u, 2166136261u, 1u, ""
};

static char dado_str_ascii_chars[128][2];
static DadoStr dado_str_ascii_table[128];
static bool dado_str_ascii_inited = false;

static void dado_str_init_ascii_table(void) {
    if (dado_str_ascii_inited) return;
    for (uint32_t c = 0; c < 128; c++) {
        uint32_t h = (2166136261u ^ c) * 16777619u;
        dado_str_ascii_chars[c][0] = (char)c;
        dado_str_ascii_chars[c][1] = '\0';
        dado_str_ascii_table[c].rc = UINT32_MAX;
        dado_str_ascii_table[c].len = 1u;
        dado_str_ascii_table[c].hash = h;
        dado_str_ascii_table[c].is_ascii = 1u;
        dado_str_ascii_table[c].data = dado_str_ascii_chars[c];
    }
    dado_str_ascii_inited = true;
}

static inline DadoStr* dado_str_empty(void) {
    return &dado_str_empty_obj;
}

static DadoStr* dado_str_ascii_char(uint8_t b) {
    if (!dado_str_ascii_inited) dado_str_init_ascii_table();
    return &dado_str_ascii_table[b & 0x7Fu];
}

static uint32_t dado_fnv1a(const char* s, size_t len, uint8_t* out_ascii) {
    uint32_t h = 2166136261u;
    uint8_t asc = 1u;
    for (size_t i = 0; i < len; i++) {
        unsigned char b = (unsigned char)s[i];
        if (b >= 0x80u) asc = 0u;
        h ^= (uint32_t)b;
        h *= 16777619u;
    }
    if (out_ascii) *out_ascii = asc;
    return h;
}

static void dado_rt_init_str_pool(DadoStr* pool, size_t count) {
    for (size_t i = 0; i < count; i++) {
        pool[i].rc = UINT32_MAX;
        pool[i].hash = dado_fnv1a(pool[i].data, (size_t)pool[i].len, &pool[i].is_ascii);
    }
}

static DadoStr* dado_str_new_len(const char* s, size_t len) {
    if (len == 0) return dado_str_empty();
    if (len == 1 && (unsigned char)s[0] < 128u) {
        return dado_str_ascii_char((uint8_t)s[0]);
    }
    if (len > (size_t)(UINT32_MAX - 1u)) dado_oom_abort();
    size_t alloc_sz = dado_checked_add_sz(sizeof(DadoStr), dado_checked_add_sz(len, 1));
    DadoStr* ds = (DadoStr*)dado_malloc(alloc_sz);
    char* buf = (char*)(ds + 1);
    ds->rc = 1u;
    ds->len = (uint32_t)len;
    ds->hash = dado_fnv1a(s, len, &ds->is_ascii);
    dado_safe_memcpy(buf, s, len);
    buf[len] = '\0';
    ds->data = buf;
    return ds;
}

static DadoStr* dado_str_new(const char* s) {
    if (!s || !s[0]) return dado_str_empty();
    return dado_str_new_len(s, strlen(s));
}

static inline DadoStr* dado_str_retain(DadoStr* s) {
    if (s && s->rc != UINT32_MAX) s->rc++;
    return s;
}

static inline void dado_str_release(DadoStr* s) {
    if (!s || s->rc == UINT32_MAX) return;
    if (--s->rc == 0) dado_free(s);
}

static inline bool dado_str_eq(const DadoStr* a, const DadoStr* b) {
    if (a == b) return true;
    if (a->len != b->len || a->hash != b->hash) return false;
    return dado_safe_memcmp(a->data, b->data, a->len) == 0;
}

static bool dado_str_eq_cstr(const DadoStr* a, const char* b, size_t blen) {
    if (a->len != blen) return false;
    return dado_safe_memcmp(a->data, b, blen) == 0;
}

/* UTF-8 utilities */
static size_t dado_utf8_char_bytes(unsigned char b) {
    if (b < 0x80u) return 1;
    if ((b & 0xE0u) == 0xC0u) return 2;
    if ((b & 0xF0u) == 0xE0u) return 3;
    if ((b & 0xF8u) == 0xF0u) return 4;
    return 1;
}

static size_t dado_utf8_char_count(const DadoStr* s) {
    if (s->is_ascii) return (size_t)s->len;
    size_t count = 0;
    for (uint32_t i = 0; i < s->len; i++) {
        if (((unsigned char)s->data[i] & 0xC0u) != 0x80u) count++;
    }
    return count;
}

static size_t dado_utf8_count_slice(const char* s, size_t byte_len) {
    size_t count = 0;
    for (size_t i = 0; i < byte_len; i++) {
        if (((unsigned char)s[i] & 0xC0u) != 0x80u) count++;
    }
    return count;
}

static uint32_t dado_utf8_decode_one(const char* s, size_t len, size_t* pos) {
    size_t p = *pos;
    if (p >= len) return 0;
    unsigned char b0 = (unsigned char)s[p];
    if (b0 < 0x80u) {
        *pos = p + 1;
        return (uint32_t)b0;
    }
    if ((b0 & 0xE0u) == 0xC0u && p + 1 < len) {
        unsigned char b1 = (unsigned char)s[p + 1];
        if ((b1 & 0xC0u) == 0x80u) {
            *pos = p + 2;
            return (((uint32_t)(b0 & 0x1Fu)) << 6) | (uint32_t)(b1 & 0x3Fu);
        }
    } else if ((b0 & 0xF0u) == 0xE0u && p + 2 < len) {
        unsigned char b1 = (unsigned char)s[p + 1];
        unsigned char b2 = (unsigned char)s[p + 2];
        if ((b1 & 0xC0u) == 0x80u && (b2 & 0xC0u) == 0x80u) {
            *pos = p + 3;
            return (((uint32_t)(b0 & 0x0Fu)) << 12) | (((uint32_t)(b1 & 0x3Fu)) << 6) |
                   (uint32_t)(b2 & 0x3Fu);
        }
    } else if ((b0 & 0xF8u) == 0xF0u && p + 3 < len) {
        unsigned char b1 = (unsigned char)s[p + 1];
        unsigned char b2 = (unsigned char)s[p + 2];
        unsigned char b3 = (unsigned char)s[p + 3];
        if ((b1 & 0xC0u) == 0x80u && (b2 & 0xC0u) == 0x80u && (b3 & 0xC0u) == 0x80u) {
            *pos = p + 4;
            return (((uint32_t)(b0 & 0x07u)) << 18) | (((uint32_t)(b1 & 0x3Fu)) << 12) |
                   (((uint32_t)(b2 & 0x3Fu)) << 6) | (uint32_t)(b3 & 0x3Fu);
        }
    }
    *pos = p + 1;
    return 0xFFFDu;
}

static size_t dado_utf8_encode_one(uint32_t cp, char out[4]) {
    if (cp <= 0x7Fu) {
        out[0] = (char)cp;
        return 1;
    }
    if (cp <= 0x7FFu) {
        out[0] = (char)(0xC0u | (cp >> 6));
        out[1] = (char)(0x80u | (cp & 0x3Fu));
        return 2;
    }
    if (cp <= 0xFFFFu) {
        out[0] = (char)(0xE0u | (cp >> 12));
        out[1] = (char)(0x80u | ((cp >> 6) & 0x3Fu));
        out[2] = (char)(0x80u | (cp & 0x3Fu));
        return 3;
    }
    if (cp <= 0x10FFFFu) {
        out[0] = (char)(0xF0u | (cp >> 18));
        out[1] = (char)(0x80u | ((cp >> 12) & 0x3Fu));
        out[2] = (char)(0x80u | ((cp >> 6) & 0x3Fu));
        out[3] = (char)(0x80u | (cp & 0x3Fu));
        return 4;
    }
    return 0;
}

/* Forward declarations for recursive retain/release */
static inline DadoVal dado_retain(DadoVal v);
static void dado_release_heap(DadoVal v);
static inline void dado_release(DadoVal v);
static bool dado_rt_any_closure_created = false;

static inline DadoVal dado_none(void) {
    DadoVal v;
    v.tag = DADO_NONE;
    v.as.i = 0;
    return v;
}

static inline DadoVal dado_bool(bool b) {
    DadoVal v;
    v.tag = DADO_BOOL;
    v.as.b = b;
    return v;
}

static inline DadoVal dado_int(int64_t i) {
    DadoVal v;
    v.tag = DADO_INT;
    v.as.i = i;
    return v;
}

static inline DadoVal dado_float(double f) {
    DadoVal v;
    v.tag = DADO_FLOAT;
    v.as.f = f;
    return v;
}

static inline DadoVal dado_val_from_str(DadoStr* ds) {
    DadoVal v;
    v.tag = DADO_STR;
    v.as.s = ds;
    return v;
}

static inline DadoVal dado_val_from_path_str(DadoStr* ds) {
    DadoVal v;
    v.tag = DADO_PATH;
    v.as.s = ds;
    return v;
}

static inline DadoVal dado_val_str_static(DadoStr* ds) {
    DadoVal v;
    v.tag = DADO_STR;
    v.as.s = ds;
    return v;
}

static DadoVal dado_val_str_len(const char* s, size_t len) {
    return dado_val_from_str(dado_str_new_len(s, len));
}

static DadoVal dado_val_str(const char* s) {
    return dado_val_from_str(dado_str_new(s));
}

static DadoVal dado_val_path_len(const char* s, size_t len) {
    return dado_val_from_path_str(dado_str_new_len(s, len));
}

static DadoVal dado_val_path(const char* s) {
    return dado_val_from_path_str(dado_str_new(s));
}

static DadoVal dado_val_list(uint32_t cap) {
    DadoList* l = (DadoList*)dado_malloc(sizeof(DadoList));
    l->rc = 1u;
    l->len = 0u;
    l->cap = cap;
    l->items = cap > 0 ? (DadoVal*)dado_malloc(dado_checked_mul_sz((size_t)cap, sizeof(DadoVal))) : NULL;
    DadoVal v;
    v.tag = DADO_LIST;
    v.as.l = l;
    return v;
}

static DadoVal dado_val_rec_cap(uint32_t cap) {
    DadoRec* r = (DadoRec*)dado_malloc(sizeof(DadoRec));
    r->rc = 1u;
    r->len = 0u;
    r->cap = cap;
    r->entries = cap > 0 ? (DadoRecEntry*)dado_malloc(dado_checked_mul_sz((size_t)cap, sizeof(DadoRecEntry))) : NULL;
    r->bucket_cap = 0u;
    r->buckets = NULL;
    DadoVal v;
    v.tag = DADO_REC;
    v.as.r = r;
    return v;
}

static DadoVal dado_val_rec(void) {
    return dado_val_rec_cap(0u);
}

static DadoVal dado_val_variant_str(DadoStr* tag, bool has_payload, DadoVal payload) {
    DadoVar* vd = (DadoVar*)dado_malloc(sizeof(DadoVar));
    vd->rc = 1u;
    vd->tag = dado_str_retain(tag);
    vd->has_payload = has_payload ? 1u : 0u;
    vd->payload = has_payload ? payload : dado_none();
    DadoVal v;
    v.tag = DADO_VARIANT;
    v.as.v = vd;
    return v;
}

static DadoVal dado_val_variant(const char* tag, bool has_payload, DadoVal payload) {
    DadoVar* vd = (DadoVar*)dado_malloc(sizeof(DadoVar));
    vd->rc = 1u;
    vd->tag = dado_str_new(tag);
    vd->has_payload = has_payload ? 1u : 0u;
    vd->payload = has_payload ? payload : dado_none();
    DadoVal v;
    v.tag = DADO_VARIANT;
    v.as.v = vd;
    return v;
}

static DadoVal dado_val_ok(DadoVal inner) {
    DadoBox* b = (DadoBox*)dado_malloc(sizeof(DadoBox));
    b->rc = 1u;
    b->val = inner;
    DadoVal v;
    v.tag = DADO_OK;
    v.as.ok = b;
    return v;
}

static bool dado_is_hard_fault_code(const char* code) {
    if (!code) return false;
    return (strncmp(code, "VM", 2) == 0) ||
           (strncmp(code, "DIV", 3) == 0) ||
           (strncmp(code, "OVF", 3) == 0) ||
           (strncmp(code, "ISO", 3) == 0) ||
           (strncmp(code, "CAP", 3) == 0) ||
           (strncmp(code, "SELFHOST_", 9) == 0);
}

static DadoVal dado_val_err_full(const char* code, const char* msg, DadoVal detail, bool is_hard) {
    DadoErr* e = (DadoErr*)dado_malloc(sizeof(DadoErr));
    e->rc = 1u;
    e->code = dado_str_new(code ? code : "err");
    e->msg = dado_str_new(msg ? msg : "");
    e->detail = detail;
    e->is_hard = (is_hard || dado_is_hard_fault_code(e->code->data)) ? 1u : 0u;
    DadoVal v;
    v.tag = DADO_ERR;
    v.as.err = e;
    return v;
}

static DadoVal dado_val_err(const char* code, DadoVal detail) {
    const char* msg = "";
    if (detail.tag == DADO_STR || detail.tag == DADO_PATH) {
        msg = detail.as.s->data;
    }
    return dado_val_err_full(code, msg, detail, dado_is_hard_fault_code(code));
}

static DadoVal dado_val_err_msg(const char* code, const char* msg) {
    DadoStr* ms = dado_str_new(msg ? msg : "");
    DadoVal detail = dado_val_from_str(dado_str_retain(ms));
    DadoErr* e = (DadoErr*)dado_malloc(sizeof(DadoErr));
    e->rc = 1u;
    e->code = dado_str_new(code ? code : "err");
    e->msg = ms;
    e->detail = detail;
    e->is_hard = dado_is_hard_fault_code(e->code->data) ? 1u : 0u;
    DadoVal v;
    v.tag = DADO_ERR;
    v.as.err = e;
    return v;
}

static DadoVal dado_hard_err(const char* code, const char* msg) {
    DadoStr* ms = dado_str_new(msg ? msg : "");
    DadoVal detail = dado_val_from_str(dado_str_retain(ms));
    DadoErr* e = (DadoErr*)dado_malloc(sizeof(DadoErr));
    e->rc = 1u;
    e->code = dado_str_new(code ? code : "VM001");
    e->msg = ms;
    e->detail = detail;
    e->is_hard = 1u;
    DadoVal v;
    v.tag = DADO_ERR;
    v.as.err = e;
    return v;
}

static DadoVal dado_val_closure(DadoClosureFn fn, uint32_t env_len, const DadoVal* env_vals, bool has_try) {
    dado_rt_any_closure_created = true;
    DadoClosure* cl = (DadoClosure*)dado_malloc(sizeof(DadoClosure));
    cl->rc = 1u;
    cl->fn = fn;
    cl->env_len = env_len;
    cl->has_try = has_try ? 1u : 0u;
    if (env_len > 0) {
        cl->env = (DadoVal*)dado_malloc(dado_checked_mul_sz((size_t)env_len, sizeof(DadoVal)));
        for (uint32_t i = 0; i < env_len; i++) {
            cl->env[i] = dado_retain(env_vals[i]);
        }
    } else {
        cl->env = NULL;
    }
    DadoVal v;
    v.tag = DADO_CLOSURE;
    v.as.cl = cl;
    return v;
}

/* Perceus single-threaded RC primitives */
static void dado_retain_heap(DadoVal v) {
    switch (v.tag) {
        case DADO_STR:
        case DADO_PATH:
            if (v.as.s && v.as.s->rc != UINT32_MAX) v.as.s->rc++;
            break;
        case DADO_LIST:
            if (v.as.l) v.as.l->rc++;
            break;
        case DADO_REC:
            if (v.as.r) v.as.r->rc++;
            break;
        case DADO_VARIANT:
            if (v.as.v) v.as.v->rc++;
            break;
        case DADO_OK:
            if (v.as.ok) v.as.ok->rc++;
            break;
        case DADO_ERR:
            if (v.as.err) v.as.err->rc++;
            break;
        case DADO_CLOSURE:
            if (v.as.cl) v.as.cl->rc++;
            break;
        default:
            break;
    }
}

static inline DadoVal dado_retain(DadoVal v) {
    if (v.tag >= DADO_STR) dado_retain_heap(v);
    return v;
}

static void dado_release_heap(DadoVal v) {
    switch (v.tag) {
        case DADO_STR:
        case DADO_PATH:
            dado_str_release(v.as.s);
            break;
        case DADO_LIST: {
            DadoList* l = v.as.l;
            if (!l || --l->rc > 0) return;
            for (uint32_t i = 0; i < l->len; i++) {
                dado_release(l->items[i]);
            }
            dado_free(l->items);
            dado_free(l);
            break;
        }
        case DADO_REC: {
            DadoRec* r = v.as.r;
            if (!r || --r->rc > 0) return;
            for (uint32_t i = 0; i < r->len; i++) {
                dado_str_release(r->entries[i].key);
                dado_release(r->entries[i].val);
            }
            dado_free(r->entries);
            dado_free(r->buckets);
            dado_free(r);
            break;
        }
        case DADO_VARIANT: {
            DadoVar* vd = v.as.v;
            if (!vd || --vd->rc > 0) return;
            dado_str_release(vd->tag);
            if (vd->has_payload) dado_release(vd->payload);
            dado_free(vd);
            break;
        }
        case DADO_OK: {
            DadoBox* b = v.as.ok;
            if (!b || --b->rc > 0) return;
            dado_release(b->val);
            dado_free(b);
            break;
        }
        case DADO_ERR: {
            DadoErr* e = v.as.err;
            if (!e || --e->rc > 0) return;
            dado_str_release(e->code);
            dado_str_release(e->msg);
            dado_release(e->detail);
            dado_free(e);
            break;
        }
        case DADO_CLOSURE: {
            DadoClosure* cl = v.as.cl;
            if (!cl || --cl->rc > 0) return;
            for (uint32_t i = 0; i < cl->env_len; i++) {
                dado_release(cl->env[i]);
            }
            dado_free(cl->env);
            dado_free(cl);
            break;
        }
        default:
            break;
    }
}

static inline void dado_release(DadoVal v) {
    if (v.tag >= DADO_STR) dado_release_heap(v);
}

static inline DadoVal dado_move(DadoVal* slot) {
    DadoVal v = *slot;
    *slot = dado_none();
    return v;
}

static void dado_assign(DadoVal* slot, DadoVal new_val) {
    DadoVal old = *slot;
    *slot = new_val;
    if (old.tag >= DADO_STR) dado_release_heap(old);
}

static bool dado_contains_closure_depth(const DadoVal* v, int depth) {
    if (!v || depth > 64) return false;
    switch (v->tag) {
        case DADO_CLOSURE:
            return true;
        case DADO_LIST:
            for (uint32_t i = 0; i < v->as.l->len; i++) {
                if (dado_contains_closure_depth(&v->as.l->items[i], depth + 1)) return true;
            }
            return false;
        case DADO_REC:
            for (uint32_t i = 0; i < v->as.r->len; i++) {
                if (dado_contains_closure_depth(&v->as.r->entries[i].val, depth + 1)) return true;
            }
            return false;
        case DADO_VARIANT:
            return v->as.v->has_payload != 0u && dado_contains_closure_depth(&v->as.v->payload, depth + 1);
        case DADO_OK:
            return dado_contains_closure_depth(&v->as.ok->val, depth + 1);
        case DADO_ERR:
            return v->as.err && dado_contains_closure_depth(&v->as.err->detail, depth + 1);
        default:
            return false;
    }
}

static bool dado_contains_closure(const DadoVal* v) {
    if (!dado_rt_any_closure_created) return false;
    return dado_contains_closure_depth(v, 0);
}

static const char* dado_type_name(DadoTag tag) {
    switch (tag) {
        case DADO_NONE:    return "none";
        case DADO_BOOL:    return "bool";
        case DADO_INT:     return "int";
        case DADO_FLOAT:   return "float";
        case DADO_STR:     return "str";
        case DADO_PATH:    return "path";
        case DADO_LIST:    return "list";
        case DADO_REC:     return "record";
        case DADO_VARIANT: return "variant";
        case DADO_OK:      return "ok";
        case DADO_ERR:     return "err";
        case DADO_CLOSURE: return "fn";
        default:           return "unknown";
    }
}

/* Runtime recursion depth, loop step, and mutating-ops accounting */
#ifndef DADO_DEFAULT_MAX_DEPTH
#define DADO_DEFAULT_MAX_DEPTH 100u
#endif
#ifndef DADO_DEFAULT_MAX_STEPS
#define DADO_DEFAULT_MAX_STEPS 20000000ULL
#endif

static uint32_t dado_rt_depth = 0u;
static uint32_t dado_rt_max_depth = DADO_DEFAULT_MAX_DEPTH;
static uint64_t dado_rt_steps = 0ULL;
static uint64_t dado_rt_max_steps = DADO_DEFAULT_MAX_STEPS;
static size_t dado_rt_committed_ops = 0;
static struct {
    const char* name;
    size_t count;
} dado_rt_ops_table[6] = {
    {"fs.write", 0}, {"fs.append", 0}, {"fs.mkdir", 0},
    {"fs.move", 0},  {"fs.del", 0},    {"exec.run", 0}
};

static void dado_rt_record_op(const char* op_name) {
    dado_rt_committed_ops++;
    for (size_t i = 0; i < 6; i++) {
        if (strcmp(dado_rt_ops_table[i].name, op_name) == 0) {
            dado_rt_ops_table[i].count++;
            return;
        }
    }
}

static void dado_rt_reset_guards(void) {
    dado_rt_depth = 0u;
    dado_rt_steps = 0ULL;
    dado_rt_committed_ops = 0;
    dado_rt_any_closure_created = false;
    for (size_t i = 0; i < 6; i++) dado_rt_ops_table[i].count = 0;
}

static void dado_rt_init(void) {
    dado_str_init_ascii_table();
    dado_rt_reset_guards();
    const char* env_steps = getenv("DADO_MAX_STEPS");
    if (env_steps && env_steps[0]) {
        char* endp = NULL;
        unsigned long long v = strtoull(env_steps, &endp, 10);
        if (endp && *endp == '\0' && v > 0) dado_rt_max_steps = (uint64_t)v;
    }
    const char* env_depth = getenv("DADO_MAX_DEPTH");
    if (env_depth && env_depth[0]) {
        char* endp = NULL;
        unsigned long v = strtoul(env_depth, &endp, 10);
        if (endp && *endp == '\0' && v > 0 && v <= 100000UL) {
            dado_rt_max_depth = (uint32_t)v;
        }
    }
}

static inline bool dado_enter_frame(void) {
    if (dado_rt_depth >= dado_rt_max_depth) return false;
    dado_rt_depth++;
    return true;
}

static inline void dado_leave_frame(void) {
    if (dado_rt_depth > 0) dado_rt_depth--;
}

static DadoVal dado_depth_fault(void) {
    return dado_hard_err("VM004", "maximum call depth exceeded");
}

static inline bool dado_step(void) {
    if (++dado_rt_steps > dado_rt_max_steps) return false;
    return true;
}

static DadoVal dado_step_fault(void) {
    return dado_hard_err("VM005", "execution exceeded step limit");
}

/* Error inspection & hard-fault propagation helpers */
static inline bool dado_is_err(DadoVal v) {
    return v.tag == DADO_ERR;
}

static inline bool dado_is_hard_err(DadoVal v) {
    return v.tag == DADO_ERR && v.as.err && v.as.err->is_hard != 0u;
}

static inline bool dado_is_soft_err(DadoVal v) {
    return v.tag == DADO_ERR && v.as.err && v.as.err->is_hard == 0u;
}

static DadoVal dado_unwrap_ok(DadoVal v) {
    if (v.tag != DADO_OK) return v;
    DadoBox* b = v.as.ok;
    if (b->rc == 1u) {
        DadoVal inner = b->val;
        dado_free(b);
        return inner;
    }
    DadoVal inner = dado_retain(b->val);
    b->rc--;
    return inner;
}

/* For `expr?`: unwraps ok(v) or propagates err (soft or hard) in *out_err */
static DadoVal dado_try(DadoVal v, DadoVal* out_err) {
    if (v.tag == DADO_ERR) {
        *out_err = v;
        return dado_none();
    }
    *out_err = dado_none();
    return dado_unwrap_ok(v);
}

/* For `expr !? fallback`: NEVER swallows hard faults */
static DadoVal dado_or_else(DadoVal v, DadoVal fallback) {
    if (v.tag == DADO_ERR) {
        if (v.as.err->is_hard) {
            dado_release(fallback);
            return v;
        }
        dado_release(v);
        return fallback;
    }
    dado_release(fallback);
    return dado_unwrap_ok(v);
}

/* For `match expr { ok(x) => ..., err(e) => ... }`:
 * returns  1 if matched (sets *out_bound, consumes v)
 * returns  0 if not matched (does NOT consume v)
 * returns -1 if v is a HARD FAULT (sets *out_bound = v so caller propagates it!) */
static int dado_match_ok(DadoVal v, DadoVal* out_bound) {
    if (dado_is_hard_err(v)) {
        *out_bound = v;
        return -1;
    }
    if (v.tag == DADO_OK) {
        *out_bound = dado_unwrap_ok(v);
        return 1;
    }
    return 0;
}

static int dado_match_err(DadoVal v, DadoVal* out_bound) {
    if (dado_is_hard_err(v)) {
        *out_bound = v;
        return -1;
    }
    if (v.tag == DADO_ERR) {
        *out_bound = v;
        return 1;
    }
    return 0;
}

/* For `expr ?? fallback`: propagates hard faults */
static DadoVal dado_coalesce(DadoVal v, DadoVal fallback) {
    if (dado_is_hard_err(v)) {
        dado_release(fallback);
        return v;
    }
    if (v.tag == DADO_NONE) {
        return fallback;
    }
    dado_release(fallback);
    return v;
}

/* Across wire -> cell/wire boundary: non-hard-code faults become soft catchable errs,
 * while hard codes (VM*, DIV*, OVF*, ISO*, CAP*, SELFHOST_*) stay uncatchable hard faults. */
static DadoVal dado_cell_boundary_err(DadoVal v) {
    if (v.tag != DADO_ERR) return dado_val_ok(v);
    if (dado_is_hard_fault_code(v.as.err->code->data)) {
        return v;
    }
    if (v.as.err->is_hard == 0u) return v;
    if (v.as.err->rc == 1u) {
        v.as.err->is_hard = 0u;
        return v;
    }
    DadoVal soft = dado_val_err_full(
        v.as.err->code->data,
        v.as.err->msg->data,
        dado_retain(v.as.err->detail),
        false
    );
    dado_release(v);
    return soft;
}

/* ============================================================================
 * SECTION 2: Containers with Perceus In-Place Reuse (rc == 1) & Mutable Paths
 * ============================================================================ */

static DadoList* dado_list_clone(const DadoList* src) {
    uint32_t cap = src->len > 0 ? src->len : 0u;
    DadoList* dst = (DadoList*)dado_malloc(sizeof(DadoList));
    dst->rc = 1u;
    dst->len = src->len;
    dst->cap = cap;
    if (cap > 0) {
        dst->items = (DadoVal*)dado_malloc(dado_checked_mul_sz((size_t)cap, sizeof(DadoVal)));
        for (uint32_t i = 0; i < src->len; i++) {
            dst->items[i] = dado_retain(src->items[i]);
        }
    } else {
        dst->items = NULL;
    }
    return dst;
}

static DadoList* dado_list_make_unique(DadoVal* slot) {
    DadoList* l = slot->as.l;
    if (l->rc == 1u) return l;
    DadoList* cloned = dado_list_clone(l);
    l->rc--;
    slot->as.l = cloned;
    return cloned;
}

static void dado_list_grow(DadoList* l, uint32_t need) {
    if (need <= l->cap) return;
    uint32_t new_cap = l->cap ? l->cap : 4u;
    while (new_cap < need) {
        if (new_cap > UINT32_MAX / 2u) {
            new_cap = need;
            break;
        }
        new_cap *= 2u;
    }
    l->items = (DadoVal*)dado_realloc(l->items, dado_checked_mul_sz((size_t)new_cap, sizeof(DadoVal)));
    l->cap = new_cap;
}

static void dado_list_push_raw(DadoList* l, DadoVal item) {
    if (l->len == UINT32_MAX) dado_oom_abort();
    dado_list_grow(l, l->len + 1u);
    l->items[l->len++] = item;
}

static DadoVal dado_list_push(DadoVal* slot, DadoVal item) {
    if (dado_is_hard_err(item)) return item;
    if (slot->tag != DADO_LIST) {
        dado_release(item);
        return dado_hard_err("TYP005", "push expects list");
    }
    DadoList* l = dado_list_make_unique(slot);
    dado_list_push_raw(l, item);
    return dado_none();
}

static DadoVal dado_list_pop(DadoVal* slot) {
    if (slot->tag != DADO_LIST) {
        return dado_hard_err("TYP005", "pop expects list");
    }
    DadoList* l = dado_list_make_unique(slot);
    if (l->len == 0) return dado_none();
    return l->items[--l->len];
}

static DadoVal dado_list_set(DadoVal* slot, int64_t idx, DadoVal val) {
    if (dado_is_hard_err(val)) return val;
    if (slot->tag != DADO_LIST) {
        dado_release(val);
        return dado_hard_err("IDX002", "invalid index assignment target");
    }
    DadoList* l = slot->as.l;
    if (idx < 0 || (uint64_t)idx >= (uint64_t)l->len) {
        dado_release(val);
        return dado_hard_err("IDX001", "index out of bounds in assignment");
    }
    l = dado_list_make_unique(slot);
    dado_assign(&l->items[(uint32_t)idx], val);
    return dado_none();
}

static DadoVal dado_list_concat(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (a.tag != DADO_LIST || b.tag != DADO_LIST) {
        dado_release(a);
        dado_release(b);
        return dado_hard_err("TYP010", "list concat expects lists");
    }
    DadoList* la = a.as.l;
    DadoList* lb = b.as.l;
    if (lb->len == 0) { dado_release(b); return a; }
    if (la->len == 0) { dado_release(a); return b; }
    if (la->len > UINT32_MAX - lb->len) dado_oom_abort();
    uint32_t total = la->len + lb->len;
    if (la->rc == 1u) {
        dado_list_grow(la, total);
        if (lb->rc == 1u) {
            for (uint32_t i = 0; i < lb->len; i++) {
                la->items[la->len++] = lb->items[i];
            }
            lb->len = 0;
            dado_free(lb->items);
            dado_free(lb);
        } else {
            for (uint32_t i = 0; i < lb->len; i++) {
                la->items[la->len++] = dado_retain(lb->items[i]);
            }
            lb->rc--;
        }
        return a;
    }
    DadoVal out = dado_val_list(total);
    DadoList* lo = out.as.l;
    for (uint32_t i = 0; i < la->len; i++) lo->items[lo->len++] = dado_retain(la->items[i]);
    for (uint32_t i = 0; i < lb->len; i++) lo->items[lo->len++] = dado_retain(lb->items[i]);
    dado_release(a);
    dado_release(b);
    return out;
}

/* DadoRec: insertion-ordered, linear scan for <= 8 items, open-addressing hash index for > 8 */
#define DADO_REC_HASH_THRESHOLD 8u

static void dado_rec_rebuild_index(DadoRec* r, uint32_t min_buckets) {
    uint32_t bcap = 32u;
    while (bcap < min_buckets) {
        if (bcap > UINT32_MAX / 2u) dado_oom_abort();
        bcap *= 2u;
    }
    int32_t* buckets = (int32_t*)dado_malloc(dado_checked_mul_sz((size_t)bcap, sizeof(int32_t)));
    for (uint32_t i = 0; i < bcap; i++) buckets[i] = -1;
    uint32_t mask = bcap - 1u;
    for (uint32_t i = 0; i < r->len; i++) {
        uint32_t slot = r->entries[i].key->hash & mask;
        while (buckets[slot] >= 0) slot = (slot + 1u) & mask;
        buckets[slot] = (int32_t)i;
    }
    dado_free(r->buckets);
    r->buckets = buckets;
    r->bucket_cap = bcap;
}

static int32_t dado_rec_find_str(const DadoRec* r, const DadoStr* key) {
    if (r->len == 0) return -1;
    if (r->bucket_cap == 0) {
        for (uint32_t i = 0; i < r->len; i++) {
            if (dado_str_eq(r->entries[i].key, key)) return (int32_t)i;
        }
        return -1;
    }
    uint32_t mask = r->bucket_cap - 1u;
    uint32_t slot = key->hash & mask;
    for (;;) {
        int32_t idx = r->buckets[slot];
        if (idx < 0) return -1;
        if (dado_str_eq(r->entries[idx].key, key)) return idx;
        slot = (slot + 1u) & mask;
    }
}

static int32_t dado_rec_find_cstr(const DadoRec* r, const char* key, size_t klen) {
    if (r->len == 0) return -1;
    if (r->bucket_cap == 0) {
        for (uint32_t i = 0; i < r->len; i++) {
            if (dado_str_eq_cstr(r->entries[i].key, key, klen)) return (int32_t)i;
        }
        return -1;
    }
    uint32_t h = dado_fnv1a(key, klen, NULL);
    uint32_t mask = r->bucket_cap - 1u;
    uint32_t slot = h & mask;
    for (;;) {
        int32_t idx = r->buckets[slot];
        if (idx < 0) return -1;
        DadoStr* ek = r->entries[idx].key;
        if (ek->hash == h && dado_str_eq_cstr(ek, key, klen)) return idx;
        slot = (slot + 1u) & mask;
    }
}

static const DadoVal* dado_rec_get_str(const DadoRec* r, const DadoStr* key) {
    int32_t idx = dado_rec_find_str(r, key);
    return idx >= 0 ? &r->entries[idx].val : NULL;
}

static const DadoVal* dado_rec_get_cstr(const DadoRec* r, const char* key) {
    int32_t idx = dado_rec_find_cstr(r, key, strlen(key));
    return idx >= 0 ? &r->entries[idx].val : NULL;
}

static DadoRec* dado_rec_clone(const DadoRec* src) {
    DadoRec* dst = (DadoRec*)dado_malloc(sizeof(DadoRec));
    dst->rc = 1u;
    dst->len = src->len;
    dst->cap = src->len;
    dst->bucket_cap = 0u;
    dst->buckets = NULL;
    if (src->len > 0) {
        dst->entries = (DadoRecEntry*)dado_malloc(dado_checked_mul_sz((size_t)src->len, sizeof(DadoRecEntry)));
        for (uint32_t i = 0; i < src->len; i++) {
            dst->entries[i].key = dado_str_retain(src->entries[i].key);
            dst->entries[i].val = dado_retain(src->entries[i].val);
        }
        if (src->len > DADO_REC_HASH_THRESHOLD) {
            dado_rec_rebuild_index(dst, src->len * 2u);
        }
    } else {
        dst->entries = NULL;
    }
    return dst;
}

static DadoRec* dado_rec_make_unique(DadoVal* slot) {
    DadoRec* r = slot->as.r;
    if (r->rc == 1u) return r;
    DadoRec* cloned = dado_rec_clone(r);
    r->rc--;
    slot->as.r = cloned;
    return cloned;
}

/* Takes ownership of `key` and `val` */
static void dado_rec_put_owned(DadoRec* r, DadoStr* key, DadoVal val) {
    int32_t idx = dado_rec_find_str(r, key);
    if (idx >= 0) {
        dado_str_release(key);
        dado_assign(&r->entries[idx].val, val);
        return;
    }
    if (r->len == UINT32_MAX) dado_oom_abort();
    if (r->len >= r->cap) {
        uint32_t new_cap = r->cap ? (r->cap <= UINT32_MAX / 2u ? r->cap * 2u : UINT32_MAX) : 4u;
        r->entries = (DadoRecEntry*)dado_realloc(
            r->entries, dado_checked_mul_sz((size_t)new_cap, sizeof(DadoRecEntry))
        );
        r->cap = new_cap;
    }
    uint32_t new_idx = r->len++;
    r->entries[new_idx].key = key;
    r->entries[new_idx].val = val;
    if (r->len > DADO_REC_HASH_THRESHOLD) {
        if (r->bucket_cap == 0 || r->len * 2u >= r->bucket_cap) {
            dado_rec_rebuild_index(r, r->len * 2u + 8u);
        } else {
            uint32_t mask = r->bucket_cap - 1u;
            uint32_t slot = key->hash & mask;
            while (r->buckets[slot] >= 0) slot = (slot + 1u) & mask;
            r->buckets[slot] = (int32_t)new_idx;
        }
    }
}

static DadoVal dado_rec_set_str(DadoVal* slot, DadoStr* key, DadoVal val) {
    if (dado_is_hard_err(val)) return val;
    if (slot->tag != DADO_REC) {
        dado_release(val);
        return dado_hard_err("FLD003", "cannot assign field on non-record");
    }
    DadoRec* r = dado_rec_make_unique(slot);
    dado_rec_put_owned(r, dado_str_retain(key), val);
    return dado_none();
}

static DadoVal dado_rec_set_cstr(DadoVal* slot, const char* key, DadoVal val) {
    if (dado_is_hard_err(val)) return val;
    if (slot->tag != DADO_REC) {
        dado_release(val);
        return dado_hard_err("FLD003", "cannot assign field on non-record");
    }
    DadoRec* r = dado_rec_make_unique(slot);
    dado_rec_put_owned(r, dado_str_new(key), val);
    return dado_none();
}

static DadoVal dado_rec_set(DadoVal* slot, DadoVal key, DadoVal val) {
    if (dado_is_err(key)) { dado_release(val); return key; }
    if (dado_is_hard_err(val)) { dado_release(key); return val; }
    if (slot->tag != DADO_REC || (key.tag != DADO_STR && key.tag != DADO_PATH)) {
        dado_release(key);
        dado_release(val);
        return dado_hard_err("IDX002", "invalid record key or target");
    }
    DadoRec* r = dado_rec_make_unique(slot);
    DadoStr* ks = key.as.s;
    dado_rec_put_owned(r, ks, val);
    return dado_none();
}

static DadoVal dado_rec_remove(DadoVal* slot, DadoVal key) {
    if (dado_is_err(key)) return key;
    if (slot->tag != DADO_REC) {
        dado_release(key);
        return dado_hard_err("TYP005", "remove expects record/map");
    }
    if (key.tag != DADO_STR && key.tag != DADO_PATH) {
        dado_release(key);
        return dado_hard_err("IDX002", "remove expects str key");
    }
    int32_t idx = dado_rec_find_str(slot->as.r, key.as.s);
    dado_release(key);
    if (idx < 0) return dado_none();
    DadoRec* r = dado_rec_make_unique(slot);
    DadoVal removed = r->entries[idx].val;
    dado_str_release(r->entries[idx].key);
    uint32_t uidx = (uint32_t)idx;
    if (uidx + 1u < r->len) {
        dado_safe_memmove(
            &r->entries[uidx],
            &r->entries[uidx + 1u],
            (size_t)(r->len - uidx - 1u) * sizeof(DadoRecEntry)
        );
    }
    r->len--;
    if (r->len <= DADO_REC_HASH_THRESHOLD) {
        dado_free(r->buckets);
        r->buckets = NULL;
        r->bucket_cap = 0u;
    } else {
        dado_rec_rebuild_index(r, r->len * 2u);
    }
    return removed;
}

static DadoVal dado_rec_spread(DadoVal* dst_slot, DadoVal src) {
    if (dado_is_err(src)) return src;
    if (dst_slot->tag != DADO_REC) {
        dado_release(src);
        return dado_hard_err("TYP011", "record spread target must be record");
    }
    if (src.tag != DADO_REC) {
        dado_release(src);
        return dado_hard_err("TYP011", "record spread '...expr' expects record");
    }
    DadoRec* dst = dado_rec_make_unique(dst_slot);
    DadoRec* sr = src.as.r;
    if (sr->rc == 1u) {
        for (uint32_t i = 0; i < sr->len; i++) {
            dado_rec_put_owned(dst, sr->entries[i].key, sr->entries[i].val);
        }
        sr->len = 0;
        dado_free(sr->entries);
        dado_free(sr->buckets);
        dado_free(sr);
    } else {
        for (uint32_t i = 0; i < sr->len; i++) {
            dado_rec_put_owned(dst, dado_str_retain(sr->entries[i].key), dado_retain(sr->entries[i].val));
        }
        sr->rc--;
    }
    return dado_none();
}

/* Nested mutable path descent helpers (for p.a[i].b = v, p.xs.push(v), etc.) */
static DadoVal* dado_mut_field_str(DadoVal* slot, const DadoStr* key, DadoVal* out_err) {
    *out_err = dado_none();
    if (slot->tag != DADO_REC) {
        *out_err = dado_hard_err("FLD003", "cannot access field on non-record");
        return NULL;
    }
    int32_t idx = dado_rec_find_str(slot->as.r, key);
    if (idx < 0) {
        *out_err = dado_hard_err("FLD002", "record has no such field");
        return NULL;
    }
    DadoRec* r = dado_rec_make_unique(slot);
    return &r->entries[idx].val;
}

static DadoVal* dado_mut_field(DadoVal* slot, const char* key, DadoVal* out_err) {
    *out_err = dado_none();
    if (slot->tag != DADO_REC) {
        *out_err = dado_hard_err("FLD003", "cannot access field on non-record");
        return NULL;
    }
    size_t klen = strlen(key);
    int32_t idx = dado_rec_find_cstr(slot->as.r, key, klen);
    if (idx < 0) {
        *out_err = dado_hard_err("FLD002", "record has no such field");
        return NULL;
    }
    DadoRec* r = dado_rec_make_unique(slot);
    return &r->entries[idx].val;
}

static DadoVal* dado_mut_index(DadoVal* slot, DadoVal idx_val, DadoVal* out_err) {
    *out_err = dado_none();
    if (dado_is_err(idx_val)) {
        *out_err = idx_val;
        return NULL;
    }
    if (slot->tag == DADO_LIST && idx_val.tag == DADO_INT) {
        int64_t i = idx_val.as.i;
        if (i < 0 || (uint64_t)i >= (uint64_t)slot->as.l->len) {
            *out_err = dado_hard_err("IDX001", "index out of bounds in path mutation");
            return NULL;
        }
        DadoList* l = dado_list_make_unique(slot);
        return &l->items[(uint32_t)i];
    }
    if (slot->tag == DADO_REC && (idx_val.tag == DADO_STR || idx_val.tag == DADO_PATH)) {
        int32_t idx = dado_rec_find_str(slot->as.r, idx_val.as.s);
        dado_release(idx_val);
        if (idx < 0) {
            *out_err = dado_hard_err("FLD002", "record has no such field");
            return NULL;
        }
        DadoRec* r = dado_rec_make_unique(slot);
        return &r->entries[idx].val;
    }
    dado_release(idx_val);
    *out_err = dado_hard_err("IDX002", "invalid index in path mutation");
    return NULL;
}

static DadoVal dado_index_set(DadoVal* slot, DadoVal idx, DadoVal val) {
    if (dado_is_err(idx)) { dado_release(val); return idx; }
    if (dado_is_hard_err(val)) { dado_release(idx); return val; }
    if (slot->tag == DADO_LIST && idx.tag == DADO_INT) {
        return dado_list_set(slot, idx.as.i, val);
    }
    if (slot->tag == DADO_REC && (idx.tag == DADO_STR || idx.tag == DADO_PATH)) {
        return dado_rec_set(slot, idx, val);
    }
    dado_release(idx);
    dado_release(val);
    return dado_hard_err("IDX002", "invalid index assignment target");
}

/* ============================================================================
 * SECTION 3: Core Operators, Indexing, Slicing & Formatting
 * ============================================================================ */

/* Forward declarations for JSON formatting used in dado_to_str / dado_bi_str */
static void dado_json_write_val(DadoBuf* b, const DadoVal* v, bool pretty, int indent);

static inline bool dado_val_is_strlike(const DadoVal* v) {
    return v->tag == DADO_STR || v->tag == DADO_PATH;
}

static inline bool dado_val_as_double(const DadoVal* v, double* out) {
    if (v->tag == DADO_FLOAT) { *out = v->as.f; return true; }
    if (v->tag == DADO_INT)   { *out = (double)v->as.i; return true; }
    return false;
}

static bool dado_eq_ref_depth(const DadoVal* a, const DadoVal* b, int depth) {
    if (depth > 256) return false;
    if (a->tag == b->tag) {
        switch (a->tag) {
            case DADO_NONE:  return true;
            case DADO_BOOL:  return a->as.b == b->as.b;
            case DADO_INT:   return a->as.i == b->as.i;
            case DADO_FLOAT: return a->as.f == b->as.f;
            case DADO_STR:
            case DADO_PATH:  return dado_str_eq(a->as.s, b->as.s);
            case DADO_LIST: {
                const DadoList* la = a->as.l;
                const DadoList* lb = b->as.l;
                if (la == lb) return true;
                if (la->len != lb->len) return false;
                for (uint32_t i = 0; i < la->len; i++) {
                    if (!dado_eq_ref_depth(&la->items[i], &lb->items[i], depth + 1)) return false;
                }
                return true;
            }
            case DADO_REC: {
                const DadoRec* ra = a->as.r;
                const DadoRec* rb = b->as.r;
                if (ra == rb) return true;
                if (ra->len != rb->len) return false;
                for (uint32_t i = 0; i < ra->len; i++) {
                    int32_t j = dado_rec_find_str(rb, ra->entries[i].key);
                    if (j < 0) return false;
                    if (!dado_eq_ref_depth(&ra->entries[i].val, &rb->entries[j].val, depth + 1)) {
                        return false;
                    }
                }
                return true;
            }
            case DADO_VARIANT: {
                const DadoVar* va = a->as.v;
                const DadoVar* vb = b->as.v;
                if (va == vb) return true;
                if (!dado_str_eq(va->tag, vb->tag)) return false;
                if (va->has_payload != vb->has_payload) return false;
                if (!va->has_payload) return true;
                return dado_eq_ref_depth(&va->payload, &vb->payload, depth + 1);
            }
            default:
                return false;
        }
    }
    if (a->tag == DADO_INT && b->tag == DADO_FLOAT) return (double)a->as.i == b->as.f;
    if (a->tag == DADO_FLOAT && b->tag == DADO_INT) return a->as.f == (double)b->as.i;
    if (dado_val_is_strlike(a) && dado_val_is_strlike(b)) return dado_str_eq(a->as.s, b->as.s);
    return false;
}

static bool dado_eq_ref(const DadoVal* a, const DadoVal* b) {
    return dado_eq_ref_depth(a, b, 0);
}

static int dado_cmp_ref(const DadoVal* a, const DadoVal* b) {
    if (a->tag == DADO_INT && b->tag == DADO_INT) {
        return (a->as.i < b->as.i) ? -1 : (a->as.i > b->as.i ? 1 : 0);
    }
    double fa = 0.0, fb = 0.0;
    if (dado_val_as_double(a, &fa) && dado_val_as_double(b, &fb)) {
        if (fa < fb) return -1;
        if (fa > fb) return 1;
        return 0;
    }
    if (dado_val_is_strlike(a) && dado_val_is_strlike(b)) {
        const DadoStr* sa = a->as.s;
        const DadoStr* sb = b->as.s;
        size_t min_len = sa->len < sb->len ? sa->len : sb->len;
        int c = dado_safe_memcmp(sa->data, sb->data, min_len);
        if (c != 0) return c < 0 ? -1 : 1;
        return (sa->len < sb->len) ? -1 : (sa->len > sb->len ? 1 : 0);
    }
    if (a->tag == DADO_BOOL && b->tag == DADO_BOOL) {
        return (int)a->as.b - (int)b->as.b;
    }
    return 0;
}

static DadoVal dado_eq(DadoVal a, DadoVal b) {
    if (dado_is_hard_err(a)) { dado_release(b); return a; }
    if (dado_is_hard_err(b)) { dado_release(a); return b; }
    bool res = dado_eq_ref(&a, &b);
    dado_release(a);
    dado_release(b);
    return dado_bool(res);
}

static DadoVal dado_neq(DadoVal a, DadoVal b) {
    if (dado_is_hard_err(a)) { dado_release(b); return a; }
    if (dado_is_hard_err(b)) { dado_release(a); return b; }
    bool res = !dado_eq_ref(&a, &b);
    dado_release(a);
    dado_release(b);
    return dado_bool(res);
}

static DadoVal dado_lt(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    bool res = dado_cmp_ref(&a, &b) < 0;
    dado_release(a);
    dado_release(b);
    return dado_bool(res);
}

static DadoVal dado_le(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    bool res = dado_cmp_ref(&a, &b) <= 0;
    dado_release(a);
    dado_release(b);
    return dado_bool(res);
}

static DadoVal dado_gt(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    bool res = dado_cmp_ref(&a, &b) > 0;
    dado_release(a);
    dado_release(b);
    return dado_bool(res);
}

static DadoVal dado_ge(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    bool res = dado_cmp_ref(&a, &b) >= 0;
    dado_release(a);
    dado_release(b);
    return dado_bool(res);
}

static inline bool dado_checked_i64_add(int64_t a, int64_t b, int64_t* out) {
    if ((b > 0 && a > INT64_MAX - b) || (b < 0 && a < INT64_MIN - b)) return false;
    *out = a + b;
    return true;
}

static inline bool dado_checked_i64_sub(int64_t a, int64_t b, int64_t* out) {
    if ((b < 0 && a > INT64_MAX + b) || (b > 0 && a < INT64_MIN + b)) return false;
    *out = a - b;
    return true;
}

static inline bool dado_checked_i64_mul(int64_t a, int64_t b, int64_t* out) {
    if (a == 0 || b == 0) { *out = 0; return true; }
    if (a > 0) {
        if (b > 0) { if (a > INT64_MAX / b) return false; }
        else       { if (b < INT64_MIN / a) return false; }
    } else {
        if (b > 0) { if (a < INT64_MIN / b) return false; }
        else       { if (a < INT64_MAX / b) return false; }
    }
    *out = a * b;
    return true;
}

static DadoVal dado_add(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (a.tag == DADO_INT && b.tag == DADO_INT) {
        int64_t r = 0;
        if (!dado_checked_i64_add(a.as.i, b.as.i, &r)) {
            return dado_hard_err("OVF001", "integer addition overflow");
        }
        return dado_int(r);
    }
    double fa = 0.0, fb = 0.0;
    if (dado_val_as_double(&a, &fa) && dado_val_as_double(&b, &fb)) {
        return dado_float(fa + fb);
    }
    if (dado_val_is_strlike(&a) && dado_val_is_strlike(&b)) {
        DadoStr* sa = a.as.s;
        DadoStr* sb = b.as.s;
        if (sa->len == 0) { dado_release(a); b.tag = DADO_STR; return b; }
        if (sb->len == 0) { dado_release(b); a.tag = DADO_STR; return a; }
        size_t total = dado_checked_add_sz((size_t)sa->len, (size_t)sb->len);
        if (total > (size_t)(UINT32_MAX - 1u)) dado_oom_abort();
        size_t alloc_sz = dado_checked_add_sz(sizeof(DadoStr), dado_checked_add_sz(total, 1));
        DadoStr* ds = (DadoStr*)dado_malloc(alloc_sz);
        char* buf = (char*)(ds + 1);
        ds->rc = 1u;
        ds->len = (uint32_t)total;
        dado_safe_memcpy(buf, sa->data, sa->len);
        dado_safe_memcpy(buf + sa->len, sb->data, sb->len);
        buf[total] = '\0';
        ds->data = buf;
        ds->hash = dado_fnv1a(buf, total, &ds->is_ascii);
        dado_release(a);
        dado_release(b);
        return dado_val_from_str(ds);
    }
    if (a.tag == DADO_LIST && b.tag == DADO_LIST) {
        return dado_list_concat(a, b);
    }
    dado_release(a);
    dado_release(b);
    return dado_hard_err("TYP010", "invalid '+' operands");
}

static DadoVal dado_sub(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (a.tag == DADO_INT && b.tag == DADO_INT) {
        int64_t r = 0;
        if (!dado_checked_i64_sub(a.as.i, b.as.i, &r)) {
            return dado_hard_err("OVF001", "integer subtraction overflow");
        }
        return dado_int(r);
    }
    double fa = 0.0, fb = 0.0;
    if (dado_val_as_double(&a, &fa) && dado_val_as_double(&b, &fb)) {
        return dado_float(fa - fb);
    }
    dado_release(a);
    dado_release(b);
    return dado_hard_err("TYP010", "invalid '-' operands");
}

static DadoVal dado_mul(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (a.tag == DADO_INT && b.tag == DADO_INT) {
        int64_t r = 0;
        if (!dado_checked_i64_mul(a.as.i, b.as.i, &r)) {
            return dado_hard_err("OVF001", "integer multiplication overflow");
        }
        return dado_int(r);
    }
    double fa = 0.0, fb = 0.0;
    if (dado_val_as_double(&a, &fa) && dado_val_as_double(&b, &fb)) {
        return dado_float(fa * fb);
    }
    dado_release(a);
    dado_release(b);
    return dado_hard_err("TYP010", "invalid '*' operands");
}

static DadoVal dado_div(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (a.tag == DADO_INT && b.tag == DADO_INT) {
        if (b.as.i == 0) return dado_hard_err("DIV001", "division by zero");
        if (a.as.i == INT64_MIN && b.as.i == -1) {
            return dado_hard_err("OVF001", "integer division overflow");
        }
        return dado_int(a.as.i / b.as.i);
    }
    double fa = 0.0, fb = 0.0;
    if (dado_val_as_double(&a, &fa) && dado_val_as_double(&b, &fb)) {
        if (fb == 0.0) return dado_hard_err("DIV001", "division by zero");
        return dado_float(fa / fb);
    }
    dado_release(a);
    dado_release(b);
    return dado_hard_err("TYP010", "invalid '/' operands");
}

static DadoVal dado_mod(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (a.tag == DADO_INT && b.tag == DADO_INT) {
        if (b.as.i == 0) return dado_hard_err("DIV001", "modulo by zero");
        if (a.as.i == INT64_MIN && b.as.i == -1) {
            return dado_hard_err("OVF001", "integer modulo overflow");
        }
        return dado_int(a.as.i % b.as.i);
    }
    dado_release(a);
    dado_release(b);
    return dado_hard_err("TYP010", "invalid '%' operands");
}

static DadoVal dado_neg(DadoVal a) {
    if (dado_is_err(a)) return a;
    if (a.tag == DADO_INT) {
        if (a.as.i == INT64_MIN) return dado_hard_err("OVF001", "integer negation overflow");
        return dado_int(-a.as.i);
    }
    if (a.tag == DADO_FLOAT) return dado_float(-a.as.f);
    dado_release(a);
    return dado_hard_err("TYP002", "invalid unary '-' operand");
}

static DadoVal dado_not(DadoVal a) {
    if (dado_is_err(a)) return a;
    if (a.tag == DADO_BOOL) return dado_bool(!a.as.b);
    dado_release(a);
    return dado_hard_err("TYP002", "invalid unary '!' operand");
}

static bool dado_truthy(DadoVal v) {
    bool res = false;
    switch (v.tag) {
        case DADO_NONE:  res = false; break;
        case DADO_BOOL:  res = v.as.b; break;
        case DADO_INT:   res = v.as.i != 0; break;
        case DADO_FLOAT: res = (v.as.f != 0.0) && !isnan(v.as.f); break;
        case DADO_STR:
        case DADO_PATH:  res = v.as.s->len > 0; break;
        case DADO_LIST:  res = v.as.l->len > 0; break;
        case DADO_REC:   res = v.as.r->len > 0; break;
        default:         res = true; break;
    }
    dado_release(v);
    return res;
}

/* Strict bool check for if / while / && / || (returns 1=true, 0=false, -1=err in *out_err) */
static int dado_expect_bool(DadoVal v, const char* code, const char* msg, DadoVal* out_err) {
    if (dado_is_err(v)) {
        *out_err = v;
        return -1;
    }
    if (v.tag == DADO_BOOL) {
        *out_err = dado_none();
        return v.as.b ? 1 : 0;
    }
    dado_release(v);
    *out_err = dado_hard_err(code ? code : "TYP004", msg ? msg : "condition requires bool");
    return -1;
}

/* Field access, .len, indexing, slicing */
static DadoVal dado_get_len(DadoVal obj) {
    if (dado_is_err(obj)) return obj;
    DadoVal res;
    switch (obj.tag) {
        case DADO_LIST:
            res = dado_int((int64_t)obj.as.l->len);
            break;
        case DADO_STR:
        case DADO_PATH:
            res = dado_int((int64_t)dado_utf8_char_count(obj.as.s));
            break;
        case DADO_REC: {
            const DadoVal* fv = dado_rec_get_cstr(obj.as.r, "len");
            res = fv ? dado_retain(*fv) : dado_int((int64_t)obj.as.r->len);
            break;
        }
        default:
            res = dado_hard_err("FLD003", "cannot access '.len' on value");
            break;
    }
    dado_release(obj);
    return res;
}

static DadoVal dado_get_field_str(DadoVal obj, const DadoStr* key) {
    if (obj.tag == DADO_REC) {
        int32_t idx = dado_rec_find_str(obj.as.r, key);
        if (idx >= 0) {
            DadoVal res = dado_retain(obj.as.r->entries[idx].val);
            dado_release(obj);
            return res;
        }
        if (key->len == 3 && memcmp(key->data, "len", 3) == 0) {
            int64_t n = (int64_t)obj.as.r->len;
            dado_release(obj);
            return dado_int(n);
        }
        dado_release(obj);
        return dado_hard_err("FLD002", "record has no such field");
    }
    if (obj.tag == DADO_ERR) {
        if (obj.as.err->is_hard) return obj;
        if (key->len == 4 && memcmp(key->data, "code", 4) == 0) {
            DadoVal res = dado_val_from_str(dado_str_retain(obj.as.err->code));
            dado_release(obj);
            return res;
        }
        if (key->len == 6 && memcmp(key->data, "detail", 6) == 0) {
            DadoVal res = dado_retain(obj.as.err->detail);
            dado_release(obj);
            return res;
        }
        dado_release(obj);
        return dado_hard_err("FLD003", "cannot access field on err");
    }
    if (key->len == 3 && memcmp(key->data, "len", 3) == 0) {
        return dado_get_len(obj);
    }
    dado_release(obj);
    return dado_hard_err("FLD003", "cannot access field on value");
}

static DadoVal dado_get_field(DadoVal obj, const char* key) {
    if (obj.tag == DADO_ERR) {
        if (obj.as.err->is_hard) return obj;
        if (strcmp(key, "code") == 0) {
            DadoVal res = dado_val_from_str(dado_str_retain(obj.as.err->code));
            dado_release(obj);
            return res;
        }
        if (strcmp(key, "detail") == 0) {
            DadoVal res = dado_retain(obj.as.err->detail);
            dado_release(obj);
            return res;
        }
        dado_release(obj);
        return dado_hard_err("FLD003", "cannot access field on err");
    }
    if (obj.tag == DADO_REC) {
        int32_t idx = dado_rec_find_cstr(obj.as.r, key, strlen(key));
        if (idx >= 0) {
            DadoVal res = dado_retain(obj.as.r->entries[idx].val);
            dado_release(obj);
            return res;
        }
        if (strcmp(key, "len") == 0) {
            int64_t n = (int64_t)obj.as.r->len;
            dado_release(obj);
            return dado_int(n);
        }
        dado_release(obj);
        return dado_hard_err("FLD002", "record has no such field");
    }
    if (strcmp(key, "len") == 0) {
        return dado_get_len(obj);
    }
    dado_release(obj);
    return dado_hard_err("FLD003", "cannot access field on value");
}

static DadoVal dado_index(DadoVal obj, DadoVal idx) {
    if (dado_is_err(obj)) { dado_release(idx); return obj; }
    if (dado_is_err(idx)) { dado_release(obj); return idx; }
    if (obj.tag == DADO_LIST && idx.tag == DADO_INT) {
        int64_t i = idx.as.i;
        if (i < 0 || (uint64_t)i >= (uint64_t)obj.as.l->len) {
            dado_release(obj);
            return dado_hard_err("IDX001", "index out of bounds");
        }
        DadoVal res = dado_retain(obj.as.l->items[(uint32_t)i]);
        dado_release(obj);
        return res;
    }
    if (dado_val_is_strlike(&obj) && idx.tag == DADO_INT) {
        int64_t i = idx.as.i;
        const DadoStr* s = obj.as.s;
        if (i >= 0 && (uint64_t)i < (uint64_t)s->len) {
            if (s->is_ascii) {
                uint8_t b = (uint8_t)s->data[(uint32_t)i];
                dado_release(obj);
                return dado_val_from_str(dado_str_ascii_char(b));
            }
            size_t pos = 0;
            int64_t cur = 0;
            while (pos < s->len) {
                size_t start_p = pos;
                (void)dado_utf8_decode_one(s->data, s->len, &pos);
                if (cur == i) {
                    DadoVal res = dado_val_str_len(s->data + start_p, pos - start_p);
                    dado_release(obj);
                    return res;
                }
                cur++;
            }
        }
        dado_release(obj);
        return dado_hard_err("IDX001", "string index out of bounds");
    }
    if (obj.tag == DADO_REC && dado_val_is_strlike(&idx)) {
        int32_t pos = dado_rec_find_str(obj.as.r, idx.as.s);
        DadoVal res = pos >= 0 ? dado_retain(obj.as.r->entries[pos].val) : dado_none();
        dado_release(obj);
        dado_release(idx);
        return res;
    }
    dado_release(obj);
    dado_release(idx);
    return dado_hard_err("IDX002", "invalid index operation");
}

static DadoVal dado_str_slice_impl(const DadoStr* s, bool has_start, int64_t start, bool has_end, int64_t end) {
    int64_t s_clamped = (has_start && start > 0) ? start : 0;
    if ((uint64_t)s_clamped >= (uint64_t)s->len) {
        return dado_val_from_str(dado_str_empty());
    }
    if (has_end && end <= s_clamped) {
        return dado_val_from_str(dado_str_empty());
    }
    if (s->is_ascii) {
        size_t s_idx = (size_t)s_clamped;
        size_t e_idx = s->len;
        if (has_end && (uint64_t)end < (uint64_t)e_idx) e_idx = (size_t)end;
        if (e_idx <= s_idx) return dado_val_from_str(dado_str_empty());
        return dado_val_str_len(s->data + s_idx, e_idx - s_idx);
    }
    size_t pos = 0;
    int64_t ch_idx = 0;
    while (pos < s->len && ch_idx < s_clamped) {
        (void)dado_utf8_decode_one(s->data, s->len, &pos);
        ch_idx++;
    }
    if (pos >= s->len) return dado_val_from_str(dado_str_empty());
    size_t start_byte = pos;
    if (!has_end) {
        return dado_val_str_len(s->data + start_byte, (size_t)s->len - start_byte);
    }
    while (pos < s->len && ch_idx < end) {
        (void)dado_utf8_decode_one(s->data, s->len, &pos);
        ch_idx++;
    }
    return dado_val_str_len(s->data + start_byte, pos - start_byte);
}

static DadoVal dado_slice(DadoVal obj, bool has_start, int64_t start, bool has_end, int64_t end) {
    if (dado_is_err(obj)) return obj;
    if (obj.tag == DADO_LIST) {
        const DadoList* l = obj.as.l;
        int64_t len = (int64_t)l->len;
        int64_t s_i = has_start ? start : 0;
        if (s_i < 0) s_i = 0;
        if (s_i > len) s_i = len;
        int64_t e_i = has_end ? end : len;
        if (e_i < s_i) e_i = s_i;
        if (e_i > len) e_i = len;
        uint32_t count = (uint32_t)(e_i - s_i);
        DadoVal out = dado_val_list(count);
        for (uint32_t i = 0; i < count; i++) {
            out.as.l->items[i] = dado_retain(l->items[(uint32_t)s_i + i]);
        }
        out.as.l->len = count;
        dado_release(obj);
        return out;
    }
    if (dado_val_is_strlike(&obj)) {
        DadoVal out = dado_str_slice_impl(obj.as.s, has_start, start, has_end, end);
        dado_release(obj);
        return out;
    }
    dado_release(obj);
    return dado_hard_err("IDX002", "cannot slice value");
}

/* Display / f-string / conversion helpers */
static void dado_write_display_val(DadoBuf* b, const DadoVal* v) {
    if (v->tag == DADO_STR || v->tag == DADO_PATH) {
        dado_buf_push_mem(b, v->as.s->data, v->as.s->len);
    } else if (v->tag == DADO_NONE) {
        dado_buf_push_mem(b, "none", 4);
    } else {
        dado_json_write_val(b, v, false, 0);
    }
}

static DadoVal dado_to_str(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    if (v.tag == DADO_STR) return v;
    if (v.tag == DADO_PATH) { v.tag = DADO_STR; return v; }
    if (v.tag == DADO_NONE) return dado_val_str("none");
    DadoBuf b;
    dado_buf_init(&b);
    dado_json_write_val(&b, &v, false, 0);
    DadoVal out = dado_val_str_len(b.data ? b.data : "", b.len);
    dado_buf_free(&b);
    dado_release(v);
    return out;
}

static DadoVal dado_fmt_concat_n(int count, DadoVal* parts) {
    DadoBuf b;
    dado_buf_init(&b);
    DadoVal err = dado_none();
    for (int i = 0; i < count; i++) {
        if (!dado_is_err(err) && dado_is_hard_err(parts[i])) {
            err = dado_move(&parts[i]);
        } else if (!dado_is_err(err)) {
            dado_write_display_val(&b, &parts[i]);
            dado_release(dado_move(&parts[i]));
        } else {
            dado_release(dado_move(&parts[i]));
        }
    }
    if (dado_is_err(err)) {
        dado_buf_free(&b);
        return err;
    }
    DadoVal out = dado_val_str_len(b.data ? b.data : "", b.len);
    dado_buf_free(&b);
    return out;
}

static DadoVal dado_fmt_concat(int count, ...) {
    DadoBuf b;
    dado_buf_init(&b);
    DadoVal err = dado_none();
    va_list ap;
    va_start(ap, count);
    for (int i = 0; i < count; i++) {
        DadoVal v = va_arg(ap, DadoVal);
        if (!dado_is_err(err) && dado_is_hard_err(v)) {
            err = v;
        } else if (!dado_is_err(err)) {
            dado_write_display_val(&b, &v);
            dado_release(v);
        } else {
            dado_release(v);
        }
    }
    va_end(ap);
    if (dado_is_err(err)) {
        dado_buf_free(&b);
        return err;
    }
    DadoVal out = dado_val_str_len(b.data ? b.data : "", b.len);
    dado_buf_free(&b);
    return out;
}

static DadoVal dado_to_bool(DadoVal v) {
    if (dado_is_err(v)) return v;
    return dado_bool(dado_truthy(v));
}

static DadoVal dado_to_path(DadoVal v) {
    if (dado_is_err(v)) return v;
    if (v.tag == DADO_PATH) return v;
    if (v.tag == DADO_STR) { v.tag = DADO_PATH; return v; }
    DadoVal s = dado_to_str(v);
    if (s.tag == DADO_STR) s.tag = DADO_PATH;
    return s;
}

/* Variant matching helper (matches DadoVar, unit string, or single-key externally-tagged record) */
static int dado_match_variant_str(DadoVal v, const DadoStr* tag, bool has_payload, DadoVal* out_payload) {
    if (dado_is_hard_err(v)) {
        *out_payload = v;
        return -1;
    }
    if (v.tag == DADO_VARIANT) {
        if (dado_str_eq(v.as.v->tag, tag) && (v.as.v->has_payload != 0u) == has_payload) {
            if (has_payload) {
                if (v.as.v->rc == 1u) {
                    *out_payload = v.as.v->payload;
                    dado_str_release(v.as.v->tag);
                    dado_free(v.as.v);
                } else {
                    *out_payload = dado_retain(v.as.v->payload);
                    v.as.v->rc--;
                }
            } else {
                *out_payload = dado_none();
                dado_release(v);
            }
            return 1;
        }
        return 0;
    }
    if (!has_payload && v.tag == DADO_STR) {
        if (dado_str_eq(v.as.s, tag)) {
            *out_payload = dado_none();
            dado_release(v);
            return 1;
        }
        return 0;
    }
    if (has_payload && v.tag == DADO_REC && v.as.r->len == 1u) {
        if (dado_str_eq(v.as.r->entries[0].key, tag)) {
            *out_payload = dado_retain(v.as.r->entries[0].val);
            dado_release(v);
            return 1;
        }
        return 0;
    }
    return 0;
}

static int dado_match_variant(DadoVal v, const char* tag, bool has_payload, DadoVal* out_payload) {
    if (dado_is_hard_err(v)) {
        *out_payload = v;
        return -1;
    }
    size_t tlen = strlen(tag);
    if (v.tag == DADO_VARIANT) {
        if (dado_str_eq_cstr(v.as.v->tag, tag, tlen) && (v.as.v->has_payload != 0u) == has_payload) {
            if (has_payload) {
                if (v.as.v->rc == 1u) {
                    *out_payload = v.as.v->payload;
                    dado_str_release(v.as.v->tag);
                    dado_free(v.as.v);
                } else {
                    *out_payload = dado_retain(v.as.v->payload);
                    v.as.v->rc--;
                }
            } else {
                *out_payload = dado_none();
                dado_release(v);
            }
            return 1;
        }
        return 0;
    }
    if (!has_payload && v.tag == DADO_STR) {
        if (dado_str_eq_cstr(v.as.s, tag, tlen)) {
            *out_payload = dado_none();
            dado_release(v);
            return 1;
        }
        return 0;
    }
    if (has_payload && v.tag == DADO_REC && v.as.r->len == 1u) {
        if (dado_str_eq_cstr(v.as.r->entries[0].key, tag, tlen)) {
            *out_payload = dado_retain(v.as.r->entries[0].val);
            dado_release(v);
            return 1;
        }
        return 0;
    }
    return 0;
}

/* ============================================================================
 * SECTION 4: Data Pack (RFC 8259 JSON, RFC 4180 CSV, TOML, BLAKE3)
 * ============================================================================ */

static void dado_json_write_str(DadoBuf* b, const char* s, size_t len) {
    dado_buf_push_char(b, '"');
    for (size_t i = 0; i < len; i++) {
        unsigned char c = (unsigned char)s[i];
        switch (c) {
            case '"':  dado_buf_push_mem(b, "\\\"", 2); break;
            case '\\': dado_buf_push_mem(b, "\\\\", 2); break;
            case '\b': dado_buf_push_mem(b, "\\b", 2); break;
            case '\f': dado_buf_push_mem(b, "\\f", 2); break;
            case '\n': dado_buf_push_mem(b, "\\n", 2); break;
            case '\r': dado_buf_push_mem(b, "\\r", 2); break;
            case '\t': dado_buf_push_mem(b, "\\t", 2); break;
            default:
                if (c < 0x20u) {
                    char esc[7];
                    snprintf(esc, sizeof(esc), "\\u%04x", (unsigned)c);
                    dado_buf_push_mem(b, esc, 6);
                } else {
                    dado_buf_push_char(b, (char)c);
                }
                break;
        }
    }
    dado_buf_push_char(b, '"');
}

static void dado_json_write_indent(DadoBuf* b, int indent) {
    dado_buf_push_char(b, '\n');
    for (int i = 0; i < indent; i++) dado_buf_push_mem(b, "  ", 2);
}

static void dado_json_write_float(DadoBuf* b, double f) {
    if (!isfinite(f)) {
        dado_buf_push_mem(b, "null", 4);
        return;
    }
    if (f == 0.0) {
        if (signbit(f)) dado_buf_push_mem(b, "-0.0", 4);
        else dado_buf_push_mem(b, "0.0", 3);
        return;
    }
    char tmp[64];
    snprintf(tmp, sizeof(tmp), "%.15g", f);
    if (strtod(tmp, NULL) != f) {
        snprintf(tmp, sizeof(tmp), "%.17g", f);
    }
    dado_buf_push_cstr(b, tmp);
    if (!strchr(tmp, '.') && !strchr(tmp, 'e') && !strchr(tmp, 'E')) {
        dado_buf_push_mem(b, ".0", 2);
    }
}

static int dado_rec_entry_ptr_cmp(const void* a, const void* b) {
    const DadoRecEntry* ea = *(const DadoRecEntry* const*)a;
    const DadoRecEntry* eb = *(const DadoRecEntry* const*)b;
    size_t ml = ea->key->len < eb->key->len ? ea->key->len : eb->key->len;
    int c = dado_safe_memcmp(ea->key->data, eb->key->data, ml);
    if (c != 0) return c;
    return (ea->key->len < eb->key->len) ? -1 : (ea->key->len > eb->key->len ? 1 : 0);
}

static void dado_rec_sorted_entries(const DadoRec* r, const DadoRecEntry** out) {
    for (uint32_t i = 0; i < r->len; i++) out[i] = &r->entries[i];
    if (r->len <= 32u) {
        for (uint32_t i = 1; i < r->len; i++) {
            const DadoRecEntry* cur = out[i];
            uint32_t j = i;
            while (j > 0) {
                const DadoRecEntry* prev = out[j - 1];
                size_t ml = prev->key->len < cur->key->len ? prev->key->len : cur->key->len;
                int c = dado_safe_memcmp(prev->key->data, cur->key->data, ml);
                if (c < 0 || (c == 0 && prev->key->len <= cur->key->len)) break;
                out[j] = prev;
                j--;
            }
            out[j] = cur;
        }
    } else {
        qsort(out, (size_t)r->len, sizeof(const DadoRecEntry*), dado_rec_entry_ptr_cmp);
    }
}

static void dado_json_write_val(DadoBuf* b, const DadoVal* v, bool pretty, int indent) {
    switch (v->tag) {
        case DADO_NONE:
            dado_buf_push_mem(b, "null", 4);
            break;
        case DADO_BOOL:
            if (v->as.b) dado_buf_push_mem(b, "true", 4);
            else dado_buf_push_mem(b, "false", 5);
            break;
        case DADO_INT: {
            char tmp[32];
            snprintf(tmp, sizeof(tmp), "%lld", (long long)v->as.i);
            dado_buf_push_cstr(b, tmp);
            break;
        }
        case DADO_FLOAT:
            dado_json_write_float(b, v->as.f);
            break;
        case DADO_STR:
        case DADO_PATH:
            dado_json_write_str(b, v->as.s->data, v->as.s->len);
            break;
        case DADO_LIST: {
            const DadoList* l = v->as.l;
            if (l->len == 0) {
                dado_buf_push_mem(b, "[]", 2);
                break;
            }
            dado_buf_push_char(b, '[');
            for (uint32_t i = 0; i < l->len; i++) {
                if (i > 0) dado_buf_push_char(b, ',');
                if (pretty) dado_json_write_indent(b, indent + 1);
                dado_json_write_val(b, &l->items[i], pretty, indent + 1);
            }
            if (pretty) dado_json_write_indent(b, indent);
            dado_buf_push_char(b, ']');
            break;
        }
        case DADO_REC: {
            const DadoRec* r = v->as.r;
            if (r->len == 0) {
                dado_buf_push_mem(b, "{}", 2);
                break;
            }
            const DadoRecEntry* stack_ptrs[32];
            const DadoRecEntry** sorted = (r->len <= 32u)
                ? stack_ptrs
                : (const DadoRecEntry**)dado_malloc(dado_checked_mul_sz((size_t)r->len, sizeof(const DadoRecEntry*)));
            dado_rec_sorted_entries(r, sorted);
            dado_buf_push_char(b, '{');
            for (uint32_t i = 0; i < r->len; i++) {
                if (i > 0) dado_buf_push_char(b, ',');
                if (pretty) dado_json_write_indent(b, indent + 1);
                dado_json_write_str(b, sorted[i]->key->data, sorted[i]->key->len);
                if (pretty) dado_buf_push_mem(b, ": ", 2);
                else dado_buf_push_char(b, ':');
                dado_json_write_val(b, &sorted[i]->val, pretty, indent + 1);
            }
            if (pretty) dado_json_write_indent(b, indent);
            dado_buf_push_char(b, '}');
            if (sorted != stack_ptrs) dado_free(sorted);
            break;
        }
        case DADO_OK:
            dado_json_write_val(b, &v->as.ok->val, pretty, indent);
            break;
        case DADO_ERR: {
            const DadoErr* e = v->as.err;
            dado_buf_push_char(b, '{');
            if (pretty) dado_json_write_indent(b, indent + 1);
            dado_buf_push_mem(b, "\"err\"", 5);
            if (pretty) dado_buf_push_mem(b, ": ", 2);
            else dado_buf_push_char(b, ':');
            dado_json_write_str(b, e->code->data, e->code->len);
            if (e->detail.tag != DADO_NONE) {
                dado_buf_push_char(b, ',');
                if (pretty) dado_json_write_indent(b, indent + 1);
                dado_buf_push_mem(b, "\"detail\"", 8);
                if (pretty) dado_buf_push_mem(b, ": ", 2);
                else dado_buf_push_char(b, ':');
                dado_json_write_val(b, &e->detail, pretty, indent + 1);
            }
            if (pretty) dado_json_write_indent(b, indent);
            dado_buf_push_char(b, '}');
            break;
        }
        case DADO_VARIANT: {
            const DadoVar* vd = v->as.v;
            if (!vd->has_payload) {
                dado_json_write_str(b, vd->tag->data, vd->tag->len);
            } else {
                dado_buf_push_char(b, '{');
                if (pretty) dado_json_write_indent(b, indent + 1);
                dado_json_write_str(b, vd->tag->data, vd->tag->len);
                if (pretty) dado_buf_push_mem(b, ": ", 2);
                else dado_buf_push_char(b, ':');
                dado_json_write_val(b, &vd->payload, pretty, indent + 1);
                if (pretty) dado_json_write_indent(b, indent);
                dado_buf_push_char(b, '}');
            }
            break;
        }
        case DADO_CLOSURE:
            dado_buf_push_mem(b, "\"<fn>\"", 6);
            break;
    }
}

/* RFC 8259 JSON parser */
typedef struct DadoJsonParser {
    const char* s;
    size_t len;
    size_t pos;
    int depth;
    const char* err_msg;
} DadoJsonParser;

static void dado_jp_skip_ws(DadoJsonParser* p) {
    while (p->pos < p->len) {
        char c = p->s[p->pos];
        if (c == ' ' || c == '\t' || c == '\n' || c == '\r') p->pos++;
        else break;
    }
}

static bool dado_jp_hex4(DadoJsonParser* p, uint32_t* out) {
    if (p->pos + 4 > p->len) return false;
    uint32_t v = 0;
    for (int i = 0; i < 4; i++) {
        char c = p->s[p->pos++];
        v <<= 4;
        if (c >= '0' && c <= '9') v |= (uint32_t)(c - '0');
        else if (c >= 'a' && c <= 'f') v |= (uint32_t)(c - 'a' + 10);
        else if (c >= 'A' && c <= 'F') v |= (uint32_t)(c - 'A' + 10);
        else return false;
    }
    *out = v;
    return true;
}

static DadoStr* dado_jp_parse_str_raw(DadoJsonParser* p) {
    if (p->pos >= p->len || p->s[p->pos] != '"') {
        p->err_msg = "expected '\"'";
        return NULL;
    }
    p->pos++;
    size_t start = p->pos;
    /* Fast path for unescaped strings */
    while (p->pos < p->len) {
        unsigned char c = (unsigned char)p->s[p->pos];
        if (c == '"') {
            DadoStr* ds = dado_str_new_len(p->s + start, p->pos - start);
            p->pos++;
            return ds;
        }
        if (c == '\\' || c < 0x20u) break;
        p->pos++;
    }
    DadoBuf b;
    dado_buf_init(&b);
    if (p->pos > start) dado_buf_push_mem(&b, p->s + start, p->pos - start);
    while (p->pos < p->len) {
        unsigned char c = (unsigned char)p->s[p->pos++];
        if (c == '"') {
            DadoStr* ds = dado_str_new_len(b.data ? b.data : "", b.len);
            dado_buf_free(&b);
            return ds;
        }
        if (c < 0x20u) {
            dado_buf_free(&b);
            p->err_msg = "unescaped control character in JSON string";
            return NULL;
        }
        if (c != '\\') {
            dado_buf_push_char(&b, (char)c);
            continue;
        }
        if (p->pos >= p->len) {
            dado_buf_free(&b);
            p->err_msg = "unterminated escape in JSON string";
            return NULL;
        }
        char esc = p->s[p->pos++];
        switch (esc) {
            case '"':  dado_buf_push_char(&b, '"'); break;
            case '\\': dado_buf_push_char(&b, '\\'); break;
            case '/':  dado_buf_push_char(&b, '/'); break;
            case 'b':  dado_buf_push_char(&b, '\b'); break;
            case 'f':  dado_buf_push_char(&b, '\f'); break;
            case 'n':  dado_buf_push_char(&b, '\n'); break;
            case 'r':  dado_buf_push_char(&b, '\r'); break;
            case 't':  dado_buf_push_char(&b, '\t'); break;
            case 'u': {
                uint32_t u1 = 0;
                if (!dado_jp_hex4(p, &u1)) {
                    dado_buf_free(&b);
                    p->err_msg = "invalid \\uXXXX escape";
                    return NULL;
                }
                uint32_t cp = u1;
                if (u1 >= 0xD800u && u1 <= 0xDBFFu) {
                    if (p->pos + 2 > p->len || p->s[p->pos] != '\\' || p->s[p->pos + 1] != 'u') {
                        dado_buf_free(&b);
                        p->err_msg = "lone high surrogate in JSON string";
                        return NULL;
                    }
                    p->pos += 2;
                    uint32_t u2 = 0;
                    if (!dado_jp_hex4(p, &u2) || u2 < 0xDC00u || u2 > 0xDFFFu) {
                        dado_buf_free(&b);
                        p->err_msg = "invalid low surrogate in JSON string";
                        return NULL;
                    }
                    cp = 0x10000u + (((u1 - 0xD800u) << 10) | (u2 - 0xDC00u));
                } else if (u1 >= 0xDC00u && u1 <= 0xDFFFu) {
                    dado_buf_free(&b);
                    p->err_msg = "lone low surrogate in JSON string";
                    return NULL;
                }
                char utf8[4];
                size_t n = dado_utf8_encode_one(cp, utf8);
                dado_buf_push_mem(&b, utf8, n);
                break;
            }
            default:
                dado_buf_free(&b);
                p->err_msg = "invalid escape sequence in JSON string";
                return NULL;
        }
    }
    dado_buf_free(&b);
    p->err_msg = "unterminated JSON string";
    return NULL;
}

static bool dado_jp_parse_value(DadoJsonParser* p, DadoVal* out);

static bool dado_jp_parse_number(DadoJsonParser* p, DadoVal* out) {
    size_t start = p->pos;
    bool is_float = false;
    if (p->pos < p->len && p->s[p->pos] == '-') p->pos++;
    if (p->pos >= p->len || !isdigit((unsigned char)p->s[p->pos])) {
        p->err_msg = "invalid JSON number";
        return false;
    }
    if (p->s[p->pos] == '0') {
        p->pos++;
        if (p->pos < p->len && isdigit((unsigned char)p->s[p->pos])) {
            p->err_msg = "leading zero in JSON number";
            return false;
        }
    } else {
        while (p->pos < p->len && isdigit((unsigned char)p->s[p->pos])) p->pos++;
    }
    if (p->pos < p->len && p->s[p->pos] == '.') {
        is_float = true;
        p->pos++;
        if (p->pos >= p->len || !isdigit((unsigned char)p->s[p->pos])) {
            p->err_msg = "invalid fractional JSON number";
            return false;
        }
        while (p->pos < p->len && isdigit((unsigned char)p->s[p->pos])) p->pos++;
    }
    if (p->pos < p->len && (p->s[p->pos] == 'e' || p->s[p->pos] == 'E')) {
        is_float = true;
        p->pos++;
        if (p->pos < p->len && (p->s[p->pos] == '+' || p->s[p->pos] == '-')) p->pos++;
        if (p->pos >= p->len || !isdigit((unsigned char)p->s[p->pos])) {
            p->err_msg = "invalid exponent in JSON number";
            return false;
        }
        while (p->pos < p->len && isdigit((unsigned char)p->s[p->pos])) p->pos++;
    }
    size_t nlen = p->pos - start;
    char stack_buf[128];
    char* nbuf = nlen < sizeof(stack_buf) ? stack_buf : (char*)dado_malloc(nlen + 1);
    dado_safe_memcpy(nbuf, p->s + start, nlen);
    nbuf[nlen] = '\0';

    bool ok = true;
    if (!is_float) {
        errno = 0;
        char* endp = NULL;
        long long iv = strtoll(nbuf, &endp, 10);
        if (errno == 0 && endp == nbuf + nlen) {
            *out = dado_int((int64_t)iv);
            if (nbuf != stack_buf) dado_free(nbuf);
            return true;
        }
    }
    errno = 0;
    char* endp = NULL;
    double dv = strtod(nbuf, &endp);
    if (endp != nbuf + nlen || !isfinite(dv)) {
        p->err_msg = "JSON number out of range";
        ok = false;
    } else {
        *out = dado_float(dv);
    }
    if (nbuf != stack_buf) dado_free(nbuf);
    return ok;
}

static bool dado_jp_parse_value(DadoJsonParser* p, DadoVal* out) {
    dado_jp_skip_ws(p);
    if (p->pos >= p->len) {
        p->err_msg = "unexpected EOF in JSON";
        return false;
    }
    char c = p->s[p->pos];
    if (c == 'n') {
        if (p->pos + 4 <= p->len && memcmp(p->s + p->pos, "null", 4) == 0) {
            p->pos += 4;
            *out = dado_none();
            return true;
        }
        p->err_msg = "invalid JSON literal";
        return false;
    }
    if (c == 't') {
        if (p->pos + 4 <= p->len && memcmp(p->s + p->pos, "true", 4) == 0) {
            p->pos += 4;
            *out = dado_bool(true);
            return true;
        }
        p->err_msg = "invalid JSON literal";
        return false;
    }
    if (c == 'f') {
        if (p->pos + 5 <= p->len && memcmp(p->s + p->pos, "false", 5) == 0) {
            p->pos += 5;
            *out = dado_bool(false);
            return true;
        }
        p->err_msg = "invalid JSON literal";
        return false;
    }
    if (c == '"') {
        DadoStr* ds = dado_jp_parse_str_raw(p);
        if (!ds) return false;
        *out = dado_val_from_str(ds);
        return true;
    }
    if (c == '-' || isdigit((unsigned char)c)) {
        return dado_jp_parse_number(p, out);
    }
    if (c == '[') {
        if (p->depth >= 128) {
            p->err_msg = "JSON nesting depth exceeded";
            return false;
        }
        p->depth++;
        p->pos++;
        DadoVal list = dado_val_list(0);
        dado_jp_skip_ws(p);
        if (p->pos < p->len && p->s[p->pos] == ']') {
            p->pos++;
            p->depth--;
            *out = list;
            return true;
        }
        for (;;) {
            DadoVal elem = dado_none();
            if (!dado_jp_parse_value(p, &elem)) {
                dado_release(list);
                p->depth--;
                return false;
            }
            dado_list_push_raw(list.as.l, elem);
            dado_jp_skip_ws(p);
            if (p->pos < p->len && p->s[p->pos] == ',') {
                p->pos++;
                continue;
            }
            if (p->pos < p->len && p->s[p->pos] == ']') {
                p->pos++;
                p->depth--;
                *out = list;
                return true;
            }
            dado_release(list);
            p->depth--;
            p->err_msg = "expected ',' or ']' in JSON array";
            return false;
        }
    }
    if (c == '{') {
        if (p->depth >= 128) {
            p->err_msg = "JSON nesting depth exceeded";
            return false;
        }
        p->depth++;
        p->pos++;
        DadoVal rec = dado_val_rec();
        dado_jp_skip_ws(p);
        if (p->pos < p->len && p->s[p->pos] == '}') {
            p->pos++;
            p->depth--;
            *out = rec;
            return true;
        }
        for (;;) {
            dado_jp_skip_ws(p);
            DadoStr* key = dado_jp_parse_str_raw(p);
            if (!key) {
                dado_release(rec);
                p->depth--;
                return false;
            }
            dado_jp_skip_ws(p);
            if (p->pos >= p->len || p->s[p->pos] != ':') {
                dado_str_release(key);
                dado_release(rec);
                p->depth--;
                p->err_msg = "expected ':' in JSON object";
                return false;
            }
            p->pos++;
            DadoVal val = dado_none();
            if (!dado_jp_parse_value(p, &val)) {
                dado_str_release(key);
                dado_release(rec);
                p->depth--;
                return false;
            }
            dado_rec_put_owned(rec.as.r, key, val);
            dado_jp_skip_ws(p);
            if (p->pos < p->len && p->s[p->pos] == ',') {
                p->pos++;
                continue;
            }
            if (p->pos < p->len && p->s[p->pos] == '}') {
                p->pos++;
                p->depth--;
                *out = rec;
                return true;
            }
            dado_release(rec);
            p->depth--;
            p->err_msg = "expected ',' or '}' in JSON object";
            return false;
        }
    }
    p->err_msg = "unexpected token in JSON";
    return false;
}

static bool dado_json_parse_cstr(const char* s, size_t len, DadoVal* out, const char** err_msg) {
    DadoJsonParser p;
    p.s = s ? s : "";
    p.len = len;
    p.pos = 0;
    p.depth = 0;
    p.err_msg = "invalid JSON";
    if (!dado_jp_parse_value(&p, out)) {
        if (err_msg) *err_msg = p.err_msg;
        return false;
    }
    dado_jp_skip_ws(&p);
    if (p.pos != p.len) {
        dado_release(*out);
        *out = dado_none();
        if (err_msg) *err_msg = "trailing characters in JSON";
        return false;
    }
    return true;
}

static DadoVal dado_data_from_json(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_val_is_strlike(&text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "data.from_json expects text: str");
    }
    DadoVal parsed = dado_none();
    const char* err = NULL;
    bool ok = dado_json_parse_cstr(text.as.s->data, text.as.s->len, &parsed, &err);
    dado_release(text);
    if (!ok) return dado_val_err_msg("json_parse_err", err ? err : "invalid JSON");
    return dado_val_ok(parsed);
}

static DadoVal dado_data_to_json(DadoVal value, DadoVal pretty_val) {
    if (dado_is_hard_err(value)) { dado_release(pretty_val); return value; }
    if (dado_is_err(pretty_val)) { dado_release(value); return pretty_val; }
    bool pretty = (pretty_val.tag == DADO_BOOL) ? pretty_val.as.b : false;
    dado_release(pretty_val);
    DadoBuf b;
    dado_buf_init(&b);
    dado_json_write_val(&b, &value, pretty, 0);
    dado_release(value);
    DadoVal out = dado_val_str_len(b.data ? b.data : "", b.len);
    dado_buf_free(&b);
    return dado_val_ok(out);
}

/* RFC 4180 CSV parser & serializer (matching host.rs) */
static void dado_csv_trim_cell(DadoBuf* cell, const char** out_p, size_t* out_len) {
    const char* s = cell->data ? cell->data : "";
    size_t a = 0, z = cell->len;
    while (a < z && isspace((unsigned char)s[a])) a++;
    while (z > a && isspace((unsigned char)s[z - 1])) z--;
    *out_p = s + a;
    *out_len = z - a;
}

static DadoVal dado_data_from_csv(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_val_is_strlike(&text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "data.from_csv expects text: str");
    }
    const char* s = text.as.s->data;
    size_t len = text.as.s->len;
    DadoVal raw_rows = dado_val_list(0);
    DadoVal cur_row = dado_val_list(0);
    DadoBuf cell;
    dado_buf_init(&cell);
    bool in_quotes = false;
    size_t i = 0;

    while (i < len) {
        char c = s[i++];
        if (in_quotes) {
            if (c == '"') {
                if (i < len && s[i] == '"') {
                    i++;
                    dado_buf_push_char(&cell, '"');
                } else {
                    in_quotes = false;
                }
            } else {
                dado_buf_push_char(&cell, c);
            }
        } else {
            if (c == '"' && cell.len == 0) {
                in_quotes = true;
            } else if (c == ',') {
                const char* cp; size_t clen;
                dado_csv_trim_cell(&cell, &cp, &clen);
                dado_list_push_raw(cur_row.as.l, dado_val_str_len(cp, clen));
                cell.len = 0;
            } else if (c == '\r' || c == '\n') {
                if (c == '\r' && i < len && s[i] == '\n') i++;
                const char* cp; size_t clen;
                dado_csv_trim_cell(&cell, &cp, &clen);
                dado_list_push_raw(cur_row.as.l, dado_val_str_len(cp, clen));
                cell.len = 0;
                bool all_empty = true;
                for (uint32_t k = 0; k < cur_row.as.l->len; k++) {
                    if (cur_row.as.l->items[k].as.s->len > 0) { all_empty = false; break; }
                }
                if (!all_empty) {
                    dado_list_push_raw(raw_rows.as.l, cur_row);
                    cur_row = dado_val_list(0);
                } else {
                    dado_release(cur_row);
                    cur_row = dado_val_list(0);
                }
            } else {
                dado_buf_push_char(&cell, c);
            }
        }
    }
    if (cell.len > 0 || cur_row.as.l->len > 0) {
        const char* cp; size_t clen;
        dado_csv_trim_cell(&cell, &cp, &clen);
        dado_list_push_raw(cur_row.as.l, dado_val_str_len(cp, clen));
        dado_list_push_raw(raw_rows.as.l, cur_row);
    } else {
        dado_release(cur_row);
    }
    dado_buf_free(&cell);
    dado_release(text);

    DadoVal out_rows = dado_val_list(0);
    if (raw_rows.as.l->len > 0) {
        DadoList* headers = raw_rows.as.l->items[0].as.l;
        for (uint32_t r = 1; r < raw_rows.as.l->len; r++) {
            DadoList* cols = raw_rows.as.l->items[r].as.l;
            bool all_empty = true;
            for (uint32_t k = 0; k < cols->len; k++) {
                if (cols->items[k].as.s->len > 0) { all_empty = false; break; }
            }
            if (all_empty) continue;
            DadoVal rec = dado_val_rec();
            for (uint32_t c = 0; c < headers->len; c++) {
                DadoStr* hk = dado_str_retain(headers->items[c].as.s);
                DadoVal val = c < cols->len ? dado_retain(cols->items[c]) : dado_val_from_str(dado_str_empty());
                dado_rec_put_owned(rec.as.r, hk, val);
            }
            dado_list_push_raw(out_rows.as.l, rec);
        }
    }
    dado_release(raw_rows);
    return dado_val_ok(out_rows);
}

static void dado_csv_write_escaped(DadoBuf* b, const char* s, size_t len) {
    bool need_quote = false;
    for (size_t i = 0; i < len; i++) {
        if (s[i] == ',' || s[i] == '"' || s[i] == '\n' || s[i] == '\r') {
            need_quote = true;
            break;
        }
    }
    if (!need_quote) {
        dado_buf_push_mem(b, s, len);
        return;
    }
    dado_buf_push_char(b, '"');
    for (size_t i = 0; i < len; i++) {
        if (s[i] == '"') dado_buf_push_mem(b, "\"\"", 2);
        else dado_buf_push_char(b, s[i]);
    }
    dado_buf_push_char(b, '"');
}

static int dado_str_ptr_cmp(const void* a, const void* b) {
    const DadoStr* sa = *(const DadoStr* const*)a;
    const DadoStr* sb = *(const DadoStr* const*)b;
    size_t ml = sa->len < sb->len ? sa->len : sb->len;
    int c = dado_safe_memcmp(sa->data, sb->data, ml);
    if (c != 0) return c;
    return (sa->len < sb->len) ? -1 : (sa->len > sb->len ? 1 : 0);
}

static DadoVal dado_data_to_csv(DadoVal rows) {
    if (dado_is_err(rows)) return rows;
    if (rows.tag != DADO_LIST) {
        dado_release(rows);
        return dado_hard_err("ARG_ERR", "data.to_csv expects rows: list<record>");
    }
    const DadoList* l = rows.as.l;
    if (l->len == 0) {
        dado_release(rows);
        return dado_val_ok(dado_val_from_str(dado_str_empty()));
    }
    /* Collect unique sorted headers (matching host.rs BTreeSet) */
    DadoVal hset = dado_val_rec();
    for (uint32_t i = 0; i < l->len; i++) {
        if (l->items[i].tag == DADO_REC) {
            const DadoRec* r = l->items[i].as.r;
            for (uint32_t j = 0; j < r->len; j++) {
                dado_rec_put_owned(hset.as.r, dado_str_retain(r->entries[j].key), dado_none());
            }
        }
    }
    uint32_t hcount = hset.as.r->len;
    DadoStr** headers = hcount > 0 ? (DadoStr**)dado_malloc(dado_checked_mul_sz((size_t)hcount, sizeof(DadoStr*))) : NULL;
    for (uint32_t i = 0; i < hcount; i++) headers[i] = hset.as.r->entries[i].key;
    if (hcount > 1) qsort(headers, hcount, sizeof(DadoStr*), dado_str_ptr_cmp);

    DadoBuf out;
    dado_buf_init(&out);
    for (uint32_t i = 0; i < hcount; i++) {
        if (i > 0) dado_buf_push_char(&out, ',');
        dado_csv_write_escaped(&out, headers[i]->data, headers[i]->len);
    }
    dado_buf_push_char(&out, '\n');

    DadoBuf tmp;
    dado_buf_init(&tmp);
    for (uint32_t i = 0; i < l->len; i++) {
        if (l->items[i].tag != DADO_REC) continue;
        const DadoRec* r = l->items[i].as.r;
        for (uint32_t j = 0; j < hcount; j++) {
            if (j > 0) dado_buf_push_char(&out, ',');
            int32_t idx = dado_rec_find_str(r, headers[j]);
            if (idx >= 0) {
                const DadoVal* fv = &r->entries[idx].val;
                if (dado_val_is_strlike(fv)) {
                    dado_csv_write_escaped(&out, fv->as.s->data, fv->as.s->len);
                } else {
                    tmp.len = 0;
                    dado_json_write_val(&tmp, fv, false, 0);
                    dado_csv_write_escaped(&out, tmp.data ? tmp.data : "", tmp.len);
                }
            }
        }
        dado_buf_push_char(&out, '\n');
    }
    dado_buf_free(&tmp);
    dado_free(headers);
    dado_release(hset);
    dado_release(rows);
    DadoVal res = dado_val_str_len(out.data ? out.data : "", out.len);
    dado_buf_free(&out);
    return dado_val_ok(res);
}

/* Lightweight TOML parser & serializer */
typedef struct DadoTomlParser {
    const char* s;
    size_t len;
    size_t pos;
    const char* err;
} DadoTomlParser;

static void dado_tp_skip_hws(DadoTomlParser* p) {
    while (p->pos < p->len && (p->s[p->pos] == ' ' || p->s[p->pos] == '\t')) p->pos++;
}

static void dado_tp_skip_ws_and_comments(DadoTomlParser* p) {
    while (p->pos < p->len) {
        char c = p->s[p->pos];
        if (c == ' ' || c == '\t' || c == '\r' || c == '\n') {
            p->pos++;
        } else if (c == '#') {
            while (p->pos < p->len && p->s[p->pos] != '\n') p->pos++;
        } else {
            break;
        }
    }
}

static bool dado_tp_parse_str(DadoTomlParser* p, DadoStr** out) {
    if (p->pos >= p->len) return false;
    char q = p->s[p->pos];
    if (q != '"' && q != '\'') return false;
    bool multiline = (p->pos + 2 < p->len && p->s[p->pos + 1] == q && p->s[p->pos + 2] == q);
    p->pos += multiline ? 3 : 1;
    if (multiline && p->pos < p->len) {
        if (p->s[p->pos] == '\r' && p->pos + 1 < p->len && p->s[p->pos + 1] == '\n') p->pos += 2;
        else if (p->s[p->pos] == '\n') p->pos++;
    }
    DadoBuf b;
    dado_buf_init(&b);
    while (p->pos < p->len) {
        if (multiline) {
            if (p->pos + 2 < p->len && p->s[p->pos] == q && p->s[p->pos + 1] == q && p->s[p->pos + 2] == q) {
                p->pos += 3;
                *out = dado_str_new_len(b.data ? b.data : "", b.len);
                dado_buf_free(&b);
                return true;
            }
        } else if (p->s[p->pos] == q) {
            p->pos++;
            *out = dado_str_new_len(b.data ? b.data : "", b.len);
            dado_buf_free(&b);
            return true;
        }
        char c = p->s[p->pos++];
        if (!multiline && (c == '\n' || c == '\r')) {
            dado_buf_free(&b);
            p->err = "unterminated TOML string";
            return false;
        }
        if (q == '"' && c == '\\' && p->pos < p->len) {
            char e = p->s[p->pos++];
            switch (e) {
                case 'n': dado_buf_push_char(&b, '\n'); break;
                case 'r': dado_buf_push_char(&b, '\r'); break;
                case 't': dado_buf_push_char(&b, '\t'); break;
                case 'b': dado_buf_push_char(&b, '\b'); break;
                case 'f': dado_buf_push_char(&b, '\f'); break;
                case '\\': dado_buf_push_char(&b, '\\'); break;
                case '"': dado_buf_push_char(&b, '"'); break;
                default: dado_buf_push_char(&b, e); break;
            }
        } else {
            dado_buf_push_char(&b, c);
        }
    }
    dado_buf_free(&b);
    p->err = "unterminated TOML string";
    return false;
}

static bool dado_tp_parse_key(DadoTomlParser* p, DadoStr** out) {
    dado_tp_skip_hws(p);
    if (p->pos >= p->len) return false;
    if (p->s[p->pos] == '"' || p->s[p->pos] == '\'') {
        return dado_tp_parse_str(p, out);
    }
    size_t start = p->pos;
    while (p->pos < p->len) {
        unsigned char c = (unsigned char)p->s[p->pos];
        if (isalnum(c) || c == '_' || c == '-') p->pos++;
        else break;
    }
    if (p->pos == start) {
        p->err = "expected TOML key";
        return false;
    }
    *out = dado_str_new_len(p->s + start, p->pos - start);
    return true;
}

static bool dado_tp_parse_val(DadoTomlParser* p, DadoVal* out, int depth);

static bool dado_tp_parse_val(DadoTomlParser* p, DadoVal* out, int depth) {
    if (depth > 64) { p->err = "TOML nesting too deep"; return false; }
    dado_tp_skip_hws(p);
    if (p->pos >= p->len) { p->err = "expected TOML value"; return false; }
    char c = p->s[p->pos];
    if (c == '"' || c == '\'') {
        DadoStr* ds = NULL;
        if (!dado_tp_parse_str(p, &ds)) return false;
        *out = dado_val_from_str(ds);
        return true;
    }
    if (c == '[') {
        p->pos++;
        DadoVal list = dado_val_list(0);
        for (;;) {
            dado_tp_skip_ws_and_comments(p);
            if (p->pos < p->len && p->s[p->pos] == ']') { p->pos++; *out = list; return true; }
            DadoVal el = dado_none();
            if (!dado_tp_parse_val(p, &el, depth + 1)) { dado_release(list); return false; }
            dado_list_push_raw(list.as.l, el);
            dado_tp_skip_ws_and_comments(p);
            if (p->pos < p->len && p->s[p->pos] == ',') { p->pos++; continue; }
            if (p->pos < p->len && p->s[p->pos] == ']') { p->pos++; *out = list; return true; }
            dado_release(list);
            p->err = "expected ',' or ']' in TOML array";
            return false;
        }
    }
    if (c == '{') {
        p->pos++;
        DadoVal rec = dado_val_rec();
        for (;;) {
            dado_tp_skip_hws(p);
            if (p->pos < p->len && p->s[p->pos] == '}') { p->pos++; *out = rec; return true; }
            DadoStr* k = NULL;
            if (!dado_tp_parse_key(p, &k)) { dado_release(rec); return false; }
            dado_tp_skip_hws(p);
            if (p->pos >= p->len || p->s[p->pos] != '=') {
                dado_str_release(k); dado_release(rec); p->err = "expected '=' in inline table"; return false;
            }
            p->pos++;
            DadoVal v = dado_none();
            if (!dado_tp_parse_val(p, &v, depth + 1)) { dado_str_release(k); dado_release(rec); return false; }
            dado_rec_put_owned(rec.as.r, k, v);
            dado_tp_skip_hws(p);
            if (p->pos < p->len && p->s[p->pos] == ',') { p->pos++; continue; }
            if (p->pos < p->len && p->s[p->pos] == '}') { p->pos++; *out = rec; return true; }
            dado_release(rec);
            p->err = "expected ',' or '}' in inline table";
            return false;
        }
    }
    /* bool or number */
    size_t start = p->pos;
    while (p->pos < p->len) {
        char ch = p->s[p->pos];
        if (ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n' || ch == '#' || ch == ',' || ch == ']' || ch == '}') break;
        p->pos++;
    }
    size_t tok_len = p->pos - start;
    if (tok_len == 4 && memcmp(p->s + start, "true", 4) == 0) { *out = dado_bool(true); return true; }
    if (tok_len == 5 && memcmp(p->s + start, "false", 5) == 0) { *out = dado_bool(false); return true; }
    /* Strip '_' from numeric literals */
    char num[128];
    size_t ni = 0;
    for (size_t i = 0; i < tok_len && ni + 1 < sizeof(num); i++) {
        char ch = p->s[start + i];
        if (ch == '_') continue;
        num[ni++] = ch;
    }
    num[ni] = '\0';
    if (ni == 0) { p->err = "invalid TOML value"; return false; }
    /* Explicit TOML radix prefixes: 0x / 0o / 0b (unsigned, no leading sign) */
    if (ni >= 3 && num[0] == '0' && (num[1] == 'x' || num[1] == 'o' || num[1] == 'b')) {
        int base = (num[1] == 'x') ? 16 : (num[1] == 'o' ? 8 : 2);
        const char* digits = num + 2;
        if (!isalnum((unsigned char)digits[0])) { p->err = "invalid prefixed TOML integer"; return false; }
        errno = 0; char* endp = NULL;
        long long iv = strtoll(digits, &endp, base);
        if (errno == 0 && endp == num + ni) { *out = dado_int((int64_t)iv); return true; }
        p->err = "invalid prefixed TOML integer";
        return false;
    }
    bool is_float = false;
    for (size_t i = 0; i < ni; i++) {
        if (num[i] == '.' || num[i] == 'e' || num[i] == 'E') { is_float = true; break; }
    }
    const char* d = (num[0] == '+' || num[0] == '-') ? num + 1 : num;
    if (!isdigit((unsigned char)d[0])) { p->err = "invalid TOML literal"; return false; }
    if (!is_float) {
        /* Reject illegal leading zeros (e.g. 01, -01) and non-decimal prefixes like +0x10 */
        if (d[0] == '0' && d[1] != '\0') { p->err = "leading zero in TOML integer"; return false; }
        errno = 0; char* endp = NULL;
        long long iv = strtoll(num, &endp, 10);
        if (errno == 0 && endp == num + ni) { *out = dado_int((int64_t)iv); return true; }
        p->err = "invalid TOML integer";
        return false;
    }
    /* Reject leading zero before digit in float (e.g. 01.5) and hex floats */
    if (d[0] == '0' && isdigit((unsigned char)d[1])) { p->err = "leading zero in TOML float"; return false; }
    if (d[0] == '0' && (d[1] == 'x' || d[1] == 'X')) { p->err = "hex float not allowed in TOML"; return false; }
    errno = 0; char* endp = NULL;
    double dv = strtod(num, &endp);
    if (errno == 0 && endp == num + ni && isfinite(dv)) { *out = dado_float(dv); return true; }
    p->err = "invalid TOML literal";
    return false;
}

static DadoRec* dado_tp_ensure_table(DadoRec* root, DadoStr** keys, size_t nkeys, bool is_array_table) {
    DadoRec* cur = root;
    for (size_t i = 0; i < nkeys; i++) {
        bool last = (i + 1 == nkeys);
        int32_t idx = dado_rec_find_str(cur, keys[i]);
        if (last && is_array_table) {
            if (idx < 0) {
                DadoVal arr = dado_val_list(1);
                DadoVal item = dado_val_rec();
                DadoRec* ret = item.as.r;
                dado_list_push_raw(arr.as.l, item);
                dado_rec_put_owned(cur, dado_str_retain(keys[i]), arr);
                return ret;
            }
            if (cur->entries[idx].val.tag != DADO_LIST) return NULL;
            DadoVal item = dado_val_rec();
            DadoRec* ret = item.as.r;
            dado_list_push_raw(cur->entries[idx].val.as.l, item);
            return ret;
        }
        if (idx < 0) {
            DadoVal sub = dado_val_rec();
            DadoRec* next = sub.as.r;
            dado_rec_put_owned(cur, dado_str_retain(keys[i]), sub);
            cur = next;
        } else {
            DadoVal* v = &cur->entries[idx].val;
            if (v->tag == DADO_REC) {
                cur = v->as.r;
            } else if (v->tag == DADO_LIST && v->as.l->len > 0 &&
                       v->as.l->items[v->as.l->len - 1].tag == DADO_REC) {
                cur = v->as.l->items[v->as.l->len - 1].as.r;
            } else {
                return NULL;
            }
        }
    }
    return cur;
}

static DadoVal dado_data_from_toml(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_val_is_strlike(&text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "data.from_toml expects text: str");
    }
    DadoTomlParser p;
    p.s = text.as.s->data;
    p.len = text.as.s->len;
    p.pos = 0;
    p.err = "invalid TOML";

    DadoVal root = dado_val_rec();
    DadoRec* cur_tbl = root.as.r;
    bool ok = true;

    for (;;) {
        dado_tp_skip_ws_and_comments(&p);
        if (p.pos >= p.len) break;
        if (p.s[p.pos] == '[') {
            bool is_arr = (p.pos + 1 < p.len && p.s[p.pos + 1] == '[');
            p.pos += is_arr ? 2 : 1;
            DadoStr* path[32];
            size_t npath = 0;
            for (;;) {
                if (npath >= 32) { p.err = "TOML table path too deep"; ok = false; break; }
                DadoStr* seg = NULL;
                if (!dado_tp_parse_key(&p, &seg)) { ok = false; break; }
                path[npath++] = seg;
                dado_tp_skip_hws(&p);
                if (p.pos < p.len && p.s[p.pos] == '.') { p.pos++; continue; }
                break;
            }
            if (ok) {
                if (is_arr) {
                    if (p.pos + 1 >= p.len || p.s[p.pos] != ']' || p.s[p.pos + 1] != ']') {
                        p.err = "expected ']]' in TOML header"; ok = false;
                    } else p.pos += 2;
                } else {
                    if (p.pos >= p.len || p.s[p.pos] != ']') {
                        p.err = "expected ']' in TOML header"; ok = false;
                    } else p.pos += 1;
                }
            }
            if (ok) {
                cur_tbl = dado_tp_ensure_table(root.as.r, path, npath, is_arr);
                if (!cur_tbl) { p.err = "conflicting TOML table key"; ok = false; }
            }
            for (size_t i = 0; i < npath; i++) dado_str_release(path[i]);
            if (!ok) break;
        } else {
            DadoStr* path[32];
            size_t npath = 0;
            for (;;) {
                if (npath >= 32) { p.err = "TOML dotted key too deep"; ok = false; break; }
                DadoStr* seg = NULL;
                if (!dado_tp_parse_key(&p, &seg)) { ok = false; break; }
                path[npath++] = seg;
                dado_tp_skip_hws(&p);
                if (p.pos < p.len && p.s[p.pos] == '.') { p.pos++; continue; }
                break;
            }
            if (ok) {
                if (p.pos >= p.len || p.s[p.pos] != '=') {
                    p.err = "expected '=' in TOML assignment"; ok = false;
                } else {
                    p.pos++;
                    DadoVal v = dado_none();
                    if (!dado_tp_parse_val(&p, &v, 0)) {
                        ok = false;
                    } else {
                        DadoRec* target = cur_tbl;
                        if (npath > 1) target = dado_tp_ensure_table(cur_tbl, path, npath - 1, false);
                        if (!target) {
                            dado_release(v);
                            p.err = "conflicting TOML dotted key";
                            ok = false;
                        } else {
                            dado_rec_put_owned(target, dado_str_retain(path[npath - 1]), v);
                        }
                    }
                }
            }
            for (size_t i = 0; i < npath; i++) dado_str_release(path[i]);
            if (!ok) break;
        }
        dado_tp_skip_hws(&p);
        if (p.pos < p.len && p.s[p.pos] == '#') {
            while (p.pos < p.len && p.s[p.pos] != '\n') p.pos++;
        }
        if (p.pos < p.len && p.s[p.pos] != '\n' && p.s[p.pos] != '\r') {
            p.err = "unexpected trailing characters on TOML line";
            ok = false;
            break;
        }
    }
    dado_release(text);
    if (!ok) {
        dado_release(root);
        return dado_val_err_msg("toml_parse_err", p.err);
    }
    return dado_val_ok(root);
}

static bool dado_toml_is_bare_key(const DadoStr* k) {
    if (k->len == 0) return false;
    for (uint32_t i = 0; i < k->len; i++) {
        unsigned char c = (unsigned char)k->data[i];
        if (!(isalnum(c) || c == '_' || c == '-')) return false;
    }
    return true;
}

static void dado_toml_write_key(DadoBuf* b, const DadoStr* k) {
    if (dado_toml_is_bare_key(k)) dado_buf_push_mem(b, k->data, k->len);
    else dado_json_write_str(b, k->data, k->len);
}

static void dado_toml_write_inline(DadoBuf* b, const DadoVal* v) {
    switch (v->tag) {
        case DADO_BOOL:
            dado_buf_push_cstr(b, v->as.b ? "true" : "false");
            break;
        case DADO_INT:
            dado_buf_printf(b, "%lld", (long long)v->as.i);
            break;
        case DADO_FLOAT:
            dado_json_write_float(b, v->as.f);
            break;
        case DADO_STR:
        case DADO_PATH:
            dado_json_write_str(b, v->as.s->data, v->as.s->len);
            break;
        case DADO_LIST:
            dado_buf_push_char(b, '[');
            for (uint32_t i = 0; i < v->as.l->len; i++) {
                if (i > 0) dado_buf_push_mem(b, ", ", 2);
                dado_toml_write_inline(b, &v->as.l->items[i]);
            }
            dado_buf_push_char(b, ']');
            break;
        case DADO_REC:
            dado_buf_push_mem(b, "{ ", 2);
            for (uint32_t i = 0; i < v->as.r->len; i++) {
                if (i > 0) dado_buf_push_mem(b, ", ", 2);
                dado_toml_write_key(b, v->as.r->entries[i].key);
                dado_buf_push_mem(b, " = ", 3);
                dado_toml_write_inline(b, &v->as.r->entries[i].val);
            }
            dado_buf_push_mem(b, " }", 2);
            break;
        case DADO_VARIANT:
            if (!v->as.v->has_payload) {
                dado_json_write_str(b, v->as.v->tag->data, v->as.v->tag->len);
            } else {
                dado_buf_push_mem(b, "{ ", 2);
                dado_toml_write_key(b, v->as.v->tag);
                dado_buf_push_mem(b, " = ", 3);
                dado_toml_write_inline(b, &v->as.v->payload);
                dado_buf_push_mem(b, " }", 2);
            }
            break;
        default:
            dado_buf_push_mem(b, "\"\"", 2);
            break;
    }
}

static void dado_toml_write_table(DadoBuf* b, const DadoRec* r, const char* prefix) {
    /* Scalar and non-table entries first */
    for (uint32_t i = 0; i < r->len; i++) {
        const DadoVal* fv = &r->entries[i].val;
        if (fv->tag == DADO_NONE || fv->tag == DADO_REC) continue;
        dado_toml_write_key(b, r->entries[i].key);
        dado_buf_push_mem(b, " = ", 3);
        dado_toml_write_inline(b, fv);
        dado_buf_push_char(b, '\n');
    }
    /* Subtables */
    for (uint32_t i = 0; i < r->len; i++) {
        const DadoVal* fv = &r->entries[i].val;
        if (fv->tag != DADO_REC) continue;
        DadoBuf hdr;
        dado_buf_init(&hdr);
        if (prefix && prefix[0]) {
            dado_buf_push_cstr(&hdr, prefix);
            dado_buf_push_char(&hdr, '.');
        }
        dado_toml_write_key(&hdr, r->entries[i].key);
        if (b->len > 0) dado_buf_push_char(b, '\n');
        dado_buf_push_char(b, '[');
        dado_buf_push_mem(b, hdr.data, hdr.len);
        dado_buf_push_mem(b, "]\n", 2);
        dado_toml_write_table(b, fv->as.r, hdr.data);
        dado_buf_free(&hdr);
    }
}

static DadoVal dado_data_to_toml(DadoVal value) {
    if (dado_is_err(value)) return value;
    if (value.tag != DADO_REC) {
        dado_release(value);
        return dado_val_err_msg("toml_ser_err", "data.to_toml expects top-level record");
    }
    DadoBuf b;
    dado_buf_init(&b);
    dado_toml_write_table(&b, value.as.r, NULL);
    dado_release(value);
    DadoVal out = dado_val_str_len(b.data ? b.data : "", b.len);
    dado_buf_free(&b);
    return dado_val_ok(out);
}

/* Spec-compliant BLAKE3 (256-bit) implementation */
static inline uint32_t dado_b3_rotr32(uint32_t x, unsigned n) {
    return (x >> n) | (x << (32u - n));
}

static inline uint32_t dado_b3_load32(const uint8_t* p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}

static void dado_b3_compress(
    const uint32_t cv[8], const uint8_t block[64],
    uint8_t block_len, uint64_t counter, uint8_t flags, uint32_t out[16]
) {
    static const uint32_t IV[8] = {
        0x6A09E667u, 0xBB67AE85u, 0x3C6EF372u, 0xA54FF53Au,
        0x510E527Fu, 0x9B05688Cu, 0x1F83D9ABu, 0x5BE0CD19u
    };
    static const uint8_t PERM[16] = {2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8};
    uint32_t m[16];
    for (int i = 0; i < 16; i++) m[i] = dado_b3_load32(block + i * 4);
    uint32_t s[16] = {
        cv[0], cv[1], cv[2], cv[3], cv[4], cv[5], cv[6], cv[7],
        IV[0], IV[1], IV[2], IV[3],
        (uint32_t)counter, (uint32_t)(counter >> 32), (uint32_t)block_len, (uint32_t)flags
    };
#define DADO_B3_G(a, b, c, d, mx, my) do { \
    s[a] = s[a] + s[b] + (mx); s[d] = dado_b3_rotr32(s[d] ^ s[a], 16); \
    s[c] = s[c] + s[d];        s[b] = dado_b3_rotr32(s[b] ^ s[c], 12); \
    s[a] = s[a] + s[b] + (my); s[d] = dado_b3_rotr32(s[d] ^ s[a], 8);  \
    s[c] = s[c] + s[d];        s[b] = dado_b3_rotr32(s[b] ^ s[c], 7);  \
} while (0)
    for (int r = 0; r < 7; r++) {
        DADO_B3_G(0, 4,  8, 12, m[0],  m[1]);
        DADO_B3_G(1, 5,  9, 13, m[2],  m[3]);
        DADO_B3_G(2, 6, 10, 14, m[4],  m[5]);
        DADO_B3_G(3, 7, 11, 15, m[6],  m[7]);
        DADO_B3_G(0, 5, 10, 15, m[8],  m[9]);
        DADO_B3_G(1, 6, 11, 12, m[10], m[11]);
        DADO_B3_G(2, 7,  8, 13, m[12], m[13]);
        DADO_B3_G(3, 4,  9, 14, m[14], m[15]);
        if (r < 6) {
            uint32_t pm[16];
            for (int i = 0; i < 16; i++) pm[i] = m[PERM[i]];
            memcpy(m, pm, sizeof(m));
        }
    }
#undef DADO_B3_G
    for (int i = 0; i < 8; i++) {
        out[i] = s[i] ^ s[i + 8];
        out[i + 8] = s[i + 8] ^ cv[i];
    }
}

static void dado_blake3_hash(const uint8_t* input, size_t len, uint8_t digest[32]) {
    static const uint32_t IV[8] = {
        0x6A09E667u, 0xBB67AE85u, 0x3C6EF372u, 0xA54FF53Au,
        0x510E527Fu, 0x9B05688Cu, 0x1F83D9ABu, 0x5BE0CD19u
    };
    enum { CHUNK_START = 1, CHUNK_END = 2, PARENT = 4, ROOT = 8 };
    uint32_t cv_stack[54][8];
    size_t stack_len = 0;
    uint64_t chunk_counter = 0;
    size_t pos = 0;
    uint32_t root_cv[8];
    uint8_t root_block[64];
    uint8_t root_block_len = 0;
    uint64_t root_counter = 0;
    uint8_t root_flags = 0;

    for (;;) {
        size_t chunk_len = len - pos;
        if (chunk_len > 1024) chunk_len = 1024;
        bool is_last_chunk = (pos + chunk_len == len);
        uint32_t cv[8];
        memcpy(cv, IV, sizeof(cv));
        size_t cpos = 0;
        uint8_t block_idx = 0;
        for (;;) {
            size_t blen = chunk_len - cpos;
            if (blen > 64) blen = 64;
            bool is_last_block = (cpos + blen == chunk_len);
            uint8_t block[64];
            memset(block, 0, sizeof(block));
            if (blen > 0) memcpy(block, input + pos + cpos, blen);
            uint8_t flags = 0;
            if (block_idx == 0) flags |= CHUNK_START;
            if (is_last_block) flags |= CHUNK_END;
            if (is_last_block && is_last_chunk && stack_len == 0) {
                memcpy(root_cv, cv, sizeof(cv));
                memcpy(root_block, block, 64);
                root_block_len = (uint8_t)blen;
                root_counter = chunk_counter;
                root_flags = flags | ROOT;
                goto finalize;
            }
            uint32_t out[16];
            dado_b3_compress(cv, block, (uint8_t)blen, chunk_counter, flags, out);
            memcpy(cv, out, sizeof(cv));
            cpos += blen;
            block_idx++;
            if (is_last_block) break;
        }
        pos += chunk_len;
        if (is_last_chunk) {
            uint32_t right[8];
            memcpy(right, cv, sizeof(right));
            while (stack_len > 0) {
                stack_len--;
                uint8_t pblock[64];
                for (int i = 0; i < 8; i++) {
                    uint32_t w = cv_stack[stack_len][i];
                    pblock[i * 4 + 0] = (uint8_t)(w);
                    pblock[i * 4 + 1] = (uint8_t)(w >> 8);
                    pblock[i * 4 + 2] = (uint8_t)(w >> 16);
                    pblock[i * 4 + 3] = (uint8_t)(w >> 24);
                }
                for (int i = 0; i < 8; i++) {
                    uint32_t w = right[i];
                    pblock[32 + i * 4 + 0] = (uint8_t)(w);
                    pblock[32 + i * 4 + 1] = (uint8_t)(w >> 8);
                    pblock[32 + i * 4 + 2] = (uint8_t)(w >> 16);
                    pblock[32 + i * 4 + 3] = (uint8_t)(w >> 24);
                }
                if (stack_len == 0) {
                    memcpy(root_cv, IV, sizeof(IV));
                    memcpy(root_block, pblock, 64);
                    root_block_len = 64;
                    root_counter = 0;
                    root_flags = PARENT | ROOT;
                    goto finalize;
                }
                uint32_t out[16];
                dado_b3_compress(IV, pblock, 64, 0, PARENT, out);
                memcpy(right, out, sizeof(right));
            }
        } else {
            chunk_counter++;
            uint64_t total_chunks = chunk_counter;
            uint32_t cur[8];
            memcpy(cur, cv, sizeof(cur));
            while ((total_chunks & 1ULL) == 0ULL && stack_len > 0) {
                stack_len--;
                uint8_t pblock[64];
                for (int i = 0; i < 8; i++) {
                    uint32_t w = cv_stack[stack_len][i];
                    pblock[i * 4 + 0] = (uint8_t)(w);
                    pblock[i * 4 + 1] = (uint8_t)(w >> 8);
                    pblock[i * 4 + 2] = (uint8_t)(w >> 16);
                    pblock[i * 4 + 3] = (uint8_t)(w >> 24);
                }
                for (int i = 0; i < 8; i++) {
                    uint32_t w = cur[i];
                    pblock[32 + i * 4 + 0] = (uint8_t)(w);
                    pblock[32 + i * 4 + 1] = (uint8_t)(w >> 8);
                    pblock[32 + i * 4 + 2] = (uint8_t)(w >> 16);
                    pblock[32 + i * 4 + 3] = (uint8_t)(w >> 24);
                }
                uint32_t out[16];
                dado_b3_compress(IV, pblock, 64, 0, PARENT, out);
                memcpy(cur, out, sizeof(cur));
                total_chunks >>= 1;
            }
            memcpy(cv_stack[stack_len++], cur, sizeof(cur));
        }
    }
finalize: {
        uint32_t out[16];
        dado_b3_compress(root_cv, root_block, root_block_len, root_counter, root_flags, out);
        for (int i = 0; i < 8; i++) {
            digest[i * 4 + 0] = (uint8_t)(out[i]);
            digest[i * 4 + 1] = (uint8_t)(out[i] >> 8);
            digest[i * 4 + 2] = (uint8_t)(out[i] >> 16);
            digest[i * 4 + 3] = (uint8_t)(out[i] >> 24);
        }
    }
}

static DadoVal dado_data_hash(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_val_is_strlike(&text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "data.hash expects text: str");
    }
    uint8_t digest[32];
    dado_blake3_hash((const uint8_t*)text.as.s->data, text.as.s->len, digest);
    dado_release(text);
    static const char HEX[17] = "0123456789abcdef";
    char hex[64];
    for (int i = 0; i < 32; i++) {
        hex[i * 2] = HEX[digest[i] >> 4];
        hex[i * 2 + 1] = HEX[digest[i] & 0x0Fu];
    }
    return dado_val_str_len(hex, 64);
}

/* ============================================================================
 * SECTION 5: Closures & Builtin Pure Functions (23 Canonical + Extended)
 * ============================================================================ */

static DadoVal dado_closure_call_ref(const DadoClosure* cl, int argc, const DadoVal* argv) {
    if (!dado_step()) return dado_step_fault();
    if (!dado_enter_frame()) return dado_depth_fault();
    DadoVal r = cl->fn(cl->env, argc, argv);
    dado_leave_frame();
    return r;
}

static DadoVal dado_closure_call(DadoVal cl_val, int argc, const DadoVal* argv) {
    if (dado_is_err(cl_val)) return cl_val;
    if (cl_val.tag != DADO_CLOSURE) {
        dado_release(cl_val);
        return dado_hard_err("CAL001", "unknown callable target");
    }
    DadoVal r = dado_closure_call_ref(cl_val.as.cl, argc, argv);
    dado_release(cl_val);
    return r;
}

/* Canonical conversions: ok, err, str, int, float */
static DadoVal dado_bi_ok(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    return dado_val_ok(v);
}

static DadoVal dado_bi_err(DadoVal code, DadoVal detail) {
    if (dado_is_hard_err(code)) { dado_release(detail); return code; }
    if (dado_is_hard_err(detail)) { dado_release(code); return detail; }
    const char* cs = dado_val_is_strlike(&code) ? code.as.s->data : "err";
    DadoVal out = dado_val_err(cs, detail);
    dado_release(code);
    return out;
}

/* Builtin str(x): matches vm.rs BuiltinId::Str (Str|Path => s, other => compact JSON) */
static DadoVal dado_bi_str(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    if (v.tag == DADO_STR) return v;
    if (v.tag == DADO_PATH) { v.tag = DADO_STR; return v; }
    DadoBuf b;
    dado_buf_init(&b);
    dado_json_write_val(&b, &v, false, 0);
    DadoVal out = dado_val_str_len(b.data ? b.data : "", b.len);
    dado_buf_free(&b);
    dado_release(v);
    return out;
}

/* Builtin int(x) -> int! */
static DadoVal dado_bi_int(DadoVal v) {
    if (dado_is_err(v)) return v;
    if (v.tag == DADO_INT) return dado_val_ok(v);
    if (v.tag == DADO_FLOAT) {
        double f = v.as.f;
        if (!isfinite(f) || f < (double)INT64_MIN || f >= 9223372036854775808.0) {
            return dado_val_err_msg("parse_int_err", "float out of int64 range");
        }
        return dado_val_ok(dado_int((int64_t)f));
    }
    if (dado_val_is_strlike(&v)) {
        const char* s = v.as.s->data;
        size_t a = 0, z = v.as.s->len;
        while (a < z && isspace((unsigned char)s[a])) a++;
        while (z > a && isspace((unsigned char)s[z - 1])) z--;
        if (a == z) {
            dado_release(v);
            return dado_val_err_msg("parse_int_err", "cannot parse empty string as int");
        }
        char buf[64];
        size_t n = z - a;
        if (n >= sizeof(buf)) {
            dado_release(v);
            return dado_val_err_msg("parse_int_err", "integer literal too long");
        }
        dado_safe_memcpy(buf, s + a, n);
        buf[n] = '\0';
        errno = 0;
        char* endp = NULL;
        long long iv = strtoll(buf, &endp, 10);
        dado_release(v);
        if (errno != 0 || !endp || *endp != '\0') {
            return dado_val_err_msg("parse_int_err", "invalid integer");
        }
        return dado_val_ok(dado_int((int64_t)iv));
    }
    dado_release(v);
    return dado_val_err("parse_int_err", dado_none());
}

static bool dado_is_hex_float_str(const char* s, size_t len) {
    size_t i = 0;
    if (i < len && (s[i] == '+' || s[i] == '-')) i++;
    return (i + 1 < len && s[i] == '0' && (s[i + 1] == 'x' || s[i + 1] == 'X'));
}

/* Builtin float(x) -> float! */
static DadoVal dado_bi_float(DadoVal v) {
    if (dado_is_err(v)) return v;
    if (v.tag == DADO_FLOAT) return dado_val_ok(v);
    if (v.tag == DADO_INT) return dado_val_ok(dado_float((double)v.as.i));
    if (dado_val_is_strlike(&v)) {
        const char* s = v.as.s->data;
        size_t a = 0, z = v.as.s->len;
        while (a < z && isspace((unsigned char)s[a])) a++;
        while (z > a && isspace((unsigned char)s[z - 1])) z--;
        if (a == z) {
            dado_release(v);
            return dado_val_err_msg("parse_float_err", "invalid float");
        }
        char buf[128];
        size_t n = z - a;
        if (n >= sizeof(buf) || isspace((unsigned char)s[a]) || dado_is_hex_float_str(s + a, n)) {
            dado_release(v);
            return dado_val_err_msg("parse_float_err", "invalid float");
        }
        dado_safe_memcpy(buf, s + a, n);
        buf[n] = '\0';
        errno = 0;
        char* endp = NULL;
        double dv = strtod(buf, &endp);
        dado_release(v);
        if (errno != 0 || !endp || *endp != '\0' || !isfinite(dv)) {
            return dado_val_err_msg("parse_float_err", "invalid float");
        }
        return dado_val_ok(dado_float(dv));
    }
    dado_release(v);
    return dado_val_err("parse_float_err", dado_none());
}

static inline DadoVal dado_to_int(DadoVal v)   { return dado_bi_int(v); }
static inline DadoVal dado_to_float(DadoVal v) { return dado_bi_float(v); }

/* Higher-Order Collection Builtins (with automatic T! lifting matching vm.rs) */
static DadoVal dado_bi_map(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (xs.tag != DADO_LIST || cl.tag != DADO_CLOSURE) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "map expects list and closure");
    }
    const DadoList* l = xs.as.l;
    const DadoClosure* c = cl.as.cl;
    bool fallible = c->has_try != 0u;
    DadoVal out = dado_val_list(l->len);
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_closure_call_ref(c, 1, &l->items[i]);
        if (r.tag == DADO_ERR) {
            dado_release(out); dado_release(xs); dado_release(cl);
            return r;
        }
        if (r.tag == DADO_OK) {
            fallible = true;
            r = dado_unwrap_ok(r);
        }
        dado_list_push_raw(out.as.l, r);
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(out) : out;
}

static DadoVal dado_bi_flat_map(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (xs.tag != DADO_LIST || cl.tag != DADO_CLOSURE) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "flat_map expects list and closure");
    }
    const DadoList* l = xs.as.l;
    const DadoClosure* c = cl.as.cl;
    bool fallible = c->has_try != 0u;
    DadoVal out = dado_val_list(0);
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_closure_call_ref(c, 1, &l->items[i]);
        if (r.tag == DADO_ERR) {
            dado_release(out); dado_release(xs); dado_release(cl);
            return r;
        }
        if (r.tag == DADO_OK) {
            fallible = true;
            r = dado_unwrap_ok(r);
        }
        if (r.tag != DADO_LIST) {
            dado_release(r); dado_release(out); dado_release(xs); dado_release(cl);
            return dado_hard_err("TYP006", "flat_map closure must return list");
        }
        for (uint32_t j = 0; j < r.as.l->len; j++) {
            dado_list_push_raw(out.as.l, dado_retain(r.as.l->items[j]));
        }
        dado_release(r);
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(out) : out;
}

static DadoVal dado_bi_filter_map(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (xs.tag != DADO_LIST || cl.tag != DADO_CLOSURE) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "filter_map expects list and closure");
    }
    const DadoList* l = xs.as.l;
    const DadoClosure* c = cl.as.cl;
    bool fallible = c->has_try != 0u;
    DadoVal out = dado_val_list(0);
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_closure_call_ref(c, 1, &l->items[i]);
        if (r.tag == DADO_ERR) {
            dado_release(out); dado_release(xs); dado_release(cl);
            return r;
        }
        if (r.tag == DADO_OK) {
            fallible = true;
            r = dado_unwrap_ok(r);
        }
        if (r.tag != DADO_NONE) dado_list_push_raw(out.as.l, r);
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(out) : out;
}

static DadoVal dado_bi_filter(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (xs.tag != DADO_LIST || cl.tag != DADO_CLOSURE) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "filter expects list and closure");
    }
    const DadoList* l = xs.as.l;
    const DadoClosure* c = cl.as.cl;
    bool fallible = c->has_try != 0u;
    DadoVal out = dado_val_list(0);
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_closure_call_ref(c, 1, &l->items[i]);
        if (r.tag == DADO_ERR) {
            dado_release(out); dado_release(xs); dado_release(cl);
            return r;
        }
        if (r.tag == DADO_OK) {
            fallible = true;
            r = dado_unwrap_ok(r);
        }
        if (r.tag != DADO_BOOL) {
            dado_release(r); dado_release(out); dado_release(xs); dado_release(cl);
            return dado_hard_err("TYP006", "filter predicate must return bool");
        }
        if (r.as.b) dado_list_push_raw(out.as.l, dado_retain(l->items[i]));
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(out) : out;
}

static DadoVal dado_bi_fold(DadoVal xs, DadoVal init, DadoVal cl) {
    if (dado_is_err(xs))   { dado_release(init); dado_release(cl); return xs; }
    if (dado_is_err(init)) { dado_release(xs);   dado_release(cl); return init; }
    if (dado_is_err(cl))   { dado_release(xs);   dado_release(init); return cl; }
    if (xs.tag != DADO_LIST || cl.tag != DADO_CLOSURE) {
        dado_release(xs); dado_release(init); dado_release(cl);
        return dado_hard_err("TYP005", "fold expects list and closure");
    }
    const DadoList* l = xs.as.l;
    const DadoClosure* c = cl.as.cl;
    bool fallible = c->has_try != 0u;
    DadoVal acc = init;
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal args[2] = {acc, l->items[i]};
        DadoVal r = dado_closure_call_ref(c, 2, args);
        dado_release(acc);
        if (r.tag == DADO_ERR) {
            dado_release(xs); dado_release(cl);
            return r;
        }
        if (r.tag == DADO_OK) {
            fallible = true;
            r = dado_unwrap_ok(r);
        }
        acc = r;
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(acc) : acc;
}

static DadoVal dado_bi_any(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (xs.tag != DADO_LIST || cl.tag != DADO_CLOSURE) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "any expects list and closure");
    }
    const DadoList* l = xs.as.l;
    const DadoClosure* c = cl.as.cl;
    bool fallible = c->has_try != 0u;
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_closure_call_ref(c, 1, &l->items[i]);
        if (r.tag == DADO_ERR) { dado_release(xs); dado_release(cl); return r; }
        if (r.tag == DADO_OK) { fallible = true; r = dado_unwrap_ok(r); }
        if (r.tag != DADO_BOOL) {
            dado_release(r); dado_release(xs); dado_release(cl);
            return dado_hard_err("TYP006", "any predicate must return bool");
        }
        if (r.as.b) {
            dado_release(xs); dado_release(cl);
            return fallible ? dado_val_ok(dado_bool(true)) : dado_bool(true);
        }
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(dado_bool(false)) : dado_bool(false);
}

static DadoVal dado_bi_all(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (xs.tag != DADO_LIST || cl.tag != DADO_CLOSURE) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "all expects list and closure");
    }
    const DadoList* l = xs.as.l;
    const DadoClosure* c = cl.as.cl;
    bool fallible = c->has_try != 0u;
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_closure_call_ref(c, 1, &l->items[i]);
        if (r.tag == DADO_ERR) { dado_release(xs); dado_release(cl); return r; }
        if (r.tag == DADO_OK) { fallible = true; r = dado_unwrap_ok(r); }
        if (r.tag != DADO_BOOL) {
            dado_release(r); dado_release(xs); dado_release(cl);
            return dado_hard_err("TYP006", "all predicate must return bool");
        }
        if (!r.as.b) {
            dado_release(xs); dado_release(cl);
            return fallible ? dado_val_ok(dado_bool(false)) : dado_bool(false);
        }
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(dado_bool(true)) : dado_bool(true);
}

static DadoVal dado_bi_find(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (xs.tag != DADO_LIST || cl.tag != DADO_CLOSURE) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "find expects list and closure");
    }
    const DadoList* l = xs.as.l;
    const DadoClosure* c = cl.as.cl;
    bool fallible = c->has_try != 0u;
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_closure_call_ref(c, 1, &l->items[i]);
        if (r.tag == DADO_ERR) { dado_release(xs); dado_release(cl); return r; }
        if (r.tag == DADO_OK) { fallible = true; r = dado_unwrap_ok(r); }
        if (r.tag != DADO_BOOL) {
            dado_release(r); dado_release(xs); dado_release(cl);
            return dado_hard_err("TYP006", "find predicate must return bool");
        }
        if (r.as.b) {
            DadoVal found = dado_retain(l->items[i]);
            dado_release(xs); dado_release(cl);
            return fallible ? dado_val_ok(found) : found;
        }
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(dado_none()) : dado_none();
}

static DadoVal dado_bi_group_by(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (xs.tag != DADO_LIST || cl.tag != DADO_CLOSURE) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "group_by expects list and closure");
    }
    const DadoList* l = xs.as.l;
    const DadoClosure* c = cl.as.cl;
    bool fallible = c->has_try != 0u;
    DadoVal out = dado_val_rec();
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal kv = dado_closure_call_ref(c, 1, &l->items[i]);
        if (kv.tag == DADO_ERR) { dado_release(out); dado_release(xs); dado_release(cl); return kv; }
        if (kv.tag == DADO_OK) { fallible = true; kv = dado_unwrap_ok(kv); }
        DadoVal ks = dado_to_str(kv);
        int32_t idx = dado_rec_find_str(out.as.r, ks.as.s);
        if (idx >= 0) {
            dado_list_push_raw(out.as.r->entries[idx].val.as.l, dado_retain(l->items[i]));
            dado_release(ks);
        } else {
            DadoVal grp = dado_val_list(1);
            dado_list_push_raw(grp.as.l, dado_retain(l->items[i]));
            dado_rec_put_owned(out.as.r, ks.as.s, grp);
        }
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(out) : out;
}

/* Stable bottom-up merge sort for sort_by / sort */
typedef struct DadoSortPair {
    DadoVal key;
    DadoVal item;
} DadoSortPair;

static void dado_stable_sort_pairs(DadoSortPair* arr, uint32_t n, bool desc) {
    if (n <= 1) return;
    DadoSortPair* tmp = (DadoSortPair*)dado_malloc(dado_checked_mul_sz((size_t)n, sizeof(DadoSortPair)));
    for (uint32_t width = 1; width < n; width *= 2u) {
        for (uint32_t left = 0; left < n; left += 2u * width) {
            uint32_t mid = left + width;
            if (mid > n) mid = n;
            uint32_t right = left + 2u * width;
            if (right > n) right = n;
            uint32_t i = left, j = mid, k = left;
            while (i < mid && j < right) {
                int c = dado_cmp_ref(&arr[i].key, &arr[j].key);
                if (desc) c = -c;
                if (c <= 0) tmp[k++] = arr[i++];
                else tmp[k++] = arr[j++];
            }
            while (i < mid) tmp[k++] = arr[i++];
            while (j < right) tmp[k++] = arr[j++];
        }
        dado_safe_memcpy(arr, tmp, (size_t)n * sizeof(DadoSortPair));
    }
    dado_free(tmp);
}

static DadoVal dado_bi_sort_by(DadoVal xs, DadoVal by_cl, DadoVal desc_val) {
    if (dado_is_err(xs))       { dado_release(by_cl); dado_release(desc_val); return xs; }
    if (dado_is_err(by_cl))    { dado_release(xs);    dado_release(desc_val); return by_cl; }
    if (dado_is_err(desc_val)) { dado_release(xs);    dado_release(by_cl);    return desc_val; }
    if (xs.tag != DADO_LIST || by_cl.tag != DADO_CLOSURE) {
        dado_release(xs); dado_release(by_cl); dado_release(desc_val);
        return dado_hard_err("TYP008", "sort_by expects list and 'by:' closure");
    }
    bool desc = (desc_val.tag == DADO_BOOL) ? desc_val.as.b : false;
    dado_release(desc_val);
    const DadoList* l = xs.as.l;
    const DadoClosure* c = by_cl.as.cl;
    if (l->len == 0) { dado_release(xs); dado_release(by_cl); return dado_val_list(0); }
    DadoSortPair* pairs = (DadoSortPair*)dado_malloc(dado_checked_mul_sz((size_t)l->len, sizeof(DadoSortPair)));
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal k = dado_closure_call_ref(c, 1, &l->items[i]);
        if (k.tag == DADO_ERR) {
            for (uint32_t j = 0; j < i; j++) {
                dado_release(pairs[j].key);
                dado_release(pairs[j].item);
            }
            dado_free(pairs); dado_release(xs); dado_release(by_cl);
            return k;
        }
        pairs[i].key = k;
        pairs[i].item = dado_retain(l->items[i]);
    }
    dado_stable_sort_pairs(pairs, l->len, desc);
    DadoVal out = dado_val_list(l->len);
    for (uint32_t i = 0; i < l->len; i++) {
        dado_release(pairs[i].key);
        out.as.l->items[i] = pairs[i].item;
    }
    out.as.l->len = l->len;
    dado_free(pairs);
    dado_release(xs);
    dado_release(by_cl);
    return out;
}

static DadoVal dado_bi_sum(DadoVal xs, DadoVal by_opt) {
    if (dado_is_err(xs))     { dado_release(by_opt); return xs; }
    if (dado_is_err(by_opt)) { dado_release(xs); return by_opt; }
    if (xs.tag != DADO_LIST) {
        dado_release(xs); dado_release(by_opt);
        return dado_hard_err("TYP005", "sum expects list");
    }
    const DadoList* l = xs.as.l;
    const DadoClosure* c = (by_opt.tag == DADO_CLOSURE) ? by_opt.as.cl : NULL;
    int64_t total_i = 0;
    double total_f = 0.0;
    bool is_float = false;
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal v = c ? dado_closure_call_ref(c, 1, &l->items[i]) : dado_retain(l->items[i]);
        if (v.tag == DADO_ERR) { dado_release(xs); dado_release(by_opt); return v; }
        if (v.tag == DADO_INT) {
            /* Saturating add matching vm.rs */
            int64_t r = 0;
            if (dado_checked_i64_add(total_i, v.as.i, &r)) total_i = r;
            else total_i = (v.as.i > 0) ? INT64_MAX : INT64_MIN;
            total_f += (double)v.as.i;
        } else if (v.tag == DADO_FLOAT) {
            is_float = true;
            total_f += v.as.f;
        } else {
            dado_release(v); dado_release(xs); dado_release(by_opt);
            return dado_hard_err("TYP007", "sum expects numeric values");
        }
    }
    dado_release(xs);
    dado_release(by_opt);
    return is_float ? dado_float(total_f) : dado_int(total_i);
}

static DadoVal dado_bi_take(DadoVal xs, DadoVal n_val) {
    if (dado_is_err(xs))    { dado_release(n_val); return xs; }
    if (dado_is_err(n_val)) { dado_release(xs); return n_val; }
    if (xs.tag != DADO_LIST) { dado_release(xs); dado_release(n_val); return dado_hard_err("TYP005", "take expects list"); }
    int64_t n = (n_val.tag == DADO_INT && n_val.as.i > 0) ? n_val.as.i : 0;
    dado_release(n_val);
    uint32_t count = (uint64_t)n < (uint64_t)xs.as.l->len ? (uint32_t)n : xs.as.l->len;
    DadoVal out = dado_val_list(count);
    for (uint32_t i = 0; i < count; i++) out.as.l->items[i] = dado_retain(xs.as.l->items[i]);
    out.as.l->len = count;
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_skip(DadoVal xs, DadoVal n_val) {
    if (dado_is_err(xs))    { dado_release(n_val); return xs; }
    if (dado_is_err(n_val)) { dado_release(xs); return n_val; }
    if (xs.tag != DADO_LIST) { dado_release(xs); dado_release(n_val); return dado_hard_err("TYP005", "skip expects list"); }
    int64_t n = (n_val.tag == DADO_INT && n_val.as.i > 0) ? n_val.as.i : 0;
    dado_release(n_val);
    uint32_t start = (uint64_t)n < (uint64_t)xs.as.l->len ? (uint32_t)n : xs.as.l->len;
    uint32_t count = xs.as.l->len - start;
    DadoVal out = dado_val_list(count);
    for (uint32_t i = 0; i < count; i++) out.as.l->items[i] = dado_retain(xs.as.l->items[start + i]);
    out.as.l->len = count;
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_slice(DadoVal target, DadoVal start_val, DadoVal end_val) {
    if (dado_is_err(target))    { dado_release(start_val); dado_release(end_val); return target; }
    if (dado_is_err(start_val)) { dado_release(target);    dado_release(end_val); return start_val; }
    if (dado_is_err(end_val))   { dado_release(target);    dado_release(start_val); return end_val; }
    bool has_s = false, has_e = false;
    int64_t s = 0, e = 0;
    if (start_val.tag == DADO_INT) { has_s = true; s = start_val.as.i; }
    else if (start_val.tag != DADO_NONE) {
        dado_release(target); dado_release(start_val); dado_release(end_val);
        return dado_hard_err("TYP005", "slice 'start' expects int");
    }
    if (end_val.tag == DADO_INT) { has_e = true; e = end_val.as.i; }
    else if (end_val.tag != DADO_NONE) {
        dado_release(target); dado_release(start_val); dado_release(end_val);
        return dado_hard_err("TYP005", "slice 'end' expects int");
    }
    return dado_slice(target, has_s, s, has_e, e);
}

static DadoVal dado_bi_reverse(DadoVal xs) {
    if (dado_is_err(xs)) return xs;
    if (xs.tag != DADO_LIST) { dado_release(xs); return dado_hard_err("TYP005", "reverse expects list"); }
    DadoList* l = xs.as.l;
    if (l->rc == 1u) {
        for (uint32_t i = 0; i < l->len / 2u; i++) {
            DadoVal tmp = l->items[i];
            l->items[i] = l->items[l->len - 1u - i];
            l->items[l->len - 1u - i] = tmp;
        }
        return xs;
    }
    DadoVal out = dado_val_list(l->len);
    for (uint32_t i = 0; i < l->len; i++) {
        out.as.l->items[i] = dado_retain(l->items[l->len - 1u - i]);
    }
    out.as.l->len = l->len;
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_unique(DadoVal xs) {
    if (dado_is_err(xs)) return xs;
    if (xs.tag != DADO_LIST) { dado_release(xs); return dado_hard_err("TYP005", "unique expects list"); }
    const DadoList* l = xs.as.l;
    DadoVal out = dado_val_list(0);
    for (uint32_t i = 0; i < l->len; i++) {
        bool dup = false;
        for (uint32_t j = 0; j < out.as.l->len; j++) {
            if (dado_eq_ref(&out.as.l->items[j], &l->items[i])) { dup = true; break; }
        }
        if (!dup) dado_list_push_raw(out.as.l, dado_retain(l->items[i]));
    }
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_keys(DadoVal rec) {
    if (dado_is_err(rec)) return rec;
    if (rec.tag != DADO_REC) { dado_release(rec); return dado_hard_err("TYP005", "keys expects record"); }
    const DadoRec* r = rec.as.r;
    DadoVal out = dado_val_list(r->len);
    if (r->len > 0) {
        const DadoRecEntry* stack_ptrs[32];
        const DadoRecEntry** sorted = (r->len <= 32u)
            ? stack_ptrs
            : (const DadoRecEntry**)dado_malloc(dado_checked_mul_sz((size_t)r->len, sizeof(const DadoRecEntry*)));
        dado_rec_sorted_entries(r, sorted);
        for (uint32_t i = 0; i < r->len; i++) {
            out.as.l->items[i] = dado_val_from_str(dado_str_retain(sorted[i]->key));
        }
        if (sorted != stack_ptrs) dado_free(sorted);
    }
    out.as.l->len = r->len;
    dado_release(rec);
    return out;
}

static DadoVal dado_bi_values(DadoVal rec) {
    if (dado_is_err(rec)) return rec;
    if (rec.tag != DADO_REC) { dado_release(rec); return dado_hard_err("TYP005", "values expects record"); }
    const DadoRec* r = rec.as.r;
    DadoVal out = dado_val_list(r->len);
    if (r->len > 0) {
        const DadoRecEntry* stack_ptrs[32];
        const DadoRecEntry** sorted = (r->len <= 32u)
            ? stack_ptrs
            : (const DadoRecEntry**)dado_malloc(dado_checked_mul_sz((size_t)r->len, sizeof(const DadoRecEntry*)));
        dado_rec_sorted_entries(r, sorted);
        for (uint32_t i = 0; i < r->len; i++) {
            out.as.l->items[i] = dado_retain(sorted[i]->val);
        }
        if (sorted != stack_ptrs) dado_free(sorted);
    }
    out.as.l->len = r->len;
    dado_release(rec);
    return out;
}

static DadoVal dado_bi_entries(DadoVal rec) {
    if (dado_is_err(rec)) return rec;
    if (rec.tag != DADO_REC) { dado_release(rec); return dado_hard_err("TYP005", "entries expects record"); }
    const DadoRec* r = rec.as.r;
    DadoVal out = dado_val_list(r->len);
    if (r->len > 0) {
        const DadoRecEntry* stack_ptrs[32];
        const DadoRecEntry** sorted = (r->len <= 32u)
            ? stack_ptrs
            : (const DadoRecEntry**)dado_malloc(dado_checked_mul_sz((size_t)r->len, sizeof(const DadoRecEntry*)));
        dado_rec_sorted_entries(r, sorted);
        for (uint32_t i = 0; i < r->len; i++) {
            DadoVal row = dado_val_rec();
            dado_rec_put_owned(row.as.r, dado_str_new("key"), dado_val_from_str(dado_str_retain(sorted[i]->key)));
            dado_rec_put_owned(row.as.r, dado_str_new("value"), dado_retain(sorted[i]->val));
            out.as.l->items[i] = row;
        }
        if (sorted != stack_ptrs) dado_free(sorted);
    }
    out.as.l->len = r->len;
    dado_release(rec);
    return out;
}

/* Extended Pure Builtin Utilities & List HOF Aliases */
static inline DadoVal dado_list_map(DadoVal xs, DadoVal cl)              { return dado_bi_map(xs, cl); }
static inline DadoVal dado_list_filter(DadoVal xs, DadoVal cl)           { return dado_bi_filter(xs, cl); }
static inline DadoVal dado_list_reduce(DadoVal xs, DadoVal init, DadoVal cl) { return dado_bi_fold(xs, init, cl); }
static inline DadoVal dado_list_any(DadoVal xs, DadoVal cl)              { return dado_bi_any(xs, cl); }
static inline DadoVal dado_list_all(DadoVal xs, DadoVal cl)              { return dado_bi_all(xs, cl); }
static inline DadoVal dado_list_find(DadoVal xs, DadoVal cl)             { return dado_bi_find(xs, cl); }

static DadoVal dado_list_count(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (xs.tag != DADO_LIST || cl.tag != DADO_CLOSURE) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "count expects list and closure");
    }
    const DadoList* l = xs.as.l;
    const DadoClosure* c = cl.as.cl;
    bool fallible = c->has_try != 0u;
    int64_t cnt = 0;
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_closure_call_ref(c, 1, &l->items[i]);
        if (r.tag == DADO_ERR) { dado_release(xs); dado_release(cl); return r; }
        if (r.tag == DADO_OK) { fallible = true; r = dado_unwrap_ok(r); }
        if (r.tag != DADO_BOOL) {
            dado_release(r); dado_release(xs); dado_release(cl);
            return dado_hard_err("TYP006", "count predicate must return bool");
        }
        if (r.as.b) cnt++;
    }
    dado_release(xs); dado_release(cl);
    return fallible ? dado_val_ok(dado_int(cnt)) : dado_int(cnt);
}

static inline DadoVal dado_bi_len(DadoVal v) { return dado_get_len(v); }

static const char* dado_memmem(const char* hay, size_t hlen, const char* needle, size_t nlen);

static DadoVal dado_bi_contains(DadoVal col, DadoVal item) {
    if (dado_is_err(col))  { dado_release(item); return col; }
    if (dado_is_err(item)) { dado_release(col); return item; }
    bool found = false;
    if (col.tag == DADO_LIST) {
        for (uint32_t i = 0; i < col.as.l->len; i++) {
            if (dado_eq_ref(&col.as.l->items[i], &item)) { found = true; break; }
        }
    } else if (col.tag == DADO_REC && dado_val_is_strlike(&item)) {
        found = dado_rec_find_str(col.as.r, item.as.s) >= 0;
    } else if (dado_val_is_strlike(&col) && dado_val_is_strlike(&item)) {
        if (item.as.s->len == 0) found = true;
        else if (item.as.s->len <= col.as.s->len) {
            found = dado_memmem(col.as.s->data, col.as.s->len, item.as.s->data, item.as.s->len) != NULL;
        }
    } else {
        dado_release(col); dado_release(item);
        return dado_hard_err("TYP005", "contains expects list, record, or str");
    }
    dado_release(col); dado_release(item);
    return dado_bool(found);
}

static DadoVal dado_bi_range(DadoVal start_v, DadoVal end_v) {
    if (dado_is_err(start_v)) { dado_release(end_v); return start_v; }
    if (dado_is_err(end_v))   { dado_release(start_v); return end_v; }
    if (start_v.tag != DADO_INT || end_v.tag != DADO_INT) {
        dado_release(start_v); dado_release(end_v);
        return dado_hard_err("TYP005", "range expects int bounds");
    }
    int64_t a = start_v.as.i, b = end_v.as.i;
    if (b <= a) return dado_val_list(0);
    uint64_t diff = (uint64_t)b - (uint64_t)a;
    if (diff > 10000000ULL) return dado_hard_err("VM005", "range size exceeds limit");
    DadoVal out = dado_val_list((uint32_t)diff);
    for (uint32_t i = 0; i < (uint32_t)diff; i++) out.as.l->items[i] = dado_int(a + (int64_t)i);
    out.as.l->len = (uint32_t)diff;
    return out;
}

static DadoVal dado_bi_sort(DadoVal xs) {
    if (dado_is_err(xs)) return xs;
    if (xs.tag != DADO_LIST) { dado_release(xs); return dado_hard_err("TYP005", "sort expects list"); }
    const DadoList* l = xs.as.l;
    if (l->len == 0) { dado_release(xs); return dado_val_list(0); }
    DadoSortPair* pairs = (DadoSortPair*)dado_malloc(dado_checked_mul_sz((size_t)l->len, sizeof(DadoSortPair)));
    for (uint32_t i = 0; i < l->len; i++) {
        pairs[i].key = dado_retain(l->items[i]);
        pairs[i].item = pairs[i].key;
    }
    dado_stable_sort_pairs(pairs, l->len, false);
    DadoVal out = dado_val_list(l->len);
    for (uint32_t i = 0; i < l->len; i++) out.as.l->items[i] = pairs[i].item;
    out.as.l->len = l->len;
    dado_free(pairs);
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_flatten(DadoVal xs) {
    if (dado_is_err(xs)) return xs;
    if (xs.tag != DADO_LIST) { dado_release(xs); return dado_hard_err("TYP005", "flatten expects list"); }
    DadoVal out = dado_val_list(0);
    for (uint32_t i = 0; i < xs.as.l->len; i++) {
        const DadoVal* el = &xs.as.l->items[i];
        if (el->tag == DADO_LIST) {
            for (uint32_t j = 0; j < el->as.l->len; j++) {
                dado_list_push_raw(out.as.l, dado_retain(el->as.l->items[j]));
            }
        } else {
            dado_list_push_raw(out.as.l, dado_retain(*el));
        }
    }
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_abs(DadoVal v) {
    if (dado_is_err(v)) return v;
    if (v.tag == DADO_INT) {
        if (v.as.i == INT64_MIN) return dado_hard_err("OVF001", "abs(INT64_MIN) overflow");
        return dado_int(v.as.i < 0 ? -v.as.i : v.as.i);
    }
    if (v.tag == DADO_FLOAT) return dado_float(fabs(v.as.f));
    dado_release(v);
    return dado_hard_err("TYP005", "abs expects number");
}

static DadoVal dado_bi_min(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (dado_cmp_ref(&a, &b) <= 0) { dado_release(b); return a; }
    dado_release(a);
    return b;
}

static DadoVal dado_bi_max(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (dado_cmp_ref(&a, &b) >= 0) { dado_release(b); return a; }
    dado_release(a);
    return b;
}

static DadoVal dado_bi_round(DadoVal v) {
    if (dado_is_err(v)) return v;
    if (v.tag == DADO_INT) return v;
    if (v.tag == DADO_FLOAT) return dado_float(round(v.as.f));
    dado_release(v);
    return dado_hard_err("TYP005", "round expects number");
}

static DadoVal dado_bi_floor(DadoVal v) {
    if (dado_is_err(v)) return v;
    if (v.tag == DADO_INT) return v;
    if (v.tag == DADO_FLOAT) return dado_float(floor(v.as.f));
    dado_release(v);
    return dado_hard_err("TYP005", "floor expects number");
}

static DadoVal dado_bi_ceil(DadoVal v) {
    if (dado_is_err(v)) return v;
    if (v.tag == DADO_INT) return v;
    if (v.tag == DADO_FLOAT) return dado_float(ceil(v.as.f));
    dado_release(v);
    return dado_hard_err("TYP005", "ceil expects number");
}

static DadoVal dado_bi_sqrt(DadoVal v) {
    if (dado_is_err(v)) return v;
    double d = 0.0;
    if (!dado_val_as_double(&v, &d)) { dado_release(v); return dado_hard_err("TYP005", "sqrt expects number"); }
    return dado_float(sqrt(d));
}

static DadoVal dado_bi_pow(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    double da = 0.0, db = 0.0;
    if (!dado_val_as_double(&a, &da) || !dado_val_as_double(&b, &db)) {
        dado_release(a); dado_release(b);
        return dado_hard_err("TYP005", "pow expects numbers");
    }
    return dado_float(pow(da, db));
}

static DadoVal dado_bi_clamp(DadoVal x, DadoVal lo, DadoVal hi) {
    if (dado_is_err(x))  { dado_release(lo); dado_release(hi); return x; }
    if (dado_is_err(lo)) { dado_release(x);  dado_release(hi); return lo; }
    if (dado_is_err(hi)) { dado_release(x);  dado_release(lo); return hi; }
    if (dado_cmp_ref(&x, &lo) < 0) { dado_release(x); dado_release(hi); return lo; }
    if (dado_cmp_ref(&x, &hi) > 0) { dado_release(x); dado_release(lo); return hi; }
    dado_release(lo); dado_release(hi);
    return x;
}

static inline DadoVal dado_bi_some(DadoVal v) { return v; }

static DadoVal dado_bi_is_ok(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    bool r = (v.tag == DADO_OK);
    dado_release(v);
    return dado_bool(r);
}

static DadoVal dado_bi_is_err(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    bool r = (v.tag == DADO_ERR);
    dado_release(v);
    return dado_bool(r);
}

static DadoVal dado_bi_is_some(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    bool r = (v.tag != DADO_NONE);
    dado_release(v);
    return dado_bool(r);
}

static DadoVal dado_bi_is_none(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    bool r = (v.tag == DADO_NONE);
    dado_release(v);
    return dado_bool(r);
}

static DadoVal dado_bi_unwrap_or(DadoVal v, DadoVal fallback) {
    if (dado_is_hard_err(v)) { dado_release(fallback); return v; }
    if (v.tag == DADO_NONE || v.tag == DADO_ERR) { dado_release(v); return fallback; }
    dado_release(fallback);
    return dado_unwrap_ok(v);
}

static DadoVal dado_bi_zip(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (a.tag != DADO_LIST || b.tag != DADO_LIST) {
        dado_release(a); dado_release(b);
        return dado_hard_err("TYP005", "zip expects lists");
    }
    uint32_t n = a.as.l->len < b.as.l->len ? a.as.l->len : b.as.l->len;
    DadoVal out = dado_val_list(n);
    for (uint32_t i = 0; i < n; i++) {
        DadoVal pair = dado_val_list(2);
        dado_list_push_raw(pair.as.l, dado_retain(a.as.l->items[i]));
        dado_list_push_raw(pair.as.l, dado_retain(b.as.l->items[i]));
        out.as.l->items[i] = pair;
    }
    out.as.l->len = n;
    dado_release(a); dado_release(b);
    return out;
}

static DadoVal dado_bi_enumerate(DadoVal xs) {
    if (dado_is_err(xs)) return xs;
    if (xs.tag != DADO_LIST) { dado_release(xs); return dado_hard_err("TYP005", "enumerate expects list"); }
    uint32_t n = xs.as.l->len;
    DadoVal out = dado_val_list(n);
    for (uint32_t i = 0; i < n; i++) {
        DadoVal pair = dado_val_list(2);
        dado_list_push_raw(pair.as.l, dado_int((int64_t)i));
        dado_list_push_raw(pair.as.l, dado_retain(xs.as.l->items[i]));
        out.as.l->items[i] = pair;
    }
    out.as.l->len = n;
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_from_entries(DadoVal xs) {
    if (dado_is_err(xs)) return xs;
    if (xs.tag != DADO_LIST) { dado_release(xs); return dado_hard_err("TYP005", "from_entries expects list"); }
    DadoVal out = dado_val_rec();
    for (uint32_t i = 0; i < xs.as.l->len; i++) {
        const DadoVal* el = &xs.as.l->items[i];
        if (el->tag == DADO_REC) {
            const DadoVal* k = dado_rec_get_cstr(el->as.r, "key");
            const DadoVal* v = dado_rec_get_cstr(el->as.r, "value");
            if (k && dado_val_is_strlike(k)) {
                dado_rec_put_owned(out.as.r, dado_str_retain(k->as.s), v ? dado_retain(*v) : dado_none());
            }
        } else if (el->tag == DADO_LIST && el->as.l->len >= 2 && dado_val_is_strlike(&el->as.l->items[0])) {
            dado_rec_put_owned(out.as.r, dado_str_retain(el->as.l->items[0].as.s), dado_retain(el->as.l->items[1]));
        }
    }
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_merge(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (a.tag != DADO_REC || b.tag != DADO_REC) {
        dado_release(a); dado_release(b);
        return dado_hard_err("TYP005", "merge expects records");
    }
    DadoVal err = dado_rec_spread(&a, b);
    if (dado_is_err(err)) { dado_release(a); return err; }
    return a;
}

static DadoVal dado_bi_type_of(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    const char* tn = dado_type_name(v.tag);
    dado_release(v);
    return dado_val_str(tn);
}

static DadoVal dado_bi_assert(DadoVal cond, DadoVal msg) {
    if (dado_is_err(cond)) { dado_release(msg); return cond; }
    if (dado_is_err(msg))  { dado_release(cond); return msg; }
    if (cond.tag == DADO_BOOL && cond.as.b) {
        dado_release(msg);
        return dado_none();
    }
    const char* ms = dado_val_is_strlike(&msg) ? msg.as.s->data : "assertion failed";
    DadoVal err = dado_hard_err("VM_ASSERT", ms);
    dado_release(cond);
    dado_release(msg);
    return err;
}

/* ============================================================================
 * SECTION 6: txt Pack (All 19 Canonical Ops + Self-Contained C99 Regex Engine)
 * ============================================================================ */

static const char* dado_memmem(const char* hay, size_t hlen, const char* needle, size_t nlen) {
    if (nlen == 0) return hay;
    if (nlen > hlen) return NULL;
    char first = needle[0];
    size_t limit = hlen - nlen + 1;
    for (size_t i = 0; i < limit; i++) {
        if (hay[i] == first && memcmp(hay + i, needle, nlen) == 0) {
            return hay + i;
        }
    }
    return NULL;
}

static DadoVal dado_txt_contains(DadoVal text, DadoVal sub) {
    if (dado_is_err(text)) { dado_release(sub); return text; }
    if (dado_is_err(sub))  { dado_release(text); return sub; }
    if (!dado_val_is_strlike(&text) || !dado_val_is_strlike(&sub)) {
        dado_release(text); dado_release(sub);
        return dado_hard_err("ARG_ERR", "txt.contains expects str arguments");
    }
    bool found = dado_memmem(text.as.s->data, text.as.s->len, sub.as.s->data, sub.as.s->len) != NULL;
    dado_release(text); dado_release(sub);
    return dado_bool(found);
}

static DadoVal dado_txt_count(DadoVal text, DadoVal sub) {
    if (dado_is_err(text)) { dado_release(sub); return text; }
    if (dado_is_err(sub))  { dado_release(text); return sub; }
    if (!dado_val_is_strlike(&text) || !dado_val_is_strlike(&sub)) {
        dado_release(text); dado_release(sub);
        return dado_hard_err("ARG_ERR", "txt.count expects str arguments");
    }
    int64_t cnt = 0;
    const DadoStr* ts = text.as.s;
    const DadoStr* ss = sub.as.s;
    if (ss->len > 0 && ss->len <= ts->len) {
        size_t pos = 0;
        while (pos + ss->len <= ts->len) {
            const char* hit = dado_memmem(ts->data + pos, ts->len - pos, ss->data, ss->len);
            if (!hit) break;
            cnt++;
            pos = (size_t)(hit - ts->data) + ss->len;
        }
    }
    dado_release(text); dado_release(sub);
    return dado_int(cnt);
}

static DadoVal dado_txt_replace(DadoVal text, DadoVal from, DadoVal to) {
    if (dado_is_err(text)) { dado_release(from); dado_release(to); return text; }
    if (dado_is_err(from)) { dado_release(text); dado_release(to); return from; }
    if (dado_is_err(to))   { dado_release(text); dado_release(from); return to; }
    if (!dado_val_is_strlike(&text) || !dado_val_is_strlike(&from) || !dado_val_is_strlike(&to)) {
        dado_release(text); dado_release(from); dado_release(to);
        return dado_hard_err("ARG_ERR", "txt.replace expects str arguments");
    }
    const DadoStr* ts = text.as.s;
    const DadoStr* fs = from.as.s;
    const DadoStr* tos = to.as.s;
    DadoBuf b;
    dado_buf_init(&b);
    if (fs->len == 0) {
        /* Matches Rust str::replace("", to): insert `to` before each char and at end */
        dado_buf_push_mem(&b, tos->data, tos->len);
        size_t pos = 0;
        while (pos < ts->len) {
            size_t start = pos;
            (void)dado_utf8_decode_one(ts->data, ts->len, &pos);
            dado_buf_push_mem(&b, ts->data + start, pos - start);
            dado_buf_push_mem(&b, tos->data, tos->len);
        }
    } else {
        size_t pos = 0;
        while (pos < ts->len) {
            const char* hit = dado_memmem(ts->data + pos, ts->len - pos, fs->data, fs->len);
            if (!hit) {
                dado_buf_push_mem(&b, ts->data + pos, ts->len - pos);
                break;
            }
            size_t hidx = (size_t)(hit - ts->data);
            if (hidx > pos) dado_buf_push_mem(&b, ts->data + pos, hidx - pos);
            dado_buf_push_mem(&b, tos->data, tos->len);
            pos = hidx + fs->len;
        }
    }
    dado_release(text); dado_release(from); dado_release(to);
    DadoVal out = dado_val_str_len(b.data ? b.data : "", b.len);
    dado_buf_free(&b);
    return out;
}

static DadoVal dado_txt_split(DadoVal text, DadoVal sep) {
    if (dado_is_err(text)) { dado_release(sep); return text; }
    if (dado_is_err(sep))  { dado_release(text); return sep; }
    if (!dado_val_is_strlike(&text) || !dado_val_is_strlike(&sep)) {
        dado_release(text); dado_release(sep);
        return dado_hard_err("ARG_ERR", "txt.split expects str arguments");
    }
    const DadoStr* ts = text.as.s;
    const DadoStr* ss = sep.as.s;
    DadoVal out = dado_val_list(0);
    if (ss->len == 0) {
        /* Matches Rust str::split(""): ["", c1, c2, ..., ""] */
        dado_list_push_raw(out.as.l, dado_val_from_str(dado_str_empty()));
        size_t pos = 0;
        while (pos < ts->len) {
            size_t st = pos;
            (void)dado_utf8_decode_one(ts->data, ts->len, &pos);
            dado_list_push_raw(out.as.l, dado_val_str_len(ts->data + st, pos - st));
        }
        dado_list_push_raw(out.as.l, dado_val_from_str(dado_str_empty()));
    } else {
        size_t pos = 0;
        for (;;) {
            const char* hit = dado_memmem(ts->data + pos, ts->len - pos, ss->data, ss->len);
            if (!hit) {
                dado_list_push_raw(out.as.l, dado_val_str_len(ts->data + pos, ts->len - pos));
                break;
            }
            size_t hidx = (size_t)(hit - ts->data);
            dado_list_push_raw(out.as.l, dado_val_str_len(ts->data + pos, hidx - pos));
            pos = hidx + ss->len;
        }
    }
    dado_release(text); dado_release(sep);
    return out;
}

static DadoVal dado_txt_join(DadoVal items, DadoVal sep) {
    if (dado_is_err(items)) { dado_release(sep); return items; }
    if (dado_is_err(sep))   { dado_release(items); return sep; }
    if (items.tag != DADO_LIST || !dado_val_is_strlike(&sep)) {
        dado_release(items); dado_release(sep);
        return dado_hard_err("ARG_ERR", "txt.join expects items: list<str>, sep: str");
    }
    const DadoList* l = items.as.l;
    const DadoStr* ss = sep.as.s;
    DadoBuf b;
    dado_buf_init(&b);
    for (uint32_t i = 0; i < l->len; i++) {
        if (i > 0 && ss->len > 0) dado_buf_push_mem(&b, ss->data, ss->len);
        const DadoVal* el = &l->items[i];
        if (dado_val_is_strlike(el)) {
            dado_buf_push_mem(&b, el->as.s->data, el->as.s->len);
        } else {
            dado_json_write_val(&b, el, false, 0);
        }
    }
    dado_release(items); dado_release(sep);
    DadoVal out = dado_val_str_len(b.data ? b.data : "", b.len);
    dado_buf_free(&b);
    return out;
}

static inline bool dado_is_unicode_ws(uint32_t cp) {
    return cp == ' ' || cp == '\t' || cp == '\n' || cp == '\r' || cp == '\v' || cp == '\f' ||
           cp == 0x85u || cp == 0xA0u || cp == 0x1680u ||
           (cp >= 0x2000u && cp <= 0x200Au) || cp == 0x2028u || cp == 0x2029u ||
           cp == 0x202Fu || cp == 0x205Fu || cp == 0x3000u || cp == 0xFEFFu;
}

static DadoVal dado_txt_trim(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_val_is_strlike(&text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.trim expects text: str");
    }
    const DadoStr* s = text.as.s;
    size_t a = 0, z = s->len;
    if (s->is_ascii) {
        while (a < z && isspace((unsigned char)s->data[a])) a++;
        while (z > a && isspace((unsigned char)s->data[z - 1])) z--;
    } else {
        while (a < z) {
            size_t next = a;
            uint32_t cp = dado_utf8_decode_one(s->data, z, &next);
            if (!dado_is_unicode_ws(cp)) break;
            a = next;
        }
        while (z > a) {
            size_t prev = z - 1;
            while (prev > a && (((unsigned char)s->data[prev] & 0xC0u) == 0x80u)) prev--;
            size_t tmp = prev;
            uint32_t cp = dado_utf8_decode_one(s->data, z, &tmp);
            if (!dado_is_unicode_ws(cp)) break;
            z = prev;
        }
    }
    DadoVal out = dado_val_str_len(s->data + a, z - a);
    dado_release(text);
    return out;
}

static DadoVal dado_txt_lower(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_val_is_strlike(&text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.lower expects text: str");
    }
    const DadoStr* s = text.as.s;
    DadoBuf b;
    dado_buf_init(&b);
    dado_buf_reserve(&b, s->len);
    for (uint32_t i = 0; i < s->len; i++) {
        unsigned char c = (unsigned char)s->data[i];
        if (c >= 'A' && c <= 'Z') dado_buf_push_char(&b, (char)(c + 32));
        else dado_buf_push_char(&b, (char)c);
    }
    dado_release(text);
    DadoVal out = dado_val_str_len(b.data ? b.data : "", b.len);
    dado_buf_free(&b);
    return out;
}

static DadoVal dado_txt_upper(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_val_is_strlike(&text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.upper expects text: str");
    }
    const DadoStr* s = text.as.s;
    DadoBuf b;
    dado_buf_init(&b);
    dado_buf_reserve(&b, s->len);
    for (uint32_t i = 0; i < s->len; i++) {
        unsigned char c = (unsigned char)s->data[i];
        if (c >= 'a' && c <= 'z') dado_buf_push_char(&b, (char)(c - 32));
        else dado_buf_push_char(&b, (char)c);
    }
    dado_release(text);
    DadoVal out = dado_val_str_len(b.data ? b.data : "", b.len);
    dado_buf_free(&b);
    return out;
}

static DadoVal dado_txt_lines(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_val_is_strlike(&text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.lines expects text: str");
    }
    const DadoStr* s = text.as.s;
    DadoVal out = dado_val_list(0);
    size_t pos = 0;
    while (pos < s->len) {
        size_t start = pos;
        while (pos < s->len && s->data[pos] != '\n') pos++;
        size_t end = pos;
        if (end > start && s->data[end - 1] == '\r') end--;
        dado_list_push_raw(out.as.l, dado_val_str_len(s->data + start, end - start));
        if (pos < s->len && s->data[pos] == '\n') pos++;
    }
    dado_release(text);
    return out;
}

static DadoVal dado_txt_words(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_val_is_strlike(&text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.words expects text: str");
    }
    const DadoStr* s = text.as.s;
    DadoVal out = dado_val_list(0);
    size_t pos = 0;
    while (pos < s->len) {
        while (pos < s->len) {
            size_t next = pos;
            uint32_t cp = dado_utf8_decode_one(s->data, s->len, &next);
            if (!dado_is_unicode_ws(cp)) break;
            pos = next;
        }
        size_t start = pos;
        while (pos < s->len) {
            size_t next = pos;
            uint32_t cp = dado_utf8_decode_one(s->data, s->len, &next);
            if (dado_is_unicode_ws(cp)) break;
            pos = next;
        }
        if (pos > start) {
            dado_list_push_raw(out.as.l, dado_val_str_len(s->data + start, pos - start));
        }
    }
    dado_release(text);
    return out;
}

static DadoVal dado_txt_starts_with(DadoVal text, DadoVal prefix) {
    if (dado_is_err(text))   { dado_release(prefix); return text; }
    if (dado_is_err(prefix)) { dado_release(text); return prefix; }
    if (!dado_val_is_strlike(&text) || !dado_val_is_strlike(&prefix)) {
        dado_release(text); dado_release(prefix);
        return dado_hard_err("ARG_ERR", "txt.starts_with expects str arguments");
    }
    bool ok = prefix.as.s->len <= text.as.s->len &&
              dado_safe_memcmp(text.as.s->data, prefix.as.s->data, prefix.as.s->len) == 0;
    dado_release(text); dado_release(prefix);
    return dado_bool(ok);
}

static DadoVal dado_txt_ends_with(DadoVal text, DadoVal suffix) {
    if (dado_is_err(text))   { dado_release(suffix); return text; }
    if (dado_is_err(suffix)) { dado_release(text); return suffix; }
    if (!dado_val_is_strlike(&text) || !dado_val_is_strlike(&suffix)) {
        dado_release(text); dado_release(suffix);
        return dado_hard_err("ARG_ERR", "txt.ends_with expects str arguments");
    }
    bool ok = suffix.as.s->len <= text.as.s->len &&
              dado_safe_memcmp(text.as.s->data + (text.as.s->len - suffix.as.s->len),
                               suffix.as.s->data, suffix.as.s->len) == 0;
    dado_release(text); dado_release(suffix);
    return dado_bool(ok);
}

static DadoVal dado_txt_chars(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_val_is_strlike(&text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.chars expects text: str");
    }
    const DadoStr* s = text.as.s;
    if (s->is_ascii) {
        DadoVal out = dado_val_list(s->len);
        for (uint32_t i = 0; i < s->len; i++) {
            out.as.l->items[i] = dado_val_from_str(dado_str_ascii_char((uint8_t)s->data[i]));
        }
        out.as.l->len = s->len;
        dado_release(text);
        return out;
    }
    DadoVal out = dado_val_list((uint32_t)dado_utf8_char_count(s));
    size_t pos = 0;
    while (pos < s->len) {
        size_t st = pos;
        (void)dado_utf8_decode_one(s->data, s->len, &pos);
        dado_list_push_raw(out.as.l, dado_val_str_len(s->data + st, pos - st));
    }
    dado_release(text);
    return out;
}

static DadoVal dado_txt_slice(DadoVal text, DadoVal start_v, DadoVal end_v) {
    if (dado_is_err(text))    { dado_release(start_v); dado_release(end_v); return text; }
    if (dado_is_err(start_v)) { dado_release(text);    dado_release(end_v); return start_v; }
    if (dado_is_err(end_v))   { dado_release(text);    dado_release(start_v); return end_v; }
    if (!dado_val_is_strlike(&text) || start_v.tag != DADO_INT) {
        dado_release(text); dado_release(start_v); dado_release(end_v);
        return dado_hard_err("ARG_ERR", "txt.slice expects text: str, start: int");
    }
    bool has_end = false;
    int64_t end_i = 0;
    if (end_v.tag == DADO_INT) { has_end = true; end_i = end_v.as.i; }
    else if (end_v.tag != DADO_NONE) {
        dado_release(text); dado_release(start_v); dado_release(end_v);
        return dado_hard_err("ARG_ERR", "txt.slice expects end: int");
    }
    DadoVal out = dado_str_slice_impl(text.as.s, true, start_v.as.i, has_end, end_i);
    dado_release(text);
    return out;
}

static DadoVal dado_txt_index_of(DadoVal text, DadoVal sub) {
    if (dado_is_err(text)) { dado_release(sub); return text; }
    if (dado_is_err(sub))  { dado_release(text); return sub; }
    if (!dado_val_is_strlike(&text) || !dado_val_is_strlike(&sub)) {
        dado_release(text); dado_release(sub);
        return dado_hard_err("ARG_ERR", "txt.index_of expects str arguments");
    }
    const DadoStr* ts = text.as.s;
    const DadoStr* ss = sub.as.s;
    const char* hit = dado_memmem(ts->data, ts->len, ss->data, ss->len);
    int64_t res = -1;
    if (hit) {
        size_t byte_idx = (size_t)(hit - ts->data);
        res = ts->is_ascii ? (int64_t)byte_idx : (int64_t)dado_utf8_count_slice(ts->data, byte_idx);
    }
    dado_release(text); dado_release(sub);
    return dado_int(res);
}

static DadoVal dado_txt_char_code(DadoVal ch) {
    if (dado_is_err(ch)) return ch;
    if (!dado_val_is_strlike(&ch)) {
        dado_release(ch);
        return dado_hard_err("ARG_ERR", "txt.char_code expects ch: str");
    }
    const DadoStr* s = ch.as.s;
    int64_t code = -1;
    if (s->len > 0) {
        size_t pos = 0;
        code = (int64_t)dado_utf8_decode_one(s->data, s->len, &pos);
    }
    dado_release(ch);
    return dado_int(code);
}

static DadoVal dado_txt_from_char_code(DadoVal code_v) {
    if (dado_is_err(code_v)) return code_v;
    if (code_v.tag != DADO_INT) {
        dado_release(code_v);
        return dado_hard_err("ARG_ERR", "txt.from_char_code expects code: int");
    }
    int64_t code = code_v.as.i;
    if (code < 0 || code > 0x10FFFF || (code >= 0xD800 && code <= 0xDFFF)) {
        return dado_val_err_msg("char_code_err", "invalid unicode scalar value");
    }
    if (code < 128) return dado_val_ok(dado_val_from_str(dado_str_ascii_char((uint8_t)code)));
    char buf[4];
    size_t n = dado_utf8_encode_one((uint32_t)code, buf);
    return dado_val_ok(dado_val_str_len(buf, n));
}

/* Lightweight Bytecode Backtracking Regex Engine (C99, bounded steps, zero deps) */
typedef enum DadoRxOp {
    DRX_MATCH = 0,
    DRX_CHAR,
    DRX_ANY,
    DRX_CLASS,
    DRX_BOL,
    DRX_EOL,
    DRX_WBOUND,
    DRX_NWBOUND,
    DRX_JMP,
    DRX_SPLIT,
    DRX_SAVE
} DadoRxOp;

typedef struct DadoRxInst {
    uint8_t op;
    uint8_t ch;
    int32_t x;
    int32_t y;
} DadoRxInst;

typedef struct DadoRxClass {
    uint32_t bits[8]; /* 256-bit ASCII/byte bitmap */
    uint8_t negate;
} DadoRxClass;

typedef struct DadoRxProg {
    DadoRxInst* code;
    int32_t len;
    int32_t cap;
    DadoRxClass* classes;
    int32_t nclasses;
    int32_t class_cap;
    int32_t ncaps;
    const char* err;
} DadoRxProg;

static inline void dado_rx_set_bit(DadoRxClass* cl, uint8_t b) {
    cl->bits[b >> 5] |= (1u << (b & 31u));
}

static inline bool dado_rx_test_bit(const DadoRxClass* cl, uint8_t b) {
    bool in = ((cl->bits[b >> 5] >> (b & 31u)) & 1u) != 0u;
    return cl->negate ? !in : in;
}

static inline bool dado_rx_is_word(unsigned char c) {
    return isalnum(c) || c == '_';
}

static int32_t dado_rx_emit(DadoRxProg* pr, uint8_t op, uint8_t ch, int32_t x, int32_t y) {
    if (pr->len >= pr->cap) {
        int32_t ncap = pr->cap ? pr->cap * 2 : 64;
        if (ncap > 32768) { pr->err = "regex too complex"; return -1; }
        pr->code = (DadoRxInst*)dado_realloc(pr->code, (size_t)ncap * sizeof(DadoRxInst));
        pr->cap = ncap;
    }
    int32_t idx = pr->len++;
    pr->code[idx].op = op;
    pr->code[idx].ch = ch;
    pr->code[idx].x = x;
    pr->code[idx].y = y;
    return idx;
}

static int32_t dado_rx_add_class(DadoRxProg* pr, DadoRxClass cl) {
    if (pr->nclasses >= pr->class_cap) {
        int32_t ncap = pr->class_cap ? pr->class_cap * 2 : 16;
        pr->classes = (DadoRxClass*)dado_realloc(pr->classes, (size_t)ncap * sizeof(DadoRxClass));
        pr->class_cap = ncap;
    }
    int32_t idx = pr->nclasses++;
    pr->classes[idx] = cl;
    return idx;
}

typedef struct DadoRxParser {
    const char* pat;
    size_t len;
    size_t pos;
    int depth;
    DadoRxProg* pr;
} DadoRxParser;

static void dado_rx_add_escape_to_class(DadoRxClass* cl, char e) {
    switch (e) {
        case 'd': for (int c = '0'; c <= '9'; c++) dado_rx_set_bit(cl, (uint8_t)c); break;
        case 'D': for (int c = 0; c < 256; c++) if (c < '0' || c > '9') dado_rx_set_bit(cl, (uint8_t)c); break;
        case 'w': for (int c = 0; c < 256; c++) if (dado_rx_is_word((unsigned char)c)) dado_rx_set_bit(cl, (uint8_t)c); break;
        case 'W': for (int c = 0; c < 256; c++) if (!dado_rx_is_word((unsigned char)c)) dado_rx_set_bit(cl, (uint8_t)c); break;
        case 's':
            dado_rx_set_bit(cl, ' '); dado_rx_set_bit(cl, '\t'); dado_rx_set_bit(cl, '\n');
            dado_rx_set_bit(cl, '\r'); dado_rx_set_bit(cl, '\f'); dado_rx_set_bit(cl, '\v');
            break;
        case 'S':
            for (int c = 0; c < 256; c++) {
                if (c != ' ' && c != '\t' && c != '\n' && c != '\r' && c != '\f' && c != '\v') {
                    dado_rx_set_bit(cl, (uint8_t)c);
                }
            }
            break;
        case 'n': dado_rx_set_bit(cl, '\n'); break;
        case 'r': dado_rx_set_bit(cl, '\r'); break;
        case 't': dado_rx_set_bit(cl, '\t'); break;
        default:  dado_rx_set_bit(cl, (uint8_t)e); break;
    }
}

static bool dado_rx_parse_alt(DadoRxParser* p);

static bool dado_rx_parse_atom(DadoRxParser* p) {
    if (p->pos >= p->len) return false;
    char c = p->pat[p->pos];
    if (c == '(') {
        if (p->depth >= 32) { p->pr->err = "regex group nesting too deep"; return false; }
        p->depth++;
        p->pos++;
        bool non_cap = false;
        if (p->pos + 1 < p->len && p->pat[p->pos] == '?' && p->pat[p->pos + 1] == ':') {
            non_cap = true;
            p->pos += 2;
        }
        int32_t cap_idx = -1;
        if (!non_cap && p->pr->ncaps < 10) {
            cap_idx = p->pr->ncaps++;
            if (dado_rx_emit(p->pr, DRX_SAVE, 0, cap_idx * 2, 0) < 0) return false;
        }
        if (!dado_rx_parse_alt(p)) return false;
        if (p->pos >= p->len || p->pat[p->pos] != ')') {
            p->pr->err = "unclosed '(' in regex";
            return false;
        }
        p->pos++;
        p->depth--;
        if (cap_idx >= 0) {
            if (dado_rx_emit(p->pr, DRX_SAVE, 0, cap_idx * 2 + 1, 0) < 0) return false;
        }
        return true;
    }
    if (c == '[') {
        p->pos++;
        DadoRxClass cl;
        memset(&cl, 0, sizeof(cl));
        if (p->pos < p->len && p->pat[p->pos] == '^') { cl.negate = 1; p->pos++; }
        bool first = true;
        while (p->pos < p->len) {
            char ch = p->pat[p->pos++];
            if (ch == ']' && !first) {
                int32_t cid = dado_rx_add_class(p->pr, cl);
                return dado_rx_emit(p->pr, DRX_CLASS, 0, cid, 0) >= 0;
            }
            first = false;
            if (ch == '\\' && p->pos < p->len) {
                char e = p->pat[p->pos++];
                if (e == 'd' || e == 'D' || e == 'w' || e == 'W' || e == 's' || e == 'S') {
                    dado_rx_add_escape_to_class(&cl, e);
                    continue;
                }
                if (e == 'n') ch = '\n';
                else if (e == 'r') ch = '\r';
                else if (e == 't') ch = '\t';
                else ch = e;
            }
            if (p->pos + 1 < p->len && p->pat[p->pos] == '-' && p->pat[p->pos + 1] != ']') {
                p->pos++;
                unsigned char hi = (unsigned char)p->pat[p->pos++];
                if (hi == '\\' && p->pos < p->len) hi = (unsigned char)p->pat[p->pos++];
                unsigned char lo = (unsigned char)ch;
                if (lo > hi) { p->pr->err = "invalid char range in regex"; return false; }
                for (unsigned int b = lo; b <= hi; b++) dado_rx_set_bit(&cl, (uint8_t)b);
            } else {
                dado_rx_set_bit(&cl, (uint8_t)ch);
            }
        }
        p->pr->err = "unclosed '[' in regex";
        return false;
    }
    if (c == '.') { p->pos++; return dado_rx_emit(p->pr, DRX_ANY, 0, 0, 0) >= 0; }
    if (c == '^') { p->pos++; return dado_rx_emit(p->pr, DRX_BOL, 0, 0, 0) >= 0; }
    if (c == '$') { p->pos++; return dado_rx_emit(p->pr, DRX_EOL, 0, 0, 0) >= 0; }
    if (c == '\\') {
        p->pos++;
        if (p->pos >= p->len) { p->pr->err = "trailing backslash in regex"; return false; }
        char e = p->pat[p->pos++];
        if (e == 'b') return dado_rx_emit(p->pr, DRX_WBOUND, 0, 0, 0) >= 0;
        if (e == 'B') return dado_rx_emit(p->pr, DRX_NWBOUND, 0, 0, 0) >= 0;
        if (e == 'd' || e == 'D' || e == 'w' || e == 'W' || e == 's' || e == 'S') {
            DadoRxClass cl;
            memset(&cl, 0, sizeof(cl));
            dado_rx_add_escape_to_class(&cl, e);
            int32_t cid = dado_rx_add_class(p->pr, cl);
            return dado_rx_emit(p->pr, DRX_CLASS, 0, cid, 0) >= 0;
        }
        uint8_t lit = (uint8_t)e;
        if (e == 'n') lit = '\n';
        else if (e == 'r') lit = '\r';
        else if (e == 't') lit = '\t';
        return dado_rx_emit(p->pr, DRX_CHAR, lit, 0, 0) >= 0;
    }
    if (c == '*' || c == '+' || c == '?') {
        p->pr->err = "nothing to repeat in regex";
        return false;
    }
    p->pos++;
    return dado_rx_emit(p->pr, DRX_CHAR, (uint8_t)c, 0, 0) >= 0;
}

static bool dado_rx_parse_quantified(DadoRxParser* p) {
    int32_t atom_start = p->pr->len;
    if (!dado_rx_parse_atom(p)) return false;
    if (p->pos >= p->len) return true;
    char q = p->pat[p->pos];
    if (q == '*' || q == '+' || q == '?') {
        p->pos++;
        bool lazy = false;
        if (p->pos < p->len && p->pat[p->pos] == '?') { lazy = true; p->pos++; }
        int32_t atom_len = p->pr->len - atom_start;
        if (q == '?') {
            /* Insert SPLIT before atom */
            if (dado_rx_emit(p->pr, DRX_JMP, 0, 0, 0) < 0) return false;
            dado_safe_memmove(&p->pr->code[atom_start + 1], &p->pr->code[atom_start],
                              (size_t)atom_len * sizeof(DadoRxInst));
            /* Adjust internal jumps inside atom */
            for (int32_t i = atom_start + 1; i <= atom_start + atom_len; i++) {
                if (p->pr->code[i].op == DRX_JMP) p->pr->code[i].x += 1;
                else if (p->pr->code[i].op == DRX_SPLIT) { p->pr->code[i].x += 1; p->pr->code[i].y += 1; }
            }
            int32_t after = p->pr->len;
            p->pr->code[atom_start].op = DRX_SPLIT;
            p->pr->code[atom_start].x = lazy ? after : (atom_start + 1);
            p->pr->code[atom_start].y = lazy ? (atom_start + 1) : after;
        } else if (q == '+') {
            int32_t after = p->pr->len + 1;
            if (dado_rx_emit(p->pr, DRX_SPLIT, 0, lazy ? after : atom_start, lazy ? atom_start : after) < 0) return false;
        } else { /* '*' */
            if (dado_rx_emit(p->pr, DRX_JMP, 0, 0, 0) < 0) return false;
            dado_safe_memmove(&p->pr->code[atom_start + 1], &p->pr->code[atom_start],
                              (size_t)atom_len * sizeof(DadoRxInst));
            for (int32_t i = atom_start + 1; i <= atom_start + atom_len; i++) {
                if (p->pr->code[i].op == DRX_JMP) p->pr->code[i].x += 1;
                else if (p->pr->code[i].op == DRX_SPLIT) { p->pr->code[i].x += 1; p->pr->code[i].y += 1; }
            }
            if (dado_rx_emit(p->pr, DRX_JMP, 0, atom_start, 0) < 0) return false;
            int32_t after = p->pr->len;
            p->pr->code[atom_start].op = DRX_SPLIT;
            p->pr->code[atom_start].x = lazy ? after : (atom_start + 1);
            p->pr->code[atom_start].y = lazy ? (atom_start + 1) : after;
        }
    } else if (q == '{') {
        size_t save_pos = p->pos;
        p->pos++;
        int lo = 0, hi = -1;
        bool has_lo = false, has_comma = false;
        while (p->pos < p->len && isdigit((unsigned char)p->pat[p->pos])) {
            has_lo = true;
            lo = lo * 10 + (p->pat[p->pos++] - '0');
            if (lo > 128) { p->pr->err = "regex quantifier too large"; return false; }
        }
        if (p->pos < p->len && p->pat[p->pos] == ',') {
            has_comma = true;
            p->pos++;
            if (p->pos < p->len && isdigit((unsigned char)p->pat[p->pos])) {
                hi = 0;
                while (p->pos < p->len && isdigit((unsigned char)p->pat[p->pos])) {
                    hi = hi * 10 + (p->pat[p->pos++] - '0');
                    if (hi > 128) { p->pr->err = "regex quantifier too large"; return false; }
                }
            }
        }
        if (!has_lo || p->pos >= p->len || p->pat[p->pos] != '}') {
            p->pos = save_pos;
            return true;
        }
        p->pos++;
        if (!has_comma) hi = lo;
        if (hi >= 0 && hi < lo) { p->pr->err = "invalid regex {m,n} bounds"; return false; }
        bool lazy = false;
        if (p->pos < p->len && p->pat[p->pos] == '?') { lazy = true; p->pos++; }
        int32_t atom_len = p->pr->len - atom_start;
        DadoRxInst* snap = (DadoRxInst*)dado_malloc((size_t)atom_len * sizeof(DadoRxInst));
        dado_safe_memcpy(snap, &p->pr->code[atom_start], (size_t)atom_len * sizeof(DadoRxInst));
        p->pr->len = atom_start;
        for (int r = 0; r < lo; r++) {
            int32_t base = p->pr->len;
            for (int32_t i = 0; i < atom_len; i++) {
                DadoRxInst ins = snap[i];
                int32_t delta = base - atom_start;
                if (ins.op == DRX_JMP) ins.x += delta;
                else if (ins.op == DRX_SPLIT) { ins.x += delta; ins.y += delta; }
                if (dado_rx_emit(p->pr, ins.op, ins.ch, ins.x, ins.y) < 0) { dado_free(snap); return false; }
            }
        }
        if (hi < 0) {
            /* Unbounded tail: same as '*' */
            int32_t split_pc = dado_rx_emit(p->pr, DRX_SPLIT, 0, 0, 0);
            if (split_pc < 0) { dado_free(snap); return false; }
            int32_t body = p->pr->len;
            for (int32_t i = 0; i < atom_len; i++) {
                DadoRxInst ins = snap[i];
                int32_t delta = body - atom_start;
                if (ins.op == DRX_JMP) ins.x += delta;
                else if (ins.op == DRX_SPLIT) { ins.x += delta; ins.y += delta; }
                if (dado_rx_emit(p->pr, ins.op, ins.ch, ins.x, ins.y) < 0) { dado_free(snap); return false; }
            }
            if (dado_rx_emit(p->pr, DRX_JMP, 0, split_pc, 0) < 0) { dado_free(snap); return false; }
            int32_t after = p->pr->len;
            p->pr->code[split_pc].x = lazy ? after : body;
            p->pr->code[split_pc].y = lazy ? body : after;
        } else {
            for (int r = lo; r < hi; r++) {
                int32_t split_pc = dado_rx_emit(p->pr, DRX_SPLIT, 0, 0, 0);
                if (split_pc < 0) { dado_free(snap); return false; }
                int32_t body = p->pr->len;
                for (int32_t i = 0; i < atom_len; i++) {
                    DadoRxInst ins = snap[i];
                    int32_t delta = body - atom_start;
                    if (ins.op == DRX_JMP) ins.x += delta;
                    else if (ins.op == DRX_SPLIT) { ins.x += delta; ins.y += delta; }
                    if (dado_rx_emit(p->pr, ins.op, ins.ch, ins.x, ins.y) < 0) { dado_free(snap); return false; }
                }
                int32_t after = p->pr->len;
                p->pr->code[split_pc].x = lazy ? after : body;
                p->pr->code[split_pc].y = lazy ? body : after;
            }
        }
        dado_free(snap);
    }
    return true;
}

static bool dado_rx_parse_concat(DadoRxParser* p) {
    while (p->pos < p->len) {
        char c = p->pat[p->pos];
        if (c == '|' || c == ')') break;
        if (!dado_rx_parse_quantified(p)) return false;
    }
    return true;
}

static bool dado_rx_parse_alt(DadoRxParser* p) {
    int32_t lhs_start = p->pr->len;
    if (!dado_rx_parse_concat(p)) return false;
    while (p->pos < p->len && p->pat[p->pos] == '|') {
        p->pos++;
        int32_t lhs_len = p->pr->len - lhs_start;
        /* Make room for SPLIT at lhs_start */
        if (dado_rx_emit(p->pr, DRX_JMP, 0, 0, 0) < 0) return false;
        dado_safe_memmove(&p->pr->code[lhs_start + 1], &p->pr->code[lhs_start],
                          (size_t)lhs_len * sizeof(DadoRxInst));
        for (int32_t i = lhs_start + 1; i <= lhs_start + lhs_len; i++) {
            if (p->pr->code[i].op == DRX_JMP) p->pr->code[i].x += 1;
            else if (p->pr->code[i].op == DRX_SPLIT) { p->pr->code[i].x += 1; p->pr->code[i].y += 1; }
        }
        int32_t jmp_pc = dado_rx_emit(p->pr, DRX_JMP, 0, 0, 0);
        if (jmp_pc < 0) return false;
        int32_t rhs_start = p->pr->len;
        if (!dado_rx_parse_concat(p)) return false;
        int32_t after = p->pr->len;
        p->pr->code[lhs_start].op = DRX_SPLIT;
        p->pr->code[lhs_start].x = lhs_start + 1;
        p->pr->code[lhs_start].y = rhs_start;
        p->pr->code[jmp_pc].x = after;
    }
    return true;
}

static bool dado_rx_compile(const char* pat, size_t len, DadoRxProg* pr) {
    memset(pr, 0, sizeof(*pr));
    pr->ncaps = 1;
    DadoRxParser p = {pat, len, 0, 0, pr};
    if (dado_rx_emit(pr, DRX_SAVE, 0, 0, 0) < 0) return false;
    if (!dado_rx_parse_alt(&p)) return false;
    if (p.pos != len) { pr->err = "unmatched ')' in regex"; return false; }
    if (dado_rx_emit(pr, DRX_SAVE, 0, 1, 0) < 0) return false;
    if (dado_rx_emit(pr, DRX_MATCH, 0, 0, 0) < 0) return false;
    return true;
}

static void dado_rx_free(DadoRxProg* pr) {
    dado_free(pr->code);
    dado_free(pr->classes);
    memset(pr, 0, sizeof(*pr));
}

typedef struct DadoRxFrame {
    int32_t pc;
    size_t sp;
    int32_t saved_slot; /* -1 if normal split frame, >= 0 if undo-save frame */
    ptrdiff_t prev_val;
} DadoRxFrame;

static bool dado_rx_exec_at(const DadoRxProg* pr, const char* s, size_t slen, size_t start_sp, ptrdiff_t caps[20]) {
    for (int i = 0; i < 20; i++) caps[i] = -1;
    enum { MAX_STACK = 4096, MAX_RX_STEPS = 1000000 };
    DadoRxFrame* stack = (DadoRxFrame*)dado_malloc(MAX_STACK * sizeof(DadoRxFrame));
    int top = 0;
    int32_t pc = 0;
    size_t sp = start_sp;
    int steps = 0;
    bool matched = false;

    for (;;) {
        if (++steps > MAX_RX_STEPS) break;
        const DadoRxInst* ins = &pr->code[pc];
        bool fail = false;
        switch (ins->op) {
            case DRX_MATCH:
                matched = true;
                goto done;
            case DRX_CHAR:
                if (sp < slen && (uint8_t)s[sp] == ins->ch) { sp++; pc++; }
                else fail = true;
                break;
            case DRX_ANY:
                if (sp < slen && s[sp] != '\n') {
                    size_t adv = dado_utf8_char_bytes((unsigned char)s[sp]);
                    sp += (sp + adv <= slen) ? adv : 1;
                    pc++;
                } else fail = true;
                break;
            case DRX_CLASS:
                if (sp < slen && dado_rx_test_bit(&pr->classes[ins->x], (uint8_t)s[sp])) {
                    sp++; pc++;
                } else fail = true;
                break;
            case DRX_BOL:
                if (sp == 0) pc++; else fail = true;
                break;
            case DRX_EOL:
                if (sp == slen) pc++; else fail = true;
                break;
            case DRX_WBOUND: {
                bool l = (sp > 0) && dado_rx_is_word((unsigned char)s[sp - 1]);
                bool r = (sp < slen) && dado_rx_is_word((unsigned char)s[sp]);
                if (l != r) pc++; else fail = true;
                break;
            }
            case DRX_NWBOUND: {
                bool l = (sp > 0) && dado_rx_is_word((unsigned char)s[sp - 1]);
                bool r = (sp < slen) && dado_rx_is_word((unsigned char)s[sp]);
                if (l == r) pc++; else fail = true;
                break;
            }
            case DRX_JMP:
                pc = ins->x;
                break;
            case DRX_SPLIT:
                if (top < MAX_STACK) {
                    stack[top].pc = ins->y;
                    stack[top].sp = sp;
                    stack[top].saved_slot = -1;
                    stack[top].prev_val = 0;
                    top++;
                }
                pc = ins->x;
                break;
            case DRX_SAVE:
                if (ins->x >= 0 && ins->x < 20) {
                    if (top < MAX_STACK) {
                        stack[top].pc = 0;
                        stack[top].sp = 0;
                        stack[top].saved_slot = ins->x;
                        stack[top].prev_val = caps[ins->x];
                        top++;
                    }
                    caps[ins->x] = (ptrdiff_t)sp;
                }
                pc++;
                break;
            default:
                fail = true;
                break;
        }
        if (fail) {
            bool resumed = false;
            while (top > 0) {
                DadoRxFrame f = stack[--top];
                if (f.saved_slot >= 0) {
                    caps[f.saved_slot] = f.prev_val;
                } else {
                    pc = f.pc;
                    sp = f.sp;
                    resumed = true;
                    break;
                }
            }
            if (!resumed) break;
        }
    }
done:
    dado_free(stack);
    return matched;
}

static bool dado_rx_search(const DadoRxProg* pr, const char* s, size_t slen, size_t from, ptrdiff_t caps[20]) {
    size_t pos = from;
    for (;;) {
        if (dado_rx_exec_at(pr, s, slen, pos, caps)) return true;
        if (pos >= slen) return false;
        size_t adv = dado_utf8_char_bytes((unsigned char)s[pos]);
        pos += (pos + adv <= slen) ? adv : 1;
    }
}

static DadoVal dado_txt_regex_find(DadoVal text, DadoVal pattern) {
    if (dado_is_err(text))    { dado_release(pattern); return text; }
    if (dado_is_err(pattern)) { dado_release(text); return pattern; }
    if (!dado_val_is_strlike(&text) || !dado_val_is_strlike(&pattern)) {
        dado_release(text); dado_release(pattern);
        return dado_hard_err("ARG_ERR", "txt.regex_find expects str arguments");
    }
    DadoRxProg pr;
    if (!dado_rx_compile(pattern.as.s->data, pattern.as.s->len, &pr)) {
        const char* err = pr.err ? pr.err : "invalid regex";
        dado_rx_free(&pr); dado_release(text); dado_release(pattern);
        return dado_val_err_msg("regex_err", err);
    }
    const char* s = text.as.s->data;
    size_t slen = text.as.s->len;
    DadoVal out = dado_val_list(0);
    size_t pos = 0;
    ptrdiff_t caps[20];
    while (pos <= slen && dado_rx_search(&pr, s, slen, pos, caps)) {
        size_t m0 = (size_t)caps[0];
        size_t m1 = (size_t)caps[1];
        dado_list_push_raw(out.as.l, dado_val_str_len(s + m0, m1 - m0));
        if (m1 > m0) {
            pos = m1;
        } else if (m1 < slen) {
            size_t adv = dado_utf8_char_bytes((unsigned char)s[m1]);
            pos = m1 + ((m1 + adv <= slen) ? adv : 1);
        } else {
            break;
        }
    }
    dado_rx_free(&pr);
    dado_release(text); dado_release(pattern);
    return dado_val_ok(out);
}

static DadoVal dado_txt_regex_replace(DadoVal text, DadoVal pattern, DadoVal to) {
    if (dado_is_err(text))    { dado_release(pattern); dado_release(to); return text; }
    if (dado_is_err(pattern)) { dado_release(text);    dado_release(to); return pattern; }
    if (dado_is_err(to))      { dado_release(text);    dado_release(pattern); return to; }
    if (!dado_val_is_strlike(&text) || !dado_val_is_strlike(&pattern) || !dado_val_is_strlike(&to)) {
        dado_release(text); dado_release(pattern); dado_release(to);
        return dado_hard_err("ARG_ERR", "txt.regex_replace expects str arguments");
    }
    DadoRxProg pr;
    if (!dado_rx_compile(pattern.as.s->data, pattern.as.s->len, &pr)) {
        const char* err = pr.err ? pr.err : "invalid regex";
        dado_rx_free(&pr); dado_release(text); dado_release(pattern); dado_release(to);
        return dado_val_err_msg("regex_err", err);
    }
    const char* s = text.as.s->data;
    size_t slen = text.as.s->len;
    const char* rep = to.as.s->data;
    size_t rlen = to.as.s->len;
    DadoBuf b;
    dado_buf_init(&b);
    size_t pos = 0;
    size_t last_emit = 0;
    ptrdiff_t caps[20];
    while (pos <= slen && dado_rx_search(&pr, s, slen, pos, caps)) {
        size_t m0 = (size_t)caps[0];
        size_t m1 = (size_t)caps[1];
        if (m0 > last_emit) dado_buf_push_mem(&b, s + last_emit, m0 - last_emit);
        for (size_t i = 0; i < rlen; i++) {
            if (rep[i] == '$' && i + 1 < rlen) {
                char nxt = rep[i + 1];
                if (nxt == '$') { dado_buf_push_char(&b, '$'); i++; continue; }
                if (nxt == '&') { dado_buf_push_mem(&b, s + m0, m1 - m0); i++; continue; }
                if (nxt >= '0' && nxt <= '9') {
                    int g = nxt - '0';
                    if (caps[g * 2] >= 0 && caps[g * 2 + 1] >= caps[g * 2]) {
                        dado_buf_push_mem(&b, s + caps[g * 2], (size_t)(caps[g * 2 + 1] - caps[g * 2]));
                    }
                    i++;
                    continue;
                }
            }
            dado_buf_push_char(&b, rep[i]);
        }
        last_emit = m1;
        if (m1 > m0) {
            pos = m1;
        } else if (m1 < slen) {
            size_t adv = dado_utf8_char_bytes((unsigned char)s[m1]);
            size_t step = (m1 + adv <= slen) ? adv : 1;
            dado_buf_push_mem(&b, s + m1, step);
            pos = m1 + step;
            last_emit = pos;
        } else {
            break;
        }
    }
    if (last_emit < slen) dado_buf_push_mem(&b, s + last_emit, slen - last_emit);
    dado_rx_free(&pr);
    dado_release(text); dado_release(pattern); dado_release(to);
    DadoVal out = dado_val_str_len(b.data ? b.data : "", b.len);
    dado_buf_free(&b);
    return dado_val_ok(out);
}

/* ============================================================================
 * SECTION 7: path, fs, env, time, exec Packs (Win32 UTF-16 & POSIX)
 * ============================================================================ */

#ifdef _WIN32
static wchar_t* dado_utf8_to_wide(const char* s) {
    if (!s) return NULL;
    int need = MultiByteToWideChar(CP_UTF8, 0, s, -1, NULL, 0);
    if (need <= 0) need = 1;
    wchar_t* w = (wchar_t*)dado_malloc((size_t)need * sizeof(wchar_t));
    if (MultiByteToWideChar(CP_UTF8, 0, s, -1, w, need) <= 0) w[0] = L'\0';
    return w;
}

static char* dado_wide_to_utf8(const wchar_t* w) {
    if (!w) return NULL;
    int need = WideCharToMultiByte(CP_UTF8, 0, w, -1, NULL, 0, NULL, NULL);
    if (need <= 0) need = 1;
    char* s = (char*)dado_malloc((size_t)need);
    if (WideCharToMultiByte(CP_UTF8, 0, w, -1, s, need, NULL, NULL) <= 0) s[0] = '\0';
    return s;
}
#endif

static void dado_normalize_slashes_buf(DadoBuf* b, const char* s, size_t len) {
    dado_buf_reserve(b, len);
    for (size_t i = 0; i < len; i++) {
        dado_buf_push_char(b, s[i] == '\\' ? '/' : s[i]);
    }
}

static bool dado_cstr_is_abs_path(const char* s, size_t len) {
    if (len >= 1 && (s[0] == '/' || s[0] == '\\')) return true;
    if (len >= 2 && isalpha((unsigned char)s[0]) && s[1] == ':') return true;
    return false;
}

/* path pack (5 canonical ops + is_abs, normalize) */
static DadoVal dado_path_join(DadoVal base, DadoVal child) {
    if (dado_is_err(base))  { dado_release(child); return base; }
    if (dado_is_err(child)) { dado_release(base); return child; }
    if (!dado_val_is_strlike(&base) || !dado_val_is_strlike(&child)) {
        dado_release(base); dado_release(child);
        return dado_hard_err("ARG_ERR", "path.join expects path/str arguments");
    }
    const DadoStr* bs = base.as.s;
    const DadoStr* cs = child.as.s;
    DadoBuf b;
    dado_buf_init(&b);
    if (cs->len == 0) {
        dado_normalize_slashes_buf(&b, bs->data, bs->len);
    } else if (bs->len == 0 || dado_cstr_is_abs_path(cs->data, cs->len)) {
        dado_normalize_slashes_buf(&b, cs->data, cs->len);
    } else {
        dado_normalize_slashes_buf(&b, bs->data, bs->len);
        if (b.len > 0 && b.data[b.len - 1] != '/') dado_buf_push_char(&b, '/');
        dado_normalize_slashes_buf(&b, cs->data, cs->len);
    }
    dado_release(base); dado_release(child);
    DadoVal out = dado_val_path_len(b.data ? b.data : "", b.len);
    dado_buf_free(&b);
    return out;
}

static DadoVal dado_path_dir(DadoVal p) {
    if (dado_is_err(p)) return p;
    if (!dado_val_is_strlike(&p)) { dado_release(p); return dado_hard_err("ARG_ERR", "path.dir expects path"); }
    DadoBuf b;
    dado_buf_init(&b);
    dado_normalize_slashes_buf(&b, p.as.s->data, p.as.s->len);
    dado_release(p);
    size_t len = b.len;
    while (len > 1 && b.data[len - 1] == '/') {
        if (len == 3 && isalpha((unsigned char)b.data[0]) && b.data[1] == ':') break;
        len--;
    }
    if (len == 0 || (len == 1 && b.data[0] == '/') ||
        (len == 3 && isalpha((unsigned char)b.data[0]) && b.data[1] == ':' && b.data[2] == '/')) {
        dado_buf_free(&b);
        return dado_val_path("");
    }
    size_t slash = len;
    while (slash > 0 && b.data[slash - 1] != '/') slash--;
    DadoVal out;
    if (slash == 0) {
        out = dado_val_path("");
    } else if (slash == 1) {
        out = dado_val_path("/");
    } else if (slash == 3 && isalpha((unsigned char)b.data[0]) && b.data[1] == ':') {
        out = dado_val_path_len(b.data, 3);
    } else {
        size_t end = slash - 1;
        while (end > 1 && b.data[end - 1] == '/') end--;
        out = dado_val_path_len(b.data, end);
    }
    dado_buf_free(&b);
    return out;
}

static void dado_path_name_span(const char* norm, size_t len, const char** out_s, size_t* out_len) {
    while (len > 1 && norm[len - 1] == '/') len--;
    if (len == 0 || (len == 1 && norm[0] == '/') ||
        (len == 3 && isalpha((unsigned char)norm[0]) && norm[1] == ':' && norm[2] == '/')) {
        *out_s = ""; *out_len = 0; return;
    }
    size_t slash = len;
    while (slash > 0 && norm[slash - 1] != '/') slash--;
    const char* name = norm + slash;
    size_t nlen = len - slash;
    if ((nlen == 1 && name[0] == '.') || (nlen == 2 && name[0] == '.' && name[1] == '.')) {
        *out_s = ""; *out_len = 0; return;
    }
    *out_s = name;
    *out_len = nlen;
}

static DadoVal dado_path_name(DadoVal p) {
    if (dado_is_err(p)) return p;
    if (!dado_val_is_strlike(&p)) { dado_release(p); return dado_hard_err("ARG_ERR", "path.name expects path"); }
    DadoBuf b;
    dado_buf_init(&b);
    dado_normalize_slashes_buf(&b, p.as.s->data, p.as.s->len);
    dado_release(p);
    const char* ns = ""; size_t nlen = 0;
    dado_path_name_span(b.data ? b.data : "", b.len, &ns, &nlen);
    DadoVal out = dado_val_str_len(ns, nlen);
    dado_buf_free(&b);
    return out;
}

static DadoVal dado_path_stem(DadoVal p) {
    if (dado_is_err(p)) return p;
    if (!dado_val_is_strlike(&p)) { dado_release(p); return dado_hard_err("ARG_ERR", "path.stem expects path"); }
    DadoBuf b;
    dado_buf_init(&b);
    dado_normalize_slashes_buf(&b, p.as.s->data, p.as.s->len);
    dado_release(p);
    const char* ns = ""; size_t nlen = 0;
    dado_path_name_span(b.data ? b.data : "", b.len, &ns, &nlen);
    size_t dot = nlen;
    while (dot > 0 && ns[dot - 1] != '.') dot--;
    DadoVal out;
    if (dot <= 1) out = dado_val_str_len(ns, nlen);
    else out = dado_val_str_len(ns, dot - 1);
    dado_buf_free(&b);
    return out;
}

static DadoVal dado_path_ext(DadoVal p) {
    if (dado_is_err(p)) return p;
    if (!dado_val_is_strlike(&p)) { dado_release(p); return dado_hard_err("ARG_ERR", "path.ext expects path"); }
    DadoBuf b;
    dado_buf_init(&b);
    dado_normalize_slashes_buf(&b, p.as.s->data, p.as.s->len);
    dado_release(p);
    const char* ns = ""; size_t nlen = 0;
    dado_path_name_span(b.data ? b.data : "", b.len, &ns, &nlen);
    size_t dot = nlen;
    while (dot > 0 && ns[dot - 1] != '.') dot--;
    DadoVal out;
    if (dot <= 1 || dot >= nlen) out = dado_val_from_str(dado_str_empty());
    else out = dado_val_str_len(ns + dot, nlen - dot);
    dado_buf_free(&b);
    return out;
}

static DadoVal dado_path_is_abs(DadoVal p) {
    if (dado_is_err(p)) return p;
    if (!dado_val_is_strlike(&p)) { dado_release(p); return dado_hard_err("ARG_ERR", "path.is_abs expects path"); }
    bool r = dado_cstr_is_abs_path(p.as.s->data, p.as.s->len);
    dado_release(p);
    return dado_bool(r);
}

static DadoVal dado_path_normalize(DadoVal p) {
    if (dado_is_err(p)) return p;
    if (!dado_val_is_strlike(&p)) { dado_release(p); return dado_hard_err("ARG_ERR", "path.normalize expects path"); }
    DadoBuf norm;
    dado_buf_init(&norm);
    dado_normalize_slashes_buf(&norm, p.as.s->data, p.as.s->len);
    dado_release(p);
    const char* s = norm.data ? norm.data : "";
    size_t len = norm.len;
    size_t prefix_len = 0;
    if (len >= 2 && isalpha((unsigned char)s[0]) && s[1] == ':') {
        prefix_len = (len >= 3 && s[2] == '/') ? 3 : 2;
    } else if (len >= 2 && s[0] == '/' && s[1] == '/') {
        prefix_len = 2;
    } else if (len >= 1 && s[0] == '/') {
        prefix_len = 1;
    }
    DadoVal stack = dado_val_list(0);
    size_t pos = prefix_len;
    while (pos <= len) {
        size_t st = pos;
        while (pos < len && s[pos] != '/') pos++;
        size_t slen = pos - st;
        if (slen == 0 || (slen == 1 && s[st] == '.')) {
            /* skip */
        } else if (slen == 2 && s[st] == '.' && s[st + 1] == '.') {
            if (stack.as.l->len > 0 && !dado_str_eq_cstr(stack.as.l->items[stack.as.l->len - 1].as.s, "..", 2)) {
                dado_release(stack.as.l->items[--stack.as.l->len]);
            } else if (prefix_len == 0) {
                dado_list_push_raw(stack.as.l, dado_val_str(".."));
            }
        } else {
            dado_list_push_raw(stack.as.l, dado_val_str_len(s + st, slen));
        }
        if (pos == len) break;
        pos++;
    }
    DadoBuf out;
    dado_buf_init(&out);
    if (prefix_len > 0) dado_buf_push_mem(&out, s, prefix_len);
    for (uint32_t i = 0; i < stack.as.l->len; i++) {
        if (i > 0) dado_buf_push_char(&out, '/');
        const DadoStr* seg = stack.as.l->items[i].as.s;
        dado_buf_push_mem(&out, seg->data, seg->len);
    }
    dado_release(stack);
    dado_buf_free(&norm);
    DadoVal res = out.len > 0 ? dado_val_path_len(out.data, out.len) : dado_val_path(".");
    dado_buf_free(&out);
    return res;
}

/* fs pack (9 canonical ops) */
static bool dado_fs_read_cstr_raw(const char* path, DadoBuf* out, char* err_buf, size_t err_sz) {
#ifdef _WIN32
    wchar_t* wp = dado_utf8_to_wide(path);
    FILE* f = _wfopen(wp, L"rb");
    dado_free(wp);
#else
    FILE* f = fopen(path, "rb");
#endif
    if (!f) {
        if (err_buf) snprintf(err_buf, err_sz, "%s: %s", path, strerror(errno));
        return false;
    }
    char chunk[8192];
    for (;;) {
        size_t n = fread(chunk, 1, sizeof(chunk), f);
        if (n > 0) dado_buf_push_mem(out, chunk, n);
        if (n < sizeof(chunk)) {
            if (ferror(f)) {
                fclose(f);
                if (err_buf) snprintf(err_buf, err_sz, "%s: read error", path);
                return false;
            }
            break;
        }
    }
    fclose(f);
    return true;
}

static bool dado_fs_mkdir_p_cstr(const char* path) {
    if (!path || !path[0]) return true;
    DadoBuf b;
    dado_buf_init(&b);
    dado_normalize_slashes_buf(&b, path, strlen(path));
    size_t len = b.len;
    while (len > 1 && b.data[len - 1] == '/') len--;
    b.data[len] = '\0';
    for (size_t i = 1; i <= len; i++) {
        if (i < len && b.data[i] != '/') continue;
        if (i == 2 && b.data[1] == ':') continue;
        if (i == 3 && b.data[1] == ':' && b.data[2] == '/') continue;
        char saved = b.data[i];
        b.data[i] = '\0';
#ifdef _WIN32
        wchar_t* wp = dado_utf8_to_wide(b.data);
        BOOL ok = CreateDirectoryW(wp, NULL);
        DWORD le = GetLastError();
        dado_free(wp);
        if (!ok && le != ERROR_ALREADY_EXISTS) {
            /* Check if it already exists as directory */
            wchar_t* wp2 = dado_utf8_to_wide(b.data);
            DWORD attr = GetFileAttributesW(wp2);
            dado_free(wp2);
            if (attr == INVALID_FILE_ATTRIBUTES || !(attr & FILE_ATTRIBUTE_DIRECTORY)) {
                dado_buf_free(&b);
                return false;
            }
        }
#else
        if (mkdir(b.data, 0755) != 0 && errno != EEXIST) {
            struct stat st;
            if (stat(b.data, &st) != 0 || !S_ISDIR(st.st_mode)) {
                dado_buf_free(&b);
                return false;
            }
        }
#endif
        b.data[i] = saved;
    }
    dado_buf_free(&b);
    return true;
}

static DadoVal dado_fs_read(DadoVal path) {
    if (dado_is_err(path)) return path;
    if (!dado_val_is_strlike(&path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.read expects path"); }
    DadoBuf b;
    dado_buf_init(&b);
    char err_buf[256];
    bool ok = dado_fs_read_cstr_raw(path.as.s->data, &b, err_buf, sizeof(err_buf));
    dado_release(path);
    if (!ok) {
        dado_buf_free(&b);
        return dado_val_err_msg("fs_read_err", err_buf);
    }
    DadoVal out = dado_val_str_len(b.data ? b.data : "", b.len);
    dado_buf_free(&b);
    return dado_val_ok(out);
}

static DadoVal dado_fs_exists(DadoVal path) {
    if (dado_is_err(path)) return path;
    if (!dado_val_is_strlike(&path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.exists expects path"); }
    bool exists = false;
#ifdef _WIN32
    wchar_t* wp = dado_utf8_to_wide(path.as.s->data);
    DWORD attr = GetFileAttributesW(wp);
    dado_free(wp);
    exists = (attr != INVALID_FILE_ATTRIBUTES);
#else
    struct stat st;
    exists = (stat(path.as.s->data, &st) == 0);
#endif
    dado_release(path);
    return dado_bool(exists);
}

static DadoVal dado_fs_stat(DadoVal path) {
    if (dado_is_err(path)) return path;
    if (!dado_val_is_strlike(&path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.stat expects path"); }
    int64_t fsize = 0;
    bool is_dir = false;
    bool exists = false;
#ifdef _WIN32
    wchar_t* wp = dado_utf8_to_wide(path.as.s->data);
    WIN32_FILE_ATTRIBUTE_DATA data;
    if (GetFileAttributesExW(wp, GetFileExInfoStandard, &data)) {
        exists = true;
        is_dir = (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
        ULARGE_INTEGER ui;
        ui.LowPart = data.nFileSizeLow;
        ui.HighPart = data.nFileSizeHigh;
        fsize = (int64_t)ui.QuadPart;
    }
    dado_free(wp);
#else
    struct stat st;
    if (stat(path.as.s->data, &st) == 0) {
        exists = true;
        is_dir = S_ISDIR(st.st_mode);
        fsize = (int64_t)st.st_size;
    }
#endif
    dado_release(path);
    DadoVal rec = dado_val_rec();
    dado_rec_put_owned(rec.as.r, dado_str_new("exists"), dado_bool(exists));
    dado_rec_put_owned(rec.as.r, dado_str_new("is_dir"), dado_bool(is_dir));
    dado_rec_put_owned(rec.as.r, dado_str_new("size"), dado_int(fsize));
    return dado_val_ok(rec);
}

static DadoVal dado_fs_write_impl(DadoVal path, DadoVal text, bool append) {
    if (dado_is_err(path)) { dado_release(text); return path; }
    if (dado_is_err(text)) { dado_release(path); return text; }
    if (!dado_val_is_strlike(&path) || !dado_val_is_strlike(&text)) {
        dado_release(path); dado_release(text);
        return dado_hard_err("ARG_ERR", "fs.write/append expects path and text");
    }
    const char* pstr = path.as.s->data;
    if (!append) {
        DadoVal parent = dado_path_dir(dado_retain(path));
        if (parent.tag == DADO_PATH && parent.as.s->len > 0) {
            (void)dado_fs_mkdir_p_cstr(parent.as.s->data);
        }
        dado_release(parent);
    }
#ifdef _WIN32
    wchar_t* wp = dado_utf8_to_wide(pstr);
    FILE* f = _wfopen(wp, append ? L"ab" : L"wb");
    dado_free(wp);
#else
    FILE* f = fopen(pstr, append ? "ab" : "wb");
#endif
    if (!f) {
        char ebuf[256];
        snprintf(ebuf, sizeof(ebuf), "%s: %s", pstr, strerror(errno));
        dado_release(path); dado_release(text);
        return dado_val_err_msg(append ? "fs_append_err" : "fs_write_err", ebuf);
    }
    size_t n = text.as.s->len;
    bool ok = (n == 0) || (fwrite(text.as.s->data, 1, n, f) == n);
    if (fclose(f) != 0) ok = false;
    if (!ok) {
        dado_release(path); dado_release(text);
        return dado_val_err_msg(append ? "fs_append_err" : "fs_write_err", "write failed");
    }
    dado_rt_record_op(append ? "fs.append" : "fs.write");
    DadoVal rec = dado_val_rec();
    DadoVal p_out = dado_val_path_len(path.as.s->data, path.as.s->len);
    dado_rec_put_owned(rec.as.r, dado_str_new("bytes"), dado_int((int64_t)n));
    dado_rec_put_owned(rec.as.r, dado_str_new("path"), p_out);
    dado_release(path); dado_release(text);
    return dado_val_ok(rec);
}

static inline DadoVal dado_fs_write(DadoVal path, DadoVal text)  { return dado_fs_write_impl(path, text, false); }
static inline DadoVal dado_fs_append(DadoVal path, DadoVal text) { return dado_fs_write_impl(path, text, true); }

static DadoVal dado_fs_mkdir(DadoVal path) {
    if (dado_is_err(path)) return path;
    if (!dado_val_is_strlike(&path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.mkdir expects path"); }
    bool ok = dado_fs_mkdir_p_cstr(path.as.s->data);
    dado_release(path);
    if (!ok) return dado_val_err_msg("fs_mkdir_err", "failed to create directory");
    dado_rt_record_op("fs.mkdir");
    return dado_val_ok(dado_bool(true));
}

static DadoVal dado_fs_move(DadoVal from, DadoVal to) {
    if (dado_is_err(from)) { dado_release(to); return from; }
    if (dado_is_err(to))   { dado_release(from); return to; }
    if (!dado_val_is_strlike(&from) || !dado_val_is_strlike(&to)) {
        dado_release(from); dado_release(to);
        return dado_hard_err("ARG_ERR", "fs.move expects from/to paths");
    }
    bool ok = false;
#ifdef _WIN32
    wchar_t* wf = dado_utf8_to_wide(from.as.s->data);
    wchar_t* wt = dado_utf8_to_wide(to.as.s->data);
    ok = MoveFileExW(wf, wt, MOVEFILE_REPLACE_EXISTING | MOVEFILE_COPY_ALLOWED) != 0;
    dado_free(wf); dado_free(wt);
#else
    ok = (rename(from.as.s->data, to.as.s->data) == 0);
#endif
    dado_release(from); dado_release(to);
    if (!ok) return dado_val_err_msg("fs_move_err", "failed to move file");
    dado_rt_record_op("fs.move");
    return dado_val_ok(dado_bool(true));
}

static bool dado_fs_del_recursive(const char* path) {
#ifdef _WIN32
    wchar_t* wp = dado_utf8_to_wide(path);
    DWORD attr = GetFileAttributesW(wp);
    if (attr == INVALID_FILE_ATTRIBUTES) { dado_free(wp); return false; }
    if (!(attr & FILE_ATTRIBUTE_DIRECTORY)) {
        BOOL ok = DeleteFileW(wp);
        dado_free(wp);
        return ok != 0;
    }
    if (attr & FILE_ATTRIBUTE_REPARSE_POINT) {
        BOOL ok = RemoveDirectoryW(wp);
        dado_free(wp);
        return ok != 0;
    }
    DadoBuf pattern;
    dado_buf_init(&pattern);
    dado_buf_push_cstr(&pattern, path);
    dado_buf_push_cstr(&pattern, "\\*");
    wchar_t* wpat = dado_utf8_to_wide(pattern.data);
    dado_buf_free(&pattern);
    WIN32_FIND_DATAW fd;
    HANDLE h = FindFirstFileW(wpat, &fd);
    dado_free(wpat);
    if (h != INVALID_HANDLE_VALUE) {
        do {
            if (wcscmp(fd.cFileName, L".") == 0 || wcscmp(fd.cFileName, L"..") == 0) continue;
            char* name = dado_wide_to_utf8(fd.cFileName);
            DadoBuf child;
            dado_buf_init(&child);
            dado_buf_push_cstr(&child, path);
            dado_buf_push_char(&child, '\\');
            dado_buf_push_cstr(&child, name);
            dado_free(name);
            bool cok = dado_fs_del_recursive(child.data);
            dado_buf_free(&child);
            if (!cok) { FindClose(h); dado_free(wp); return false; }
        } while (FindNextFileW(h, &fd));
        FindClose(h);
    }
    BOOL ok = RemoveDirectoryW(wp);
    dado_free(wp);
    return ok != 0;
#else
    struct stat st;
    if (lstat(path, &st) != 0) return false;
    if (!S_ISDIR(st.st_mode)) return unlink(path) == 0;
    DIR* d = opendir(path);
    if (!d) return false;
    struct dirent* ent;
    while ((ent = readdir(d)) != NULL) {
        if (strcmp(ent->d_name, ".") == 0 || strcmp(ent->d_name, "..") == 0) continue;
        DadoBuf child;
        dado_buf_init(&child);
        dado_buf_push_cstr(&child, path);
        dado_buf_push_char(&child, '/');
        dado_buf_push_cstr(&child, ent->d_name);
        bool cok = dado_fs_del_recursive(child.data);
        dado_buf_free(&child);
        if (!cok) { closedir(d); return false; }
    }
    closedir(d);
    return rmdir(path) == 0;
#endif
}

static DadoVal dado_fs_del(DadoVal path) {
    if (dado_is_err(path)) return path;
    if (!dado_val_is_strlike(&path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.del expects path"); }
    bool ok = dado_fs_del_recursive(path.as.s->data);
    dado_release(path);
    if (!ok) return dado_val_err_msg("fs_del_err", "failed to delete path");
    dado_rt_record_op("fs.del");
    return dado_val_ok(dado_bool(true));
}

/* Glob matcher supporting *, ?, **, [a-z], [!...] */
static bool dado_glob_match_rec(const char* pat, const char* s, int depth) {
    if (depth > 128) return false;
    while (*pat) {
        if (pat[0] == '*' && pat[1] == '*') {
            while (pat[0] == '*') pat++;
            if (pat[0] == '/') pat++;
            if (*pat == '\0') return true;
            for (const char* p = s; ; p++) {
                if (dado_glob_match_rec(pat, p, depth + 1)) return true;
                if (*p == '\0') break;
            }
            return false;
        }
        if (*pat == '*') {
            pat++;
            for (const char* p = s; ; p++) {
                if (dado_glob_match_rec(pat, p, depth + 1)) return true;
                if (*p == '\0' || *p == '/') break;
            }
            return false;
        }
        if (*pat == '?') {
            if (*s == '\0' || *s == '/') return false;
            pat++; s++;
        } else if (*pat == '[') {
            if (*s == '\0' || *s == '/') return false;
            pat++;
            bool neg = false;
            if (*pat == '!' || *pat == '^') { neg = true; pat++; }
            bool hit = false;
            unsigned char sc = (unsigned char)*s;
            while (*pat && *pat != ']') {
                unsigned char lo = (unsigned char)*pat++;
                if (*pat == '-' && pat[1] && pat[1] != ']') {
                    pat++;
                    unsigned char hi = (unsigned char)*pat++;
                    if (sc >= lo && sc <= hi) hit = true;
                } else if (sc == lo) {
                    hit = true;
                }
            }
            if (*pat == ']') pat++;
            if (neg) hit = !hit;
            if (!hit) return false;
            s++;
        } else {
            if (*s != *pat) return false;
            pat++; s++;
        }
    }
    return *s == '\0';
}

static bool dado_fs_is_excluded(const char* name, const DadoList* excl) {
    if (!excl || excl->len == 0) return false;
    for (uint32_t i = 0; i < excl->len; i++) {
        const char* ex = excl->items[i].as.s->data;
#ifdef _WIN32
        if (_stricmp(name, ex) == 0) return true;
#else
        if (strcmp(name, ex) == 0) return true;
#endif
    }
    return false;
}

static void dado_fs_walk(
    const char* base, const char* cur, const char* glob_pat,
    const DadoList* excl, DadoList* out, int depth
) {
    if (depth > 128) return;
#ifdef _WIN32
    DadoBuf pattern;
    dado_buf_init(&pattern);
    dado_buf_push_cstr(&pattern, cur);
    if (pattern.len > 0 && pattern.data[pattern.len - 1] != '/' && pattern.data[pattern.len - 1] != '\\') {
        dado_buf_push_char(&pattern, '/');
    }
    dado_buf_push_char(&pattern, '*');
    wchar_t* wpat = dado_utf8_to_wide(pattern.data);
    dado_buf_free(&pattern);
    WIN32_FIND_DATAW fd;
    HANDLE h = FindFirstFileW(wpat, &fd);
    dado_free(wpat);
    if (h == INVALID_HANDLE_VALUE) return;
    do {
        if (wcscmp(fd.cFileName, L".") == 0 || wcscmp(fd.cFileName, L"..") == 0) continue;
        char* name = dado_wide_to_utf8(fd.cFileName);
        bool is_dir = (fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
        if (is_dir && dado_fs_is_excluded(name, excl)) { dado_free(name); continue; }
        DadoBuf full;
        dado_buf_init(&full);
        dado_normalize_slashes_buf(&full, cur, strlen(cur));
        if (full.len > 0 && full.data[full.len - 1] != '/') dado_buf_push_char(&full, '/');
        dado_buf_push_cstr(&full, name);
        if (is_dir) {
            dado_fs_walk(base, full.data, glob_pat, excl, out, depth + 1);
        } else {
            size_t blen = strlen(base);
            const char* rel = full.data;
            if (strncmp(full.data, base, blen) == 0) {
                rel = full.data + blen;
                if (*rel == '/') rel++;
            }
            if (dado_glob_match_rec(glob_pat, rel, 0) || dado_glob_match_rec(glob_pat, name, 0)) {
                dado_list_push_raw(out, dado_val_path_len(full.data, full.len));
            }
        }
        dado_buf_free(&full);
        dado_free(name);
    } while (FindNextFileW(h, &fd));
    FindClose(h);
#else
    DIR* d = opendir(cur);
    if (!d) return;
    struct dirent* ent;
    while ((ent = readdir(d)) != NULL) {
        if (strcmp(ent->d_name, ".") == 0 || strcmp(ent->d_name, "..") == 0) continue;
        DadoBuf full;
        dado_buf_init(&full);
        dado_normalize_slashes_buf(&full, cur, strlen(cur));
        if (full.len > 0 && full.data[full.len - 1] != '/') dado_buf_push_char(&full, '/');
        dado_buf_push_cstr(&full, ent->d_name);
        struct stat st;
        if (stat(full.data, &st) == 0) {
            if (S_ISDIR(st.st_mode)) {
                if (!dado_fs_is_excluded(ent->d_name, excl)) {
                    dado_fs_walk(base, full.data, glob_pat, excl, out, depth + 1);
                }
            } else if (S_ISREG(st.st_mode)) {
                size_t blen = strlen(base);
                const char* rel = full.data;
                if (strncmp(full.data, base, blen) == 0) {
                    rel = full.data + blen;
                    if (*rel == '/') rel++;
                }
                if (dado_glob_match_rec(glob_pat, rel, 0) || dado_glob_match_rec(glob_pat, ent->d_name, 0)) {
                    dado_list_push_raw(out, dado_val_path_len(full.data, full.len));
                }
            }
        }
        dado_buf_free(&full);
    }
    closedir(d);
#endif
}

static DadoVal dado_fs_find(DadoVal dir, DadoVal glob, DadoVal exclude_dirs) {
    if (dado_is_err(dir))          { dado_release(glob); dado_release(exclude_dirs); return dir; }
    if (dado_is_err(glob))         { dado_release(dir);  dado_release(exclude_dirs); return glob; }
    if (dado_is_err(exclude_dirs)) { dado_release(dir);  dado_release(glob);         return exclude_dirs; }
    if (!dado_val_is_strlike(&dir) || !dado_val_is_strlike(&glob)) {
        dado_release(dir); dado_release(glob); dado_release(exclude_dirs);
        return dado_hard_err("ARG_ERR", "fs.find expects dir: path, glob: str");
    }
    const DadoList* excl = NULL;
    if (exclude_dirs.tag != DADO_NONE) {
        if (exclude_dirs.tag != DADO_LIST) {
            dado_release(dir); dado_release(glob); dado_release(exclude_dirs);
            return dado_hard_err("ARG_ERR", "fs.find 'exclude_dirs' must be list<str>");
        }
        excl = exclude_dirs.as.l;
        for (uint32_t i = 0; i < excl->len; i++) {
            if (!dado_val_is_strlike(&excl->items[i]) || excl->items[i].as.s->len == 0 ||
                strchr(excl->items[i].as.s->data, '/') || strchr(excl->items[i].as.s->data, '\\')) {
                dado_release(dir); dado_release(glob); dado_release(exclude_dirs);
                return dado_hard_err("ARG_ERR", "invalid exclude_dirs entry");
            }
        }
    }
    DadoBuf base_norm;
    dado_buf_init(&base_norm);
    dado_normalize_slashes_buf(&base_norm, dir.as.s->data, dir.as.s->len);
    while (base_norm.len > 1 && base_norm.data[base_norm.len - 1] == '/') {
        base_norm.data[--base_norm.len] = '\0';
    }
    DadoVal out = dado_val_list(0);
    dado_fs_walk(base_norm.data ? base_norm.data : ".", base_norm.data ? base_norm.data : ".",
                 glob.as.s->data, excl, out.as.l, 0);
    dado_buf_free(&base_norm);
    dado_release(dir); dado_release(glob); dado_release(exclude_dirs);
    /* Sort paths deterministically */
    if (out.as.l->len > 1) {
        DadoVal sorted = dado_bi_sort(out);
        return dado_val_ok(sorted);
    }
    return dado_val_ok(out);
}

/* env pack (3 canonical ops + has, arch) */
static DadoVal dado_env_get(DadoVal name) {
    if (dado_is_err(name)) return name;
    if (!dado_val_is_strlike(&name)) { dado_release(name); return dado_hard_err("ARG_ERR", "env.get expects name: str"); }
#ifdef _WIN32
    wchar_t* wn = dado_utf8_to_wide(name.as.s->data);
    const wchar_t* wv = _wgetenv(wn);
    dado_free(wn);
    dado_release(name);
    if (!wv) return dado_none();
    char* u8 = dado_wide_to_utf8(wv);
    DadoVal out = dado_val_str(u8);
    dado_free(u8);
    return out;
#else
    const char* v = getenv(name.as.s->data);
    dado_release(name);
    if (!v) return dado_none();
    return dado_val_str(v);
#endif
}

static DadoVal dado_env_has(DadoVal name) {
    DadoVal v = dado_env_get(name);
    if (dado_is_err(v)) return v;
    bool has = (v.tag != DADO_NONE);
    dado_release(v);
    return dado_bool(has);
}

static DadoVal dado_env_cwd(void) {
#ifdef _WIN32
    DWORD need = GetCurrentDirectoryW(0, NULL);
    if (need == 0) return dado_val_path(".");
    wchar_t* w = (wchar_t*)dado_malloc((size_t)(need + 1) * sizeof(wchar_t));
    DWORD got = GetCurrentDirectoryW(need + 1, w);
    if (got == 0) { dado_free(w); return dado_val_path("."); }
    char* u8 = dado_wide_to_utf8(w);
    dado_free(w);
    DadoBuf b;
    dado_buf_init(&b);
    dado_normalize_slashes_buf(&b, u8, strlen(u8));
    dado_free(u8);
    DadoVal out = dado_val_path_len(b.data ? b.data : ".", b.len);
    dado_buf_free(&b);
    return out;
#else
    char buf[4096];
    if (!getcwd(buf, sizeof(buf))) return dado_val_path(".");
    return dado_val_path(buf);
#endif
}

static DadoVal dado_env_os(void) {
#if defined(_WIN32)
    return dado_val_str("windows");
#elif defined(__APPLE__)
    return dado_val_str("macos");
#elif defined(__linux__)
    return dado_val_str("linux");
#else
    return dado_val_str("unix");
#endif
}

static DadoVal dado_env_arch(void) {
#if defined(__x86_64__) || defined(_M_X64)
    return dado_val_str("x86_64");
#elif defined(__aarch64__) || defined(_M_ARM64)
    return dado_val_str("aarch64");
#elif defined(__i386__) || defined(_M_IX86)
    return dado_val_str("x86");
#else
    return dado_val_str("unknown");
#endif
}

/* time pack (2 canonical ops + sleep_ms) */
static int64_t dado_unix_ms_raw(void) {
#ifdef _WIN32
    FILETIME ft;
    GetSystemTimeAsFileTime(&ft);
    ULARGE_INTEGER ui;
    ui.LowPart = ft.dwLowDateTime;
    ui.HighPart = ft.dwHighDateTime;
    /* 100-ns intervals from 1601-01-01 to 1970-01-01 */
    const uint64_t EPOCH_DIFF = 116444736000000000ULL;
    if (ui.QuadPart < EPOCH_DIFF) return 0;
    return (int64_t)((ui.QuadPart - EPOCH_DIFF) / 10000ULL);
#else
    struct timeval tv;
    if (gettimeofday(&tv, NULL) != 0) return 0;
    return (int64_t)tv.tv_sec * 1000LL + (int64_t)(tv.tv_usec / 1000);
#endif
}

static DadoVal dado_time_unix_ms(void) {
    return dado_int(dado_unix_ms_raw());
}

static DadoVal dado_time_now(void) {
    int64_t unix_secs = dado_unix_ms_raw() / 1000;
    int64_t days = unix_secs / 86400;
    int64_t rem = unix_secs % 86400;
    if (rem < 0) { rem += 86400; days--; }
    int64_t hour = rem / 3600;
    int64_t min = (rem % 3600) / 60;
    int64_t sec = rem % 60;
    int64_t z = days + 719468;
    int64_t era = (z >= 0 ? z : z - 146096) / 146097;
    uint64_t doe = (uint64_t)(z - era * 146097);
    uint64_t yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    int64_t y = (int64_t)yoe + era * 400;
    uint64_t doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    uint64_t mp = (5 * doy + 2) / 153;
    uint64_t d = doy - (153 * mp + 2) / 5 + 1;
    uint64_t m = mp < 10 ? mp + 3 : mp - 9;
    int64_t year = y + (m <= 2 ? 1 : 0);
    char buf[32];
    snprintf(buf, sizeof(buf), "%04lld-%02u-%02uT%02lld:%02lld:%02lldZ",
             (long long)year, (unsigned)m, (unsigned)d,
             (long long)hour, (long long)min, (long long)sec);
    return dado_val_str(buf);
}

static DadoVal dado_time_sleep_ms(DadoVal ms_val) {
    if (dado_is_err(ms_val)) return ms_val;
    int64_t ms = (ms_val.tag == DADO_INT && ms_val.as.i > 0) ? ms_val.as.i : 0;
    dado_release(ms_val);
    if (ms > 0) {
#ifdef _WIN32
        Sleep((DWORD)(ms > 300000 ? 300000 : ms));
#else
        struct timespec ts;
        if (ms > 300000) ms = 300000;
        ts.tv_sec = (time_t)(ms / 1000);
        ts.tv_nsec = (long)((ms % 1000) * 1000000L);
        nanosleep(&ts, NULL);
#endif
    }
    return dado_none();
}

/* exec pack (exec.run — direct CreateProcessW / fork+execvp, NEVER shell) */
#ifdef _WIN32
typedef struct DadoWinPipeReader {
    HANDLE hRead;
    char* data;
    size_t len;
    size_t cap;
    volatile LONG cancel;
} DadoWinPipeReader;

static DWORD WINAPI dado_win_pipe_thread(LPVOID param) {
    DadoWinPipeReader* r = (DadoWinPipeReader*)param;
    char buf[4096];
    DWORD got = 0;
    for (;;) {
        if (InterlockedCompareExchange(&r->cancel, 0, 0) != 0) break;
        BOOL ok = ReadFile(r->hRead, buf, sizeof(buf), &got, NULL);
        if (!ok || got == 0) break;
        if (r->len + got + 1 > r->cap) {
            size_t ncap = r->cap ? r->cap * 2 : 4096;
            while (ncap < r->len + got + 1) ncap *= 2;
            char* nd = (char*)realloc(r->data, ncap);
            if (!nd) break;
            r->data = nd;
            r->cap = ncap;
        }
        memcpy(r->data + r->len, buf, got);
        r->len += got;
        r->data[r->len] = '\0';
    }
    return 0;
}

static void dado_win_join_pipe_thread(HANDLE th, DadoWinPipeReader* r) {
    if (!th) return;
    if (WaitForSingleObject(th, 2000) == WAIT_TIMEOUT) {
        InterlockedExchange(&r->cancel, 1);
        do {
            CancelSynchronousIo(th);
        } while (WaitForSingleObject(th, 50) == WAIT_TIMEOUT);
    }
    CloseHandle(th);
}

static int dado_win_env_cmp(const void* a, const void* b) {
    const wchar_t* sa = *(const wchar_t* const*)a;
    const wchar_t* sb = *(const wchar_t* const*)b;
    const wchar_t* eqa = wcschr(sa + 1, L'=');
    const wchar_t* eqb = wcschr(sb + 1, L'=');
    size_t la = eqa ? (size_t)(eqa - sa) : wcslen(sa);
    size_t lb = eqb ? (size_t)(eqb - sb) : wcslen(sb);
    size_t minl = la < lb ? la : lb;
    int c = _wcsnicmp(sa, sb, minl);
    if (c != 0) return c;
    if (la < lb) return -1;
    if (la > lb) return 1;
    return _wcsicmp(sa, sb);
}

static void dado_win_append_quoted_arg(DadoBuf* cmd, const char* arg, size_t len) {
    bool need_q = (len == 0);
    for (size_t i = 0; i < len && !need_q; i++) {
        if (arg[i] == ' ' || arg[i] == '\t' || arg[i] == '"' || arg[i] == '\n' || arg[i] == '\v') {
            need_q = true;
        }
    }
    if (!need_q) {
        dado_buf_push_mem(cmd, arg, len);
        return;
    }
    dado_buf_push_char(cmd, '"');
    size_t bs = 0;
    for (size_t i = 0; i < len; i++) {
        if (arg[i] == '\\') {
            bs++;
        } else if (arg[i] == '"') {
            for (size_t k = 0; k < bs * 2 + 1; k++) dado_buf_push_char(cmd, '\\');
            dado_buf_push_char(cmd, '"');
            bs = 0;
        } else {
            for (size_t k = 0; k < bs; k++) dado_buf_push_char(cmd, '\\');
            dado_buf_push_char(cmd, arg[i]);
            bs = 0;
        }
    }
    for (size_t k = 0; k < bs * 2; k++) dado_buf_push_char(cmd, '\\');
    dado_buf_push_char(cmd, '"');
}

static wchar_t* dado_win_build_env_block(const DadoRec* env_rec) {
    if (!env_rec || env_rec->len == 0) return NULL;
    /* Merge inherited environment + overrides */
    DadoVal merged = dado_val_rec();
    LPWCH cur_env = GetEnvironmentStringsW();
    if (cur_env) {
        const wchar_t* p = cur_env;
        while (*p) {
            size_t wlen = wcslen(p);
            const wchar_t* eq = wcschr(p + 1, L'=');
            if (eq) {
                char* full = dado_wide_to_utf8(p);
                const char* eq8 = strchr(full + 1, '=');
                if (eq8) {
                    DadoStr* k = dado_str_new_len(full, (size_t)(eq8 - full));
                    DadoVal v = dado_val_str(eq8 + 1);
                    dado_rec_put_owned(merged.as.r, k, v);
                }
                dado_free(full);
            }
            p += wlen + 1;
        }
        FreeEnvironmentStringsW(cur_env);
    }
    for (uint32_t i = 0; i < env_rec->len; i++) {
        /* Case-insensitive replace on Windows */
        const char* nk = env_rec->entries[i].key->data;
        bool replaced = false;
        for (uint32_t j = 0; j < merged.as.r->len; j++) {
            if (_stricmp(merged.as.r->entries[j].key->data, nk) == 0) {
                dado_assign(&merged.as.r->entries[j].val, dado_retain(env_rec->entries[i].val));
                replaced = true;
                break;
            }
        }
        if (!replaced) {
            dado_rec_put_owned(merged.as.r, dado_str_retain(env_rec->entries[i].key),
                               dado_retain(env_rec->entries[i].val));
        }
    }
    size_t total_wchars = 1;
    wchar_t** items = (wchar_t**)dado_malloc(dado_checked_mul_sz((size_t)merged.as.r->len, sizeof(wchar_t*)));
    for (uint32_t i = 0; i < merged.as.r->len; i++) {
        DadoBuf line;
        dado_buf_init(&line);
        dado_buf_push_mem(&line, merged.as.r->entries[i].key->data, merged.as.r->entries[i].key->len);
        dado_buf_push_char(&line, '=');
        const DadoVal* ev = &merged.as.r->entries[i].val;
        if (dado_val_is_strlike(ev)) dado_buf_push_mem(&line, ev->as.s->data, ev->as.s->len);
        items[i] = dado_utf8_to_wide(line.data);
        total_wchars += wcslen(items[i]) + 1;
        dado_buf_free(&line);
    }
    if (merged.as.r->len > 1) {
        qsort(items, (size_t)merged.as.r->len, sizeof(wchar_t*), dado_win_env_cmp);
    }
    wchar_t* block = (wchar_t*)dado_malloc(total_wchars * sizeof(wchar_t));
    size_t pos = 0;
    for (uint32_t i = 0; i < merged.as.r->len; i++) {
        size_t l = wcslen(items[i]) + 1;
        memcpy(block + pos, items[i], l * sizeof(wchar_t));
        pos += l;
        dado_free(items[i]);
    }
    block[pos] = L'\0';
    dado_free(items);
    dado_release(merged);
    return block;
}
#endif

static DadoVal dado_exec_run(DadoVal bin, DadoVal args, DadoVal cwd, DadoVal timeout_ms_v, DadoVal env_v) {
    if (dado_is_err(bin))          { dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v); return bin; }
    if (dado_is_err(args))         { dado_release(bin);  dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v); return args; }
    if (dado_is_err(cwd))          { dado_release(bin);  dado_release(args); dado_release(timeout_ms_v); dado_release(env_v); return cwd; }
    if (dado_is_err(timeout_ms_v)) { dado_release(bin);  dado_release(args); dado_release(cwd); dado_release(env_v); return timeout_ms_v; }
    if (dado_is_err(env_v))        { dado_release(bin);  dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); return env_v; }

    if (!dado_val_is_strlike(&bin) || args.tag != DADO_LIST) {
        dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
        return dado_hard_err("ARG_ERR", "exec.run expects bin: str, args: list<str>");
    }
    bool has_timeout = false;
    uint64_t timeout_ms = 0;
    if (timeout_ms_v.tag == DADO_INT) {
        has_timeout = true;
        int64_t t = timeout_ms_v.as.i;
        if (t < 100) t = 100;
        if (t > 300000) t = 300000;
        timeout_ms = (uint64_t)t;
    }
    const DadoRec* env_rec = NULL;
    if (env_v.tag != DADO_NONE) {
        if (env_v.tag != DADO_REC) {
            dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
            return dado_hard_err("ARG_ERR", "exec.run 'env' must be map<str,str>");
        }
        env_rec = env_v.as.r;
        for (uint32_t i = 0; i < env_rec->len; i++) {
            const DadoStr* ek = env_rec->entries[i].key;
            if (ek->len == 0 || strchr(ek->data, '=') != NULL || !dado_val_is_strlike(&env_rec->entries[i].val)) {
                dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
                return dado_hard_err("ARG_ERR", "invalid env entry in exec.run");
            }
        }
    }

#ifdef _WIN32
    DadoBuf cmdline;
    dado_buf_init(&cmdline);
    dado_win_append_quoted_arg(&cmdline, bin.as.s->data, bin.as.s->len);
    for (uint32_t i = 0; i < args.as.l->len; i++) {
        dado_buf_push_char(&cmdline, ' ');
        const DadoVal* av = &args.as.l->items[i];
        if (dado_val_is_strlike(av)) {
            dado_win_append_quoted_arg(&cmdline, av->as.s->data, av->as.s->len);
        } else {
            DadoBuf jb;
            dado_buf_init(&jb);
            dado_json_write_val(&jb, av, false, 0);
            dado_win_append_quoted_arg(&cmdline, jb.data ? jb.data : "", jb.len);
            dado_buf_free(&jb);
        }
    }
    wchar_t* wcmd = dado_utf8_to_wide(cmdline.data);
    dado_buf_free(&cmdline);
    wchar_t* wcwd = dado_val_is_strlike(&cwd) ? dado_utf8_to_wide(cwd.as.s->data) : NULL;
    wchar_t* wenv = dado_win_build_env_block(env_rec);

    SECURITY_ATTRIBUTES sa;
    sa.nLength = sizeof(sa);
    sa.lpSecurityDescriptor = NULL;
    sa.bInheritHandle = TRUE;
    HANDLE out_r = NULL, out_w = NULL, err_r = NULL, err_w = NULL;
    if (!CreatePipe(&out_r, &out_w, &sa, 0) || !CreatePipe(&err_r, &err_w, &sa, 0)) {
        if (out_r) CloseHandle(out_r);
        if (out_w) CloseHandle(out_w);
        if (err_r) CloseHandle(err_r);
        if (err_w) CloseHandle(err_w);
        dado_free(wcmd); dado_free(wcwd); dado_free(wenv);
        dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
        return dado_val_err_msg("exec_err", "failed to create pipes");
    }
    SetHandleInformation(out_r, HANDLE_FLAG_INHERIT, 0);
    SetHandleInformation(err_r, HANDLE_FLAG_INHERIT, 0);

    STARTUPINFOW si;
    ZeroMemory(&si, sizeof(si));
    si.cb = sizeof(si);
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
    si.hStdOutput = out_w;
    si.hStdError = err_w;

    PROCESS_INFORMATION pi;
    ZeroMemory(&pi, sizeof(pi));
    DWORD flags = wenv ? CREATE_UNICODE_ENVIRONMENT : 0;
    BOOL ok = CreateProcessW(NULL, wcmd, NULL, NULL, TRUE, flags, wenv, wcwd, &si, &pi);
    CloseHandle(out_w);
    CloseHandle(err_w);
    dado_free(wcmd); dado_free(wcwd); dado_free(wenv);

    if (!ok) {
        CloseHandle(out_r); CloseHandle(err_r);
        char ebuf[256];
        snprintf(ebuf, sizeof(ebuf), "%s: CreateProcessW failed (err %lu)", bin.as.s->data, (unsigned long)GetLastError());
        dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
        return dado_val_err_msg("exec_err", ebuf);
    }

    DadoWinPipeReader r_out = {out_r, NULL, 0, 0, 0};
    DadoWinPipeReader r_err = {err_r, NULL, 0, 0, 0};
    HANDLE t_out = CreateThread(NULL, 0, dado_win_pipe_thread, &r_out, 0, NULL);
    HANDLE t_err = t_out ? CreateThread(NULL, 0, dado_win_pipe_thread, &r_err, 0, NULL) : NULL;
    if (!t_out || !t_err) {
        TerminateProcess(pi.hProcess, 1);
        WaitForSingleObject(pi.hProcess, 1000);
        dado_win_join_pipe_thread(t_out, &r_out);
        dado_win_join_pipe_thread(t_err, &r_err);
        CloseHandle(out_r);
        CloseHandle(err_r);
        CloseHandle(pi.hProcess);
        CloseHandle(pi.hThread);
        free(r_out.data);
        free(r_err.data);
        dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
        return dado_val_err_msg("exec_err", "failed to create pipe reader thread");
    }

    DWORD wait_ms = has_timeout ? (DWORD)timeout_ms : INFINITE;
    DWORD wr = WaitForSingleObject(pi.hProcess, wait_ms);
    bool timed_out = (wr == WAIT_TIMEOUT);
    DWORD exit_code = (DWORD)-1;
    if (timed_out) {
        TerminateProcess(pi.hProcess, 1);
        WaitForSingleObject(pi.hProcess, 1000);
    } else {
        GetExitCodeProcess(pi.hProcess, &exit_code);
    }
    dado_win_join_pipe_thread(t_out, &r_out);
    dado_win_join_pipe_thread(t_err, &r_err);
    CloseHandle(out_r);
    CloseHandle(err_r);
    CloseHandle(pi.hProcess);
    CloseHandle(pi.hThread);

    if (timed_out) {
        free(r_out.data); free(r_err.data);
        char ebuf[256];
        snprintf(ebuf, sizeof(ebuf), "'%s' exceeded %llums timeout", bin.as.s->data, (unsigned long long)timeout_ms);
        dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
        return dado_val_err_msg("exec_timeout", ebuf);
    }

    DadoVal v_stdout = dado_val_str_len(r_out.data ? r_out.data : "", r_out.len);
    DadoVal v_stderr = dado_val_str_len(r_err.data ? r_err.data : "", r_err.len);
    free(r_out.data); free(r_err.data);
    dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);

    dado_rt_record_op("exec.run");
    DadoVal rec = dado_val_rec();
    dado_rec_put_owned(rec.as.r, dado_str_new("code"), dado_int((int64_t)(int32_t)exit_code));
    dado_rec_put_owned(rec.as.r, dado_str_new("stderr"), v_stderr);
    dado_rec_put_owned(rec.as.r, dado_str_new("stdout"), v_stdout);
    return dado_val_ok(rec);
#else
    int out_p[2], err_p[2];
    if (pipe(out_p) != 0) {
        dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
        return dado_val_err_msg("exec_err", "pipe failed");
    }
    if (pipe(err_p) != 0) {
        close(out_p[0]); close(out_p[1]);
        dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
        return dado_val_err_msg("exec_err", "pipe failed");
    }
    uint32_t nargs = args.as.l->len;
    char** argv_c = (char**)dado_malloc(dado_checked_mul_sz((size_t)(nargs + 2), sizeof(char*)));
    DadoBuf* arg_bufs = nargs > 0 ? (DadoBuf*)dado_calloc(nargs, sizeof(DadoBuf)) : NULL;
    argv_c[0] = (char*)bin.as.s->data;
    for (uint32_t i = 0; i < nargs; i++) {
        const DadoVal* av = &args.as.l->items[i];
        if (dado_val_is_strlike(av)) {
            argv_c[i + 1] = (char*)av->as.s->data;
        } else {
            dado_json_write_val(&arg_bufs[i], av, false, 0);
            argv_c[i + 1] = arg_bufs[i].data ? arg_bufs[i].data : (char*)"";
        }
    }
    argv_c[nargs + 1] = NULL;

    pid_t pid = fork();
    if (pid < 0) {
        close(out_p[0]); close(out_p[1]); close(err_p[0]); close(err_p[1]);
        for (uint32_t i = 0; i < nargs; i++) dado_buf_free(&arg_bufs[i]);
        dado_free(arg_bufs); dado_free(argv_c);
        dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
        return dado_val_err_msg("exec_err", "fork failed");
    }
    if (pid == 0) {
        close(out_p[0]); close(err_p[0]);
        dup2(out_p[1], STDOUT_FILENO);
        dup2(err_p[1], STDERR_FILENO);
        close(out_p[1]); close(err_p[1]);
        if (dado_val_is_strlike(&cwd)) {
            if (chdir(cwd.as.s->data) != 0) _exit(127);
        }
        if (env_rec) {
            for (uint32_t i = 0; i < env_rec->len; i++) {
                setenv(env_rec->entries[i].key->data, env_rec->entries[i].val.as.s->data, 1);
            }
        }
        execvp(argv_c[0], argv_c);
        _exit(127);
    }
    close(out_p[1]); close(err_p[1]);
    fcntl(out_p[0], F_SETFL, O_NONBLOCK);
    fcntl(err_p[0], F_SETFL, O_NONBLOCK);
    DadoBuf b_out, b_err;
    dado_buf_init(&b_out); dado_buf_init(&b_err);
    int64_t deadline = has_timeout ? dado_unix_ms_raw() + (int64_t)timeout_ms : 0;
    bool open_out = true, open_err = true, timed_out = false;
    while (open_out || open_err) {
        if (has_timeout && dado_unix_ms_raw() >= deadline) {
            timed_out = true;
            kill(pid, SIGKILL);
            break;
        }
        fd_set rfds;
        FD_ZERO(&rfds);
        int maxfd = -1;
        if (open_out) { FD_SET(out_p[0], &rfds); if (out_p[0] > maxfd) maxfd = out_p[0]; }
        if (open_err) { FD_SET(err_p[0], &rfds); if (err_p[0] > maxfd) maxfd = err_p[0]; }
        struct timeval tv = {0, 20000};
        int ready = select(maxfd + 1, &rfds, NULL, NULL, &tv);
        if (ready > 0) {
            char tmp[4096];
            if (open_out && FD_ISSET(out_p[0], &rfds)) {
                ssize_t n = read(out_p[0], tmp, sizeof(tmp));
                if (n > 0) dado_buf_push_mem(&b_out, tmp, (size_t)n);
                else if (n == 0 || (n < 0 && errno != EAGAIN && errno != EINTR)) open_out = false;
            }
            if (open_err && FD_ISSET(err_p[0], &rfds)) {
                ssize_t n = read(err_p[0], tmp, sizeof(tmp));
                if (n > 0) dado_buf_push_mem(&b_err, tmp, (size_t)n);
                else if (n == 0 || (n < 0 && errno != EAGAIN && errno != EINTR)) open_err = false;
            }
        }
    }
    close(out_p[0]); close(err_p[0]);
    int status = 0;
    waitpid(pid, &status, 0);
    for (uint32_t i = 0; i < nargs; i++) dado_buf_free(&arg_bufs[i]);
    dado_free(arg_bufs); dado_free(argv_c);
    if (timed_out) {
        dado_buf_free(&b_out); dado_buf_free(&b_err);
        char ebuf[256];
        snprintf(ebuf, sizeof(ebuf), "'%s' exceeded %llums timeout", bin.as.s->data, (unsigned long long)timeout_ms);
        dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
        return dado_val_err_msg("exec_timeout", ebuf);
    }
    int code = WIFEXITED(status) ? WEXITSTATUS(status) : -1;
    DadoVal v_out = dado_val_str_len(b_out.data ? b_out.data : "", b_out.len);
    DadoVal v_err = dado_val_str_len(b_err.data ? b_err.data : "", b_err.len);
    dado_buf_free(&b_out); dado_buf_free(&b_err);
    dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
    dado_rt_record_op("exec.run");
    DadoVal rec = dado_val_rec();
    dado_rec_put_owned(rec.as.r, dado_str_new("code"), dado_int((int64_t)code));
    dado_rec_put_owned(rec.as.r, dado_str_new("stderr"), v_err);
    dado_rec_put_owned(rec.as.r, dado_str_new("stdout"), v_out);
    return dado_val_ok(rec);
#endif
}

/* ============================================================================
 * SECTION 8: Type Validation / Coercion & CLI Synthesizer (dado_cli_run)
 * ============================================================================ */

typedef struct DadoParamSpec {
    const char* name;
    const char* type_desc; /* e.g. "int", "int(1..100)", "float", "bool", "str", "str(non_empty)", "path", "any", "opt<T>", "list<T>", "map<K,V>", "enum(a|b)", "tagged(Int(int)|Empty)", "{a:int,b:str}" */
    bool required;
    bool is_bool;
    bool is_path;
} DadoParamSpec;

typedef DadoVal (*DadoEntryFn)(DadoVal inputs_rec);

typedef struct DadoEntrySpec {
    const char* tool_name;
    const char* kind; /* "cell" or "wire" */
    const DadoParamSpec* params;
    size_t param_count;
    const char* schema_json;
    DadoEntryFn entry_fn;
} DadoEntrySpec;

typedef struct DadoTypeDef {
    const char* desc;
} DadoTypeDef;

static const DadoTypeDef* dado_rt_types = NULL;
static size_t dado_rt_type_count = 0;

static void dado_rt_set_types(const DadoTypeDef* types, size_t count) {
    dado_rt_types = types;
    dado_rt_type_count = count;
}

static const char* dado_td_trim(const char* s, size_t* out_len) {
    size_t a = 0, z = strlen(s);
    while (a < z && isspace((unsigned char)s[a])) a++;
    while (z > a && isspace((unsigned char)s[z - 1])) z--;
    *out_len = z - a;
    return s + a;
}

static const char* dado_td_resolve_named(const char* td, size_t len) {
    if (!dado_rt_types || len < 4 || td[0] != '$' || td[1] != 'T' || td[2] != '_') return NULL;
    size_t id = 0;
    for (size_t i = 3; i < len; i++) {
        if (td[i] < '0' || td[i] > '9') return NULL;
        id = id * 10u + (size_t)(td[i] - '0');
        if (id >= dado_rt_type_count) return NULL;
    }
    return dado_rt_types[id].desc;
}

static bool dado_td_is_optional(const char* td_raw) {
    const char* cur = td_raw;
    for (int hop = 0; hop < 32 && cur; hop++) {
        size_t len = 0;
        const char* td = dado_td_trim(cur, &len);
        if (len == 0) return false;
        if (td[len - 1] == '?') return true;
        if (len > 5 && memcmp(td, "opt<", 4) == 0 && td[len - 1] == '>') return true;
        const char* next = dado_td_resolve_named(td, len);
        if (!next) return false;
        cur = next;
    }
    return false;
}

/* Find matching delimiter at depth 0, respecting quoted string literals and backslash escapes */
static const char* dado_td_find_delim(const char* s, size_t len, char target) {
    int p = 0, a = 0, b = 0;
    bool in_quote = false;
    for (size_t i = 0; i < len; i++) {
        char c = s[i];
        if (in_quote) {
            if (c == '\\' && i + 1 < len) { i++; continue; }
            if (c == '"') in_quote = false;
            continue;
        }
        if (c == '"') { in_quote = true; continue; }
        if (c == '(') p++; else if (c == ')') p--;
        else if (c == '<') a++; else if (c == '>') a--;
        else if (c == '{') b++; else if (c == '}') b--;
        else if (c == target && p == 0 && a == 0 && b == 0) return s + i;
    }
    return NULL;
}

/* Compare DadoStr against an enum descriptor literal (handling optional quotes and \" / \\ escapes) */
static bool dado_td_enum_lit_eq(const DadoStr* s, const char* a, const char* z) {
    if (z - a >= 2 && a[0] == '"' && z[-1] == '"') {
        a++;
        z--;
        size_t j = 0;
        for (const char* q = a; q < z; q++) {
            char ch = *q;
            if (ch == '\\' && q + 1 < z) {
                q++;
                ch = *q;
            }
            if (j >= s->len || s->data[j] != ch) return false;
            j++;
        }
        return j == s->len;
    }
    return dado_str_eq_cstr(s, a, (size_t)(z - a));
}

static DadoVal dado_coerce_value_depth(DadoVal val, const char* td_raw, int depth);

static DadoVal dado_coerce_value(DadoVal val, const char* type_desc) {
    return dado_coerce_value_depth(val, type_desc, 0);
}

static DadoVal dado_coerce_value_depth(DadoVal val, const char* td_raw, int depth) {
    if (dado_is_err(val)) return val;
    if (!td_raw) return val;
    if (depth > 256) {
        dado_release(val);
        return dado_val_err_msg("IN003", "type validation exceeded maximum nesting depth");
    }
    size_t len = 0;
    const char* td = dado_td_trim(td_raw, &len);
    if (len == 0 || (len == 3 && memcmp(td, "any", 3) == 0)) return val;

    /* Named recursive type reference $T_<id> */
    const char* resolved_named = dado_td_resolve_named(td, len);
    if (resolved_named) {
        return dado_coerce_value_depth(val, resolved_named, depth + 1);
    }

    /* T? or opt<T> */
    if (td[len - 1] == '?') {
        if (val.tag == DADO_NONE) return val;
        char* inner = (char*)dado_malloc(len);
        dado_safe_memcpy(inner, td, len - 1);
        inner[len - 1] = '\0';
        DadoVal r = dado_coerce_value_depth(val, inner, depth + 1);
        dado_free(inner);
        return r;
    }
    if (len > 5 && memcmp(td, "opt<", 4) == 0 && td[len - 1] == '>') {
        if (val.tag == DADO_NONE) return val;
        char* inner = (char*)dado_malloc(len - 4);
        dado_safe_memcpy(inner, td + 4, len - 5);
        inner[len - 5] = '\0';
        DadoVal r = dado_coerce_value_depth(val, inner, depth + 1);
        dado_free(inner);
        return r;
    }
    /* T! or fallible<T> */
    if (td[len - 1] == '!') {
        if (val.tag == DADO_OK) {
            char* inner = (char*)dado_malloc(len);
            dado_safe_memcpy(inner, td, len - 1);
            inner[len - 1] = '\0';
            DadoVal c = dado_coerce_value_depth(dado_unwrap_ok(val), inner, depth + 1);
            dado_free(inner);
            return dado_is_err(c) ? c : dado_val_ok(c);
        }
        char* inner = (char*)dado_malloc(len);
        dado_safe_memcpy(inner, td, len - 1);
        inner[len - 1] = '\0';
        DadoVal r = dado_coerce_value_depth(val, inner, depth + 1);
        dado_free(inner);
        return r;
    }

    /* int and int(lo..hi) */
    if (len == 3 && memcmp(td, "int", 3) == 0) {
        if (val.tag == DADO_INT) return val;
        dado_release(val);
        return dado_val_err_msg("IN003", "expected int");
    }
    if (len > 5 && memcmp(td, "int(", 4) == 0 && td[len - 1] == ')') {
        if (val.tag != DADO_INT) { dado_release(val); return dado_val_err_msg("IN003", "expected int"); }
        const char* dots = strstr(td + 4, "..");
        if (dots && dots < td + len - 1) {
            int64_t lo = strtoll(td + 4, NULL, 10);
            int64_t hi = strtoll(dots + 2, NULL, 10);
            if (val.as.i < lo || val.as.i > hi) {
                char msg[96];
                snprintf(msg, sizeof(msg), "value %lld out of range %lld..%lld",
                         (long long)val.as.i, (long long)lo, (long long)hi);
                return dado_val_err_msg("IN003", msg);
            }
        }
        return val;
    }
    if (len == 5 && memcmp(td, "float", 5) == 0) {
        if (val.tag == DADO_FLOAT) return val;
        if (val.tag == DADO_INT) return dado_float((double)val.as.i);
        dado_release(val);
        return dado_val_err_msg("IN003", "expected float");
    }
    if (len == 4 && memcmp(td, "bool", 4) == 0) {
        if (val.tag == DADO_BOOL) return val;
        dado_release(val);
        return dado_val_err_msg("IN003", "expected bool");
    }
    if (len == 3 && memcmp(td, "str", 3) == 0) {
        if (dado_val_is_strlike(&val)) { val.tag = DADO_STR; return val; }
        dado_release(val);
        return dado_val_err_msg("IN003", "expected str");
    }
    if (len == 14 && memcmp(td, "str(non_empty)", 14) == 0) {
        if (!dado_val_is_strlike(&val)) { dado_release(val); return dado_val_err_msg("IN003", "expected str"); }
        if (val.as.s->len == 0) { dado_release(val); return dado_val_err_msg("IN003", "expected non_empty str"); }
        val.tag = DADO_STR;
        return val;
    }
    if (len == 4 && memcmp(td, "path", 4) == 0) {
        if (dado_val_is_strlike(&val)) { val.tag = DADO_PATH; return val; }
        dado_release(val);
        return dado_val_err_msg("IN003", "expected path");
    }

    /* list<T> */
    if (len > 6 && memcmp(td, "list<", 5) == 0 && td[len - 1] == '>') {
        if (val.tag != DADO_LIST) { dado_release(val); return dado_val_err_msg("IN003", "expected list"); }
        if (val.as.l->len == 0) return val;
        char* elem_td = (char*)dado_malloc(len - 5);
        dado_safe_memcpy(elem_td, td + 5, len - 6);
        elem_td[len - 6] = '\0';
        size_t etlen = 0;
        const char* et = dado_td_trim(elem_td, &etlen);
        if (etlen == 3 && memcmp(et, "any", 3) == 0) {
            dado_free(elem_td);
            return val;
        }
        DadoVal out = dado_val_list(val.as.l->len);
        for (uint32_t i = 0; i < val.as.l->len; i++) {
            DadoVal c = dado_coerce_value_depth(dado_retain(val.as.l->items[i]), elem_td, depth + 1);
            if (dado_is_err(c)) { dado_free(elem_td); dado_release(out); dado_release(val); return c; }
            dado_list_push_raw(out.as.l, c);
        }
        dado_free(elem_td);
        dado_release(val);
        return out;
    }

    /* map<K,V> */
    if (len > 5 && memcmp(td, "map<", 4) == 0 && td[len - 1] == '>') {
        if (val.tag != DADO_REC) { dado_release(val); return dado_val_err_msg("IN003", "expected map/record"); }
        if (val.as.r->len == 0) return val;
        const char* inner = td + 4;
        size_t ilen = len - 5;
        const char* comma = dado_td_find_delim(inner, ilen, ',');
        if (!comma) return val;
        size_t vlen = (size_t)((inner + ilen) - (comma + 1));
        char* vtd = (char*)dado_malloc(vlen + 1);
        dado_safe_memcpy(vtd, comma + 1, vlen);
        vtd[vlen] = '\0';
        size_t vtlen = 0;
        const char* vt = dado_td_trim(vtd, &vtlen);
        if (vtlen == 3 && memcmp(vt, "any", 3) == 0) {
            dado_free(vtd);
            return val;
        }
        DadoVal out = dado_val_rec_cap(val.as.r->len);
        for (uint32_t i = 0; i < val.as.r->len; i++) {
            DadoVal c = dado_coerce_value_depth(dado_retain(val.as.r->entries[i].val), vtd, depth + 1);
            if (dado_is_err(c)) { dado_free(vtd); dado_release(out); dado_release(val); return c; }
            dado_rec_put_owned(out.as.r, dado_str_retain(val.as.r->entries[i].key), c);
        }
        dado_free(vtd);
        dado_release(val);
        return out;
    }

    /* enum("a"|"b") or enum(a|b) */
    if (len > 6 && memcmp(td, "enum(", 5) == 0 && td[len - 1] == ')') {
        if (!dado_val_is_strlike(&val)) { dado_release(val); return dado_val_err_msg("IN003", "expected enum string"); }
        const char* p = td + 5;
        const char* end = td + len - 1;
        while (p < end) {
            const char* bar = dado_td_find_delim(p, (size_t)(end - p), '|');
            const char* seg_end = bar ? bar : end;
            const char* a = p;
            const char* z = seg_end;
            while (a < z && isspace((unsigned char)*a)) a++;
            while (z > a && isspace((unsigned char)z[-1])) z--;
            if (dado_td_enum_lit_eq(val.as.s, a, z)) return val;
            if (!bar) break;
            p = bar + 1;
        }
        dado_release(val);
        return dado_val_err_msg("IN003", "value not in enum");
    }

    /* tagged(Int(int)|Add({left:any,right:any})|Empty) — externally-tagged JSON -> DadoVar */
    if (len > 8 && memcmp(td, "tagged(", 7) == 0 && td[len - 1] == ')') {
        const char* body = td + 7;
        const char* bend = td + len - 1;
        const char* tag_s = NULL;
        size_t tag_len = 0;
        bool has_p = false;
        DadoVal payload = dado_none();
        if (val.tag == DADO_VARIANT) {
            tag_s = val.as.v->tag->data;
            tag_len = val.as.v->tag->len;
            has_p = val.as.v->has_payload != 0u;
            if (has_p) payload = dado_retain(val.as.v->payload);
        } else if (val.tag == DADO_STR) {
            tag_s = val.as.s->data;
            tag_len = val.as.s->len;
            has_p = false;
        } else if (val.tag == DADO_REC && val.as.r->len == 1u) {
            tag_s = val.as.r->entries[0].key->data;
            tag_len = val.as.r->entries[0].key->len;
            has_p = true;
            payload = dado_retain(val.as.r->entries[0].val);
        } else {
            dado_release(val);
            return dado_val_err_msg("IN003", "expected tagged enum variant");
        }
        const char* p = body;
        while (p < bend) {
            const char* bar = dado_td_find_delim(p, (size_t)(bend - p), '|');
            const char* seg_end = bar ? bar : bend;
            const char* a = p;
            const char* z = seg_end;
            while (a < z && isspace((unsigned char)*a)) a++;
            while (z > a && isspace((unsigned char)z[-1])) z--;
            const char* lp = (const char*)memchr(a, '(', (size_t)(z - a));
            size_t vname_len = lp ? (size_t)(lp - a) : (size_t)(z - a);
            while (vname_len > 0 && isspace((unsigned char)a[vname_len - 1])) vname_len--;
            if (vname_len == tag_len && dado_safe_memcmp(a, tag_s, tag_len) == 0) {
                if (lp && z[-1] == ')') {
                    if (!has_p) {
                        dado_release(payload); dado_release(val);
                        return dado_val_err_msg("IN003", "variant requires payload");
                    }
                    size_t ptd_len = (size_t)((z - 1) - (lp + 1));
                    char* ptd = (char*)dado_malloc(ptd_len + 1);
                    dado_safe_memcpy(ptd, lp + 1, ptd_len);
                    ptd[ptd_len] = '\0';
                    DadoVal cp = dado_coerce_value_depth(payload, ptd, depth + 1);
                    dado_free(ptd);
                    if (dado_is_err(cp)) { dado_release(val); return cp; }
                    char* tcopy = (char*)dado_malloc(tag_len + 1);
                    dado_safe_memcpy(tcopy, tag_s, tag_len);
                    tcopy[tag_len] = '\0';
                    DadoVal out = dado_val_variant(tcopy, true, cp);
                    dado_free(tcopy);
                    dado_release(val);
                    return out;
                } else {
                    if (has_p) {
                        dado_release(payload); dado_release(val);
                        return dado_val_err_msg("IN003", "unit variant does not take payload");
                    }
                    char* tcopy = (char*)dado_malloc(tag_len + 1);
                    dado_safe_memcpy(tcopy, tag_s, tag_len);
                    tcopy[tag_len] = '\0';
                    DadoVal out = dado_val_variant(tcopy, false, dado_none());
                    dado_free(tcopy);
                    dado_release(val);
                    return out;
                }
            }
            if (!bar) break;
            p = bar + 1;
        }
        dado_release(payload);
        dado_release(val);
        return dado_val_err_msg("IN003", "unknown tagged enum variant");
    }

    /* Record {k:T, ...} */
    if (len >= 2 && td[0] == '{' && td[len - 1] == '}') {
        if (val.tag != DADO_REC) { dado_release(val); return dado_val_err_msg("IN003", "expected record"); }
        DadoVal out = dado_retain(val);
        const char* p = td + 1;
        const char* end = td + len - 1;
        while (p < end) {
            const char* comma = dado_td_find_delim(p, (size_t)(end - p), ',');
            const char* seg_end = comma ? comma : end;
            const char* colon = dado_td_find_delim(p, (size_t)(seg_end - p), ':');
            if (colon) {
                const char* ka = p;
                const char* kz = colon;
                while (ka < kz && isspace((unsigned char)*ka)) ka++;
                while (kz > ka && isspace((unsigned char)kz[-1])) kz--;
                size_t klen = (size_t)(kz - ka);
                size_t ftlen = (size_t)(seg_end - (colon + 1));
                char* ftd = (char*)dado_malloc(ftlen + 1);
                dado_safe_memcpy(ftd, colon + 1, ftlen);
                ftd[ftlen] = '\0';
                bool is_opt = dado_td_is_optional(ftd);
                int32_t fidx = dado_rec_find_cstr(out.as.r, ka, klen);
                if (fidx < 0) {
                    dado_free(ftd);
                    if (!is_opt) {
                        dado_release(out); dado_release(val);
                        return dado_val_err_msg("IN003", "missing required record field");
                    }
                } else {
                    DadoVal cf = dado_coerce_value_depth(dado_retain(out.as.r->entries[fidx].val), ftd, depth + 1);
                    dado_free(ftd);
                    if (dado_is_err(cf)) { dado_release(out); dado_release(val); return cf; }
                    DadoRec* ur = dado_rec_make_unique(&out);
                    dado_assign(&ur->entries[fidx].val, cf);
                }
            }
            if (!comma) break;
            p = comma + 1;
        }
        dado_release(val);
        return out;
    }

    return val;
}

/* Zero-allocation read-only validator for cell/wire `out { ... }` contracts (OUT001) */
static bool dado_validate_ref(const DadoVal* val, const char* td_raw, int depth, char* err_buf, size_t err_cap) {
    if (!td_raw) return true;
    if (depth > 256) {
        snprintf(err_buf, err_cap, "output validation exceeded maximum nesting depth");
        return false;
    }
    size_t len = 0;
    const char* td = dado_td_trim(td_raw, &len);
    if (len == 0 || (len == 3 && memcmp(td, "any", 3) == 0)) return true;

    const char* resolved_named = dado_td_resolve_named(td, len);
    if (resolved_named) {
        return dado_validate_ref(val, resolved_named, depth + 1, err_buf, err_cap);
    }
    if (td[len - 1] == '?') {
        if (val->tag == DADO_NONE) return true;
        char* inner = (char*)dado_malloc(len);
        dado_safe_memcpy(inner, td, len - 1);
        inner[len - 1] = '\0';
        bool ok = dado_validate_ref(val, inner, depth + 1, err_buf, err_cap);
        dado_free(inner);
        return ok;
    }
    if (len > 5 && memcmp(td, "opt<", 4) == 0 && td[len - 1] == '>') {
        if (val->tag == DADO_NONE) return true;
        char* inner = (char*)dado_malloc(len - 4);
        dado_safe_memcpy(inner, td + 4, len - 5);
        inner[len - 5] = '\0';
        bool ok = dado_validate_ref(val, inner, depth + 1, err_buf, err_cap);
        dado_free(inner);
        return ok;
    }
    if (td[len - 1] == '!') {
        if (val->tag == DADO_ERR) return true;
        const DadoVal* target = (val->tag == DADO_OK) ? &val->as.ok->val : val;
        char* inner = (char*)dado_malloc(len);
        dado_safe_memcpy(inner, td, len - 1);
        inner[len - 1] = '\0';
        bool ok = dado_validate_ref(target, inner, depth + 1, err_buf, err_cap);
        dado_free(inner);
        return ok;
    }
    if (len == 3 && memcmp(td, "int", 3) == 0) {
        if (val->tag == DADO_INT) return true;
        snprintf(err_buf, err_cap, "expected int, got %s", dado_type_name(val->tag));
        return false;
    }
    if (len > 5 && memcmp(td, "int(", 4) == 0 && td[len - 1] == ')') {
        if (val->tag != DADO_INT) {
            snprintf(err_buf, err_cap, "expected int, got %s", dado_type_name(val->tag));
            return false;
        }
        const char* dots = strstr(td + 4, "..");
        if (dots && dots < td + len - 1) {
            int64_t lo = strtoll(td + 4, NULL, 10);
            int64_t hi = strtoll(dots + 2, NULL, 10);
            if (val->as.i < lo || val->as.i > hi) {
                snprintf(err_buf, err_cap, "value %lld out of range %lld..%lld",
                         (long long)val->as.i, (long long)lo, (long long)hi);
                return false;
            }
        }
        return true;
    }
    if (len == 5 && memcmp(td, "float", 5) == 0) {
        if (val->tag == DADO_FLOAT || val->tag == DADO_INT) return true;
        snprintf(err_buf, err_cap, "expected float, got %s", dado_type_name(val->tag));
        return false;
    }
    if (len == 4 && memcmp(td, "bool", 4) == 0) {
        if (val->tag == DADO_BOOL) return true;
        snprintf(err_buf, err_cap, "expected bool, got %s", dado_type_name(val->tag));
        return false;
    }
    if (len == 3 && memcmp(td, "str", 3) == 0) {
        if (dado_val_is_strlike(val)) return true;
        snprintf(err_buf, err_cap, "expected str, got %s", dado_type_name(val->tag));
        return false;
    }
    if (len == 14 && memcmp(td, "str(non_empty)", 14) == 0) {
        if (!dado_val_is_strlike(val)) {
            snprintf(err_buf, err_cap, "expected str, got %s", dado_type_name(val->tag));
            return false;
        }
        if (val->as.s->len == 0) {
            snprintf(err_buf, err_cap, "expected non_empty str");
            return false;
        }
        return true;
    }
    if (len == 4 && memcmp(td, "path", 4) == 0) {
        if (dado_val_is_strlike(val)) return true;
        snprintf(err_buf, err_cap, "expected path, got %s", dado_type_name(val->tag));
        return false;
    }
    if (len > 6 && memcmp(td, "list<", 5) == 0 && td[len - 1] == '>') {
        if (val->tag != DADO_LIST) {
            snprintf(err_buf, err_cap, "expected list, got %s", dado_type_name(val->tag));
            return false;
        }
        if (val->as.l->len == 0) return true;
        char* elem_td = (char*)dado_malloc(len - 5);
        dado_safe_memcpy(elem_td, td + 5, len - 6);
        elem_td[len - 6] = '\0';
        size_t etlen = 0;
        const char* et = dado_td_trim(elem_td, &etlen);
        if (etlen == 3 && memcmp(et, "any", 3) == 0) { dado_free(elem_td); return true; }
        for (uint32_t i = 0; i < val->as.l->len; i++) {
            if (!dado_validate_ref(&val->as.l->items[i], elem_td, depth + 1, err_buf, err_cap)) {
                dado_free(elem_td);
                return false;
            }
        }
        dado_free(elem_td);
        return true;
    }
    if (len > 5 && memcmp(td, "map<", 4) == 0 && td[len - 1] == '>') {
        if (val->tag != DADO_REC) {
            snprintf(err_buf, err_cap, "expected map/record, got %s", dado_type_name(val->tag));
            return false;
        }
        if (val->as.r->len == 0) return true;
        const char* inner = td + 4;
        size_t ilen = len - 5;
        const char* comma = dado_td_find_delim(inner, ilen, ',');
        if (!comma) return true;
        size_t vlen = (size_t)((inner + ilen) - (comma + 1));
        char* vtd = (char*)dado_malloc(vlen + 1);
        dado_safe_memcpy(vtd, comma + 1, vlen);
        vtd[vlen] = '\0';
        size_t vtlen = 0;
        const char* vt = dado_td_trim(vtd, &vtlen);
        if (vtlen == 3 && memcmp(vt, "any", 3) == 0) { dado_free(vtd); return true; }
        for (uint32_t i = 0; i < val->as.r->len; i++) {
            if (!dado_validate_ref(&val->as.r->entries[i].val, vtd, depth + 1, err_buf, err_cap)) {
                dado_free(vtd);
                return false;
            }
        }
        dado_free(vtd);
        return true;
    }
    if (len > 6 && memcmp(td, "enum(", 5) == 0 && td[len - 1] == ')') {
        if (!dado_val_is_strlike(val)) {
            snprintf(err_buf, err_cap, "expected enum string, got %s", dado_type_name(val->tag));
            return false;
        }
        const char* p = td + 5;
        const char* end = td + len - 1;
        while (p < end) {
            const char* bar = dado_td_find_delim(p, (size_t)(end - p), '|');
            const char* seg_end = bar ? bar : end;
            const char* a = p;
            const char* z = seg_end;
            while (a < z && isspace((unsigned char)*a)) a++;
            while (z > a && isspace((unsigned char)z[-1])) z--;
            if (dado_td_enum_lit_eq(val->as.s, a, z)) return true;
            if (!bar) break;
            p = bar + 1;
        }
        snprintf(err_buf, err_cap, "value not in enum");
        return false;
    }
    if (len > 8 && memcmp(td, "tagged(", 7) == 0 && td[len - 1] == ')') {
        const char* body = td + 7;
        const char* bend = td + len - 1;
        const char* tag_s = NULL;
        size_t tag_len = 0;
        bool has_p = false;
        const DadoVal* payload = NULL;
        if (val->tag == DADO_VARIANT) {
            tag_s = val->as.v->tag->data;
            tag_len = val->as.v->tag->len;
            has_p = val->as.v->has_payload != 0u;
            if (has_p) payload = &val->as.v->payload;
        } else if (val->tag == DADO_STR) {
            tag_s = val->as.s->data;
            tag_len = val->as.s->len;
        } else if (val->tag == DADO_REC && val->as.r->len == 1u) {
            tag_s = val->as.r->entries[0].key->data;
            tag_len = val->as.r->entries[0].key->len;
            has_p = true;
            payload = &val->as.r->entries[0].val;
        } else {
            snprintf(err_buf, err_cap, "expected tagged enum variant, got %s", dado_type_name(val->tag));
            return false;
        }
        const char* p = body;
        while (p < bend) {
            const char* bar = dado_td_find_delim(p, (size_t)(bend - p), '|');
            const char* seg_end = bar ? bar : bend;
            const char* a = p;
            const char* z = seg_end;
            while (a < z && isspace((unsigned char)*a)) a++;
            while (z > a && isspace((unsigned char)z[-1])) z--;
            const char* lp = (const char*)memchr(a, '(', (size_t)(z - a));
            size_t vname_len = lp ? (size_t)(lp - a) : (size_t)(z - a);
            while (vname_len > 0 && isspace((unsigned char)a[vname_len - 1])) vname_len--;
            if (vname_len == tag_len && dado_safe_memcmp(a, tag_s, tag_len) == 0) {
                if (lp && z[-1] == ')') {
                    if (!has_p || !payload) {
                        snprintf(err_buf, err_cap, "variant requires payload");
                        return false;
                    }
                    size_t ptd_len = (size_t)((z - 1) - (lp + 1));
                    char* ptd = (char*)dado_malloc(ptd_len + 1);
                    dado_safe_memcpy(ptd, lp + 1, ptd_len);
                    ptd[ptd_len] = '\0';
                    bool ok = dado_validate_ref(payload, ptd, depth + 1, err_buf, err_cap);
                    dado_free(ptd);
                    return ok;
                } else {
                    if (has_p) {
                        snprintf(err_buf, err_cap, "unit variant does not take payload");
                        return false;
                    }
                    return true;
                }
            }
            if (!bar) break;
            p = bar + 1;
        }
        snprintf(err_buf, err_cap, "unknown tagged enum variant");
        return false;
    }
    if (len >= 2 && td[0] == '{' && td[len - 1] == '}') {
        if (val->tag != DADO_REC) {
            snprintf(err_buf, err_cap, "expected record, got %s", dado_type_name(val->tag));
            return false;
        }
        const char* p = td + 1;
        const char* end = td + len - 1;
        while (p < end) {
            const char* comma = dado_td_find_delim(p, (size_t)(end - p), ',');
            const char* seg_end = comma ? comma : end;
            const char* colon = dado_td_find_delim(p, (size_t)(seg_end - p), ':');
            if (colon) {
                const char* ka = p;
                const char* kz = colon;
                while (ka < kz && isspace((unsigned char)*ka)) ka++;
                while (kz > ka && isspace((unsigned char)kz[-1])) kz--;
                size_t klen = (size_t)(kz - ka);
                size_t ftlen = (size_t)(seg_end - (colon + 1));
                char* ftd = (char*)dado_malloc(ftlen + 1);
                dado_safe_memcpy(ftd, colon + 1, ftlen);
                ftd[ftlen] = '\0';
                bool is_opt = dado_td_is_optional(ftd);
                int32_t fidx = dado_rec_find_cstr(val->as.r, ka, klen);
                if (fidx < 0) {
                    dado_free(ftd);
                    if (!is_opt) {
                        snprintf(err_buf, err_cap, "missing required output field '%.*s'", (int)klen, ka);
                        return false;
                    }
                } else {
                    bool ok = dado_validate_ref(&val->as.r->entries[fidx].val, ftd, depth + 1, err_buf, err_cap);
                    dado_free(ftd);
                    if (!ok) return false;
                }
            }
            if (!comma) break;
            p = comma + 1;
        }
        return true;
    }
    return true;
}

static DadoVal dado_check_out(DadoVal val, const char* out_desc) {
    if (dado_is_err(val) || !out_desc || !out_desc[0]) return val;
    char err_buf[256];
    err_buf[0] = '\0';
    if (!dado_validate_ref(&val, out_desc, 0, err_buf, sizeof(err_buf))) {
        dado_release(val);
        return dado_val_err_msg("OUT001", err_buf[0] ? err_buf : "output does not match declared out schema");
    }
    return val;
}

static DadoVal dado_data_from_json_typed(DadoVal text, const char* type_desc) {
    DadoVal res = dado_data_from_json(text);
    if (res.tag != DADO_OK || !type_desc || !type_desc[0]) return res;
    DadoVal inner = dado_unwrap_ok(res);
    DadoVal coerced = dado_coerce_value(inner, type_desc);
    if (coerced.tag == DADO_ERR) {
        if (coerced.as.err->is_hard) return coerced;
        DadoVal out = dado_val_err_msg("schema_mismatch", coerced.as.err->msg->data);
        dado_release(coerced);
        return out;
    }
    return dado_val_ok(coerced);
}

/* CLI string parser & runner */
static void dado_cli_emit_json_str(const char* raw, size_t raw_len, bool has_max_chars, size_t max_chars) {
    if (has_max_chars && max_chars > 0) {
        size_t total_chars = dado_utf8_count_slice(raw, raw_len);
        if (total_chars > max_chars) {
            size_t pos = 0, cnt = 0;
            while (pos < raw_len && cnt < max_chars) {
                (void)dado_utf8_decode_one(raw, raw_len, &pos);
                cnt++;
            }
            DadoBuf b;
            dado_buf_init(&b);
            dado_buf_printf(&b, "{\"truncated_chars\":%zu,\"preview\":", total_chars - max_chars);
            dado_json_write_str(&b, raw, pos);
            dado_buf_push_mem(&b, "}\n", 2);
            fwrite(b.data, 1, b.len, stdout);
            dado_buf_free(&b);
            return;
        }
    }
    fwrite(raw, 1, raw_len, stdout);
    fputc('\n', stdout);
}

static bool dado_cli_read_stdin(DadoBuf* out) {
    char chunk[4096];
    for (;;) {
        size_t n = fread(chunk, 1, sizeof(chunk), stdin);
        if (n > 0) dado_buf_push_mem(out, chunk, n);
        if (n < sizeof(chunk)) return !ferror(stdin);
    }
}

static DadoVal dado_cli_coerce_str(const char* s, size_t slen, const char* td_raw) {
    const char* cur_td = td_raw ? td_raw : "any";
    size_t len = 0;
    const char* td = dado_td_trim(cur_td, &len);
    for (int hop = 0; hop < 32; hop++) {
        const char* next = dado_td_resolve_named(td, len);
        if (!next) break;
        cur_td = next;
        td = dado_td_trim(cur_td, &len);
    }
    if (len > 0 && td[len - 1] == '?') {
        if ((slen == 4 && memcmp(s, "none", 4) == 0) || (slen == 4 && memcmp(s, "null", 4) == 0)) {
            return dado_none();
        }
        char* inner = (char*)dado_malloc(len);
        dado_safe_memcpy(inner, td, len - 1);
        inner[len - 1] = '\0';
        DadoVal r = dado_cli_coerce_str(s, slen, inner);
        dado_free(inner);
        return r;
    }
    if (len > 5 && memcmp(td, "opt<", 4) == 0 && td[len - 1] == '>') {
        if ((slen == 4 && memcmp(s, "none", 4) == 0) || (slen == 4 && memcmp(s, "null", 4) == 0)) {
            return dado_none();
        }
        char* inner = (char*)dado_malloc(len - 4);
        dado_safe_memcpy(inner, td + 4, len - 5);
        inner[len - 5] = '\0';
        DadoVal r = dado_cli_coerce_str(s, slen, inner);
        dado_free(inner);
        return r;
    }
    if ((len == 3 && memcmp(td, "int", 3) == 0) || (len > 4 && memcmp(td, "int(", 4) == 0)) {
        if (slen == 0 || isspace((unsigned char)s[0])) {
            return dado_val_err_msg("IN_ARG", "expected integer");
        }
        errno = 0; char* endp = NULL;
        long long iv = strtoll(s, &endp, 10);
        if (errno != 0 || !endp || (size_t)(endp - s) != slen) {
            return dado_val_err_msg("IN_ARG", "expected integer");
        }
        return dado_coerce_value(dado_int((int64_t)iv), cur_td);
    }
    if (len == 5 && memcmp(td, "float", 5) == 0) {
        if (slen == 0 || isspace((unsigned char)s[0]) || dado_is_hex_float_str(s, slen)) {
            return dado_val_err_msg("IN_ARG", "expected float");
        }
        errno = 0; char* endp = NULL;
        double dv = strtod(s, &endp);
        if (errno != 0 || !endp || (size_t)(endp - s) != slen || !isfinite(dv)) {
            return dado_val_err_msg("IN_ARG", "expected float");
        }
        return dado_float(dv);
    }
    if (len == 4 && memcmp(td, "bool", 4) == 0) {
        if ((slen == 4 && memcmp(s, "true", 4) == 0) || (slen == 1 && s[0] == '1')) return dado_bool(true);
        if ((slen == 5 && memcmp(s, "false", 5) == 0) || (slen == 1 && s[0] == '0')) return dado_bool(false);
        return dado_val_err_msg("IN_ARG", "expected bool");
    }
    if ((len == 3 && memcmp(td, "str", 3) == 0) || (len > 4 && memcmp(td, "str(", 4) == 0) ||
        (len > 5 && memcmp(td, "enum(", 5) == 0)) {
        return dado_coerce_value(dado_val_str_len(s, slen), cur_td);
    }
    if (len == 4 && memcmp(td, "path", 4) == 0) {
        return dado_val_path_len(s, slen);
    }
    /* Structured / tagged / any -> JSON parse with fallback */
    DadoVal parsed = dado_none();
    const char* jerr = NULL;
    if (dado_json_parse_cstr(s, slen, &parsed, &jerr)) {
        return dado_coerce_value(parsed, cur_td);
    }
    if (len == 3 && memcmp(td, "any", 3) == 0) {
        return dado_val_str_len(s, slen);
    }
    if (len > 7 && memcmp(td, "tagged(", 7) == 0) {
        return dado_coerce_value(dado_val_str_len(s, slen), cur_td);
    }
    return dado_val_err_msg("IN_ARG", jerr ? jerr : "expected JSON for structured input");
}

static const DadoParamSpec* dado_find_param(const DadoEntrySpec* spec, const char* name, size_t nlen) {
    for (size_t i = 0; i < spec->param_count; i++) {
        if (strlen(spec->params[i].name) == nlen && memcmp(spec->params[i].name, name, nlen) == 0) {
            return &spec->params[i];
        }
    }
    return NULL;
}

static void dado_cli_emit_in_arg_err(const char* msg, const DadoEntrySpec* spec) {
    DadoBuf b;
    dado_buf_init(&b);
    dado_buf_push_cstr(&b, "{\"ok\":false,\"code\":\"IN_ARG\",\"msg\":");
    dado_json_write_str(&b, msg ? msg : "invalid argument", strlen(msg ? msg : "invalid argument"));
    if (spec->schema_json && spec->schema_json[0]) {
        dado_buf_push_cstr(&b, ",\"schema\":");
        dado_buf_push_cstr(&b, spec->schema_json);
    }
    dado_buf_push_mem(&b, "}\n", 2);
    fwrite(b.data, 1, b.len, stdout);
    dado_buf_free(&b);
}

static int dado_cli_run(int argc, char** argv, const DadoEntrySpec* spec) {
    dado_rt_init();
    bool flag_schema = false;
    bool has_max_chars = false;
    size_t max_chars = 0;
    bool passthrough = false;

    DadoVal inputs = dado_val_rec();
    int i = 1;
    while (i < argc) {
        const char* a = argv[i];
        if (!passthrough) {
            if (strcmp(a, "--") == 0) { passthrough = true; i++; continue; }
            if (strcmp(a, "--schema") == 0 || strcmp(a, "--help") == 0 || strcmp(a, "-h") == 0) {
                flag_schema = true; i++; continue;
            }
            if (strncmp(a, "--max-chars=", 12) == 0) {
                const char* mv = a + 12;
                errno = 0;
                char* endp = NULL;
                unsigned long v = (mv[0] >= '0' && mv[0] <= '9') ? strtoul(mv, &endp, 10) : 0;
                if (errno != 0 || !endp || *endp != '\0' || v == 0) {
                    dado_release(inputs);
                    fputs("{\"ok\":false,\"code\":\"CLI_ARG\",\"msg\":\"invalid '--max-chars' value\"}\n", stdout);
                    return 2;
                }
                has_max_chars = true; max_chars = (size_t)v; i++; continue;
            }
            if (strcmp(a, "--max-chars") == 0) {
                if (i + 1 >= argc) {
                    dado_release(inputs);
                    fputs("{\"ok\":false,\"code\":\"CLI_ARG\",\"msg\":\"missing value for '--max-chars'\"}\n", stdout);
                    return 2;
                }
                i++;
                const char* mv = argv[i];
                errno = 0;
                char* endp = NULL;
                unsigned long v = (mv[0] >= '0' && mv[0] <= '9') ? strtoul(mv, &endp, 10) : 0;
                if (errno != 0 || !endp || *endp != '\0' || v == 0) {
                    dado_release(inputs);
                    fputs("{\"ok\":false,\"code\":\"CLI_ARG\",\"msg\":\"invalid '--max-chars' value\"}\n", stdout);
                    return 2;
                }
                has_max_chars = true; max_chars = (size_t)v; i++; continue;
            }
        }
        if (strncmp(a, "--", 2) != 0) {
            char msg[256];
            snprintf(msg, sizeof(msg), "unexpected positional argument '%s'; use --name value", a);
            dado_cli_emit_in_arg_err(msg, spec);
            dado_release(inputs);
            return 2;
        }
        const char* body = a + 2;
        const char* eq = strchr(body, '=');
        const DadoParamSpec* pspec = NULL;
        const char* val_raw = NULL;

        if (eq) {
            pspec = dado_find_param(spec, body, (size_t)(eq - body));
            val_raw = eq + 1;
        } else {
            size_t blen = strlen(body);
            /* Support --no-<boolflag> */
            if (blen > 3 && memcmp(body, "no-", 3) == 0) {
                const DadoParamSpec* bp = dado_find_param(spec, body + 3, blen - 3);
                if (bp && bp->is_bool) {
                    dado_rec_put_owned(inputs.as.r, dado_str_new(bp->name), dado_bool(false));
                    i++;
                    continue;
                }
            }
            pspec = dado_find_param(spec, body, blen);
            if (pspec && pspec->is_bool &&
                (i + 1 >= argc || strncmp(argv[i + 1], "--", 2) == 0)) {
                dado_rec_put_owned(inputs.as.r, dado_str_new(pspec->name), dado_bool(true));
                i++;
                continue;
            }
            if (!pspec) {
                char msg[256];
                snprintf(msg, sizeof(msg), "unknown input flag '--%s'", body);
                dado_cli_emit_in_arg_err(msg, spec);
                dado_release(inputs);
                return 2;
            }
            if (i + 1 >= argc) {
                char msg[256];
                snprintf(msg, sizeof(msg), "missing value for '--%s'", body);
                dado_cli_emit_in_arg_err(msg, spec);
                dado_release(inputs);
                return 2;
            }
            i++;
            val_raw = argv[i];
        }
        if (!pspec) {
            char msg[256];
            snprintf(msg, sizeof(msg), "unknown input flag '%s'", a);
            dado_cli_emit_in_arg_err(msg, spec);
            dado_release(inputs);
            return 2;
        }

        /* Resolve @- (stdin) and @path (file) for non-path parameters */
        DadoBuf file_buf;
        dado_buf_init(&file_buf);
        const char* resolved = val_raw;
        size_t resolved_len = strlen(val_raw);
        if (!pspec->is_path) {
            if (strcmp(val_raw, "@-") == 0) {
                if (!dado_cli_read_stdin(&file_buf)) {
                    dado_buf_free(&file_buf);
                    dado_cli_emit_in_arg_err("failed to read stdin", spec);
                    dado_release(inputs);
                    return 2;
                }
                resolved = file_buf.data ? file_buf.data : "";
                resolved_len = file_buf.len;
            } else if (val_raw[0] == '@') {
                char ebuf[256];
                if (!dado_fs_read_cstr_raw(val_raw + 1, &file_buf, ebuf, sizeof(ebuf))) {
                    dado_buf_free(&file_buf);
                    dado_cli_emit_in_arg_err(ebuf, spec);
                    dado_release(inputs);
                    return 2;
                }
                resolved = file_buf.data ? file_buf.data : "";
                resolved_len = file_buf.len;
            }
        }
        DadoVal coerced = dado_cli_coerce_str(resolved, resolved_len, pspec->type_desc);
        dado_buf_free(&file_buf);
        if (dado_is_err(coerced)) {
            const char* ecode = (coerced.as.err && coerced.as.err->code && coerced.as.err->code->len > 0)
                ? coerced.as.err->code->data : "IN_ARG";
            const char* emsg = (coerced.as.err && coerced.as.err->msg)
                ? coerced.as.err->msg->data : "invalid argument";
            int err_exit = 2;
            if (strcmp(ecode, "IN_ARG") == 0) {
                dado_cli_emit_in_arg_err(emsg, spec);
            } else {
                err_exit = 1;
                DadoBuf b;
                dado_buf_init(&b);
                dado_buf_push_cstr(&b, "{\"ok\":false,\"code\":");
                dado_json_write_str(&b, ecode, strlen(ecode));
                dado_buf_push_cstr(&b, ",\"cell\":");
                dado_json_write_str(&b, spec->tool_name ? spec->tool_name : "", strlen(spec->tool_name ? spec->tool_name : ""));
                dado_buf_push_cstr(&b, ",\"line\":0,\"msg\":");
                dado_json_write_str(&b, emsg, strlen(emsg));
                dado_buf_push_cstr(&b, ",\"locals\":{},\"committed_ops\":0}");
                dado_cli_emit_json_str(b.data, b.len, has_max_chars, max_chars);
                dado_buf_free(&b);
            }
            dado_release(coerced);
            dado_release(inputs);
            return err_exit;
        }
        dado_rec_put_owned(inputs.as.r, dado_str_new(pspec->name), coerced);
        i++;
    }

    if (flag_schema) {
        dado_release(inputs);
        const char* sj = (spec->schema_json && spec->schema_json[0]) ? spec->schema_json : "{}";
        dado_cli_emit_json_str(sj, strlen(sj), has_max_chars, max_chars);
        return 0;
    }

    /* Check required inputs */
    for (size_t k = 0; k < spec->param_count; k++) {
        if (spec->params[k].required && dado_rec_get_cstr(inputs.as.r, spec->params[k].name) == NULL) {
            char msg[256];
            snprintf(msg, sizeof(msg), "missing required input '%s'", spec->params[k].name);
            DadoBuf b;
            dado_buf_init(&b);
            dado_buf_push_cstr(&b, "{\"ok\":false,\"code\":\"IN002\",\"cell\":");
            dado_json_write_str(&b, spec->tool_name ? spec->tool_name : "", strlen(spec->tool_name ? spec->tool_name : ""));
            dado_buf_push_cstr(&b, ",\"line\":0,\"msg\":");
            dado_json_write_str(&b, msg, strlen(msg));
            dado_buf_push_cstr(&b, ",\"locals\":{},\"committed_ops\":0}");
            dado_cli_emit_json_str(b.data, b.len, has_max_chars, max_chars);
            dado_buf_free(&b);
            dado_release(inputs);
            return 1;
        }
    }

    DadoVal res = spec->entry_fn(inputs);
    DadoBuf out;
    dado_buf_init(&out);
    int exit_code = 0;
    if (res.tag == DADO_ERR) {
        exit_code = 1;
        const DadoErr* e = res.as.err;
        dado_buf_push_cstr(&out, "{\"ok\":false,\"code\":");
        dado_json_write_str(&out, e->code->data, e->code->len);
        dado_buf_push_cstr(&out, ",\"cell\":");
        dado_json_write_str(&out, spec->tool_name ? spec->tool_name : "", strlen(spec->tool_name ? spec->tool_name : ""));
        dado_buf_push_cstr(&out, ",\"line\":0,\"msg\":");
        dado_json_write_str(&out, e->msg->data, e->msg->len);
        if (e->detail.tag != DADO_NONE) {
            dado_buf_push_cstr(&out, ",\"detail\":");
            dado_json_write_val(&out, &e->detail, false, 0);
        }
        dado_buf_printf(&out, ",\"locals\":{},\"committed_ops\":%zu}", dado_rt_committed_ops);
    } else {
        DadoVal val = dado_unwrap_ok(res);
        res = dado_none();
        dado_buf_push_cstr(&out, "{\"ok\":true,\"mode\":\"run\",\"out\":");
        dado_json_write_val(&out, &val, false, 0);
        if (dado_rt_committed_ops > 0) {
            dado_buf_push_cstr(&out, ",\"ops\":{");
            bool first_op = true;
            for (size_t oi = 0; oi < 6; oi++) {
                if (dado_rt_ops_table[oi].count > 0) {
                    if (!first_op) dado_buf_push_char(&out, ',');
                    first_op = false;
                    dado_json_write_str(&out, dado_rt_ops_table[oi].name, strlen(dado_rt_ops_table[oi].name));
                    dado_buf_printf(&out, ":%zu", dado_rt_ops_table[oi].count);
                }
            }
            dado_buf_push_char(&out, '}');
        }
        dado_buf_push_char(&out, '}');
        dado_release(val);
    }
    dado_release(res);
    dado_cli_emit_json_str(out.data, out.len, has_max_chars, max_chars);
    dado_buf_free(&out);
#ifdef DADO_RT_DEBUG_ALLOC
    if (dado_debug_live_allocs != 0) {
        fprintf(stderr, "DADO_RT_LEAK: %zu live allocations\n", dado_debug_live_allocs);
        return 99;
    }
#endif
    return exit_code;
}

#endif /* DADO_RT_H */
