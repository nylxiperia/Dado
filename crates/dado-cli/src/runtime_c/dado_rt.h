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
 *   dado_coerce_input(v, type_desc, &failed), dado_cli_run(argc, argv, &spec)
 * ============================================================================ */

#ifndef DADO_RT_H
#define DADO_RT_H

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

#ifndef DADO_EMBED_SELFHOST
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
#include <ucontext.h>
#include <unistd.h>
#endif
#endif /* !DADO_EMBED_SELFHOST */

/* ============================================================================
 * SECTION 0: Safe Allocators, Freelist Pool, Debug Leak Tracking & Byte Buffer
 * ============================================================================ */

#ifdef DADO_RT_DEBUG_ALLOC
static size_t dado_debug_live_allocs = 0;
#endif

static void dado_oom_abort(void) {
    fputs("{\"ok\":false,\"code\":\"VM_OOM\",\"msg\":\"out of memory\"}\n", stderr);
    abort();
}

static inline void dado_check_ptr(void* p) {
    uint64_t addr = (uint64_t)(uintptr_t)p;
    if ((addr & 0xFFFF000000000007ULL) != 0ULL) dado_oom_abort();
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
    dado_check_ptr(p);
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
    dado_check_ptr(p);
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
    dado_check_ptr(q);
    return q;
}

static void dado_free(void* p) {
    if (!p) return;
#ifdef DADO_RT_DEBUG_ALLOC
    if (dado_debug_live_allocs == 0) {
        fputs("DADO_RT_DOUBLE_FREE: dado_free called with live_allocs == 0\n", stderr);
        abort();
    }
    dado_debug_live_allocs--;
#endif
    free(p);
}

/* Single-threaded slab-backed small-object freelist pool (32B / 64B / 128B / 160B / 256B).
 * 160B exactly matches sizeof(DadoRec) (32B header + 8 * 16B inline entries) with zero waste.
 * Slabs are allocated in 64KB chunks via raw malloc and reclaimed in bulk by dado_rt_shutdown_pools(). */
typedef struct DadoPoolNode {
    struct DadoPoolNode* next;
} DadoPoolNode;

typedef struct DadoPoolSlab {
    struct DadoPoolSlab* next;
    uint64_t _align_pad;
} DadoPoolSlab;

enum {
    DADO_POOL_CLASSES = 5,
    DADO_POOL_SLAB_BYTES = 65536
};

static const size_t dado_pool_class_sizes[DADO_POOL_CLASSES] = { 32u, 64u, 128u, 160u, 256u };
static DadoPoolNode* dado_pool_heads[DADO_POOL_CLASSES] = { NULL, NULL, NULL, NULL, NULL };
static DadoPoolSlab* dado_pool_slabs = NULL;

static inline int dado_pool_class_of(size_t n) {
    if (n <= 32u) return 0;
    if (n <= 64u) return 1;
    if (n <= 128u) return 2;
    if (n <= 160u) return 3;
    if (n <= 256u) return 4;
    return -1;
}

static inline size_t dado_pool_round_size(size_t n) {
    if (n <= 32u) return 32u;
    if (n <= 64u) return 64u;
    if (n <= 128u) return 128u;
    if (n <= 160u) return 160u;
    if (n <= 256u) return 256u;
    return n;
}

static void* dado_pool_refill(int cls) {
    size_t sz = dado_pool_class_sizes[cls];
    size_t count = DADO_POOL_SLAB_BYTES / sz;
    if (count < 16u) count = 16u;
    size_t total = sizeof(DadoPoolSlab) + count * sz;
    DadoPoolSlab* slab = (DadoPoolSlab*)malloc(total);
    if (!slab) dado_oom_abort();
    slab->next = dado_pool_slabs;
    dado_pool_slabs = slab;
    char* base = (char*)(slab + 1);
    dado_check_ptr(base);
    dado_check_ptr(base + (count - 1u) * sz);
    DadoPoolNode* head = dado_pool_heads[cls];
    for (size_t i = count - 1u; i >= 1u; i--) {
        DadoPoolNode* node = (DadoPoolNode*)(base + i * sz);
        node->next = head;
        head = node;
    }
    dado_pool_heads[cls] = head;
#ifdef DADO_RT_DEBUG_ALLOC
    dado_debug_live_allocs++;
#endif
    return (void*)base;
}

static inline void* dado_pool_alloc(size_t n) {
    int cls = dado_pool_class_of(n);
    if (cls >= 0) {
        DadoPoolNode* head = dado_pool_heads[cls];
        if (head) {
            dado_pool_heads[cls] = head->next;
#ifdef DADO_RT_DEBUG_ALLOC
            dado_debug_live_allocs++;
#endif
            return (void*)head;
        }
        return dado_pool_refill(cls);
    }
    return dado_malloc(n);
}

static inline void dado_pool_free(void* p, size_t n) {
    if (!p) return;
    int cls = dado_pool_class_of(n);
    if (cls >= 0) {
        DadoPoolNode* node = (DadoPoolNode*)p;
        node->next = dado_pool_heads[cls];
        dado_pool_heads[cls] = node;
#ifdef DADO_RT_DEBUG_ALLOC
        if (dado_debug_live_allocs == 0) {
            fputs("DADO_RT_DOUBLE_FREE: dado_pool_free called with live_allocs == 0\n", stderr);
            abort();
        }
        dado_debug_live_allocs--;
#endif
        return;
    }
    dado_free(p);
}

static void* dado_pool_realloc(void* p, size_t old_sz, size_t new_sz) {
    if (!p) return dado_pool_alloc(new_sz);
    int old_cls = dado_pool_class_of(old_sz);
    int new_cls = dado_pool_class_of(new_sz);
    if (old_cls >= 0 && old_cls == new_cls) {
        return p;
    }
    if (old_cls < 0 && new_cls < 0) {
        return dado_realloc(p, new_sz);
    }
    void* q = dado_pool_alloc(new_sz);
    size_t cp = old_sz < new_sz ? old_sz : new_sz;
    if (cp > 0) memcpy(q, p, cp);
    dado_pool_free(p, old_sz);
    return q;
}

typedef struct DadoUtf8SliceCache {
    const void* str;
    int64_t ch_idx;
    size_t byte_pos;
} DadoUtf8SliceCache;

static DadoUtf8SliceCache dado_utf8_slice_cache = { NULL, 0, 0 };

static inline void dado_utf8_slice_cache_invalidate(const void* s) {
    if (dado_utf8_slice_cache.str == s) {
        dado_utf8_slice_cache.str = NULL;
    }
}

static void dado_rt_shutdown_pools(void) {
    dado_utf8_slice_cache.str = NULL;
    DadoPoolSlab* slab = dado_pool_slabs;
    while (slab) {
        DadoPoolSlab* next = slab->next;
        free(slab);
        slab = next;
    }
    dado_pool_slabs = NULL;
    for (int cls = 0; cls < DADO_POOL_CLASSES; cls++) {
        dado_pool_heads[cls] = NULL;
    }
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

static inline void dado_buf_init(DadoBuf* b) {
    b->data = NULL;
    b->len = 0;
    b->cap = 0;
}

static inline void dado_buf_free(DadoBuf* b) {
    dado_free(b->data);
    b->data = NULL;
    b->len = 0;
    b->cap = 0;
}

static void dado_buf_grow(DadoBuf* b, size_t need) {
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

static inline void dado_buf_reserve(DadoBuf* b, size_t extra) {
    size_t need = dado_checked_add_sz(dado_checked_add_sz(b->len, extra), 1);
    if (need > b->cap) dado_buf_grow(b, need);
}

static inline void dado_buf_push_char(DadoBuf* b, char c) {
    if (b->len + 2 > b->cap) dado_buf_reserve(b, 1);
    b->data[b->len++] = c;
    b->data[b->len] = '\0';
}

static inline void dado_buf_push_mem(DadoBuf* b, const char* s, size_t n) {
    if (n == 0) return;
    if (b->len + n + 1 > b->cap) dado_buf_reserve(b, n);
    memcpy(b->data + b->len, s, n);
    b->len += n;
    b->data[b->len] = '\0';
}

static inline void dado_buf_push_cstr(DadoBuf* b, const char* s) {
    if (!s) return;
    dado_buf_push_mem(b, s, strlen(s));
}

static void dado_buf_push_i64(DadoBuf* b, int64_t v) {
    char tmp[32];
    char* p = tmp + sizeof(tmp);
    bool neg = (v < 0);
    uint64_t uv = neg ? (0ULL - (uint64_t)v) : (uint64_t)v;
    do {
        *--p = (char)('0' + (uv % 10ULL));
        uv /= 10ULL;
    } while (uv != 0ULL);
    if (neg) *--p = '-';
    dado_buf_push_mem(b, p, (size_t)((tmp + sizeof(tmp)) - p));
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
 * SECTION 1: 8-Byte NaN-Boxed Value Model, UTF-8, Static Strings, RC & Guards
 * ============================================================================
 * IEEE-754 Quiet NaN-Boxing Layout (sizeof(DadoVal) == 8):
 *   < 0xFFF8_0000_0000_0000 : IEEE-754 double (NaN canonicalized to 0x7FF8000000000000)
 *   0xFFF8_0000_0000_0000   : DADO_VAL_NONE
 *   0xFFF8_0000_0000_0002   : DADO_VAL_FALSE
 *   0xFFF8_0000_0000_0003   : DADO_VAL_TRUE
 *   0xFFF9_xxxx_xxxx_xxxx   : Small 48-bit signed int [-2^47, 2^47 - 1]
 *   0xFFFA_pppp_pppp_pppp   : Immortal static DadoStr* (rc == UINT32_MAX, RC no-op!)
 *   --- DADO_RC_MIN (0xFFFB_0000_0000_0000): RC-managed heap pointers below ---
 *   0xFFFB_pppp_pppp_pppp   : Heap DadoStr*
 *   0xFFFC_pppp_pppp_pppp   : Heap DadoList*
 *   0xFFFD_pppp_pppp_pppp   : Heap DadoRec*
 *   0xFFFE_pppp_pppp_pppp   : Heap DadoErr*
 *   0xFFFF_pppp_pppp_pppS   : Other 8-byte-aligned heap objects (subtag S in low 3 bits):
 *                             S=0: DadoStr* (PATH), S=1: DadoVar*, S=2: DadoBox* (OK),
 *                             S=3: DadoClosure*, S=4: DadoIntBox* (64-bit BigInt),
 *                             S=5: DadoBytes* (zero-copy byte buffer view),
 *                             S=6: DadoHandle* (linear opaque resource handle<Tag>),
 *                             S=7: DadoCont* (one-shot algebraic effect continuation)
 * ============================================================================ */

typedef struct DadoStr DadoStr;
typedef struct DadoBytesBuf DadoBytesBuf;
typedef struct DadoBytes DadoBytes;
typedef struct DadoList DadoList;
typedef struct DadoRec DadoRec;
typedef struct DadoVar DadoVar;
typedef struct DadoBox DadoBox;
typedef struct DadoErr DadoErr;
typedef struct DadoClosure DadoClosure;
typedef struct DadoIntBox DadoIntBox;
typedef struct DadoHandle DadoHandle;
typedef struct DadoFiber DadoFiber;
typedef struct DadoEffHandler DadoEffHandler;
typedef struct DadoCont DadoCont;

typedef enum DadoTag {
    DADO_NONE = 0,
    DADO_BOOL,
    DADO_INT,
    DADO_FLOAT,
    DADO_STR,
    DADO_BYTES,
    DADO_PATH,
    DADO_LIST,
    DADO_REC,
    DADO_VARIANT,
    DADO_OK,
    DADO_ERR,
    DADO_CLOSURE,
    DADO_HANDLE,
    DADO_CONT
} DadoTag;

typedef uint64_t DadoVal;

/* Compile-time size guarantee: DadoVal == 8 bytes (fits in a single x64/ARM64 register) */
typedef char dado_static_assert_val_size[(sizeof(DadoVal) == 8) ? 1 : -1];

#define DADO_CANON_NAN        0x7FF8000000000000ULL
#define DADO_TAG_BASE         0xFFF8000000000000ULL
#define DADO_TAG_MASK         0xFFFF000000000000ULL
#define DADO_PAYLOAD_MASK     0x0000FFFFFFFFFFFFULL
#define DADO_PTR_MASK_ALIGNED 0x0000FFFFFFFFFFF8ULL
#define DADO_OTHER_MASK       0xFFFF000000000007ULL

#define DADO_VAL_NONE         0xFFF8000000000000ULL
#define DADO_VAL_FALSE        0xFFF8000000000002ULL
#define DADO_VAL_TRUE         0xFFF8000000000003ULL

#define DADO_TAG_SINT         0xFFF9000000000000ULL
#define DADO_TAG_ISTR         0xFFFA000000000000ULL
#define DADO_RC_MIN           0xFFFB000000000000ULL
#define DADO_TAG_HSTR         0xFFFB000000000000ULL
#define DADO_TAG_LIST         0xFFFC000000000000ULL
#define DADO_TAG_REC          0xFFFD000000000000ULL
#define DADO_TAG_ERR          0xFFFE000000000000ULL
#define DADO_TAG_OTHER        0xFFFF000000000000ULL

#define DADO_SUB_PATH         0ULL
#define DADO_SUB_VARIANT      1ULL
#define DADO_SUB_OK           2ULL
#define DADO_SUB_CLOSURE      3ULL
#define DADO_SUB_BIGINT       4ULL
#define DADO_SUB_BYTES        5ULL
#define DADO_SUB_HANDLE       6ULL
#define DADO_SUB_CONT         7ULL

#define DADO_SINT_MIN         (-140737488355328LL)
#define DADO_SINT_MAX         ( 140737488355327LL)

struct DadoIntBox {
    uint32_t rc;
    int64_t val;
};

struct DadoStr {
    uint32_t rc;      /* UINT32_MAX => static immortal string */
    uint32_t len;     /* UTF-8 byte length */
    uint32_t cap;     /* usable byte capacity excluding NUL (0 for static/immortal) */
    uint32_t hash;    /* FNV-1a 32-bit hash (0 => lazily uncomputed; non-zero once computed) */
    uint8_t is_ascii; /* 0 = non-ascii, 1 = ascii, 2 = lazily unknown */
    const char* data; /* NUL-terminated UTF-8 payload (inline trailing bytes, adopted heap buf, or static literal) */
};

struct DadoBytesBuf {
    uint32_t rc;      /* UINT32_MAX => static immortal empty buffer */
    uint32_t _pad;
    size_t len;
    size_t cap;
    uint8_t* data;
};

struct DadoBytes {
    uint32_t rc;
    uint32_t _pad;
    DadoBytesBuf* buf;
    size_t offset;
    size_t len;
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

#define DADO_REC_INLINE_CAP 8u
#define DADO_REC_HASH_THRESHOLD 8u

struct DadoRec {
    uint32_t rc;
    uint32_t len;
    uint32_t cap;
    uint32_t bucket_cap; /* 0 when len <= 8 (linear scan); power of 2 when > 8 */
    DadoRecEntry* entries;
    int32_t* buckets;    /* -1 = empty; >= 0 = index into entries */
    DadoRecEntry inline_entries[DADO_REC_INLINE_CAP];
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

#ifndef DADO_HANDLE_DESTRUCTOR_DEFINED
#define DADO_HANDLE_DESTRUCTOR_DEFINED 1
typedef void (*DadoHandleDestructor)(void* ptr);
#endif

struct DadoHandle {
    uint32_t rc;
    uint32_t closed;
    uint64_t id;
    void* ptr;
    char* tag;
    DadoHandleDestructor dtor;
};

typedef DadoVal (*DadoHandleBodyFn)(void* env);
typedef DadoVal (*DadoHandleClauseFn)(void* env, int op_idx, int argc, const DadoVal* argv, DadoVal resume_val);

typedef struct DadoEffOpSpec {
    const char* eff_canon;
    const char* op_name;
} DadoEffOpSpec;

struct DadoEffHandler {
    uint32_t rc;
    uint32_t live;
    uint64_t id;
    DadoHandleClauseFn clause_fn;
    void* clause_env;
    const DadoEffOpSpec* ops;
    int op_count;
    int _pad;
    DadoFiber* owner_fiber;
};

struct DadoCont {
    uint32_t rc;
    uint32_t used;
    uint64_t handler_id;
    DadoFiber* fiber;
    DadoEffHandler* handler;
    uint32_t owns_fiber;
    uint32_t _pad;
};

/* Compile-time pool-class size bounds & 8-byte alignment guarantees (NaN-Boxing low-3-bit subtag safety) */
#define DADO_STATIC_ASSERT(name, cond) typedef char dado_static_assert_##name[(cond) ? 1 : -1]
#define DADO_ASSERT_ALIGN8(name, T) \
    typedef struct { char _c; T _v; } dado_align_probe_##name; \
    DADO_STATIC_ASSERT(align8_##name, offsetof(dado_align_probe_##name, _v) >= 8u && (offsetof(dado_align_probe_##name, _v) % 8u) == 0u)

DADO_STATIC_ASSERT(pool_slab_align8, (sizeof(DadoPoolSlab) % 8u) == 0u);
DADO_STATIC_ASSERT(rec_size,         sizeof(DadoRec)     <= 160u && (sizeof(DadoRec)     % 8u) == 0u);
DADO_STATIC_ASSERT(str_size,         sizeof(DadoStr)      <=  32u && (sizeof(DadoStr)      % 8u) == 0u);
DADO_STATIC_ASSERT(bytesbuf_size,    sizeof(DadoBytesBuf) <=  32u && (sizeof(DadoBytesBuf) % 8u) == 0u);
DADO_STATIC_ASSERT(bytes_size,       sizeof(DadoBytes)    <=  32u && (sizeof(DadoBytes)    % 8u) == 0u);
DADO_STATIC_ASSERT(list_size,        sizeof(DadoList)     <=  32u && (sizeof(DadoList)     % 8u) == 0u);
DADO_STATIC_ASSERT(intbox_size,      sizeof(DadoIntBox)   <=  32u && (sizeof(DadoIntBox)   % 8u) == 0u);
DADO_STATIC_ASSERT(var_size,         sizeof(DadoVar)      <=  32u && (sizeof(DadoVar)      % 8u) == 0u);
DADO_STATIC_ASSERT(box_size,         sizeof(DadoBox)      <=  32u && (sizeof(DadoBox)      % 8u) == 0u);
DADO_STATIC_ASSERT(err_size,         sizeof(DadoErr)      <=  64u && (sizeof(DadoErr)      % 8u) == 0u);
DADO_STATIC_ASSERT(closure_size,     sizeof(DadoClosure)  <=  32u && (sizeof(DadoClosure)  % 8u) == 0u);
DADO_STATIC_ASSERT(handle_size,      sizeof(DadoHandle)   <=  64u && (sizeof(DadoHandle)   % 8u) == 0u);
DADO_STATIC_ASSERT(effhandler_size,  sizeof(DadoEffHandler) <= 64u && (sizeof(DadoEffHandler) % 8u) == 0u);
DADO_STATIC_ASSERT(cont_size,        sizeof(DadoCont)     <=  64u && (sizeof(DadoCont)     % 8u) == 0u);
DADO_ASSERT_ALIGN8(pool_slab, DadoPoolSlab);
DADO_ASSERT_ALIGN8(rec,       DadoRec);
DADO_ASSERT_ALIGN8(str,       DadoStr);
DADO_ASSERT_ALIGN8(bytesbuf,  DadoBytesBuf);
DADO_ASSERT_ALIGN8(bytes,     DadoBytes);
DADO_ASSERT_ALIGN8(list,      DadoList);
DADO_ASSERT_ALIGN8(intbox,    DadoIntBox);
DADO_ASSERT_ALIGN8(var,       DadoVar);
DADO_ASSERT_ALIGN8(box,       DadoBox);
DADO_ASSERT_ALIGN8(err,       DadoErr);
DADO_ASSERT_ALIGN8(closure,   DadoClosure);
DADO_ASSERT_ALIGN8(handle,    DadoHandle);
DADO_ASSERT_ALIGN8(effhandler, DadoEffHandler);
DADO_ASSERT_ALIGN8(cont,      DadoCont);

/* Inline type predicates and payload extractors */
static inline bool dado_is_float(DadoVal v)   { return v < DADO_TAG_BASE; }
static inline bool dado_is_none(DadoVal v)    { return v == DADO_VAL_NONE; }
static inline bool dado_is_bool(DadoVal v)    { return (v & ~1ULL) == DADO_VAL_FALSE; }
static inline bool dado_is_sint(DadoVal v)    { return (v & DADO_TAG_MASK) == DADO_TAG_SINT; }
static inline bool dado_is_bigint(DadoVal v)  { return (v & DADO_OTHER_MASK) == (DADO_TAG_OTHER | DADO_SUB_BIGINT); }
static inline bool dado_is_int(DadoVal v)     { return dado_is_sint(v) || dado_is_bigint(v); }
static inline bool dado_is_istr(DadoVal v)    { return (v & DADO_TAG_MASK) == DADO_TAG_ISTR; }
static inline bool dado_is_hstr(DadoVal v)    { return (v & DADO_TAG_MASK) == DADO_TAG_HSTR; }
static inline bool dado_is_str(DadoVal v)     { return (v & 0xFFFE000000000000ULL) == DADO_TAG_ISTR; }
static inline bool dado_is_bytes(DadoVal v)   { return (v & DADO_OTHER_MASK) == (DADO_TAG_OTHER | DADO_SUB_BYTES); }
static inline bool dado_is_path(DadoVal v)    { return (v & DADO_OTHER_MASK) == (DADO_TAG_OTHER | DADO_SUB_PATH); }
static inline bool dado_is_strlike_v(DadoVal v) { return dado_is_str(v) || dado_is_path(v); }
static inline bool dado_is_list(DadoVal v)    { return (v & DADO_TAG_MASK) == DADO_TAG_LIST; }
static inline bool dado_is_rec(DadoVal v)     { return (v & DADO_TAG_MASK) == DADO_TAG_REC; }
static inline bool dado_is_err(DadoVal v)     { return (v & DADO_TAG_MASK) == DADO_TAG_ERR; }
static inline bool dado_is_variant(DadoVal v) { return (v & DADO_OTHER_MASK) == (DADO_TAG_OTHER | DADO_SUB_VARIANT); }
static inline bool dado_is_ok(DadoVal v)      { return (v & DADO_OTHER_MASK) == (DADO_TAG_OTHER | DADO_SUB_OK); }
static inline bool dado_is_closure(DadoVal v) { return (v & DADO_OTHER_MASK) == (DADO_TAG_OTHER | DADO_SUB_CLOSURE); }
static inline bool dado_is_handle(DadoVal v)  { return (v & DADO_OTHER_MASK) == (DADO_TAG_OTHER | DADO_SUB_HANDLE); }
static inline bool dado_is_cont(DadoVal v)    { return (v & DADO_OTHER_MASK) == (DADO_TAG_OTHER | DADO_SUB_CONT); }

static inline bool dado_as_bool(DadoVal v) { return (v & 1ULL) != 0ULL; }

static inline int64_t dado_as_sint(DadoVal v) {
    uint64_t raw = v & DADO_PAYLOAD_MASK;
    return (int64_t)((raw ^ (1ULL << 47)) - (1ULL << 47));
}

static inline int64_t dado_as_int(DadoVal v) {
    if (dado_is_sint(v)) return dado_as_sint(v);
    return ((const DadoIntBox*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED))->val;
}

static inline double dado_as_float(DadoVal v) {
    double f = 0.0;
    memcpy(&f, &v, sizeof(f));
    return f;
}

static inline DadoStr* dado_as_str(DadoVal v)         { return (DadoStr*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED); }
static inline DadoBytes* dado_as_bytes(DadoVal v)     { return (DadoBytes*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED); }
static inline DadoList* dado_as_list(DadoVal v)       { return (DadoList*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED); }
static inline DadoRec* dado_as_rec(DadoVal v)         { return (DadoRec*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED); }
static inline DadoVar* dado_as_var(DadoVal v)         { return (DadoVar*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED); }
static inline DadoBox* dado_as_ok(DadoVal v)          { return (DadoBox*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED); }
static inline DadoErr* dado_as_err(DadoVal v)         { return (DadoErr*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED); }
static inline DadoClosure* dado_as_closure(DadoVal v) { return (DadoClosure*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED); }
static inline DadoHandle* dado_as_handle(DadoVal v)   { return (DadoHandle*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED); }
static inline DadoCont* dado_as_cont(DadoVal v)       { return (DadoCont*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED); }

static inline DadoTag dado_tag(DadoVal v) {
    if (v < DADO_TAG_BASE) return DADO_FLOAT;
    switch (v >> 48) {
        case 0xFFF8u: return (v == DADO_VAL_NONE) ? DADO_NONE : DADO_BOOL;
        case 0xFFF9u: return DADO_INT;
        case 0xFFFAu:
        case 0xFFFBu: return DADO_STR;
        case 0xFFFCu: return DADO_LIST;
        case 0xFFFDu: return DADO_REC;
        case 0xFFFEu: return DADO_ERR;
        default:
            switch (v & 7u) {
                case DADO_SUB_PATH:    return DADO_PATH;
                case DADO_SUB_VARIANT: return DADO_VARIANT;
                case DADO_SUB_OK:      return DADO_OK;
                case DADO_SUB_CLOSURE: return DADO_CLOSURE;
                case DADO_SUB_BIGINT:  return DADO_INT;
                case DADO_SUB_BYTES:   return DADO_BYTES;
                case DADO_SUB_HANDLE:  return DADO_HANDLE;
                case DADO_SUB_CONT:    return DADO_CONT;
                default:               return DADO_NONE;
            }
    }
}

/* Static immortal empty string, 128 ASCII single-char strings, and compile-time string pool */
static DadoStr dado_str_empty_obj = {
    UINT32_MAX, 0u, 0u, 2166136261u, 1u, ""
};

static char dado_str_ascii_chars[128][2];
static DadoStr dado_str_ascii_table[128];
static bool dado_str_ascii_inited = false;

static void dado_str_init_ascii_table(void) {
    if (dado_str_ascii_inited) return;
    for (uint32_t c = 0; c < 128; c++) {
        uint32_t h = (2166136261u ^ c) * 16777619u;
        if (h == 0u) h = 1u;
        dado_str_ascii_chars[c][0] = (char)c;
        dado_str_ascii_chars[c][1] = '\0';
        dado_str_ascii_table[c].rc = UINT32_MAX;
        dado_str_ascii_table[c].len = 1u;
        dado_str_ascii_table[c].cap = 0u;
        dado_str_ascii_table[c].hash = h;
        dado_str_ascii_table[c].is_ascii = 1u;
        dado_str_ascii_table[c].data = dado_str_ascii_chars[c];
    }
    dado_str_ascii_inited = true;
}

static inline DadoStr* dado_str_empty(void) {
    return &dado_str_empty_obj;
}

static inline DadoStr* dado_str_ascii_char(uint8_t b) {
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
    if (h == 0u) h = 1u;
    if (out_ascii) *out_ascii = asc;
    return h;
}

static uint32_t dado_str_compute_hash(const DadoStr* s_const) {
    DadoStr* s = (DadoStr*)s_const;
    uint8_t asc = 1u;
    uint32_t h = dado_fnv1a(s->data, (size_t)s->len, &asc);
    s->hash = h;
    if (s->is_ascii == 2u) s->is_ascii = asc;
    return h;
}

static inline uint32_t dado_str_hash(const DadoStr* s) {
    if (s->hash != 0u) return s->hash;
    return dado_str_compute_hash(s);
}

static bool dado_str_compute_ascii(const DadoStr* s_const) {
    DadoStr* s = (DadoStr*)s_const;
    const unsigned char* p = (const unsigned char*)s->data;
    uint32_t len = s->len;
    uint8_t asc = 1u;
    for (uint32_t i = 0; i < len; i++) {
        if (p[i] >= 0x80u) { asc = 0u; break; }
    }
    s->is_ascii = asc;
    return asc != 0u;
}

static inline bool dado_str_is_ascii(const DadoStr* s) {
    if (s->is_ascii != 2u) return s->is_ascii != 0u;
    return dado_str_compute_ascii(s);
}

static void dado_rt_init_str_pool(DadoStr* pool, size_t count) {
    dado_str_init_ascii_table();
    for (size_t i = 0; i < count; i++) {
        pool[i].rc = UINT32_MAX;
        pool[i].cap = 0u;
        pool[i].hash = dado_fnv1a(pool[i].data, (size_t)pool[i].len, &pool[i].is_ascii);
    }
}

static DadoStr* dado_str_new_len(const char* s, size_t len) {
    if (len == 0) return dado_str_empty();
    if (len == 1 && (unsigned char)s[0] < 128u) {
        return dado_str_ascii_char((uint8_t)s[0]);
    }
    if (len > (size_t)(UINT32_MAX - 1u)) dado_oom_abort();
    size_t raw_sz = dado_checked_add_sz(sizeof(DadoStr), dado_checked_add_sz(len, 1));
    size_t alloc_sz = dado_pool_round_size(raw_sz);
    DadoStr* ds = (DadoStr*)dado_pool_alloc(alloc_sz);
    char* buf = (char*)(ds + 1);
    ds->rc = 1u;
    ds->len = (uint32_t)len;
    size_t cap = alloc_sz - sizeof(DadoStr) - 1u;
    ds->cap = (cap > (size_t)(UINT32_MAX - 1u)) ? (UINT32_MAX - 1u) : (uint32_t)cap;
    ds->hash = 0u;      /* lazy FNV-1a */
    ds->is_ascii = 2u;  /* lazy ASCII check */
    dado_safe_memcpy(buf, s, len);
    buf[len] = '\0';
    ds->data = buf;
    return ds;
}

static DadoStr* dado_str_new(const char* s) {
    if (!s || !s[0]) return dado_str_empty();
    return dado_str_new_len(s, strlen(s));
}

/* Adopt a DadoBuf's heap allocation directly as a DadoStr (zero-copy for large outputs!) */
static DadoStr* dado_str_from_buf(DadoBuf* b) {
    if (!b->data || b->len == 0) {
        dado_buf_free(b);
        return dado_str_empty();
    }
    if (b->len == 1 && (unsigned char)b->data[0] < 128u) {
        uint8_t c = (uint8_t)b->data[0];
        dado_buf_free(b);
        return dado_str_ascii_char(c);
    }
    if (b->len <= 128u) {
        DadoStr* ds = dado_str_new_len(b->data, b->len);
        dado_buf_free(b);
        return ds;
    }
    if (b->len > (size_t)(UINT32_MAX - 1u)) dado_oom_abort();
    DadoStr* ds = (DadoStr*)dado_pool_alloc(sizeof(DadoStr));
    ds->rc = 1u;
    ds->len = (uint32_t)b->len;
    size_t cap = (b->cap > 0) ? (b->cap - 1u) : b->len;
    ds->cap = (cap > (size_t)(UINT32_MAX - 1u)) ? (UINT32_MAX - 1u) : (uint32_t)cap;
    ds->hash = 0u;
    ds->is_ascii = 2u;
    ds->data = b->data;
    b->data = NULL;
    b->len = 0;
    b->cap = 0;
    return ds;
}

static void dado_str_free_obj(DadoStr* s) {
    dado_utf8_slice_cache_invalidate(s);
    if (s->data != (const char*)(s + 1)) {
        dado_free((void*)s->data);
        dado_pool_free(s, sizeof(DadoStr));
    } else {
        dado_pool_free(s, sizeof(DadoStr) + (size_t)s->cap + 1u);
    }
}

static inline DadoStr* dado_str_retain(DadoStr* s) {
    if (s && s->rc != UINT32_MAX) s->rc++;
    return s;
}

static inline void dado_str_release(DadoStr* s) {
    if (!s || s->rc == UINT32_MAX) return;
    if (--s->rc == 0u) dado_str_free_obj(s);
}

static inline bool dado_str_eq(const DadoStr* a, const DadoStr* b) {
    if (a == b) return true;
    if (a->len != b->len) return false;
    if (a->hash != 0u && b->hash != 0u && a->hash != b->hash) return false;
    return dado_safe_memcmp(a->data, b->data, a->len) == 0;
}

static inline bool dado_str_eq_cstr(const DadoStr* a, const char* b, size_t blen) {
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
    if (dado_str_is_ascii(s)) return (size_t)s->len;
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

/* Forward declarations for recursive retain/release and exact live closure tracking */
static inline DadoVal dado_retain(DadoVal v);
static void dado_destroy_heap(DadoVal v);
static inline void dado_release(DadoVal v);
static void dado_cont_destroy(DadoCont* cont);
static DadoVal dado_cont_resume(DadoCont* cont, int argc, const DadoVal* argv);
static uint32_t dado_rt_live_closures = 0u;
static uint32_t dado_rt_live_handles = 0u;
static uint32_t dado_rt_live_conts = 0u;
static uint64_t dado_next_handle_id = 1ULL;

static inline DadoVal dado_none(void) {
    return DADO_VAL_NONE;
}

static inline DadoVal dado_bool(bool b) {
    return DADO_VAL_FALSE | (uint64_t)(b ? 1u : 0u);
}

static inline DadoVal dado_sint(int64_t i) {
    return DADO_TAG_SINT | ((uint64_t)i & DADO_PAYLOAD_MASK);
}

static DadoVal dado_int_box(int64_t i) {
    DadoIntBox* b = (DadoIntBox*)dado_pool_alloc(sizeof(DadoIntBox));
    b->rc = 1u;
    b->val = i;
    return DADO_TAG_OTHER | (uint64_t)(uintptr_t)b | DADO_SUB_BIGINT;
}

static inline DadoVal dado_int(int64_t i) {
    if (i >= DADO_SINT_MIN && i <= DADO_SINT_MAX) {
        return DADO_TAG_SINT | ((uint64_t)i & DADO_PAYLOAD_MASK);
    }
    return dado_int_box(i);
}

static inline DadoVal dado_float(double f) {
    uint64_t u = 0;
    memcpy(&u, &f, sizeof(u));
    if ((u & 0x7FF0000000000000ULL) == 0x7FF0000000000000ULL &&
        (u & 0x000FFFFFFFFFFFFFULL) != 0ULL) {
        return DADO_CANON_NAN;
    }
    return u;
}

static inline DadoVal dado_val_from_str(DadoStr* ds) {
    return (ds->rc == UINT32_MAX ? DADO_TAG_ISTR : DADO_TAG_HSTR) | (uint64_t)(uintptr_t)ds;
}

static inline DadoVal dado_val_from_path_str(DadoStr* ds) {
    return DADO_TAG_OTHER | (uint64_t)(uintptr_t)ds | DADO_SUB_PATH;
}

static inline DadoVal dado_val_str_static(DadoStr* ds) {
    return DADO_TAG_ISTR | (uint64_t)(uintptr_t)ds;
}

static inline DadoVal dado_val_as_str_tag(DadoVal v) {
    DadoStr* ds = dado_as_str(v);
    return dado_val_from_str(ds);
}

static inline DadoVal dado_val_as_path_tag(DadoVal v) {
    return DADO_TAG_OTHER | (v & DADO_PTR_MASK_ALIGNED) | DADO_SUB_PATH;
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

/* Zero-copy sliceable byte buffer & view constructors (32B slab-pooled) */
static DadoBytesBuf dado_bytes_empty_buf_obj = { UINT32_MAX, 0u, 0u, 0u, NULL };

static inline DadoBytesBuf* dado_bytes_buf_retain(DadoBytesBuf* b) {
    if (b && b->rc != UINT32_MAX) b->rc++;
    return b;
}

static inline void dado_bytes_buf_release(DadoBytesBuf* b) {
    if (!b || b->rc == UINT32_MAX) return;
    if (--b->rc == 0u) {
        if (b->data) dado_free(b->data);
        dado_pool_free(b, sizeof(DadoBytesBuf));
    }
}

static DadoBytesBuf* dado_bytes_buf_new_cap(size_t cap) {
    if (cap == 0u) return &dado_bytes_empty_buf_obj;
    DadoBytesBuf* b = (DadoBytesBuf*)dado_pool_alloc(sizeof(DadoBytesBuf));
    b->rc = 1u;
    b->_pad = 0u;
    b->len = 0u;
    b->cap = cap;
    b->data = (uint8_t*)dado_malloc(cap);
    return b;
}

static DadoBytesBuf* dado_bytes_buf_adopt(uint8_t* data, size_t len, size_t cap) {
    if (!data || cap == 0u) {
        if (data) dado_free(data);
        return &dado_bytes_empty_buf_obj;
    }
    DadoBytesBuf* b = (DadoBytesBuf*)dado_pool_alloc(sizeof(DadoBytesBuf));
    b->rc = 1u;
    b->_pad = 0u;
    b->len = len;
    b->cap = cap;
    b->data = data;
    return b;
}

static DadoVal dado_val_bytes_from_buf(DadoBytesBuf* buf, size_t offset, size_t len) {
    DadoBytes* bv = (DadoBytes*)dado_pool_alloc(sizeof(DadoBytes));
    bv->rc = 1u;
    bv->_pad = 0u;
    bv->buf = buf;
    bv->offset = offset;
    bv->len = len;
    return DADO_TAG_OTHER | (uint64_t)(uintptr_t)bv | DADO_SUB_BYTES;
}

static DadoVal dado_val_bytes_empty(void) {
    return dado_val_bytes_from_buf(&dado_bytes_empty_buf_obj, 0u, 0u);
}

static DadoVal dado_val_bytes_copy(const uint8_t* data, size_t len) {
    if (len == 0u) return dado_val_bytes_empty();
    DadoBytesBuf* b = dado_bytes_buf_new_cap(len);
    memcpy(b->data, data, len);
    b->len = len;
    return dado_val_bytes_from_buf(b, 0u, len);
}

static DadoVal dado_val_list(uint32_t cap) {
    DadoList* l = (DadoList*)dado_pool_alloc(sizeof(DadoList));
    l->rc = 1u;
    l->len = 0u;
    l->cap = cap;
    l->items = cap > 0 ? (DadoVal*)dado_pool_alloc(dado_checked_mul_sz((size_t)cap, sizeof(DadoVal))) : NULL;
    return DADO_TAG_LIST | (uint64_t)(uintptr_t)l;
}

static DadoVal dado_val_rec_cap(uint32_t cap) {
    DadoRec* r = (DadoRec*)dado_pool_alloc(sizeof(DadoRec));
    r->rc = 1u;
    r->len = 0u;
    r->bucket_cap = 0u;
    r->buckets = NULL;
    if (cap <= DADO_REC_INLINE_CAP) {
        r->cap = DADO_REC_INLINE_CAP;
        r->entries = r->inline_entries;
    } else {
        r->cap = cap;
        r->entries = (DadoRecEntry*)dado_pool_alloc(dado_checked_mul_sz((size_t)cap, sizeof(DadoRecEntry)));
    }
    return DADO_TAG_REC | (uint64_t)(uintptr_t)r;
}

static inline DadoVal dado_val_rec(void) {
    return dado_val_rec_cap(0u);
}

static DadoVal dado_val_variant_str(DadoStr* tag, bool has_payload, DadoVal payload) {
    DadoVar* vd = (DadoVar*)dado_pool_alloc(sizeof(DadoVar));
    vd->rc = 1u;
    vd->tag = dado_str_retain(tag);
    vd->has_payload = has_payload ? 1u : 0u;
    vd->payload = has_payload ? payload : DADO_VAL_NONE;
    return DADO_TAG_OTHER | (uint64_t)(uintptr_t)vd | DADO_SUB_VARIANT;
}

static DadoVal dado_val_variant(const char* tag, bool has_payload, DadoVal payload) {
    DadoVar* vd = (DadoVar*)dado_pool_alloc(sizeof(DadoVar));
    vd->rc = 1u;
    vd->tag = dado_str_new(tag);
    vd->has_payload = has_payload ? 1u : 0u;
    vd->payload = has_payload ? payload : DADO_VAL_NONE;
    return DADO_TAG_OTHER | (uint64_t)(uintptr_t)vd | DADO_SUB_VARIANT;
}

static DadoVal dado_val_ok(DadoVal inner) {
    DadoBox* b = (DadoBox*)dado_pool_alloc(sizeof(DadoBox));
    b->rc = 1u;
    b->val = inner;
    return DADO_TAG_OTHER | (uint64_t)(uintptr_t)b | DADO_SUB_OK;
}

static bool dado_is_hard_fault_code(const char* code) {
    if (!code) return false;
    return (strncmp(code, "VM", 2) == 0) ||
           (strncmp(code, "DIV", 3) == 0) ||
           (strncmp(code, "OVF", 3) == 0) ||
           (strncmp(code, "ISO", 3) == 0) ||
           (strncmp(code, "CAP", 3) == 0) ||
           (strncmp(code, "EXT", 3) == 0) ||
           (strncmp(code, "EFF", 3) == 0) ||
           (strcmp(code, "__DADO_EFF_ABORT__") == 0) ||
           (strncmp(code, "SELFHOST_", 9) == 0);
}

static DadoVal dado_val_err_full(const char* code, const char* msg, DadoVal detail, bool is_hard) {
    DadoErr* e = (DadoErr*)dado_pool_alloc(sizeof(DadoErr));
    e->rc = 1u;
    e->code = dado_str_new(code ? code : "err");
    e->msg = dado_str_new(msg ? msg : "");
    e->detail = detail;
    e->is_hard = (is_hard || dado_is_hard_fault_code(e->code->data)) ? 1u : 0u;
    return DADO_TAG_ERR | (uint64_t)(uintptr_t)e;
}

static DadoVal dado_val_err(const char* code, DadoVal detail) {
    const char* msg = "";
    if (dado_is_strlike_v(detail)) {
        msg = dado_as_str(detail)->data;
    }
    return dado_val_err_full(code, msg, detail, dado_is_hard_fault_code(code));
}

static DadoVal dado_val_err_msg(const char* code, const char* msg) {
    DadoStr* ms = dado_str_new(msg ? msg : "");
    DadoVal detail = dado_val_from_str(dado_str_retain(ms));
    DadoErr* e = (DadoErr*)dado_pool_alloc(sizeof(DadoErr));
    e->rc = 1u;
    e->code = dado_str_new(code ? code : "err");
    e->msg = ms;
    e->detail = detail;
    e->is_hard = dado_is_hard_fault_code(e->code->data) ? 1u : 0u;
    return DADO_TAG_ERR | (uint64_t)(uintptr_t)e;
}

static DadoVal dado_hard_err(const char* code, const char* msg) {
    DadoStr* ms = dado_str_new(msg ? msg : "");
    DadoVal detail = dado_val_from_str(dado_str_retain(ms));
    DadoErr* e = (DadoErr*)dado_pool_alloc(sizeof(DadoErr));
    e->rc = 1u;
    e->code = dado_str_new(code ? code : "VM001");
    e->msg = ms;
    e->detail = detail;
    e->is_hard = 1u;
    return DADO_TAG_ERR | (uint64_t)(uintptr_t)e;
}

static DadoVal dado_val_closure(DadoClosureFn fn, uint32_t env_len, const DadoVal* env_vals, bool has_try) {
    dado_rt_live_closures++;
    DadoClosure* cl = (DadoClosure*)dado_pool_alloc(sizeof(DadoClosure));
    cl->rc = 1u;
    cl->fn = fn;
    cl->env_len = env_len;
    cl->has_try = has_try ? 1u : 0u;
    if (env_len > 0) {
        cl->env = (DadoVal*)dado_pool_alloc(dado_checked_mul_sz((size_t)env_len, sizeof(DadoVal)));
        for (uint32_t i = 0; i < env_len; i++) {
            cl->env[i] = dado_retain(env_vals[i]);
        }
    } else {
        cl->env = NULL;
    }
    return DADO_TAG_OTHER | (uint64_t)(uintptr_t)cl | DADO_SUB_CLOSURE;
}

static DadoVal dado_val_handle(const char* tag, void* ptr, DadoHandleDestructor dtor) {
    const char* t = (tag && tag[0]) ? tag : "Handle";
    size_t tlen = strlen(t);
    char* tcopy = (char*)dado_malloc(tlen + 1u);
    memcpy(tcopy, t, tlen + 1u);
    DadoHandle* h = (DadoHandle*)dado_pool_alloc(sizeof(DadoHandle));
    h->rc = 1u;
    h->closed = 0u;
    h->id = dado_next_handle_id++;
    h->ptr = ptr;
    h->tag = tcopy;
    h->dtor = dtor;
    dado_rt_live_handles++;
    return DADO_TAG_OTHER | (uint64_t)(uintptr_t)h | DADO_SUB_HANDLE;
}

static bool dado_handle_close(DadoVal v, const char* expected_tag) {
    if (!dado_is_handle(v)) return false;
    DadoHandle* h = dado_as_handle(v);
    if (expected_tag && strcmp(h->tag, expected_tag) != 0) return false;
    if (h->closed) return false;
    /* Mark closed BEFORE calling dtor to prevent re-entrant double-free */
    h->closed = 1u;
    if (h->dtor) {
        void* p = h->ptr;
        h->ptr = NULL;
        h->dtor(p);
    }
    return true;
}

/* Ultra-lean single-threaded Perceus RC primitives (2-4 instructions on fast path!) */
static inline DadoVal dado_retain(DadoVal v) {
    if (v >= DADO_RC_MIN) {
        uint32_t* rcp = (uint32_t*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED);
        if (*rcp != UINT32_MAX) (*rcp)++;
    }
    return v;
}

static inline void dado_rec_free_shell(DadoRec* r) {
    if (r->entries != r->inline_entries) {
        dado_pool_free(r->entries, (size_t)r->cap * sizeof(DadoRecEntry));
    }
    dado_free(r->buckets);
    dado_pool_free(r, sizeof(DadoRec));
}

static void dado_destroy_heap(DadoVal v) {
    switch (v >> 48) {
        case 0xFFFBu: /* Heap DadoStr */
            dado_str_free_obj(dado_as_str(v));
            break;
        case 0xFFFCu: { /* DadoList */
            DadoList* l = dado_as_list(v);
            for (uint32_t i = 0; i < l->len; i++) {
                dado_release(l->items[i]);
            }
            if (l->items) dado_pool_free(l->items, (size_t)l->cap * sizeof(DadoVal));
            dado_pool_free(l, sizeof(DadoList));
            break;
        }
        case 0xFFFDu: { /* DadoRec */
            DadoRec* r = dado_as_rec(v);
            for (uint32_t i = 0; i < r->len; i++) {
                dado_str_release(r->entries[i].key);
                dado_release(r->entries[i].val);
            }
            dado_rec_free_shell(r);
            break;
        }
        case 0xFFFEu: { /* DadoErr */
            DadoErr* e = dado_as_err(v);
            dado_str_release(e->code);
            dado_str_release(e->msg);
            dado_release(e->detail);
            dado_pool_free(e, sizeof(DadoErr));
            break;
        }
        default: { /* 0xFFFF: subtagged other heap objects */
            switch (v & 7u) {
                case DADO_SUB_PATH:
                    dado_str_free_obj(dado_as_str(v));
                    break;
                case DADO_SUB_VARIANT: {
                    DadoVar* vd = dado_as_var(v);
                    dado_str_release(vd->tag);
                    if (vd->has_payload) dado_release(vd->payload);
                    dado_pool_free(vd, sizeof(DadoVar));
                    break;
                }
                case DADO_SUB_OK: {
                    DadoBox* b = dado_as_ok(v);
                    dado_release(b->val);
                    dado_pool_free(b, sizeof(DadoBox));
                    break;
                }
                case DADO_SUB_CLOSURE: {
                    DadoClosure* cl = dado_as_closure(v);
                    if (dado_rt_live_closures > 0u) dado_rt_live_closures--;
                    for (uint32_t i = 0; i < cl->env_len; i++) {
                        dado_release(cl->env[i]);
                    }
                    if (cl->env) dado_pool_free(cl->env, (size_t)cl->env_len * sizeof(DadoVal));
                    dado_pool_free(cl, sizeof(DadoClosure));
                    break;
                }
                case DADO_SUB_BIGINT: {
                    DadoIntBox* ib = (DadoIntBox*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED);
                    dado_pool_free(ib, sizeof(DadoIntBox));
                    break;
                }
                case DADO_SUB_BYTES: {
                    DadoBytes* bv = dado_as_bytes(v);
                    dado_bytes_buf_release(bv->buf);
                    dado_pool_free(bv, sizeof(DadoBytes));
                    break;
                }
                case DADO_SUB_HANDLE: {
                    DadoHandle* h = dado_as_handle(v);
                    if (dado_rt_live_handles > 0u) dado_rt_live_handles--;
                    if (!h->closed) {
                        /* Mark closed BEFORE invoking dtor to guard against re-entrant double-free */
                        h->closed = 1u;
                        if (h->dtor) {
                            void* p = h->ptr;
                            h->ptr = NULL;
                            h->dtor(p);
                        }
                    }
                    dado_free(h->tag);
                    dado_pool_free(h, sizeof(DadoHandle));
                    break;
                }
                case DADO_SUB_CONT: {
                    DadoCont* ct = dado_as_cont(v);
                    if (dado_rt_live_conts > 0u) dado_rt_live_conts--;
                    dado_cont_destroy(ct);
                    break;
                }
                default:
                    break;
            }
            break;
        }
    }
}

static inline void dado_release(DadoVal v) {
    if (v >= DADO_RC_MIN) {
        uint32_t* rcp = (uint32_t*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED);
        if (*rcp != UINT32_MAX && --(*rcp) == 0u) {
            dado_destroy_heap(v);
        }
    }
}

static inline DadoVal dado_move(DadoVal* slot) {
    DadoVal v = *slot;
    *slot = DADO_VAL_NONE;
    return v;
}

static inline void dado_assign(DadoVal* slot, DadoVal new_val) {
    DadoVal old = *slot;
    *slot = new_val;
    dado_release(old);
}

typedef struct {
    DadoVal local[64];
    DadoVal* data;
    size_t len;
    size_t cap;
} DadoValWorkstack;

static inline void dado_ws_init(DadoValWorkstack* ws) {
    ws->data = ws->local;
    ws->len = 0u;
    ws->cap = 64u;
}

static inline void dado_ws_free(DadoValWorkstack* ws) {
    if (ws->data && ws->data != ws->local) {
        dado_free(ws->data);
    }
    ws->data = NULL;
    ws->len = 0u;
    ws->cap = 0u;
}

static inline void dado_ws_push(DadoValWorkstack* ws, DadoVal v) {
    if (v < DADO_RC_MIN) return;
    if (ws->len >= ws->cap) {
        size_t new_cap = dado_checked_mul_sz(ws->cap, 2u);
        size_t bytes = dado_checked_mul_sz(new_cap, sizeof(DadoVal));
        if (ws->data == ws->local) {
            DadoVal* heap = (DadoVal*)dado_malloc(bytes);
            memcpy(heap, ws->local, ws->len * sizeof(DadoVal));
            ws->data = heap;
        } else {
            ws->data = (DadoVal*)dado_realloc(ws->data, bytes);
        }
        ws->cap = new_cap;
    }
    ws->data[ws->len++] = v;
}

static bool dado_contains_closure_iter(DadoVal root) {
    if (root < DADO_RC_MIN) return false;
    DadoValWorkstack ws;
    dado_ws_init(&ws);
    dado_ws_push(&ws, root);
    bool found = false;
    while (ws.len > 0u) {
        DadoVal v = ws.data[--ws.len];
        if (dado_is_closure(v)) {
            found = true;
            break;
        }
        if (dado_is_list(v)) {
            const DadoList* l = dado_as_list(v);
            for (uint32_t i = 0u; i < l->len; i++) {
                dado_ws_push(&ws, l->items[i]);
            }
        } else if (dado_is_rec(v)) {
            const DadoRec* r = dado_as_rec(v);
            for (uint32_t i = 0u; i < r->len; i++) {
                dado_ws_push(&ws, r->entries[i].val);
            }
        } else if (dado_is_variant(v)) {
            const DadoVar* vd = dado_as_var(v);
            if (vd->has_payload != 0u) {
                dado_ws_push(&ws, vd->payload);
            }
        } else if (dado_is_ok(v)) {
            dado_ws_push(&ws, dado_as_ok(v)->val);
        } else if (dado_is_err(v)) {
            const DadoErr* e = dado_as_err(v);
            if (e) dado_ws_push(&ws, e->detail);
        }
    }
    dado_ws_free(&ws);
    return found;
}

static inline bool dado_contains_closure(const DadoVal* v) {
    if (!v || dado_rt_live_closures == 0u) return false;
    return dado_contains_closure_iter(*v);
}

static bool dado_contains_handle_iter(DadoVal root) {
    if (root < DADO_RC_MIN) return false;
    DadoValWorkstack ws;
    dado_ws_init(&ws);
    dado_ws_push(&ws, root);
    bool found = false;
    while (ws.len > 0u) {
        DadoVal v = ws.data[--ws.len];
        if (dado_is_handle(v)) {
            found = true;
            break;
        }
        if (dado_is_list(v)) {
            const DadoList* l = dado_as_list(v);
            for (uint32_t i = 0u; i < l->len; i++) {
                dado_ws_push(&ws, l->items[i]);
            }
        } else if (dado_is_rec(v)) {
            const DadoRec* r = dado_as_rec(v);
            for (uint32_t i = 0u; i < r->len; i++) {
                dado_ws_push(&ws, r->entries[i].val);
            }
        } else if (dado_is_variant(v)) {
            const DadoVar* vd = dado_as_var(v);
            if (vd->has_payload != 0u) {
                dado_ws_push(&ws, vd->payload);
            }
        } else if (dado_is_ok(v)) {
            dado_ws_push(&ws, dado_as_ok(v)->val);
        } else if (dado_is_err(v)) {
            const DadoErr* e = dado_as_err(v);
            if (e) dado_ws_push(&ws, e->detail);
        } else if (dado_is_closure(v)) {
            const DadoClosure* cl = dado_as_closure(v);
            if (cl && cl->env) {
                for (uint32_t i = 0u; i < cl->env_len; i++) {
                    dado_ws_push(&ws, cl->env[i]);
                }
            }
        }
    }
    dado_ws_free(&ws);
    return found;
}

static inline bool dado_contains_handle(DadoVal v) {
    if (dado_rt_live_handles == 0u) return false;
    return dado_contains_handle_iter(v);
}

static bool dado_contains_cont_iter(DadoVal root) {
    if (root < DADO_RC_MIN) return false;
    DadoValWorkstack ws;
    dado_ws_init(&ws);
    dado_ws_push(&ws, root);
    bool found = false;
    while (ws.len > 0u) {
        DadoVal v = ws.data[--ws.len];
        if (dado_is_cont(v)) {
            found = true;
            break;
        }
        if (dado_is_list(v)) {
            const DadoList* l = dado_as_list(v);
            for (uint32_t i = 0u; i < l->len; i++) {
                dado_ws_push(&ws, l->items[i]);
            }
        } else if (dado_is_rec(v)) {
            const DadoRec* r = dado_as_rec(v);
            for (uint32_t i = 0u; i < r->len; i++) {
                dado_ws_push(&ws, r->entries[i].val);
            }
        } else if (dado_is_variant(v)) {
            const DadoVar* vd = dado_as_var(v);
            if (vd->has_payload != 0u) {
                dado_ws_push(&ws, vd->payload);
            }
        } else if (dado_is_ok(v)) {
            dado_ws_push(&ws, dado_as_ok(v)->val);
        } else if (dado_is_err(v)) {
            const DadoErr* e = dado_as_err(v);
            if (e) dado_ws_push(&ws, e->detail);
        } else if (dado_is_closure(v)) {
            const DadoClosure* cl = dado_as_closure(v);
            if (cl && cl->env) {
                for (uint32_t i = 0u; i < cl->env_len; i++) {
                    dado_ws_push(&ws, cl->env[i]);
                }
            }
        }
    }
    dado_ws_free(&ws);
    return found;
}

static inline bool dado_contains_cont(DadoVal v) {
    if (dado_rt_live_conts == 0u) return false;
    return dado_contains_cont_iter(v);
}

static const char* dado_find_closed_handle_iter(DadoVal root) {
    if (root < DADO_RC_MIN) return NULL;
    DadoValWorkstack ws;
    dado_ws_init(&ws);
    dado_ws_push(&ws, root);
    const char* hit = NULL;
    while (ws.len > 0u) {
        DadoVal v = ws.data[--ws.len];
        if (dado_is_handle(v)) {
            const DadoHandle* h = dado_as_handle(v);
            if (h->closed) {
                hit = h->tag;
                break;
            }
            continue;
        }
        if (dado_is_list(v)) {
            const DadoList* l = dado_as_list(v);
            for (uint32_t i = 0u; i < l->len; i++) {
                dado_ws_push(&ws, l->items[i]);
            }
        } else if (dado_is_rec(v)) {
            const DadoRec* r = dado_as_rec(v);
            for (uint32_t i = 0u; i < r->len; i++) {
                dado_ws_push(&ws, r->entries[i].val);
            }
        } else if (dado_is_variant(v)) {
            const DadoVar* vd = dado_as_var(v);
            if (vd->has_payload != 0u) {
                dado_ws_push(&ws, vd->payload);
            }
        } else if (dado_is_ok(v)) {
            dado_ws_push(&ws, dado_as_ok(v)->val);
        } else if (dado_is_err(v)) {
            const DadoErr* e = dado_as_err(v);
            if (e) dado_ws_push(&ws, e->detail);
        } else if (dado_is_closure(v)) {
            const DadoClosure* cl = dado_as_closure(v);
            if (cl && cl->env) {
                for (uint32_t i = 0u; i < cl->env_len; i++) {
                    dado_ws_push(&ws, cl->env[i]);
                }
            }
        }
    }
    dado_ws_free(&ws);
    return hit;
}

static inline bool dado_contains_closed_handle(DadoVal v) {
    if (dado_rt_live_handles == 0u) return false;
    return dado_find_closed_handle_iter(v) != NULL;
}

static const char* dado_type_name(DadoTag tag) {
    switch (tag) {
        case DADO_NONE:    return "none";
        case DADO_BOOL:    return "bool";
        case DADO_INT:     return "int";
        case DADO_FLOAT:   return "float";
        case DADO_STR:     return "str";
        case DADO_BYTES:   return "bytes";
        case DADO_PATH:    return "path";
        case DADO_LIST:    return "list";
        case DADO_REC:     return "record";
        case DADO_VARIANT: return "variant";
        case DADO_OK:      return "ok";
        case DADO_ERR:     return "err";
        case DADO_CLOSURE: return "fn";
        case DADO_HANDLE:  return "handle";
        case DADO_CONT:    return "continuation";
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
static bool dado_prop_err_active = false;
static inline void dado_set_prop_err(bool v) { dado_prop_err_active = v; }
static inline bool dado_take_prop_err(void) {
    bool v = dado_prop_err_active;
    dado_prop_err_active = false;
    return v;
}
#ifndef DADO_EMBED_SELFHOST
static uint32_t dado_hof_depth = 0u;
static inline void dado_enter_isolation(void) { dado_hof_depth++; }
static inline void dado_leave_isolation(void) { if (dado_hof_depth > 0u) dado_hof_depth--; }
#else
static inline void dado_enter_isolation(void) {}
static inline void dado_leave_isolation(void) {}
#endif
#ifndef DADO_EMBED_SELFHOST
static size_t dado_rt_committed_ops = 0;
static struct {
    const char* name;
    size_t count;
} dado_rt_ops_table[7] = {
    {"fs.write", 0}, {"fs.write_bytes", 0}, {"fs.append", 0}, {"fs.mkdir", 0},
    {"fs.move", 0},  {"fs.del", 0},         {"exec.run", 0}
};

static void dado_rt_record_op(const char* op_name) {
    dado_rt_committed_ops++;
    for (size_t i = 0; i < 7; i++) {
        if (strcmp(dado_rt_ops_table[i].name, op_name) == 0) {
            dado_rt_ops_table[i].count++;
            return;
        }
    }
}
#endif

static void dado_rt_reset_guards(void) {
    dado_rt_depth = 0u;
    dado_rt_steps = 0ULL;
    dado_prop_err_active = false;
#ifndef DADO_EMBED_SELFHOST
    dado_hof_depth = 0u;
#endif
    dado_rt_live_closures = 0u;
    dado_rt_live_handles = 0u;
    dado_rt_live_conts = 0u;
    dado_next_handle_id = 1ULL;
#ifdef DADO_EMBED_SELFHOST
    dado_rt_max_steps = DADO_DEFAULT_MAX_STEPS;
    dado_rt_max_depth = DADO_DEFAULT_MAX_DEPTH;
#else
    dado_rt_committed_ops = 0;
    for (size_t i = 0; i < 7; i++) dado_rt_ops_table[i].count = 0;
#endif
}

static void dado_rt_init(void) {
    dado_str_init_ascii_table();
    dado_rt_reset_guards();
#ifdef DADO_EMBED_SELFHOST
    dado_rt_max_steps = DADO_DEFAULT_MAX_STEPS;
    dado_rt_max_depth = DADO_DEFAULT_MAX_DEPTH;
#else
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
#endif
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
static inline bool dado_is_hard_err(DadoVal v) {
    return dado_is_err(v) && dado_as_err(v)->is_hard != 0u;
}

static inline bool dado_is_soft_err(DadoVal v) {
    return dado_is_err(v) && dado_as_err(v)->is_hard == 0u;
}

static DadoVal dado_unwrap_ok(DadoVal v) {
    if (!dado_is_ok(v)) return v;
    DadoBox* b = dado_as_ok(v);
    if (b->rc == 1u) {
        DadoVal inner = b->val;
        dado_pool_free(b, sizeof(DadoBox));
        return inner;
    }
    DadoVal inner = dado_retain(b->val);
    b->rc--;
    return inner;
}

/* For `expr?`: unwraps ok(v) or propagates err (soft or hard) in *out_err */
static DadoVal dado_try(DadoVal v, DadoVal* out_err) {
    if (dado_is_err(v)) {
        *out_err = v;
        return DADO_VAL_NONE;
    }
    *out_err = DADO_VAL_NONE;
    return dado_unwrap_ok(v);
}

/* For `expr !? fallback`: NEVER swallows hard faults */
static DadoVal dado_or_else(DadoVal v, DadoVal fallback) {
    if (dado_is_err(v)) {
        if (dado_as_err(v)->is_hard) {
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
    if (dado_is_ok(v)) {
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
    if (dado_is_err(v)) {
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
    if (dado_is_none(v)) {
        return fallback;
    }
    dado_release(fallback);
    return v;
}

/* Across wire -> cell/wire boundary: non-hard-code faults become soft catchable errs,
 * while hard codes (VM*, DIV*, OVF*, ISO*, CAP*, SELFHOST_*) stay uncatchable hard faults. */
static DadoVal dado_cell_boundary_err(DadoVal v) {
    dado_prop_err_active = false;
    if (!dado_is_err(v)) return dado_val_ok(v);
    DadoErr* e = dado_as_err(v);
    if (dado_is_hard_fault_code(e->code->data)) {
        return v;
    }
    if (e->is_hard == 0u) return v;
    if (e->rc == 1u) {
        e->is_hard = 0u;
        return v;
    }
    DadoVal soft = dado_val_err_full(
        e->code->data,
        e->msg->data,
        dado_retain(e->detail),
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
    DadoList* dst = (DadoList*)dado_pool_alloc(sizeof(DadoList));
    dst->rc = 1u;
    dst->len = src->len;
    dst->cap = cap;
    if (cap > 0) {
        dst->items = (DadoVal*)dado_pool_alloc(dado_checked_mul_sz((size_t)cap, sizeof(DadoVal)));
        for (uint32_t i = 0; i < src->len; i++) {
            dst->items[i] = dado_retain(src->items[i]);
        }
    } else {
        dst->items = NULL;
    }
    return dst;
}

static DadoList* dado_list_make_unique(DadoVal* slot) {
    DadoList* l = dado_as_list(*slot);
    if (l->rc == 1u) return l;
    DadoList* cloned = dado_list_clone(l);
    l->rc--;
    *slot = DADO_TAG_LIST | (uint64_t)(uintptr_t)cloned;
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
    size_t old_sz = (size_t)l->cap * sizeof(DadoVal);
    size_t new_sz = dado_checked_mul_sz((size_t)new_cap, sizeof(DadoVal));
    l->items = l->items
        ? (DadoVal*)dado_pool_realloc(l->items, old_sz, new_sz)
        : (DadoVal*)dado_pool_alloc(new_sz);
    l->cap = new_cap;
}

static inline void dado_list_push_raw(DadoList* l, DadoVal item) {
    if (l->len >= l->cap) {
        if (l->len == UINT32_MAX) dado_oom_abort();
        dado_list_grow(l, l->len + 1u);
    }
    l->items[l->len++] = item;
}

/* Zero-copy O(1) bytes view slice & Perceus rc == 1 in-place mutation helpers */
static void dado_bytes_buf_grow(DadoBytesBuf* buf, size_t need) {
    if (need <= buf->cap) return;
    size_t new_cap = buf->cap ? buf->cap : 16u;
    while (new_cap < need) {
        if (new_cap > SIZE_MAX / 2u) {
            new_cap = need;
            break;
        }
        new_cap *= 2u;
    }
    buf->data = (uint8_t*)dado_realloc(buf->data, new_cap);
    buf->cap = new_cap;
}

static DadoVal dado_bytes_slice_raw(const DadoBytes* b, bool has_start, int64_t start, bool has_end, int64_t end) {
    int64_t len_i = (int64_t)b->len;
    int64_t s = has_start ? start : 0;
    if (s < 0) s = 0;
    if (s > len_i) s = len_i;
    int64_t e = has_end ? end : len_i;
    if (e < s) e = s;
    if (e > len_i) e = len_i;
    size_t new_len = (size_t)(e - s);
    size_t new_off = b->offset + (size_t)s;
    return dado_val_bytes_from_buf(dado_bytes_buf_retain(b->buf), new_off, new_len);
}

static DadoVal dado_bytes_set(DadoVal* slot, int64_t idx, DadoVal val) {
    if (dado_is_hard_err(val)) return val;
    if (!dado_is_bytes(*slot)) {
        dado_release(val);
        return dado_hard_err("IDX002", "invalid bytes index assignment target");
    }
    DadoBytes* b = dado_as_bytes(*slot);
    if (idx < 0 || (uint64_t)idx >= (uint64_t)b->len) {
        dado_release(val);
        return dado_hard_err("VM003", "bytes index out of bounds in assignment");
    }
    if (!dado_is_int(val)) {
        dado_release(val);
        return dado_hard_err("VM002", "bytes assignment expects int in 0..=255");
    }
    int64_t n = dado_as_int(val);
    dado_release(val);
    if (n < 0 || n > 255) {
        return dado_hard_err("VM002", "byte value out of range 0..=255");
    }
    if (b->rc == 1u) {
        if (b->buf->rc == 1u) {
            b->buf->data[b->offset + (size_t)idx] = (uint8_t)n;
            return DADO_VAL_NONE;
        }
        DadoBytesBuf* nb = dado_bytes_buf_new_cap(b->len);
        if (b->len > 0u) memcpy(nb->data, b->buf->data + b->offset, b->len);
        nb->len = b->len;
        nb->data[(size_t)idx] = (uint8_t)n;
        dado_bytes_buf_release(b->buf);
        b->buf = nb;
        b->offset = 0u;
        return DADO_VAL_NONE;
    }
    DadoBytesBuf* nb = dado_bytes_buf_new_cap(b->len);
    if (b->len > 0u) memcpy(nb->data, b->buf->data + b->offset, b->len);
    nb->len = b->len;
    nb->data[(size_t)idx] = (uint8_t)n;
    dado_assign(slot, dado_val_bytes_from_buf(nb, 0u, b->len));
    return DADO_VAL_NONE;
}

static DadoVal dado_bytes_push(DadoVal* slot, DadoVal item) {
    if (dado_is_hard_err(item)) return item;
    if (!dado_is_bytes(*slot)) {
        dado_release(item);
        return dado_hard_err("TYP005", "push expects list or bytes");
    }
    if (!dado_is_int(item)) {
        dado_release(item);
        return dado_hard_err("VM002", "bytes.push expects int in 0..=255");
    }
    int64_t n = dado_as_int(item);
    dado_release(item);
    if (n < 0 || n > 255) {
        return dado_hard_err("VM002", "byte value out of range 0..=255");
    }
    DadoBytes* b = dado_as_bytes(*slot);
    if (b->rc == 1u) {
        if (b->buf->rc == 1u && b->offset + b->len == b->buf->len) {
            size_t need = dado_checked_add_sz(b->buf->len, 1u);
            dado_bytes_buf_grow(b->buf, need);
            b->buf->data[b->buf->len++] = (uint8_t)n;
            b->len++;
            return DADO_VAL_NONE;
        }
        size_t need = dado_checked_add_sz(b->len, 1u);
        size_t cap = need < 16u ? 16u : need;
        DadoBytesBuf* nb = dado_bytes_buf_new_cap(cap);
        if (b->len > 0u) memcpy(nb->data, b->buf->data + b->offset, b->len);
        nb->data[b->len] = (uint8_t)n;
        nb->len = need;
        dado_bytes_buf_release(b->buf);
        b->buf = nb;
        b->offset = 0u;
        b->len = need;
        return DADO_VAL_NONE;
    }
    size_t need = dado_checked_add_sz(b->len, 1u);
    size_t cap = need < 16u ? 16u : need;
    DadoBytesBuf* nb = dado_bytes_buf_new_cap(cap);
    if (b->len > 0u) memcpy(nb->data, b->buf->data + b->offset, b->len);
    nb->data[b->len] = (uint8_t)n;
    nb->len = need;
    dado_assign(slot, dado_val_bytes_from_buf(nb, 0u, need));
    return DADO_VAL_NONE;
}

static DadoVal dado_bytes_pop(DadoVal* slot) {
    if (!dado_is_bytes(*slot)) {
        return dado_hard_err("TYP005", "pop expects list or bytes");
    }
    DadoBytes* b = dado_as_bytes(*slot);
    if (b->len == 0u) return DADO_VAL_NONE;
    uint8_t byte = b->buf->data[b->offset + b->len - 1u];
    if (b->rc == 1u) {
        bool at_tail = (b->buf->rc == 1u && b->offset + b->len == b->buf->len);
        b->len--;
        if (at_tail) b->buf->len--;
        return dado_sint((int64_t)byte);
    }
    DadoVal nv = dado_val_bytes_from_buf(dado_bytes_buf_retain(b->buf), b->offset, b->len - 1u);
    dado_assign(slot, nv);
    return dado_sint((int64_t)byte);
}

/* Alias-safe Perceus bytes concatenation: handles self-concat (a == b) and shared buf safely */
static DadoVal dado_bytes_concat_owned_borrow(DadoVal a, DadoVal b) {
    DadoBytes* va = dado_as_bytes(a);
    const DadoBytes* vb = dado_as_bytes(b);
    if (vb->len == 0u) return a;
    if (va->len == 0u) {
        DadoVal out = dado_retain(b);
        dado_release(a);
        return out;
    }
    if (va->rc == 1u && va->buf->rc == 1u && va->offset + va->len == va->buf->len) {
        bool same_buf = (va->buf == vb->buf);
        size_t b_len = vb->len;
        size_t b_off = vb->offset;
        size_t old_buf_len = va->buf->len;
        size_t new_buf_len = dado_checked_add_sz(old_buf_len, b_len);
        dado_bytes_buf_grow(va->buf, new_buf_len);
        const uint8_t* src = same_buf ? (va->buf->data + b_off) : (vb->buf->data + b_off);
        memmove(va->buf->data + old_buf_len, src, b_len);
        va->buf->len = new_buf_len;
        va->len += b_len;
        return a;
    }
    size_t total = dado_checked_add_sz(va->len, vb->len);
    DadoBytesBuf* nb = dado_bytes_buf_new_cap(total);
    memcpy(nb->data, va->buf->data + va->offset, va->len);
    memcpy(nb->data + va->len, vb->buf->data + vb->offset, vb->len);
    nb->len = total;
    dado_release(a);
    return dado_val_bytes_from_buf(nb, 0u, total);
}

static DadoVal dado_bytes_concat(DadoVal a, DadoVal b) {
    DadoBytes* va = dado_as_bytes(a);
    DadoBytes* vb = dado_as_bytes(b);
    if (vb->len == 0u) { dado_release(b); return a; }
    if (va->len == 0u) { dado_release(a); return b; }
    if (va->rc == 1u && va->buf->rc == 1u && va->offset + va->len == va->buf->len) {
        bool same_buf = (va->buf == vb->buf);
        size_t b_len = vb->len;
        size_t b_off = vb->offset;
        size_t old_buf_len = va->buf->len;
        size_t new_buf_len = dado_checked_add_sz(old_buf_len, b_len);
        dado_bytes_buf_grow(va->buf, new_buf_len);
        const uint8_t* src = same_buf ? (va->buf->data + b_off) : (vb->buf->data + b_off);
        memmove(va->buf->data + old_buf_len, src, b_len);
        va->buf->len = new_buf_len;
        va->len += b_len;
        dado_release(b);
        return a;
    }
    size_t total = dado_checked_add_sz(va->len, vb->len);
    DadoBytesBuf* nb = dado_bytes_buf_new_cap(total);
    memcpy(nb->data, va->buf->data + va->offset, va->len);
    memcpy(nb->data + va->len, vb->buf->data + vb->offset, vb->len);
    nb->len = total;
    dado_release(a);
    dado_release(b);
    return dado_val_bytes_from_buf(nb, 0u, total);
}

static DadoVal dado_list_push(DadoVal* slot, DadoVal item) {
    if (dado_is_hard_err(item)) return item;
    if (dado_is_bytes(*slot)) return dado_bytes_push(slot, item);
    if (!dado_is_list(*slot)) {
        dado_release(item);
        return dado_hard_err("TYP005", "push expects list");
    }
    DadoList* l = dado_list_make_unique(slot);
    dado_list_push_raw(l, item);
    return DADO_VAL_NONE;
}

static DadoVal dado_list_pop(DadoVal* slot) {
    if (dado_is_bytes(*slot)) return dado_bytes_pop(slot);
    if (!dado_is_list(*slot)) {
        return dado_hard_err("TYP005", "pop expects list");
    }
    DadoList* l = dado_list_make_unique(slot);
    if (l->len == 0) return DADO_VAL_NONE;
    return l->items[--l->len];
}

static DadoVal dado_list_set(DadoVal* slot, int64_t idx, DadoVal val) {
    if (dado_is_hard_err(val)) return val;
    if (!dado_is_list(*slot)) {
        dado_release(val);
        return dado_hard_err("IDX002", "invalid index assignment target");
    }
    DadoList* l = dado_as_list(*slot);
    if (idx < 0 || (uint64_t)idx >= (uint64_t)l->len) {
        dado_release(val);
        return dado_hard_err("IDX001", "index out of bounds in assignment");
    }
    l = dado_list_make_unique(slot);
    dado_assign(&l->items[(uint32_t)idx], val);
    return DADO_VAL_NONE;
}

static DadoVal dado_list_concat(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (!dado_is_list(a) || !dado_is_list(b)) {
        dado_release(a);
        dado_release(b);
        return dado_hard_err("TYP010", "list concat expects lists");
    }
    DadoList* la = dado_as_list(a);
    DadoList* lb = dado_as_list(b);
    if (lb->len == 0) { dado_release(b); return a; }
    if (la->len == 0) { dado_release(a); return b; }
    if (la->len > UINT32_MAX - lb->len) dado_oom_abort();
    uint32_t total = la->len + lb->len;
    if (la->rc == 1u && la != lb) {
        dado_list_grow(la, total);
        if (lb->rc == 1u) {
            for (uint32_t i = 0; i < lb->len; i++) {
                la->items[la->len++] = lb->items[i];
            }
            lb->len = 0;
            if (lb->items) dado_pool_free(lb->items, (size_t)lb->cap * sizeof(DadoVal));
            dado_pool_free(lb, sizeof(DadoList));
        } else {
            for (uint32_t i = 0; i < lb->len; i++) {
                la->items[la->len++] = dado_retain(lb->items[i]);
            }
            lb->rc--;
        }
        return a;
    }
    DadoVal out = dado_val_list(total);
    DadoList* lo = dado_as_list(out);
    for (uint32_t i = 0; i < la->len; i++) lo->items[lo->len++] = dado_retain(la->items[i]);
    for (uint32_t i = 0; i < lb->len; i++) lo->items[lo->len++] = dado_retain(lb->items[i]);
    dado_release(a);
    dado_release(b);
    return out;
}

/* DadoRec: insertion-ordered, Inline8 single-alloc for <= 8 items, open-addressing hash index for > 8 */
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
        uint32_t slot = dado_str_hash(r->entries[i].key) & mask;
        while (buckets[slot] >= 0) slot = (slot + 1u) & mask;
        buckets[slot] = (int32_t)i;
    }
    dado_free(r->buckets);
    r->buckets = buckets;
    r->bucket_cap = bcap;
}

static void dado_rec_grow(DadoRec* r) {
    if (r->len == UINT32_MAX) dado_oom_abort();
    uint32_t new_cap = r->cap ? (r->cap <= UINT32_MAX / 2u ? r->cap * 2u : UINT32_MAX) : 16u;
    if (new_cap <= DADO_REC_INLINE_CAP) new_cap = 16u;
    size_t new_sz = dado_checked_mul_sz((size_t)new_cap, sizeof(DadoRecEntry));
    if (r->entries == r->inline_entries) {
        DadoRecEntry* heap_e = (DadoRecEntry*)dado_pool_alloc(new_sz);
        if (r->len > 0) memcpy(heap_e, r->inline_entries, (size_t)r->len * sizeof(DadoRecEntry));
        r->entries = heap_e;
    } else {
        size_t old_sz = (size_t)r->cap * sizeof(DadoRecEntry);
        r->entries = (DadoRecEntry*)dado_pool_realloc(r->entries, old_sz, new_sz);
    }
    r->cap = new_cap;
}

static void dado_rec_index_insert(DadoRec* r, const DadoStr* key, uint32_t new_idx) {
    if (r->bucket_cap == 0u || r->len * 2u >= r->bucket_cap) {
        dado_rec_rebuild_index(r, r->len * 2u + 8u);
    } else {
        uint32_t mask = r->bucket_cap - 1u;
        uint32_t slot = dado_str_hash(key) & mask;
        while (r->buckets[slot] >= 0) slot = (slot + 1u) & mask;
        r->buckets[slot] = (int32_t)new_idx;
    }
}

static int32_t dado_rec_find_str(const DadoRec* r, const DadoStr* key) {
    if (r->len == 0) return -1;
    if (r->bucket_cap == 0) {
        const DadoRecEntry* e = r->entries;
        uint32_t n = r->len;
        for (uint32_t i = 0; i < n; i++) {
            if (e[i].key == key) return (int32_t)i;
        }
        for (uint32_t i = 0; i < n; i++) {
            if (dado_str_eq(e[i].key, key)) return (int32_t)i;
        }
        return -1;
    }
    uint32_t mask = r->bucket_cap - 1u;
    uint32_t slot = dado_str_hash(key) & mask;
    for (;;) {
        int32_t idx = r->buckets[slot];
        if (idx < 0) return -1;
        if (r->entries[idx].key == key || dado_str_eq(r->entries[idx].key, key)) return idx;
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
        if (dado_str_hash(ek) == h && dado_str_eq_cstr(ek, key, klen)) return idx;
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
    DadoRec* dst = (DadoRec*)dado_pool_alloc(sizeof(DadoRec));
    dst->rc = 1u;
    dst->len = src->len;
    dst->bucket_cap = 0u;
    dst->buckets = NULL;
    if (src->len <= DADO_REC_INLINE_CAP) {
        dst->cap = DADO_REC_INLINE_CAP;
        dst->entries = dst->inline_entries;
    } else {
        dst->cap = src->len;
        dst->entries = (DadoRecEntry*)dado_pool_alloc(dado_checked_mul_sz((size_t)src->len, sizeof(DadoRecEntry)));
    }
    for (uint32_t i = 0; i < src->len; i++) {
        dst->entries[i].key = dado_str_retain(src->entries[i].key);
        dst->entries[i].val = dado_retain(src->entries[i].val);
    }
    if (src->len > DADO_REC_HASH_THRESHOLD) {
        dado_rec_rebuild_index(dst, src->len * 2u);
    }
    return dst;
}

static DadoRec* dado_rec_make_unique(DadoVal* slot) {
    DadoRec* r = dado_as_rec(*slot);
    if (r->rc == 1u) return r;
    DadoRec* cloned = dado_rec_clone(r);
    r->rc--;
    *slot = DADO_TAG_REC | (uint64_t)(uintptr_t)cloned;
    return cloned;
}

/* Fast unchecked append for record literals with statically unique keys (takes ownership of key & val) */
static inline void dado_rec_push_new(DadoRec* r, DadoStr* key, DadoVal val) {
    if (r->len >= r->cap) dado_rec_grow(r);
    uint32_t new_idx = r->len++;
    r->entries[new_idx].key = key;
    r->entries[new_idx].val = val;
    if (r->len > DADO_REC_HASH_THRESHOLD) {
        dado_rec_index_insert(r, key, new_idx);
    }
}

/* Takes ownership of `key` and `val` */
static void dado_rec_put_owned(DadoRec* r, DadoStr* key, DadoVal val) {
    int32_t idx = dado_rec_find_str(r, key);
    if (idx >= 0) {
        dado_str_release(key);
        dado_assign(&r->entries[idx].val, val);
        return;
    }
    if (r->len >= r->cap) dado_rec_grow(r);
    uint32_t new_idx = r->len++;
    r->entries[new_idx].key = key;
    r->entries[new_idx].val = val;
    if (r->len > DADO_REC_HASH_THRESHOLD) {
        dado_rec_index_insert(r, key, new_idx);
    }
}

static DadoVal dado_rec_set_str(DadoVal* slot, DadoStr* key, DadoVal val) {
    if (dado_is_hard_err(val)) return val;
    if (!dado_is_rec(*slot)) {
        dado_release(val);
        return dado_hard_err("FLD003", "cannot assign field on non-record");
    }
    DadoRec* r = dado_rec_make_unique(slot);
    dado_rec_put_owned(r, dado_str_retain(key), val);
    return DADO_VAL_NONE;
}

static DadoVal dado_rec_set_cstr(DadoVal* slot, const char* key, DadoVal val) {
    if (dado_is_hard_err(val)) return val;
    if (!dado_is_rec(*slot)) {
        dado_release(val);
        return dado_hard_err("FLD003", "cannot assign field on non-record");
    }
    DadoRec* r = dado_rec_make_unique(slot);
    dado_rec_put_owned(r, dado_str_new(key), val);
    return DADO_VAL_NONE;
}

static DadoVal dado_rec_set(DadoVal* slot, DadoVal key, DadoVal val) {
    if (dado_is_err(key)) { dado_release(val); return key; }
    if (dado_is_hard_err(val)) { dado_release(key); return val; }
    if (!dado_is_rec(*slot) || !dado_is_strlike_v(key)) {
        dado_release(key);
        dado_release(val);
        return dado_hard_err("IDX002", "invalid record key or target");
    }
    DadoRec* r = dado_rec_make_unique(slot);
    DadoStr* ks = dado_as_str(key);
    dado_rec_put_owned(r, ks, val);
    return DADO_VAL_NONE;
}

static DadoVal dado_rec_remove(DadoVal* slot, DadoVal key) {
    if (dado_is_err(key)) return key;
    if (!dado_is_rec(*slot)) {
        dado_release(key);
        return dado_hard_err("TYP005", "remove expects record/map");
    }
    if (!dado_is_strlike_v(key)) {
        dado_release(key);
        return dado_hard_err("IDX002", "remove expects str key");
    }
    int32_t idx = dado_rec_find_str(dado_as_rec(*slot), dado_as_str(key));
    dado_release(key);
    if (idx < 0) return DADO_VAL_NONE;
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
    if (!dado_is_rec(*dst_slot)) {
        dado_release(src);
        return dado_hard_err("TYP011", "record spread target must be record");
    }
    if (!dado_is_rec(src)) {
        dado_release(src);
        return dado_hard_err("TYP011", "record spread '...expr' expects record");
    }
    DadoRec* dst = dado_rec_make_unique(dst_slot);
    DadoRec* sr = dado_as_rec(src);
    if (sr->rc == 1u) {
        for (uint32_t i = 0; i < sr->len; i++) {
            dado_rec_put_owned(dst, sr->entries[i].key, sr->entries[i].val);
        }
        sr->len = 0;
        dado_rec_free_shell(sr);
    } else {
        for (uint32_t i = 0; i < sr->len; i++) {
            dado_rec_put_owned(dst, dado_str_retain(sr->entries[i].key), dado_retain(sr->entries[i].val));
        }
        sr->rc--;
    }
    return DADO_VAL_NONE;
}

/* Nested mutable path descent helpers (for p.a[i].b = v, p.xs.push(v), etc.) */
static DadoVal* dado_mut_field_str(DadoVal* slot, const DadoStr* key, DadoVal* out_err) {
    *out_err = DADO_VAL_NONE;
    if (!dado_is_rec(*slot)) {
        *out_err = dado_hard_err("FLD003", "cannot access field on non-record");
        return NULL;
    }
    int32_t idx = dado_rec_find_str(dado_as_rec(*slot), key);
    if (idx < 0) {
        *out_err = dado_hard_err("FLD002", "record has no such field");
        return NULL;
    }
    DadoRec* r = dado_rec_make_unique(slot);
    return &r->entries[idx].val;
}

static DadoVal* dado_mut_field(DadoVal* slot, const char* key, DadoVal* out_err) {
    *out_err = DADO_VAL_NONE;
    if (!dado_is_rec(*slot)) {
        *out_err = dado_hard_err("FLD003", "cannot access field on non-record");
        return NULL;
    }
    size_t klen = strlen(key);
    int32_t idx = dado_rec_find_cstr(dado_as_rec(*slot), key, klen);
    if (idx < 0) {
        *out_err = dado_hard_err("FLD002", "record has no such field");
        return NULL;
    }
    DadoRec* r = dado_rec_make_unique(slot);
    return &r->entries[idx].val;
}

static DadoVal* dado_mut_index(DadoVal* slot, DadoVal idx_val, DadoVal* out_err) {
    *out_err = DADO_VAL_NONE;
    if (dado_is_err(idx_val)) {
        *out_err = idx_val;
        return NULL;
    }
    if (dado_is_list(*slot) && dado_is_int(idx_val)) {
        int64_t i = dado_as_int(idx_val);
        dado_release(idx_val);
        if (i < 0 || (uint64_t)i >= (uint64_t)dado_as_list(*slot)->len) {
            *out_err = dado_hard_err("IDX001", "index out of bounds in path mutation");
            return NULL;
        }
        DadoList* l = dado_list_make_unique(slot);
        return &l->items[(uint32_t)i];
    }
    if (dado_is_rec(*slot) && dado_is_strlike_v(idx_val)) {
        int32_t idx = dado_rec_find_str(dado_as_rec(*slot), dado_as_str(idx_val));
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
    if (dado_is_list(*slot) && dado_is_int(idx)) {
        int64_t i = dado_as_int(idx);
        dado_release(idx);
        return dado_list_set(slot, i, val);
    }
    if (dado_is_bytes(*slot) && dado_is_int(idx)) {
        int64_t i = dado_as_int(idx);
        dado_release(idx);
        return dado_bytes_set(slot, i, val);
    }
    if (dado_is_rec(*slot) && dado_is_strlike_v(idx)) {
        return dado_rec_set(slot, idx, val);
    }
    dado_release(idx);
    dado_release(val);
    return dado_hard_err("IDX002", "invalid index assignment target");
}

/* ============================================================================
 * SECTION 3: Core Operators, Borrow Fast Paths, Indexing, Slicing & Formatting
 * ============================================================================ */

/* Forward declarations for JSON formatting used in dado_to_str / dado_bi_str */
static void dado_json_write_val(DadoBuf* b, const DadoVal* v, bool pretty, int indent);

static inline bool dado_val_is_strlike(const DadoVal* v) {
    return dado_is_strlike_v(*v);
}

static inline bool dado_val_as_double(const DadoVal* vp, double* out) {
    DadoVal v = *vp;
    if (dado_is_float(v)) { *out = dado_as_float(v); return true; }
    if (dado_is_int(v))   { *out = (double)dado_as_int(v); return true; }
    return false;
}

static bool dado_eq_ref_depth(const DadoVal* ap, const DadoVal* bp, int depth) {
    if (depth > 256) return false;
    DadoVal a = *ap;
    DadoVal b = *bp;
    if (a == b && a >= DADO_TAG_BASE && a < DADO_TAG_ERR) return true;
    DadoTag ta = dado_tag(a);
    DadoTag tb = dado_tag(b);
    if (ta == tb) {
        switch (ta) {
            case DADO_NONE:  return true;
            case DADO_BOOL:  return dado_as_bool(a) == dado_as_bool(b);
            case DADO_INT:   return dado_as_int(a) == dado_as_int(b);
            case DADO_FLOAT: return dado_as_float(a) == dado_as_float(b);
            case DADO_STR:
            case DADO_PATH:  return dado_str_eq(dado_as_str(a), dado_as_str(b));
            case DADO_BYTES: {
                const DadoBytes* ba = dado_as_bytes(a);
                const DadoBytes* bb = dado_as_bytes(b);
                if (ba == bb) return true;
                if (ba->len != bb->len) return false;
                if (ba->len == 0u) return true;
                return memcmp(ba->buf->data + ba->offset, bb->buf->data + bb->offset, ba->len) == 0;
            }
            case DADO_LIST: {
                const DadoList* la = dado_as_list(a);
                const DadoList* lb = dado_as_list(b);
                if (la == lb) return true;
                if (la->len != lb->len) return false;
                for (uint32_t i = 0; i < la->len; i++) {
                    if (!dado_eq_ref_depth(&la->items[i], &lb->items[i], depth + 1)) return false;
                }
                return true;
            }
            case DADO_REC: {
                const DadoRec* ra = dado_as_rec(a);
                const DadoRec* rb = dado_as_rec(b);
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
                const DadoVar* va = dado_as_var(a);
                const DadoVar* vb = dado_as_var(b);
                if (va == vb) return true;
                if (!dado_str_eq(va->tag, vb->tag)) return false;
                if (va->has_payload != vb->has_payload) return false;
                if (!va->has_payload) return true;
                return dado_eq_ref_depth(&va->payload, &vb->payload, depth + 1);
            }
            case DADO_HANDLE: {
                const DadoHandle* ha = dado_as_handle(a);
                const DadoHandle* hb = dado_as_handle(b);
                if (ha == hb) return true;
                return ha->id == hb->id && strcmp(ha->tag, hb->tag) == 0;
            }
            case DADO_CONT:
                return dado_as_cont(a) == dado_as_cont(b);
            default:
                return false;
        }
    }
    if (ta == DADO_INT && tb == DADO_FLOAT) return (double)dado_as_int(a) == dado_as_float(b);
    if (ta == DADO_FLOAT && tb == DADO_INT) return dado_as_float(a) == (double)dado_as_int(b);
    if (dado_is_strlike_v(a) && dado_is_strlike_v(b)) return dado_str_eq(dado_as_str(a), dado_as_str(b));
    return false;
}

static bool dado_eq_ref(const DadoVal* a, const DadoVal* b) {
    return dado_eq_ref_depth(a, b, 0);
}

static int dado_cmp_ref(const DadoVal* ap, const DadoVal* bp) {
    DadoVal a = *ap;
    DadoVal b = *bp;
    if (dado_is_int(a) && dado_is_int(b)) {
        int64_t ia = dado_as_int(a), ib = dado_as_int(b);
        return (ia < ib) ? -1 : (ia > ib ? 1 : 0);
    }
    double fa = 0.0, fb = 0.0;
    if (dado_val_as_double(ap, &fa) && dado_val_as_double(bp, &fb)) {
        if (fa < fb) return -1;
        if (fa > fb) return 1;
        return 0;
    }
    if (dado_is_strlike_v(a) && dado_is_strlike_v(b)) {
        const DadoStr* sa = dado_as_str(a);
        const DadoStr* sb = dado_as_str(b);
        size_t min_len = sa->len < sb->len ? sa->len : sb->len;
        int c = dado_safe_memcmp(sa->data, sb->data, min_len);
        if (c != 0) return c < 0 ? -1 : 1;
        return (sa->len < sb->len) ? -1 : (sa->len > sb->len ? 1 : 0);
    }
    if (dado_is_bytes(a) && dado_is_bytes(b)) {
        const DadoBytes* ba = dado_as_bytes(a);
        const DadoBytes* bb = dado_as_bytes(b);
        size_t min_len = ba->len < bb->len ? ba->len : bb->len;
        int c = min_len > 0u ? memcmp(ba->buf->data + ba->offset, bb->buf->data + bb->offset, min_len) : 0;
        if (c != 0) return c < 0 ? -1 : 1;
        return (ba->len < bb->len) ? -1 : (ba->len > bb->len ? 1 : 0);
    }
    if (dado_is_bool(a) && dado_is_bool(b)) {
        return (int)dado_as_bool(a) - (int)dado_as_bool(b);
    }
    return 0;
}

/* Borrowed equality/comparison fast paths (inputs NOT consumed, 0 RC traffic!) */
static DadoVal dado_eq_slow_borrow(DadoVal a, DadoVal b) {
    if (dado_is_hard_err(a)) return dado_retain(a);
    if (dado_is_hard_err(b)) return dado_retain(b);
    return dado_bool(dado_eq_ref(&a, &b));
}

static inline DadoVal dado_eq_borrow(DadoVal a, DadoVal b) {
    if (a == b && a >= DADO_TAG_BASE && a < DADO_TAG_ERR) return DADO_VAL_TRUE;
    if (dado_is_sint(a) && dado_is_sint(b)) return DADO_VAL_FALSE;
    if (dado_is_istr(a) && dado_is_istr(b)) {
        const DadoStr* sa = dado_as_str(a);
        const DadoStr* sb = dado_as_str(b);
        if (sa->len != sb->len || sa->hash != sb->hash) return DADO_VAL_FALSE;
    }
    if ((a == DADO_VAL_NONE || b == DADO_VAL_NONE) && !dado_is_hard_err(a) && !dado_is_hard_err(b)) {
        return dado_bool(a == b);
    }
    return dado_eq_slow_borrow(a, b);
}

static inline DadoVal dado_neq_borrow(DadoVal a, DadoVal b) {
    if (a == b && a >= DADO_TAG_BASE && a < DADO_TAG_ERR) return DADO_VAL_FALSE;
    if (dado_is_sint(a) && dado_is_sint(b)) return DADO_VAL_TRUE;
    if (dado_is_istr(a) && dado_is_istr(b)) {
        const DadoStr* sa = dado_as_str(a);
        const DadoStr* sb = dado_as_str(b);
        if (sa->len != sb->len || sa->hash != sb->hash) return DADO_VAL_TRUE;
    }
    if ((a == DADO_VAL_NONE || b == DADO_VAL_NONE) && !dado_is_hard_err(a) && !dado_is_hard_err(b)) {
        return dado_bool(a != b);
    }
    DadoVal r = dado_eq_slow_borrow(a, b);
    return dado_is_bool(r) ? (r ^ 1ULL) : r;
}

static DadoVal dado_cmp_op_slow_borrow(DadoVal a, DadoVal b, int op_kind) {
    if (dado_is_err(a)) return dado_retain(a);
    if (dado_is_err(b)) return dado_retain(b);
    int c = dado_cmp_ref(&a, &b);
    switch (op_kind) {
        case 0: return dado_bool(c < 0);
        case 1: return dado_bool(c <= 0);
        case 2: return dado_bool(c > 0);
        default: return dado_bool(c >= 0);
    }
}

static inline DadoVal dado_lt_borrow(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) return dado_bool(dado_as_sint(a) < dado_as_sint(b));
    return dado_cmp_op_slow_borrow(a, b, 0);
}

static inline DadoVal dado_le_borrow(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) return dado_bool(dado_as_sint(a) <= dado_as_sint(b));
    return dado_cmp_op_slow_borrow(a, b, 1);
}

static inline DadoVal dado_gt_borrow(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) return dado_bool(dado_as_sint(a) > dado_as_sint(b));
    return dado_cmp_op_slow_borrow(a, b, 2);
}

static inline DadoVal dado_ge_borrow(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) return dado_bool(dado_as_sint(a) >= dado_as_sint(b));
    return dado_cmp_op_slow_borrow(a, b, 3);
}

static inline DadoVal dado_eq(DadoVal a, DadoVal b) {
    DadoVal r = dado_eq_borrow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static inline DadoVal dado_neq(DadoVal a, DadoVal b) {
    DadoVal r = dado_neq_borrow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static inline DadoVal dado_lt(DadoVal a, DadoVal b) {
    DadoVal r = dado_lt_borrow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static inline DadoVal dado_le(DadoVal a, DadoVal b) {
    DadoVal r = dado_le_borrow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static inline DadoVal dado_gt(DadoVal a, DadoVal b) {
    DadoVal r = dado_gt_borrow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static inline DadoVal dado_ge(DadoVal a, DadoVal b) {
    DadoVal r = dado_ge_borrow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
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

/* In-place geometric string append for uniquely owned heap DadoStr (rc == 1 && cap > 0).
 * Alias-safe: if `bdata` points inside `sa->data`, its offset is preserved across realloc. */
static DadoStr* dado_str_append_inplace(DadoStr* sa, const char* bdata, uint32_t blen, uint8_t b_is_ascii) {
    dado_utf8_slice_cache_invalidate(sa);
    size_t total = dado_checked_add_sz((size_t)sa->len, (size_t)blen);
    if (total > (size_t)(UINT32_MAX - 1u)) dado_oom_abort();
    uintptr_t b_addr = (uintptr_t)bdata;
    uintptr_t s_start = (uintptr_t)sa->data;
    uintptr_t s_end = s_start + (uintptr_t)sa->len;
    bool b_aliased = (blen > 0u && b_addr >= s_start && b_addr < s_end);
    size_t b_off = b_aliased ? (size_t)(b_addr - s_start) : 0u;
    bool is_inline = (sa->data == (const char*)(sa + 1));
    if (total > (size_t)sa->cap) {
        size_t new_cap = sa->cap ? (size_t)sa->cap : 32u;
        while (new_cap < total) {
            if (new_cap > (size_t)(UINT32_MAX - 1u) / 2u) {
                new_cap = total;
                break;
            }
            new_cap *= 2u;
        }
        if (is_inline) {
            size_t old_sz = sizeof(DadoStr) + (size_t)sa->cap + 1u;
            size_t raw_new = dado_checked_add_sz(sizeof(DadoStr), dado_checked_add_sz(new_cap, 1u));
            size_t new_sz = dado_pool_round_size(raw_new);
            sa = (DadoStr*)dado_pool_realloc(sa, old_sz, new_sz);
            sa->data = (const char*)(sa + 1);
            size_t actual_cap = new_sz - sizeof(DadoStr) - 1u;
            sa->cap = (actual_cap > (size_t)(UINT32_MAX - 1u)) ? (UINT32_MAX - 1u) : (uint32_t)actual_cap;
        } else {
            char* nb = (char*)dado_realloc((void*)sa->data, new_cap + 1u);
            sa->data = nb;
            sa->cap = (uint32_t)new_cap;
        }
    }
    char* dst = is_inline ? (char*)(sa + 1) : (char*)sa->data;
    if (b_aliased) {
        bdata = dst + b_off;
    }
    dado_safe_memmove(dst + sa->len, bdata, blen);
    dst[total] = '\0';
    sa->len = (uint32_t)total;
    sa->hash = 0u;
    if (sa->is_ascii == 1u && b_is_ascii == 1u) sa->is_ascii = 1u;
    else if (sa->is_ascii == 0u || b_is_ascii == 0u) sa->is_ascii = 0u;
    else sa->is_ascii = 2u;
    return sa;
}

static DadoVal dado_str_concat_new(const DadoStr* sa, const DadoStr* sb) {
    size_t total = dado_checked_add_sz((size_t)sa->len, (size_t)sb->len);
    if (total > (size_t)(UINT32_MAX - 1u)) dado_oom_abort();
    size_t raw_sz = dado_checked_add_sz(sizeof(DadoStr), dado_checked_add_sz(total, 1u));
    size_t alloc_sz = dado_pool_round_size(raw_sz);
    DadoStr* ds = (DadoStr*)dado_pool_alloc(alloc_sz);
    char* buf = (char*)(ds + 1);
    ds->rc = 1u;
    ds->len = (uint32_t)total;
    size_t cap = alloc_sz - sizeof(DadoStr) - 1u;
    ds->cap = (cap > (size_t)(UINT32_MAX - 1u)) ? (UINT32_MAX - 1u) : (uint32_t)cap;
    ds->hash = 0u;
    if (sa->is_ascii == 1u && sb->is_ascii == 1u) ds->is_ascii = 1u;
    else if (sa->is_ascii == 0u || sb->is_ascii == 0u) ds->is_ascii = 0u;
    else ds->is_ascii = 2u;
    dado_safe_memcpy(buf, sa->data, sa->len);
    dado_safe_memcpy(buf + sa->len, sb->data, sb->len);
    buf[total] = '\0';
    ds->data = buf;
    return DADO_TAG_HSTR | (uint64_t)(uintptr_t)ds;
}

static DadoVal dado_add_slow(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (dado_is_int(a) && dado_is_int(b)) {
        int64_t r = 0;
        bool ok = dado_checked_i64_add(dado_as_int(a), dado_as_int(b), &r);
        dado_release(a);
        dado_release(b);
        if (!ok) return dado_hard_err("OVF001", "integer addition overflow");
        return dado_int(r);
    }
    double fa = 0.0, fb = 0.0;
    if (dado_val_as_double(&a, &fa) && dado_val_as_double(&b, &fb)) {
        dado_release(a);
        dado_release(b);
        return dado_float(fa + fb);
    }
    if (dado_is_strlike_v(a) && dado_is_strlike_v(b)) {
        DadoStr* sa = dado_as_str(a);
        DadoStr* sb = dado_as_str(b);
        if (sa->len == 0) { dado_release(a); return dado_val_as_str_tag(b); }
        if (sb->len == 0) { dado_release(b); return dado_val_as_str_tag(a); }
        if (sa->rc == 1u && sa->cap > 0u && sa != sb) {
            sa = dado_str_append_inplace(sa, sb->data, sb->len, sb->is_ascii);
            dado_release(b);
            return DADO_TAG_HSTR | (uint64_t)(uintptr_t)sa;
        }
        DadoVal out = dado_str_concat_new(sa, sb);
        dado_release(a);
        dado_release(b);
        return out;
    }
    if (dado_is_list(a) && dado_is_list(b)) {
        return dado_list_concat(a, b);
    }
    if (dado_is_bytes(a) && dado_is_bytes(b)) {
        return dado_bytes_concat(a, b);
    }
    dado_release(a);
    dado_release(b);
    return dado_hard_err("TYP010", "invalid '+' operands");
}

static inline DadoVal dado_add(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) {
        return dado_int(dado_as_sint(a) + dado_as_sint(b));
    }
    return dado_add_slow(a, b);
}

/* Consumes `a` (enables rc == 1 in-place string/list/bytes append!), borrows `b` */
static DadoVal dado_add_owned_borrow_slow(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) return a;
    if (dado_is_err(b)) { dado_release(a); return dado_retain(b); }
    if (dado_is_int(a) && dado_is_int(b)) {
        int64_t r = 0;
        bool ok = dado_checked_i64_add(dado_as_int(a), dado_as_int(b), &r);
        dado_release(a);
        if (!ok) return dado_hard_err("OVF001", "integer addition overflow");
        return dado_int(r);
    }
    double fa = 0.0, fb = 0.0;
    if (dado_val_as_double(&a, &fa) && dado_val_as_double(&b, &fb)) {
        dado_release(a);
        return dado_float(fa + fb);
    }
    if (dado_is_strlike_v(a) && dado_is_strlike_v(b)) {
        DadoStr* sa = dado_as_str(a);
        const DadoStr* sb = dado_as_str(b);
        if (sa->len == 0) { dado_release(a); return dado_val_as_str_tag(dado_retain(b)); }
        if (sb->len == 0) { return dado_val_as_str_tag(a); }
        if (sa->rc == 1u && sa->cap > 0u && sa != sb) {
            sa = dado_str_append_inplace(sa, sb->data, sb->len, sb->is_ascii);
            return DADO_TAG_HSTR | (uint64_t)(uintptr_t)sa;
        }
        DadoVal out = dado_str_concat_new(sa, sb);
        dado_release(a);
        return out;
    }
    if (dado_is_list(a) && dado_is_list(b)) {
        return dado_list_concat(a, dado_retain(b));
    }
    if (dado_is_bytes(a) && dado_is_bytes(b)) {
        return dado_bytes_concat_owned_borrow(a, b);
    }
    dado_release(a);
    return dado_hard_err("TYP010", "invalid '+' operands");
}

static inline DadoVal dado_add_owned_borrow(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) {
        return dado_int(dado_as_sint(a) + dado_as_sint(b));
    }
    return dado_add_owned_borrow_slow(a, b);
}

static DadoVal dado_add_borrow_slow(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) return dado_retain(a);
    if (dado_is_err(b)) return dado_retain(b);
    if (dado_is_int(a) && dado_is_int(b)) {
        int64_t r = 0;
        if (!dado_checked_i64_add(dado_as_int(a), dado_as_int(b), &r)) {
            return dado_hard_err("OVF001", "integer addition overflow");
        }
        return dado_int(r);
    }
    double fa = 0.0, fb = 0.0;
    if (dado_val_as_double(&a, &fa) && dado_val_as_double(&b, &fb)) {
        return dado_float(fa + fb);
    }
    if (dado_is_strlike_v(a) && dado_is_strlike_v(b)) {
        const DadoStr* sa = dado_as_str(a);
        const DadoStr* sb = dado_as_str(b);
        if (sa->len == 0) return dado_val_as_str_tag(dado_retain(b));
        if (sb->len == 0) return dado_val_as_str_tag(dado_retain(a));
        return dado_str_concat_new(sa, sb);
    }
    if (dado_is_list(a) && dado_is_list(b)) {
        return dado_list_concat(dado_retain(a), dado_retain(b));
    }
    if (dado_is_bytes(a) && dado_is_bytes(b)) {
        return dado_bytes_concat(dado_retain(a), dado_retain(b));
    }
    return dado_hard_err("TYP010", "invalid '+' operands");
}

static inline DadoVal dado_add_borrow(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) {
        return dado_int(dado_as_sint(a) + dado_as_sint(b));
    }
    return dado_add_borrow_slow(a, b);
}

static DadoVal dado_sub_borrow_slow(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) return dado_retain(a);
    if (dado_is_err(b)) return dado_retain(b);
    if (dado_is_int(a) && dado_is_int(b)) {
        int64_t r = 0;
        if (!dado_checked_i64_sub(dado_as_int(a), dado_as_int(b), &r)) {
            return dado_hard_err("OVF001", "integer subtraction overflow");
        }
        return dado_int(r);
    }
    double fa = 0.0, fb = 0.0;
    if (dado_val_as_double(&a, &fa) && dado_val_as_double(&b, &fb)) {
        return dado_float(fa - fb);
    }
    return dado_hard_err("TYP010", "invalid '-' operands");
}

static inline DadoVal dado_sub_borrow(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) {
        return dado_int(dado_as_sint(a) - dado_as_sint(b));
    }
    return dado_sub_borrow_slow(a, b);
}

static inline DadoVal dado_sub(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) {
        return dado_int(dado_as_sint(a) - dado_as_sint(b));
    }
    DadoVal r = dado_sub_borrow_slow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static inline DadoVal dado_sub_owned_borrow(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) {
        return dado_int(dado_as_sint(a) - dado_as_sint(b));
    }
    DadoVal r = dado_sub_borrow_slow(a, b);
    dado_release(a);
    return r;
}

static DadoVal dado_mul_borrow_slow(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) return dado_retain(a);
    if (dado_is_err(b)) return dado_retain(b);
    if (dado_is_int(a) && dado_is_int(b)) {
        int64_t r = 0;
        if (!dado_checked_i64_mul(dado_as_int(a), dado_as_int(b), &r)) {
            return dado_hard_err("OVF001", "integer multiplication overflow");
        }
        return dado_int(r);
    }
    double fa = 0.0, fb = 0.0;
    if (dado_val_as_double(&a, &fa) && dado_val_as_double(&b, &fb)) {
        return dado_float(fa * fb);
    }
    return dado_hard_err("TYP010", "invalid '*' operands");
}

static inline DadoVal dado_mul_borrow(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) {
        int64_t ia = dado_as_sint(a);
        int64_t ib = dado_as_sint(b);
        if ((int64_t)(int32_t)ia == ia && (int64_t)(int32_t)ib == ib) {
            return dado_int(ia * ib);
        }
    }
    return dado_mul_borrow_slow(a, b);
}

static inline DadoVal dado_mul(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) {
        int64_t ia = dado_as_sint(a);
        int64_t ib = dado_as_sint(b);
        if ((int64_t)(int32_t)ia == ia && (int64_t)(int32_t)ib == ib) {
            return dado_int(ia * ib);
        }
    }
    DadoVal r = dado_mul_borrow_slow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static DadoVal dado_div_borrow(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) return dado_retain(a);
    if (dado_is_err(b)) return dado_retain(b);
    if (dado_is_int(a) && dado_is_int(b)) {
        int64_t ia = dado_as_int(a), ib = dado_as_int(b);
        if (ib == 0) return dado_hard_err("DIV001", "division by zero");
        if (ia == INT64_MIN && ib == -1) {
            return dado_hard_err("OVF001", "integer division overflow");
        }
        return dado_int(ia / ib);
    }
    double fa = 0.0, fb = 0.0;
    if (dado_val_as_double(&a, &fa) && dado_val_as_double(&b, &fb)) {
        if (fb == 0.0) return dado_hard_err("DIV001", "division by zero");
        return dado_float(fa / fb);
    }
    return dado_hard_err("TYP010", "invalid '/' operands");
}

static inline DadoVal dado_div(DadoVal a, DadoVal b) {
    DadoVal r = dado_div_borrow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static DadoVal dado_mod_borrow(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) return dado_retain(a);
    if (dado_is_err(b)) return dado_retain(b);
    if (dado_is_int(a) && dado_is_int(b)) {
        int64_t ia = dado_as_int(a), ib = dado_as_int(b);
        if (ib == 0) return dado_hard_err("DIV001", "modulo by zero");
        if (ia == INT64_MIN && ib == -1) {
            return dado_hard_err("OVF001", "integer modulo overflow");
        }
        return dado_int(ia % ib);
    }
    return dado_hard_err("TYP010", "invalid '%' operands");
}

static inline DadoVal dado_mod(DadoVal a, DadoVal b) {
    DadoVal r = dado_mod_borrow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static DadoVal dado_neg_borrow_slow(DadoVal a) {
    if (dado_is_err(a)) return dado_retain(a);
    if (dado_is_int(a)) {
        int64_t ia = dado_as_int(a);
        if (ia == INT64_MIN) return dado_hard_err("OVF001", "integer negation overflow");
        return dado_int(-ia);
    }
    if (dado_is_float(a)) return dado_float(-dado_as_float(a));
    return dado_hard_err("TYP002", "invalid unary '-' operand");
}

static inline DadoVal dado_neg_borrow(DadoVal a) {
    if (dado_is_sint(a)) return dado_int(-dado_as_sint(a));
    return dado_neg_borrow_slow(a);
}

static inline DadoVal dado_neg(DadoVal a) {
    if (dado_is_sint(a)) return dado_int(-dado_as_sint(a));
    DadoVal r = dado_neg_borrow_slow(a);
    dado_release(a);
    return r;
}

static DadoVal dado_not_borrow_slow(DadoVal a) {
    if (dado_is_err(a)) return dado_retain(a);
    return dado_hard_err("TYP002", "invalid unary '!' operand");
}

static inline DadoVal dado_not_borrow(DadoVal a) {
    if (dado_is_bool(a)) return a ^ 1ULL;
    return dado_not_borrow_slow(a);
}

static inline DadoVal dado_not(DadoVal a) {
    if (dado_is_bool(a)) return a ^ 1ULL;
    DadoVal r = dado_not_borrow_slow(a);
    dado_release(a);
    return r;
}

/* Portable zero-UB 64-bit bitwise operations */
static inline int64_t dado_bit_not_i64(int64_t a) {
    uint64_t u = ~(uint64_t)a;
    int64_t r = 0;
    memcpy(&r, &u, sizeof(r));
    return r;
}

static inline int64_t dado_bit_and_i64(int64_t a, int64_t b) {
    uint64_t u = (uint64_t)a & (uint64_t)b;
    int64_t r = 0;
    memcpy(&r, &u, sizeof(r));
    return r;
}

static inline int64_t dado_bit_or_i64(int64_t a, int64_t b) {
    uint64_t u = (uint64_t)a | (uint64_t)b;
    int64_t r = 0;
    memcpy(&r, &u, sizeof(r));
    return r;
}

static inline int64_t dado_bit_xor_i64(int64_t a, int64_t b) {
    uint64_t u = (uint64_t)a ^ (uint64_t)b;
    int64_t r = 0;
    memcpy(&r, &u, sizeof(r));
    return r;
}

static inline int64_t dado_shl_i64(int64_t a, int64_t b, int* fault) {
    if (b < 0 || b >= 64) {
        if (fault) *fault = 1;
        return 0;
    }
    uint64_t u = (uint64_t)a << (unsigned)b;
    int64_t r = 0;
    memcpy(&r, &u, sizeof(r));
    return r;
}

static inline int64_t dado_shr_i64(int64_t a, int64_t b, int* fault) {
    if (b < 0 || b >= 64) {
        if (fault) *fault = 1;
        return 0;
    }
    uint64_t u = (uint64_t)a;
    uint64_t res_u = (a < 0 && b > 0) ? ~((~u) >> (unsigned)b) : (u >> (unsigned)b);
    int64_t r = 0;
    memcpy(&r, &res_u, sizeof(r));
    return r;
}

static DadoVal dado_bit_not_borrow(DadoVal a) {
    if (dado_is_hard_err(a)) return dado_retain(a);
    if (dado_is_int(a)) return dado_int(dado_bit_not_i64(dado_as_int(a)));
    return dado_hard_err("VM002", "bitwise '~' expects int");
}

static inline DadoVal dado_bit_not(DadoVal a) {
    if (dado_is_sint(a)) return dado_int(dado_bit_not_i64(dado_as_sint(a)));
    DadoVal r = dado_bit_not_borrow(a);
    dado_release(a);
    return r;
}

static DadoVal dado_bit_and_borrow(DadoVal a, DadoVal b) {
    if (dado_is_hard_err(a)) return dado_retain(a);
    if (dado_is_hard_err(b)) return dado_retain(b);
    if (dado_is_int(a) && dado_is_int(b)) return dado_int(dado_bit_and_i64(dado_as_int(a), dado_as_int(b)));
    return dado_hard_err("VM002", "bitwise '&' expects int operands");
}

static inline DadoVal dado_bit_and(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) return dado_int(dado_bit_and_i64(dado_as_sint(a), dado_as_sint(b)));
    DadoVal r = dado_bit_and_borrow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static DadoVal dado_bit_or_borrow(DadoVal a, DadoVal b) {
    if (dado_is_hard_err(a)) return dado_retain(a);
    if (dado_is_hard_err(b)) return dado_retain(b);
    if (dado_is_int(a) && dado_is_int(b)) return dado_int(dado_bit_or_i64(dado_as_int(a), dado_as_int(b)));
    return dado_hard_err("VM002", "bitwise '|' expects int operands");
}

static inline DadoVal dado_bit_or(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) return dado_int(dado_bit_or_i64(dado_as_sint(a), dado_as_sint(b)));
    DadoVal r = dado_bit_or_borrow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static DadoVal dado_bit_xor_borrow(DadoVal a, DadoVal b) {
    if (dado_is_hard_err(a)) return dado_retain(a);
    if (dado_is_hard_err(b)) return dado_retain(b);
    if (dado_is_int(a) && dado_is_int(b)) return dado_int(dado_bit_xor_i64(dado_as_int(a), dado_as_int(b)));
    return dado_hard_err("VM002", "bitwise '^' expects int operands");
}

static inline DadoVal dado_bit_xor(DadoVal a, DadoVal b) {
    if (dado_is_sint(a) && dado_is_sint(b)) return dado_int(dado_bit_xor_i64(dado_as_sint(a), dado_as_sint(b)));
    DadoVal r = dado_bit_xor_borrow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static DadoVal dado_shl_borrow(DadoVal a, DadoVal b) {
    if (dado_is_hard_err(a)) return dado_retain(a);
    if (dado_is_hard_err(b)) return dado_retain(b);
    if (dado_is_int(a) && dado_is_int(b)) {
        int fault = 0;
        int64_t r = dado_shl_i64(dado_as_int(a), dado_as_int(b), &fault);
        if (fault) return dado_hard_err("OVF001", "shift count out of range (0..63)");
        return dado_int(r);
    }
    return dado_hard_err("VM002", "bitwise '<<' expects int operands");
}

static inline DadoVal dado_shl(DadoVal a, DadoVal b) {
    DadoVal r = dado_shl_borrow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static DadoVal dado_shr_borrow(DadoVal a, DadoVal b) {
    if (dado_is_hard_err(a)) return dado_retain(a);
    if (dado_is_hard_err(b)) return dado_retain(b);
    if (dado_is_int(a) && dado_is_int(b)) {
        int fault = 0;
        int64_t r = dado_shr_i64(dado_as_int(a), dado_as_int(b), &fault);
        if (fault) return dado_hard_err("OVF001", "shift count out of range (0..63)");
        return dado_int(r);
    }
    return dado_hard_err("VM002", "bitwise '>>' expects int operands");
}

static inline DadoVal dado_shr(DadoVal a, DadoVal b) {
    DadoVal r = dado_shr_borrow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static bool dado_truthy_borrow(DadoVal v) {
    switch (dado_tag(v)) {
        case DADO_NONE:  return false;
        case DADO_BOOL:  return dado_as_bool(v);
        case DADO_INT:   return dado_as_int(v) != 0;
        case DADO_FLOAT: { double f = dado_as_float(v); return (f != 0.0) && !isnan(f); }
        case DADO_STR:
        case DADO_PATH:  return dado_as_str(v)->len > 0;
        case DADO_BYTES: return dado_as_bytes(v)->len > 0;
        case DADO_LIST:  return dado_as_list(v)->len > 0;
        case DADO_REC:   return dado_as_rec(v)->len > 0;
        default:         return true;
    }
}

static inline bool dado_truthy(DadoVal v) {
    bool res = dado_truthy_borrow(v);
    dado_release(v);
    return res;
}

/* Strict bool check for if / while / && / || (returns 1=true, 0=false, -1=err in *out_err) */
static int dado_expect_bool_slow(DadoVal v, const char* code, const char* msg, DadoVal* out_err, bool consume) {
    if (dado_is_err(v)) {
        *out_err = consume ? v : dado_retain(v);
        return -1;
    }
    if (consume) dado_release(v);
    *out_err = dado_hard_err(code ? code : "TYP004", msg ? msg : "condition requires bool");
    return -1;
}

static inline int dado_expect_bool_borrow(DadoVal v, const char* code, const char* msg, DadoVal* out_err) {
    if (v == DADO_VAL_TRUE)  { *out_err = DADO_VAL_NONE; return 1; }
    if (v == DADO_VAL_FALSE) { *out_err = DADO_VAL_NONE; return 0; }
    return dado_expect_bool_slow(v, code, msg, out_err, false);
}

static inline int dado_expect_bool(DadoVal v, const char* code, const char* msg, DadoVal* out_err) {
    if (v == DADO_VAL_TRUE)  { *out_err = DADO_VAL_NONE; return 1; }
    if (v == DADO_VAL_FALSE) { *out_err = DADO_VAL_NONE; return 0; }
    return dado_expect_bool_slow(v, code, msg, out_err, true);
}

/* Field access, .len, indexing, slicing (with inline borrow fast paths!) */
static DadoVal dado_get_len_slow_borrow(DadoVal obj) {
    if (dado_is_err(obj)) return dado_retain(obj);
    if (dado_is_list(obj)) return dado_int((int64_t)dado_as_list(obj)->len);
    if (dado_is_bytes(obj)) return dado_int((int64_t)dado_as_bytes(obj)->len);
    if (dado_is_strlike_v(obj)) return dado_int((int64_t)dado_utf8_char_count(dado_as_str(obj)));
    if (dado_is_rec(obj)) {
        const DadoRec* r = dado_as_rec(obj);
        const DadoVal* fv = dado_rec_get_cstr(r, "len");
        return fv ? dado_retain(*fv) : dado_int((int64_t)r->len);
    }
    return dado_hard_err("FLD003", "cannot access '.len' on value");
}

static inline DadoVal dado_get_len_borrow(DadoVal obj) {
    if (dado_is_list(obj)) return dado_int((int64_t)dado_as_list(obj)->len);
    if (dado_is_bytes(obj)) return dado_int((int64_t)dado_as_bytes(obj)->len);
    if (dado_is_str(obj)) {
        const DadoStr* s = dado_as_str(obj);
        if (s->is_ascii == 1u) return dado_int((int64_t)s->len);
    }
    return dado_get_len_slow_borrow(obj);
}

static inline DadoVal dado_get_len(DadoVal obj) {
    DadoVal res = dado_get_len_borrow(obj);
    dado_release(obj);
    return res;
}

static DadoVal dado_get_field_rec_slow(const DadoRec* r, const DadoStr* key) {
    int32_t idx = dado_rec_find_str(r, key);
    if (idx >= 0) return dado_retain(r->entries[idx].val);
    if (key->len == 3 && memcmp(key->data, "len", 3) == 0) {
        return dado_int((int64_t)r->len);
    }
    return dado_hard_err("FLD002", "record has no such field");
}

static DadoVal dado_get_field_str_slow_borrow(DadoVal obj, const DadoStr* key) {
    if (dado_is_err(obj)) {
        const DadoErr* e = dado_as_err(obj);
        if (e->is_hard) return dado_retain(obj);
        if (key->len == 4 && memcmp(key->data, "code", 4) == 0) {
            return dado_val_from_str(dado_str_retain(e->code));
        }
        if (key->len == 6 && memcmp(key->data, "detail", 6) == 0) {
            return dado_retain(e->detail);
        }
        return dado_hard_err("FLD003", "cannot access field on err");
    }
    if (key->len == 3 && memcmp(key->data, "len", 3) == 0) {
        return dado_get_len_borrow(obj);
    }
    return dado_hard_err("FLD003", "cannot access field on value");
}

static inline DadoVal dado_get_field_str_borrow(DadoVal obj, const DadoStr* key) {
    if (dado_is_rec(obj)) {
        const DadoRec* r = dado_as_rec(obj);
        if (r->bucket_cap == 0u) {
            for (uint32_t i = 0; i < r->len; i++) {
                if (r->entries[i].key == key) return dado_retain(r->entries[i].val);
            }
        }
        return dado_get_field_rec_slow(r, key);
    }
    return dado_get_field_str_slow_borrow(obj, key);
}

static inline DadoVal dado_get_field_str(DadoVal obj, const DadoStr* key) {
    DadoVal res = dado_get_field_str_borrow(obj, key);
    dado_release(obj);
    return res;
}

static DadoVal dado_get_field(DadoVal obj, const char* key) {
    if (dado_is_err(obj)) {
        const DadoErr* e = dado_as_err(obj);
        if (e->is_hard) return obj;
        if (strcmp(key, "code") == 0) {
            DadoVal res = dado_val_from_str(dado_str_retain(e->code));
            dado_release(obj);
            return res;
        }
        if (strcmp(key, "detail") == 0) {
            DadoVal res = dado_retain(e->detail);
            dado_release(obj);
            return res;
        }
        dado_release(obj);
        return dado_hard_err("FLD003", "cannot access field on err");
    }
    if (dado_is_rec(obj)) {
        const DadoRec* r = dado_as_rec(obj);
        int32_t idx = dado_rec_find_cstr(r, key, strlen(key));
        if (idx >= 0) {
            DadoVal res = dado_retain(r->entries[idx].val);
            dado_release(obj);
            return res;
        }
        if (strcmp(key, "len") == 0) {
            int64_t n = (int64_t)r->len;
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

static DadoVal dado_index_slow_borrow(DadoVal obj, DadoVal idx) {
    if (dado_is_err(obj)) return dado_retain(obj);
    if (dado_is_err(idx)) return dado_retain(idx);
    if (dado_is_list(obj) && dado_is_int(idx)) {
        const DadoList* l = dado_as_list(obj);
        int64_t i = dado_as_int(idx);
        if (i < 0 || (uint64_t)i >= (uint64_t)l->len) {
            return dado_hard_err("IDX001", "index out of bounds");
        }
        return dado_retain(l->items[(uint32_t)i]);
    }
    if (dado_is_bytes(obj) && dado_is_int(idx)) {
        const DadoBytes* b = dado_as_bytes(obj);
        int64_t i = dado_as_int(idx);
        if (i < 0 || (uint64_t)i >= (uint64_t)b->len) {
            return dado_hard_err("VM003", "bytes index out of bounds");
        }
        return dado_sint((int64_t)b->buf->data[b->offset + (size_t)i]);
    }
    if (dado_is_strlike_v(obj) && dado_is_int(idx)) {
        int64_t i = dado_as_int(idx);
        const DadoStr* s = dado_as_str(obj);
        if (i >= 0 && (uint64_t)i < (uint64_t)s->len) {
            if (dado_str_is_ascii(s)) {
                return dado_val_str_static(dado_str_ascii_char((uint8_t)s->data[(uint32_t)i]));
            }
            size_t pos = 0;
            int64_t cur = 0;
            while (pos < s->len) {
                size_t start_p = pos;
                (void)dado_utf8_decode_one(s->data, s->len, &pos);
                if (cur == i) {
                    return dado_val_str_len(s->data + start_p, pos - start_p);
                }
                cur++;
            }
        }
        return dado_hard_err("IDX001", "string index out of bounds");
    }
    if (dado_is_rec(obj) && dado_is_strlike_v(idx)) {
        const DadoRec* r = dado_as_rec(obj);
        int32_t pos = dado_rec_find_str(r, dado_as_str(idx));
        return pos >= 0 ? dado_retain(r->entries[pos].val) : DADO_VAL_NONE;
    }
    return dado_hard_err("IDX002", "invalid index operation");
}

static inline DadoVal dado_index_borrow(DadoVal obj, DadoVal idx) {
    if (dado_is_list(obj) && dado_is_sint(idx)) {
        const DadoList* l = dado_as_list(obj);
        int64_t i = dado_as_sint(idx);
        if ((uint64_t)i < (uint64_t)l->len) {
            return dado_retain(l->items[(uint32_t)i]);
        }
        return dado_hard_err("IDX001", "index out of bounds");
    }
    return dado_index_slow_borrow(obj, idx);
}

static inline DadoVal dado_index(DadoVal obj, DadoVal idx) {
    DadoVal res = dado_index_borrow(obj, idx);
    dado_release(obj);
    dado_release(idx);
    return res;
}

static DadoVal dado_str_slice_impl(const DadoStr* s, bool has_start, int64_t start, bool has_end, int64_t end) {
    int64_t s_clamped = (has_start && start > 0) ? start : 0;
    if ((uint64_t)s_clamped >= (uint64_t)s->len) {
        return dado_val_str_static(dado_str_empty());
    }
    if (has_end && end <= s_clamped) {
        return dado_val_str_static(dado_str_empty());
    }
    if (dado_str_is_ascii(s)) {
        size_t s_idx = (size_t)s_clamped;
        size_t e_idx = s->len;
        if (has_end && (uint64_t)end < (uint64_t)e_idx) e_idx = (size_t)end;
        if (e_idx <= s_idx) return dado_val_str_static(dado_str_empty());
        return dado_val_str_len(s->data + s_idx, e_idx - s_idx);
    }
    size_t slen = s->len;
    const unsigned char* bytes = (const unsigned char*)s->data;
    size_t pos = 0;
    int64_t ch_idx = 0;
    if (dado_utf8_slice_cache.str == (const void*)s && s_clamped >= dado_utf8_slice_cache.ch_idx) {
        pos = dado_utf8_slice_cache.byte_pos;
        ch_idx = dado_utf8_slice_cache.ch_idx;
    }
    while (pos < slen && ch_idx < s_clamped) {
        if (bytes[pos] < 0x80u) pos++;
        else (void)dado_utf8_decode_one(s->data, slen, &pos);
        ch_idx++;
    }
    if (pos >= slen) {
        dado_utf8_slice_cache.str = (const void*)s;
        dado_utf8_slice_cache.ch_idx = ch_idx;
        dado_utf8_slice_cache.byte_pos = pos;
        return dado_val_str_static(dado_str_empty());
    }
    size_t start_byte = pos;
    if (!has_end) {
        dado_utf8_slice_cache.str = (const void*)s;
        dado_utf8_slice_cache.ch_idx = ch_idx;
        dado_utf8_slice_cache.byte_pos = pos;
        return dado_val_str_len(s->data + start_byte, slen - start_byte);
    }
    while (pos < slen && ch_idx < end) {
        if (bytes[pos] < 0x80u) pos++;
        else (void)dado_utf8_decode_one(s->data, slen, &pos);
        ch_idx++;
    }
    dado_utf8_slice_cache.str = (const void*)s;
    dado_utf8_slice_cache.ch_idx = ch_idx;
    dado_utf8_slice_cache.byte_pos = pos;
    return dado_val_str_len(s->data + start_byte, pos - start_byte);
}

static DadoVal dado_slice(DadoVal obj, bool has_start, int64_t start, bool has_end, int64_t end) {
    if (dado_is_err(obj)) return obj;
    if (dado_is_list(obj)) {
        const DadoList* l = dado_as_list(obj);
        int64_t len = (int64_t)l->len;
        int64_t s_i = has_start ? start : 0;
        if (s_i < 0) s_i = 0;
        if (s_i > len) s_i = len;
        int64_t e_i = has_end ? end : len;
        if (e_i < s_i) e_i = s_i;
        if (e_i > len) e_i = len;
        uint32_t count = (uint32_t)(e_i - s_i);
        DadoVal out = dado_val_list(count);
        DadoList* ol = dado_as_list(out);
        for (uint32_t i = 0; i < count; i++) {
            ol->items[i] = dado_retain(l->items[(uint32_t)s_i + i]);
        }
        ol->len = count;
        dado_release(obj);
        return out;
    }
    if (dado_is_strlike_v(obj)) {
        DadoVal out = dado_str_slice_impl(dado_as_str(obj), has_start, start, has_end, end);
        dado_release(obj);
        return out;
    }
    if (dado_is_bytes(obj)) {
        DadoVal out = dado_bytes_slice_raw(dado_as_bytes(obj), has_start, start, has_end, end);
        dado_release(obj);
        return out;
    }
    dado_release(obj);
    return dado_hard_err("IDX002", "cannot slice value");
}

/* Unified for-loop iteration helpers for list<T> and bytes */
static inline bool dado_is_iterable(DadoVal v) {
    return dado_is_list(v) || dado_is_bytes(v);
}

static inline size_t dado_iter_len(DadoVal v) {
    return dado_is_list(v) ? (size_t)dado_as_list(v)->len : dado_as_bytes(v)->len;
}

static inline DadoVal dado_iter_get(DadoVal v, size_t idx) {
    if (dado_is_list(v)) return dado_retain(dado_as_list(v)->items[idx]);
    const DadoBytes* b = dado_as_bytes(v);
    return dado_sint((int64_t)b->buf->data[b->offset + idx]);
}

/* Strict RFC 4648 standard Base64 encoder/decoder */
static void dado_b64_encode_buf(DadoBuf* out, const uint8_t* input, size_t len) {
    static const char B64_TBL[65] =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    if (len == 0u || !input) return;
    size_t out_len = ((len + 2u) / 3u) * 4u;
    dado_buf_reserve(out, out_len);
    size_t i = 0u;
    while (i + 3u <= len) {
        uint8_t b0 = input[i];
        uint8_t b1 = input[i + 1u];
        uint8_t b2 = input[i + 2u];
        out->data[out->len++] = B64_TBL[b0 >> 2];
        out->data[out->len++] = B64_TBL[((b0 & 0x03u) << 4) | (b1 >> 4)];
        out->data[out->len++] = B64_TBL[((b1 & 0x0Fu) << 2) | (b2 >> 6)];
        out->data[out->len++] = B64_TBL[b2 & 0x3Fu];
        i += 3u;
    }
    size_t rem = len - i;
    if (rem == 1u) {
        uint8_t b0 = input[i];
        out->data[out->len++] = B64_TBL[b0 >> 2];
        out->data[out->len++] = B64_TBL[(b0 & 0x03u) << 4];
        out->data[out->len++] = '=';
        out->data[out->len++] = '=';
    } else if (rem == 2u) {
        uint8_t b0 = input[i];
        uint8_t b1 = input[i + 1u];
        out->data[out->len++] = B64_TBL[b0 >> 2];
        out->data[out->len++] = B64_TBL[((b0 & 0x03u) << 4) | (b1 >> 4)];
        out->data[out->len++] = B64_TBL[(b1 & 0x0Fu) << 2];
        out->data[out->len++] = '=';
    }
    out->data[out->len] = '\0';
}

static inline int dado_b64_val(unsigned char c) {
    if (c >= 'A' && c <= 'Z') return (int)(c - 'A');
    if (c >= 'a' && c <= 'z') return (int)(c - 'a' + 26);
    if (c >= '0' && c <= '9') return (int)(c - '0' + 52);
    if (c == '+') return 62;
    if (c == '/') return 63;
    return -1;
}

static bool dado_b64_decode_raw(const char* input, size_t len, uint8_t** out_data, size_t* out_len, char* err_buf, size_t err_cap) {
    *out_data = NULL;
    *out_len = 0u;
    if (len == 0u) return true;
    if ((len % 4u) != 0u) {
        if (err_buf && err_cap > 0u) snprintf(err_buf, err_cap, "invalid base64 length %zu (must be a multiple of 4)", len);
        return false;
    }
    size_t chunks = len / 4u;
    size_t max_out = chunks * 3u;
    uint8_t* buf = (uint8_t*)dado_malloc(max_out);
    size_t pos = 0u;
    for (size_t ci = 0u; ci < chunks; ci++) {
        size_t base = ci * 4u;
        unsigned char c0 = (unsigned char)input[base];
        unsigned char c1 = (unsigned char)input[base + 1u];
        unsigned char c2 = (unsigned char)input[base + 2u];
        unsigned char c3 = (unsigned char)input[base + 3u];
        bool is_last = (ci + 1u == chunks);
        int v0 = dado_b64_val(c0);
        if (v0 < 0) {
            dado_free(buf);
            if (err_buf && err_cap > 0u) snprintf(err_buf, err_cap, "invalid base64 character at offset %zu", base);
            return false;
        }
        int v1 = dado_b64_val(c1);
        if (v1 < 0) {
            dado_free(buf);
            if (err_buf && err_cap > 0u) snprintf(err_buf, err_cap, "invalid base64 character at offset %zu", base + 1u);
            return false;
        }
        if (c2 == '=') {
            if (!is_last || c3 != '=') {
                dado_free(buf);
                if (err_buf && err_cap > 0u) snprintf(err_buf, err_cap, "invalid base64 padding at offset %zu", base + 2u);
                return false;
            }
            if ((v1 & 0x0F) != 0) {
                dado_free(buf);
                if (err_buf && err_cap > 0u) snprintf(err_buf, err_cap, "non-canonical base64 padding bits");
                return false;
            }
            buf[pos++] = (uint8_t)((v0 << 2) | (v1 >> 4));
        } else if (c3 == '=') {
            if (!is_last) {
                dado_free(buf);
                if (err_buf && err_cap > 0u) snprintf(err_buf, err_cap, "invalid base64 padding at offset %zu", base + 3u);
                return false;
            }
            int v2 = dado_b64_val(c2);
            if (v2 < 0) {
                dado_free(buf);
                if (err_buf && err_cap > 0u) snprintf(err_buf, err_cap, "invalid base64 character at offset %zu", base + 2u);
                return false;
            }
            if ((v2 & 0x03) != 0) {
                dado_free(buf);
                if (err_buf && err_cap > 0u) snprintf(err_buf, err_cap, "non-canonical base64 padding bits");
                return false;
            }
            buf[pos++] = (uint8_t)((v0 << 2) | (v1 >> 4));
            buf[pos++] = (uint8_t)(((v1 & 0x0F) << 4) | (v2 >> 2));
        } else {
            int v2 = dado_b64_val(c2);
            if (v2 < 0) {
                dado_free(buf);
                if (err_buf && err_cap > 0u) snprintf(err_buf, err_cap, "invalid base64 character at offset %zu", base + 2u);
                return false;
            }
            int v3 = dado_b64_val(c3);
            if (v3 < 0) {
                dado_free(buf);
                if (err_buf && err_cap > 0u) snprintf(err_buf, err_cap, "invalid base64 character at offset %zu", base + 3u);
                return false;
            }
            buf[pos++] = (uint8_t)((v0 << 2) | (v1 >> 4));
            buf[pos++] = (uint8_t)(((v1 & 0x0F) << 4) | (v2 >> 2));
            buf[pos++] = (uint8_t)(((v2 & 0x03) << 6) | v3);
        }
    }
    *out_data = buf;
    *out_len = pos;
    return true;
}

/* Display / f-string / conversion helpers */
static void dado_write_handle_display(DadoBuf* b, const DadoHandle* h) {
    if (h->closed) {
        dado_buf_printf(b, "<handle:%s#%llu:closed>", h->tag, (unsigned long long)h->id);
    } else {
        dado_buf_printf(b, "<handle:%s#%llu>", h->tag, (unsigned long long)h->id);
    }
}

static void dado_write_display_val(DadoBuf* b, const DadoVal* vp) {
    DadoVal v = *vp;
    if (dado_is_strlike_v(v)) {
        const DadoStr* s = dado_as_str(v);
        dado_buf_push_mem(b, s->data, s->len);
    } else if (dado_is_bytes(v)) {
        const DadoBytes* bv = dado_as_bytes(v);
        dado_b64_encode_buf(b, bv->len > 0u ? (bv->buf->data + bv->offset) : NULL, bv->len);
    } else if (dado_is_handle(v)) {
        dado_write_handle_display(b, dado_as_handle(v));
    } else if (dado_is_cont(v)) {
        dado_buf_push_mem(b, "<continuation>", 14);
    } else if (dado_is_none(v)) {
        dado_buf_push_mem(b, "none", 4);
    } else {
        dado_json_write_val(b, vp, false, 0);
    }
}

static DadoVal dado_to_str(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    if (dado_is_str(v)) return v;
    if (dado_is_path(v)) return dado_val_as_str_tag(v);
    if (dado_is_bytes(v)) {
        const DadoBytes* bv = dado_as_bytes(v);
        DadoBuf b;
        dado_buf_init(&b);
        dado_b64_encode_buf(&b, bv->len > 0u ? (bv->buf->data + bv->offset) : NULL, bv->len);
        dado_release(v);
        return dado_val_from_str(dado_str_from_buf(&b));
    }
    if (dado_is_handle(v)) {
        DadoBuf b;
        dado_buf_init(&b);
        dado_write_handle_display(&b, dado_as_handle(v));
        dado_release(v);
        return dado_val_from_str(dado_str_from_buf(&b));
    }
    if (dado_is_cont(v)) {
        dado_release(v);
        return dado_val_str("<continuation>");
    }
    if (dado_is_none(v)) return dado_val_str("none");
    DadoBuf b;
    dado_buf_init(&b);
    dado_json_write_val(&b, &v, false, 0);
    dado_release(v);
    return dado_val_from_str(dado_str_from_buf(&b));
}

static DadoVal dado_fmt_concat_n(int count, DadoVal* parts) {
    DadoBuf b;
    dado_buf_init(&b);
    DadoVal err = DADO_VAL_NONE;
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
    return dado_val_from_str(dado_str_from_buf(&b));
}

static DadoVal dado_fmt_concat(int count, ...) {
    DadoBuf b;
    dado_buf_init(&b);
    DadoVal err = DADO_VAL_NONE;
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
    return dado_val_from_str(dado_str_from_buf(&b));
}

static DadoVal dado_to_bool(DadoVal v) {
    if (dado_is_err(v)) return v;
    return dado_bool(dado_truthy(v));
}

static DadoVal dado_to_path(DadoVal v) {
    if (dado_is_err(v)) return v;
    if (dado_is_path(v)) return v;
    if (dado_is_str(v)) return dado_val_as_path_tag(v);
    DadoVal s = dado_to_str(v);
    if (dado_is_str(s)) return dado_val_as_path_tag(s);
    return s;
}

/* Variant matching helper (matches DadoVar, unit string, or single-key externally-tagged record) */
static int dado_match_variant_str(DadoVal v, const DadoStr* tag, bool has_payload, DadoVal* out_payload) {
    if (dado_is_hard_err(v)) {
        *out_payload = v;
        return -1;
    }
    if (dado_is_variant(v)) {
        DadoVar* vd = dado_as_var(v);
        if (dado_str_eq(vd->tag, tag) && (vd->has_payload != 0u) == has_payload) {
            if (has_payload) {
                if (vd->rc == 1u) {
                    *out_payload = vd->payload;
                    dado_str_release(vd->tag);
                    dado_pool_free(vd, sizeof(DadoVar));
                } else {
                    *out_payload = dado_retain(vd->payload);
                    vd->rc--;
                }
            } else {
                *out_payload = DADO_VAL_NONE;
                dado_release(v);
            }
            return 1;
        }
        return 0;
    }
    if (!has_payload && dado_is_str(v)) {
        if (dado_str_eq(dado_as_str(v), tag)) {
            *out_payload = DADO_VAL_NONE;
            dado_release(v);
            return 1;
        }
        return 0;
    }
    if (has_payload && dado_is_rec(v)) {
        const DadoRec* r = dado_as_rec(v);
        if (r->len == 1u && dado_str_eq(r->entries[0].key, tag)) {
            *out_payload = dado_retain(r->entries[0].val);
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
    if (dado_is_variant(v)) {
        DadoVar* vd = dado_as_var(v);
        if (dado_str_eq_cstr(vd->tag, tag, tlen) && (vd->has_payload != 0u) == has_payload) {
            if (has_payload) {
                if (vd->rc == 1u) {
                    *out_payload = vd->payload;
                    dado_str_release(vd->tag);
                    dado_pool_free(vd, sizeof(DadoVar));
                } else {
                    *out_payload = dado_retain(vd->payload);
                    vd->rc--;
                }
            } else {
                *out_payload = DADO_VAL_NONE;
                dado_release(v);
            }
            return 1;
        }
        return 0;
    }
    if (!has_payload && dado_is_str(v)) {
        if (dado_str_eq_cstr(dado_as_str(v), tag, tlen)) {
            *out_payload = DADO_VAL_NONE;
            dado_release(v);
            return 1;
        }
        return 0;
    }
    if (has_payload && dado_is_rec(v)) {
        const DadoRec* r = dado_as_rec(v);
        if (r->len == 1u && dado_str_eq_cstr(r->entries[0].key, tag, tlen)) {
            *out_payload = dado_retain(r->entries[0].val);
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
    dado_buf_reserve(b, len + 2u);
    b->data[b->len++] = '"';
    size_t i = 0;
    while (i < len) {
        size_t start = i;
        while (i < len) {
            unsigned char c = (unsigned char)s[i];
            if (c < 0x20u || c == '"' || c == '\\') break;
            i++;
        }
        if (i > start) {
            dado_buf_push_mem(b, s + start, i - start);
        }
        if (i < len) {
            unsigned char c = (unsigned char)s[i++];
            switch (c) {
                case '"':  dado_buf_push_mem(b, "\\\"", 2); break;
                case '\\': dado_buf_push_mem(b, "\\\\", 2); break;
                case '\b': dado_buf_push_mem(b, "\\b", 2); break;
                case '\f': dado_buf_push_mem(b, "\\f", 2); break;
                case '\n': dado_buf_push_mem(b, "\\n", 2); break;
                case '\r': dado_buf_push_mem(b, "\\r", 2); break;
                case '\t': dado_buf_push_mem(b, "\\t", 2); break;
                default: {
                    char esc[7];
                    snprintf(esc, sizeof(esc), "\\u%04x", (unsigned)c);
                    dado_buf_push_mem(b, esc, 6);
                    break;
                }
            }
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

static void dado_json_write_val(DadoBuf* b, const DadoVal* vp, bool pretty, int indent) {
    DadoVal v = *vp;
    switch (dado_tag(v)) {
        case DADO_NONE:
            dado_buf_push_mem(b, "null", 4);
            break;
        case DADO_BOOL:
            if (dado_as_bool(v)) dado_buf_push_mem(b, "true", 4);
            else dado_buf_push_mem(b, "false", 5);
            break;
        case DADO_INT:
            dado_buf_push_i64(b, dado_as_int(v));
            break;
        case DADO_FLOAT:
            dado_json_write_float(b, dado_as_float(v));
            break;
        case DADO_STR:
        case DADO_PATH: {
            const DadoStr* s = dado_as_str(v);
            dado_json_write_str(b, s->data, s->len);
            break;
        }
        case DADO_BYTES: {
            const DadoBytes* bv = dado_as_bytes(v);
            dado_buf_push_char(b, '"');
            dado_b64_encode_buf(b, bv->len > 0u ? (bv->buf->data + bv->offset) : NULL, bv->len);
            dado_buf_push_char(b, '"');
            break;
        }
        case DADO_LIST: {
            const DadoList* l = dado_as_list(v);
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
            const DadoRec* r = dado_as_rec(v);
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
            dado_json_write_val(b, &dado_as_ok(v)->val, pretty, indent);
            break;
        case DADO_ERR: {
            const DadoErr* e = dado_as_err(v);
            dado_buf_push_char(b, '{');
            if (pretty) dado_json_write_indent(b, indent + 1);
            dado_buf_push_mem(b, "\"err\"", 5);
            if (pretty) dado_buf_push_mem(b, ": ", 2);
            else dado_buf_push_char(b, ':');
            dado_json_write_str(b, e->code->data, e->code->len);
            if (!dado_is_none(e->detail)) {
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
            const DadoVar* vd = dado_as_var(v);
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
        case DADO_HANDLE: {
            DadoBuf hb;
            dado_buf_init(&hb);
            dado_write_handle_display(&hb, dado_as_handle(v));
            dado_json_write_str(b, hb.data ? hb.data : "", hb.len);
            dado_buf_free(&hb);
            break;
        }
        case DADO_CONT:
            dado_buf_push_mem(b, "\"<continuation>\"", 16);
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
            dado_list_push_raw(dado_as_list(list), elem);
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
            dado_rec_put_owned(dado_as_rec(rec), key, val);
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
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "data.from_json expects text: str");
    }
    DadoVal parsed = DADO_VAL_NONE;
    const char* err = NULL;
    const DadoStr* ts = dado_as_str(text);
    bool ok = dado_json_parse_cstr(ts->data, ts->len, &parsed, &err);
    dado_release(text);
    if (!ok) return dado_val_err_msg("json_parse_err", err ? err : "invalid JSON");
    return dado_val_ok(parsed);
}

static DadoVal dado_data_to_json(DadoVal value, DadoVal pretty_val) {
    if (dado_is_hard_err(value)) { dado_release(pretty_val); return value; }
    if (dado_is_err(pretty_val)) { dado_release(value); return pretty_val; }
    if (dado_contains_handle(value)) {
        dado_release(value);
        dado_release(pretty_val);
        return dado_hard_err("ISO005", "opaque handle cannot be serialized to JSON");
    }
    if (dado_contains_cont(value)) {
        dado_release(value);
        dado_release(pretty_val);
        return dado_hard_err("EFF003", "effect continuation cannot be serialized to JSON");
    }
    bool pretty = dado_is_bool(pretty_val) ? dado_as_bool(pretty_val) : false;
    dado_release(pretty_val);
    DadoBuf b;
    dado_buf_init(&b);
    if (dado_is_rec(value) || dado_is_list(value)) {
        dado_buf_reserve(&b, 4096u);
    }
    dado_json_write_val(&b, &value, pretty, 0);
    dado_release(value);
    return dado_val_ok(dado_val_from_str(dado_str_from_buf(&b)));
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
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "data.from_csv expects text: str");
    }
    const char* s = dado_as_str(text)->data;
    size_t len = dado_as_str(text)->len;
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
                dado_list_push_raw(dado_as_list(cur_row), dado_val_str_len(cp, clen));
                cell.len = 0;
            } else if (c == '\r' || c == '\n') {
                if (c == '\r' && i < len && s[i] == '\n') i++;
                const char* cp; size_t clen;
                dado_csv_trim_cell(&cell, &cp, &clen);
                dado_list_push_raw(dado_as_list(cur_row), dado_val_str_len(cp, clen));
                cell.len = 0;
                bool all_empty = true;
                DadoList* crl = dado_as_list(cur_row);
                for (uint32_t k = 0; k < crl->len; k++) {
                    if (dado_as_str(crl->items[k])->len > 0) { all_empty = false; break; }
                }
                if (!all_empty) {
                    dado_list_push_raw(dado_as_list(raw_rows), cur_row);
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
    if (cell.len > 0 || dado_as_list(cur_row)->len > 0) {
        const char* cp; size_t clen;
        dado_csv_trim_cell(&cell, &cp, &clen);
        dado_list_push_raw(dado_as_list(cur_row), dado_val_str_len(cp, clen));
        dado_list_push_raw(dado_as_list(raw_rows), cur_row);
    } else {
        dado_release(cur_row);
    }
    dado_buf_free(&cell);
    dado_release(text);

    DadoVal out_rows = dado_val_list(0);
    DadoList* rrl = dado_as_list(raw_rows);
    if (rrl->len > 0) {
        DadoList* headers = dado_as_list(rrl->items[0]);
        for (uint32_t r = 1; r < rrl->len; r++) {
            DadoList* cols = dado_as_list(rrl->items[r]);
            bool all_empty = true;
            for (uint32_t k = 0; k < cols->len; k++) {
                if (dado_as_str(cols->items[k])->len > 0) { all_empty = false; break; }
            }
            if (all_empty) continue;
            DadoVal rec = dado_val_rec();
            for (uint32_t c = 0; c < headers->len; c++) {
                DadoStr* hk = dado_str_retain(dado_as_str(headers->items[c]));
                DadoVal val = c < cols->len ? dado_retain(cols->items[c]) : dado_val_str_static(dado_str_empty());
                dado_rec_put_owned(dado_as_rec(rec), hk, val);
            }
            dado_list_push_raw(dado_as_list(out_rows), rec);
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
    if (dado_contains_handle(rows)) {
        dado_release(rows);
        return dado_hard_err("ISO005", "opaque handle cannot be serialized to CSV");
    }
    if (dado_contains_cont(rows)) {
        dado_release(rows);
        return dado_hard_err("EFF003", "effect continuation cannot be serialized to CSV");
    }
    if (!dado_is_list(rows)) {
        dado_release(rows);
        return dado_hard_err("ARG_ERR", "data.to_csv expects rows: list<record>");
    }
    const DadoList* l = dado_as_list(rows);
    if (l->len == 0) {
        dado_release(rows);
        return dado_val_ok(dado_val_str_static(dado_str_empty()));
    }
    /* Collect unique sorted headers (matching host.rs BTreeSet) */
    DadoVal hset = dado_val_rec();
    DadoRec* hsr = dado_as_rec(hset);
    for (uint32_t i = 0; i < l->len; i++) {
        if (dado_is_rec(l->items[i])) {
            const DadoRec* r = dado_as_rec(l->items[i]);
            for (uint32_t j = 0; j < r->len; j++) {
                dado_rec_put_owned(hsr, dado_str_retain(r->entries[j].key), DADO_VAL_NONE);
            }
        }
    }
    uint32_t hcount = hsr->len;
    DadoStr** headers = hcount > 0 ? (DadoStr**)dado_malloc(dado_checked_mul_sz((size_t)hcount, sizeof(DadoStr*))) : NULL;
    for (uint32_t i = 0; i < hcount; i++) headers[i] = hsr->entries[i].key;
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
        if (!dado_is_rec(l->items[i])) continue;
        const DadoRec* r = dado_as_rec(l->items[i]);
        for (uint32_t j = 0; j < hcount; j++) {
            if (j > 0) dado_buf_push_char(&out, ',');
            int32_t idx = dado_rec_find_str(r, headers[j]);
            if (idx >= 0) {
                const DadoVal* fv = &r->entries[idx].val;
                if (dado_val_is_strlike(fv)) {
                    const DadoStr* fs = dado_as_str(*fv);
                    dado_csv_write_escaped(&out, fs->data, fs->len);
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
    return dado_val_ok(dado_val_from_str(dado_str_from_buf(&out)));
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
            dado_list_push_raw(dado_as_list(list), el);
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
            dado_rec_put_owned(dado_as_rec(rec), k, v);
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
                DadoRec* ret = dado_as_rec(item);
                dado_list_push_raw(dado_as_list(arr), item);
                dado_rec_put_owned(cur, dado_str_retain(keys[i]), arr);
                return ret;
            }
            if (!dado_is_list(cur->entries[idx].val)) return NULL;
            DadoVal item = dado_val_rec();
            DadoRec* ret = dado_as_rec(item);
            dado_list_push_raw(dado_as_list(cur->entries[idx].val), item);
            return ret;
        }
        if (idx < 0) {
            DadoVal sub = dado_val_rec();
            DadoRec* next = dado_as_rec(sub);
            dado_rec_put_owned(cur, dado_str_retain(keys[i]), sub);
            cur = next;
        } else {
            DadoVal v = cur->entries[idx].val;
            if (dado_is_rec(v)) {
                cur = dado_as_rec(v);
            } else if (dado_is_list(v) && dado_as_list(v)->len > 0 &&
                       dado_is_rec(dado_as_list(v)->items[dado_as_list(v)->len - 1])) {
                DadoList* vl = dado_as_list(v);
                cur = dado_as_rec(vl->items[vl->len - 1]);
            } else {
                return NULL;
            }
        }
    }
    return cur;
}

static DadoVal dado_data_from_toml(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "data.from_toml expects text: str");
    }
    DadoTomlParser p;
    p.s = dado_as_str(text)->data;
    p.len = dado_as_str(text)->len;
    p.pos = 0;
    p.err = "invalid TOML";

    DadoVal root = dado_val_rec();
    DadoRec* cur_tbl = dado_as_rec(root);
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
                cur_tbl = dado_tp_ensure_table(dado_as_rec(root), path, npath, is_arr);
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

static void dado_toml_write_inline(DadoBuf* b, const DadoVal* vp) {
    DadoVal v = *vp;
    switch (dado_tag(v)) {
        case DADO_BOOL:
            dado_buf_push_cstr(b, dado_as_bool(v) ? "true" : "false");
            break;
        case DADO_INT:
            dado_buf_push_i64(b, dado_as_int(v));
            break;
        case DADO_FLOAT:
            dado_json_write_float(b, dado_as_float(v));
            break;
        case DADO_STR:
        case DADO_PATH: {
            const DadoStr* s = dado_as_str(v);
            dado_json_write_str(b, s->data, s->len);
            break;
        }
        case DADO_BYTES: {
            const DadoBytes* bv = dado_as_bytes(v);
            dado_buf_push_char(b, '"');
            dado_b64_encode_buf(b, bv->len > 0u ? (bv->buf->data + bv->offset) : NULL, bv->len);
            dado_buf_push_char(b, '"');
            break;
        }
        case DADO_LIST: {
            const DadoList* l = dado_as_list(v);
            dado_buf_push_char(b, '[');
            for (uint32_t i = 0; i < l->len; i++) {
                if (i > 0) dado_buf_push_mem(b, ", ", 2);
                dado_toml_write_inline(b, &l->items[i]);
            }
            dado_buf_push_char(b, ']');
            break;
        }
        case DADO_REC: {
            const DadoRec* r = dado_as_rec(v);
            dado_buf_push_mem(b, "{ ", 2);
            for (uint32_t i = 0; i < r->len; i++) {
                if (i > 0) dado_buf_push_mem(b, ", ", 2);
                dado_toml_write_key(b, r->entries[i].key);
                dado_buf_push_mem(b, " = ", 3);
                dado_toml_write_inline(b, &r->entries[i].val);
            }
            dado_buf_push_mem(b, " }", 2);
            break;
        }
        case DADO_VARIANT: {
            const DadoVar* vd = dado_as_var(v);
            if (!vd->has_payload) {
                dado_json_write_str(b, vd->tag->data, vd->tag->len);
            } else {
                dado_buf_push_mem(b, "{ ", 2);
                dado_toml_write_key(b, vd->tag);
                dado_buf_push_mem(b, " = ", 3);
                dado_toml_write_inline(b, &vd->payload);
                dado_buf_push_mem(b, " }", 2);
            }
            break;
        }
        default:
            dado_buf_push_mem(b, "\"\"", 2);
            break;
    }
}

static void dado_toml_write_table(DadoBuf* b, const DadoRec* r, const char* prefix) {
    /* Scalar and non-table entries first */
    for (uint32_t i = 0; i < r->len; i++) {
        const DadoVal* fv = &r->entries[i].val;
        if (dado_is_none(*fv) || dado_is_rec(*fv)) continue;
        dado_toml_write_key(b, r->entries[i].key);
        dado_buf_push_mem(b, " = ", 3);
        dado_toml_write_inline(b, fv);
        dado_buf_push_char(b, '\n');
    }
    /* Subtables */
    for (uint32_t i = 0; i < r->len; i++) {
        const DadoVal* fv = &r->entries[i].val;
        if (!dado_is_rec(*fv)) continue;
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
        dado_toml_write_table(b, dado_as_rec(*fv), hdr.data);
        dado_buf_free(&hdr);
    }
}

static DadoVal dado_data_to_toml(DadoVal value) {
    if (dado_is_err(value)) return value;
    if (dado_contains_handle(value)) {
        dado_release(value);
        return dado_hard_err("ISO005", "opaque handle cannot be serialized to TOML");
    }
    if (dado_contains_cont(value)) {
        dado_release(value);
        return dado_hard_err("EFF003", "effect continuation cannot be serialized to TOML");
    }
    if (!dado_is_rec(value)) {
        dado_release(value);
        return dado_val_err_msg("toml_ser_err", "data.to_toml expects top-level record");
    }
    DadoBuf b;
    dado_buf_init(&b);
    dado_toml_write_table(&b, dado_as_rec(value), NULL);
    dado_release(value);
    return dado_val_ok(dado_val_from_str(dado_str_from_buf(&b)));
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
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "data.hash expects text: str");
    }
    uint8_t digest[32];
    const DadoStr* ts = dado_as_str(text);
    dado_blake3_hash((const uint8_t*)ts->data, ts->len, digest);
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
 * SECTION 4B: Bytes Pack (16 Canonical Pure Ops)
 * ============================================================================ */

static bool dado_utf8_validate(const uint8_t* s, size_t len) {
    size_t i = 0u;
    while (i < len) {
        uint8_t b0 = s[i];
        if (b0 < 0x80u) {
            i += 1u;
        } else if (b0 >= 0xC2u && b0 <= 0xDFu) {
            if (i + 1u >= len) return false;
            uint8_t b1 = s[i + 1u];
            if ((b1 & 0xC0u) != 0x80u) return false;
            i += 2u;
        } else if (b0 == 0xE0u) {
            if (i + 2u >= len) return false;
            uint8_t b1 = s[i + 1u], b2 = s[i + 2u];
            if (b1 < 0xA0u || b1 > 0xBFu || (b2 & 0xC0u) != 0x80u) return false;
            i += 3u;
        } else if ((b0 >= 0xE1u && b0 <= 0xECu) || (b0 >= 0xEEu && b0 <= 0xEFu)) {
            if (i + 2u >= len) return false;
            uint8_t b1 = s[i + 1u], b2 = s[i + 2u];
            if ((b1 & 0xC0u) != 0x80u || (b2 & 0xC0u) != 0x80u) return false;
            i += 3u;
        } else if (b0 == 0xEDu) {
            if (i + 2u >= len) return false;
            uint8_t b1 = s[i + 1u], b2 = s[i + 2u];
            if (b1 < 0x80u || b1 > 0x9Fu || (b2 & 0xC0u) != 0x80u) return false;
            i += 3u;
        } else if (b0 == 0xF0u) {
            if (i + 3u >= len) return false;
            uint8_t b1 = s[i + 1u], b2 = s[i + 2u], b3 = s[i + 3u];
            if (b1 < 0x90u || b1 > 0xBFu || (b2 & 0xC0u) != 0x80u || (b3 & 0xC0u) != 0x80u) return false;
            i += 4u;
        } else if (b0 >= 0xF1u && b0 <= 0xF3u) {
            if (i + 3u >= len) return false;
            uint8_t b1 = s[i + 1u], b2 = s[i + 2u], b3 = s[i + 3u];
            if ((b1 & 0xC0u) != 0x80u || (b2 & 0xC0u) != 0x80u || (b3 & 0xC0u) != 0x80u) return false;
            i += 4u;
        } else if (b0 == 0xF4u) {
            if (i + 3u >= len) return false;
            uint8_t b1 = s[i + 1u], b2 = s[i + 2u], b3 = s[i + 3u];
            if (b1 < 0x80u || b1 > 0x8Fu || (b2 & 0xC0u) != 0x80u || (b3 & 0xC0u) != 0x80u) return false;
            i += 4u;
        } else {
            return false;
        }
    }
    return true;
}

static DadoVal dado_bytes_empty(void) {
    return dado_val_bytes_empty();
}

static DadoVal dado_bytes_alloc(DadoVal len_v) {
    if (dado_is_hard_err(len_v)) return len_v;
    if (!dado_is_int(len_v)) {
        dado_release(len_v);
        return dado_hard_err("ARG_ERR", "bytes.alloc expects len: int");
    }
    int64_t n = dado_as_int(len_v);
    dado_release(len_v);
    if (n < 0 || n > 268435456LL) {
        char ebuf[128];
        snprintf(ebuf, sizeof(ebuf), "bytes.alloc len %lld out of range (0..=268435456)", (long long)n);
        return dado_val_err_msg("BYTES001", ebuf);
    }
    if (n == 0) return dado_val_ok(dado_val_bytes_empty());
    size_t sz = (size_t)n;
    uint8_t* raw = (uint8_t*)dado_calloc(1u, sz);
    DadoBytesBuf* bb = dado_bytes_buf_adopt(raw, sz, sz);
    return dado_val_ok(dado_val_bytes_from_buf(bb, 0u, sz));
}

static DadoVal dado_bytes_from_str(DadoVal text) {
    if (dado_is_hard_err(text)) return text;
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "bytes.from_str expects text: str");
    }
    const DadoStr* ts = dado_as_str(text);
    DadoVal out = dado_val_bytes_copy((const uint8_t*)ts->data, (size_t)ts->len);
    dado_release(text);
    return out;
}

static DadoVal dado_bytes_to_str(DadoVal data) {
    if (dado_is_hard_err(data)) return data;
    if (!dado_is_bytes(data)) {
        dado_release(data);
        return dado_hard_err("ARG_ERR", "bytes.to_str expects data: bytes");
    }
    const DadoBytes* bv = dado_as_bytes(data);
    const uint8_t* ptr = bv->len > 0u ? (bv->buf->data + bv->offset) : (const uint8_t*)"";
    if (!dado_utf8_validate(ptr, bv->len)) {
        dado_release(data);
        return dado_val_err_msg("BYTES002", "invalid UTF-8");
    }
    DadoVal out = dado_val_str_len((const char*)ptr, bv->len);
    dado_release(data);
    return dado_val_ok(out);
}

static DadoVal dado_bytes_from_list(DadoVal items) {
    if (dado_is_hard_err(items)) return items;
    if (!dado_is_list(items)) {
        dado_release(items);
        return dado_hard_err("ARG_ERR", "bytes.from_list expects items: list<int>");
    }
    const DadoList* l = dado_as_list(items);
    if (l->len == 0u) {
        dado_release(items);
        return dado_val_ok(dado_val_bytes_empty());
    }
    uint8_t* buf = (uint8_t*)dado_malloc((size_t)l->len);
    for (uint32_t i = 0u; i < l->len; i++) {
        DadoVal it = l->items[i];
        if (dado_is_hard_err(it)) {
            DadoVal err = dado_retain(it);
            dado_free(buf);
            dado_release(items);
            return err;
        }
        if (!dado_is_int(it)) {
            char ebuf[128];
            snprintf(ebuf, sizeof(ebuf), "bytes.from_list element at index %u expects int in 0..=255, got %s",
                     (unsigned)i, dado_type_name(dado_tag(it)));
            dado_free(buf);
            dado_release(items);
            return dado_val_err_msg("BYTES001", ebuf);
        }
        int64_t n = dado_as_int(it);
        if (n < 0 || n > 255) {
            char ebuf[128];
            snprintf(ebuf, sizeof(ebuf), "bytes.from_list element at index %u value %lld out of range 0..=255",
                     (unsigned)i, (long long)n);
            dado_free(buf);
            dado_release(items);
            return dado_val_err_msg("BYTES001", ebuf);
        }
        buf[i] = (uint8_t)n;
    }
    size_t nlen = (size_t)l->len;
    dado_release(items);
    DadoBytesBuf* bb = dado_bytes_buf_adopt(buf, nlen, nlen);
    return dado_val_ok(dado_val_bytes_from_buf(bb, 0u, nlen));
}

static DadoVal dado_bytes_to_list(DadoVal data) {
    if (dado_is_hard_err(data)) return data;
    if (!dado_is_bytes(data)) {
        dado_release(data);
        return dado_hard_err("ARG_ERR", "bytes.to_list expects data: bytes");
    }
    const DadoBytes* bv = dado_as_bytes(data);
    if (bv->len > (size_t)UINT32_MAX) dado_oom_abort();
    uint32_t n = (uint32_t)bv->len;
    DadoVal out = dado_val_list(n);
    DadoList* ol = dado_as_list(out);
    const uint8_t* ptr = bv->len > 0u ? (bv->buf->data + bv->offset) : NULL;
    for (uint32_t i = 0u; i < n; i++) {
        ol->items[i] = dado_sint((int64_t)ptr[i]);
    }
    ol->len = n;
    dado_release(data);
    return out;
}

static inline int dado_hex_nibble(unsigned char c) {
    if (c >= '0' && c <= '9') return (int)(c - '0');
    if (c >= 'a' && c <= 'f') return (int)(c - 'a' + 10);
    if (c >= 'A' && c <= 'F') return (int)(c - 'A' + 10);
    return -1;
}

static DadoVal dado_bytes_from_hex(DadoVal text) {
    if (dado_is_hard_err(text)) return text;
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "bytes.from_hex expects text: str");
    }
    const DadoStr* ts = dado_as_str(text);
    size_t len = (size_t)ts->len;
    if ((len % 2u) != 0u) {
        char ebuf[128];
        snprintf(ebuf, sizeof(ebuf), "invalid hex string length %zu (must be even)", len);
        dado_release(text);
        return dado_val_err_msg("BYTES003", ebuf);
    }
    if (len == 0u) {
        dado_release(text);
        return dado_val_ok(dado_val_bytes_empty());
    }
    size_t out_len = len / 2u;
    uint8_t* buf = (uint8_t*)dado_malloc(out_len);
    for (size_t i = 0u; i < len; i += 2u) {
        int hi = dado_hex_nibble((unsigned char)ts->data[i]);
        if (hi < 0) {
            char ebuf[96];
            snprintf(ebuf, sizeof(ebuf), "invalid hex character at offset %zu", i);
            dado_free(buf);
            dado_release(text);
            return dado_val_err_msg("BYTES003", ebuf);
        }
        int lo = dado_hex_nibble((unsigned char)ts->data[i + 1u]);
        if (lo < 0) {
            char ebuf[96];
            snprintf(ebuf, sizeof(ebuf), "invalid hex character at offset %zu", i + 1u);
            dado_free(buf);
            dado_release(text);
            return dado_val_err_msg("BYTES003", ebuf);
        }
        buf[i / 2u] = (uint8_t)((hi << 4) | lo);
    }
    dado_release(text);
    DadoBytesBuf* bb = dado_bytes_buf_adopt(buf, out_len, out_len);
    return dado_val_ok(dado_val_bytes_from_buf(bb, 0u, out_len));
}

static DadoVal dado_bytes_to_hex(DadoVal data) {
    if (dado_is_hard_err(data)) return data;
    if (!dado_is_bytes(data)) {
        dado_release(data);
        return dado_hard_err("ARG_ERR", "bytes.to_hex expects data: bytes");
    }
    const DadoBytes* bv = dado_as_bytes(data);
    if (bv->len == 0u) {
        dado_release(data);
        return dado_val_str_static(dado_str_empty());
    }
    static const char HEX[17] = "0123456789abcdef";
    DadoBuf b;
    dado_buf_init(&b);
    size_t out_len = dado_checked_mul_sz(bv->len, 2u);
    dado_buf_reserve(&b, out_len);
    const uint8_t* ptr = bv->buf->data + bv->offset;
    for (size_t i = 0u; i < bv->len; i++) {
        uint8_t byte = ptr[i];
        b.data[b.len++] = HEX[byte >> 4];
        b.data[b.len++] = HEX[byte & 0x0Fu];
    }
    b.data[b.len] = '\0';
    dado_release(data);
    return dado_val_from_str(dado_str_from_buf(&b));
}

static DadoVal dado_bytes_from_base64(DadoVal text) {
    if (dado_is_hard_err(text)) return text;
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "bytes.from_base64 expects text: str");
    }
    const DadoStr* ts = dado_as_str(text);
    uint8_t* dec = NULL;
    size_t dlen = 0u;
    char ebuf[128];
    if (!dado_b64_decode_raw(ts->data, (size_t)ts->len, &dec, &dlen, ebuf, sizeof(ebuf))) {
        dado_release(text);
        return dado_val_err_msg("BYTES004", ebuf);
    }
    dado_release(text);
    if (dlen == 0u) {
        if (dec) dado_free(dec);
        return dado_val_ok(dado_val_bytes_empty());
    }
    DadoBytesBuf* bb = dado_bytes_buf_adopt(dec, dlen, dlen);
    return dado_val_ok(dado_val_bytes_from_buf(bb, 0u, dlen));
}

static DadoVal dado_bytes_to_base64(DadoVal data) {
    if (dado_is_hard_err(data)) return data;
    if (!dado_is_bytes(data)) {
        dado_release(data);
        return dado_hard_err("ARG_ERR", "bytes.to_base64 expects data: bytes");
    }
    const DadoBytes* bv = dado_as_bytes(data);
    DadoBuf b;
    dado_buf_init(&b);
    dado_b64_encode_buf(&b, bv->len > 0u ? (bv->buf->data + bv->offset) : NULL, bv->len);
    dado_release(data);
    return dado_val_from_str(dado_str_from_buf(&b));
}

static DadoVal dado_bytes_slice(DadoVal data, DadoVal start_v, DadoVal end_v) {
    if (dado_is_hard_err(data))    { dado_release(start_v); dado_release(end_v); return data; }
    if (dado_is_hard_err(start_v)) { dado_release(data);    dado_release(end_v); return start_v; }
    if (dado_is_hard_err(end_v))   { dado_release(data);    dado_release(start_v); return end_v; }
    if (!dado_is_bytes(data)) {
        dado_release(data); dado_release(start_v); dado_release(end_v);
        return dado_hard_err("ARG_ERR", "bytes.slice expects data: bytes");
    }
    if (!dado_is_int(start_v)) {
        dado_release(data); dado_release(start_v); dado_release(end_v);
        return dado_hard_err("ARG_ERR", "bytes.slice expects start: int");
    }
    int64_t start = dado_as_int(start_v);
    dado_release(start_v);
    bool has_end = false;
    int64_t end = 0;
    if (dado_is_int(end_v)) {
        has_end = true;
        end = dado_as_int(end_v);
        dado_release(end_v);
    } else if (!dado_is_none(end_v)) {
        dado_release(data); dado_release(end_v);
        return dado_hard_err("ARG_ERR", "bytes.slice expects end: int");
    }
    DadoVal out = dado_bytes_slice_raw(dado_as_bytes(data), true, start, has_end, end);
    dado_release(data);
    return out;
}

static DadoVal dado_bytes_concat_list(DadoVal items) {
    if (dado_is_hard_err(items)) return items;
    if (!dado_is_list(items)) {
        dado_release(items);
        return dado_hard_err("VM002", "bytes.concat expects items: list<bytes>");
    }
    const DadoList* l = dado_as_list(items);
    size_t total = 0u;
    for (uint32_t i = 0u; i < l->len; i++) {
        if (dado_is_hard_err(l->items[i])) {
            DadoVal err = dado_retain(l->items[i]);
            dado_release(items);
            return err;
        }
        if (!dado_is_bytes(l->items[i])) {
            dado_release(items);
            return dado_hard_err("VM002", "bytes.concat expects list<bytes>");
        }
        total = dado_checked_add_sz(total, dado_as_bytes(l->items[i])->len);
    }
    if (total == 0u) {
        dado_release(items);
        return dado_val_bytes_empty();
    }
    DadoBytesBuf* bb = dado_bytes_buf_new_cap(total);
    size_t pos = 0u;
    for (uint32_t i = 0u; i < l->len; i++) {
        const DadoBytes* bv = dado_as_bytes(l->items[i]);
        if (bv->len > 0u) {
            memcpy(bb->data + pos, bv->buf->data + bv->offset, bv->len);
            pos += bv->len;
        }
    }
    bb->len = total;
    dado_release(items);
    return dado_val_bytes_from_buf(bb, 0u, total);
}

static DadoVal dado_bytes_index_of(DadoVal data, DadoVal sub) {
    if (dado_is_hard_err(data)) { dado_release(sub); return data; }
    if (dado_is_hard_err(sub))  { dado_release(data); return sub; }
    if (!dado_is_bytes(data) || !dado_is_bytes(sub)) {
        dado_release(data); dado_release(sub);
        return dado_hard_err("ARG_ERR", "bytes.index_of expects data: bytes and sub: bytes");
    }
    const DadoBytes* hay = dado_as_bytes(data);
    const DadoBytes* ndl = dado_as_bytes(sub);
    int64_t found = -1;
    if (ndl->len == 0u) {
        found = 0;
    } else if (ndl->len <= hay->len) {
        const uint8_t* hp = hay->buf->data + hay->offset;
        const uint8_t* np = ndl->buf->data + ndl->offset;
        size_t limit = hay->len - ndl->len;
        size_t pos = 0u;
        while (pos <= limit) {
            const uint8_t* hit = (const uint8_t*)memchr(hp + pos, np[0], limit - pos + 1u);
            if (!hit) break;
            size_t idx = (size_t)(hit - hp);
            if (ndl->len == 1u || memcmp(hit + 1u, np + 1u, ndl->len - 1u) == 0) {
                found = (int64_t)idx;
                break;
            }
            pos = idx + 1u;
        }
    }
    dado_release(data);
    dado_release(sub);
    return dado_int(found);
}

static DadoVal dado_bytes_hash(DadoVal data) {
    if (dado_is_hard_err(data)) return data;
    if (!dado_is_bytes(data)) {
        dado_release(data);
        return dado_hard_err("ARG_ERR", "bytes.hash expects data: bytes");
    }
    const DadoBytes* bv = dado_as_bytes(data);
    uint8_t digest[32];
    const uint8_t* ptr = bv->len > 0u ? (bv->buf->data + bv->offset) : (const uint8_t*)"";
    dado_blake3_hash(ptr, bv->len, digest);
    dado_release(data);
    static const char HEX[17] = "0123456789abcdef";
    char hex[64];
    for (int i = 0; i < 32; i++) {
        hex[i * 2] = HEX[digest[i] >> 4];
        hex[i * 2 + 1] = HEX[digest[i] & 0x0Fu];
    }
    return dado_val_str_len(hex, 64);
}

static DadoVal dado_bytes_read_int(DadoVal data, DadoVal offset_v, DadoVal width_v, DadoVal signed_v, DadoVal endian_v) {
    if (dado_is_hard_err(data))     { dado_release(offset_v); dado_release(width_v); dado_release(signed_v); dado_release(endian_v); return data; }
    if (dado_is_hard_err(offset_v)) { dado_release(data); dado_release(width_v); dado_release(signed_v); dado_release(endian_v); return offset_v; }
    if (dado_is_hard_err(width_v))  { dado_release(data); dado_release(offset_v); dado_release(signed_v); dado_release(endian_v); return width_v; }
    if (dado_is_hard_err(signed_v)) { dado_release(data); dado_release(offset_v); dado_release(width_v); dado_release(endian_v); return signed_v; }
    if (dado_is_hard_err(endian_v)) { dado_release(data); dado_release(offset_v); dado_release(width_v); dado_release(signed_v); return endian_v; }
    if (!dado_is_bytes(data)) {
        dado_release(data); dado_release(offset_v); dado_release(width_v); dado_release(signed_v); dado_release(endian_v);
        return dado_hard_err("ARG_ERR", "bytes.read_int expects data: bytes");
    }
    if (!dado_is_int(offset_v) || !dado_is_int(width_v)) {
        dado_release(data); dado_release(offset_v); dado_release(width_v); dado_release(signed_v); dado_release(endian_v);
        return dado_hard_err("ARG_ERR", "bytes.read_int expects offset: int and width: int");
    }
    bool is_signed = false;
    if (dado_is_bool(signed_v)) {
        is_signed = dado_as_bool(signed_v);
    } else if (!dado_is_none(signed_v)) {
        dado_release(data); dado_release(offset_v); dado_release(width_v); dado_release(signed_v); dado_release(endian_v);
        return dado_hard_err("ARG_ERR", "bytes.read_int expects signed: bool");
    }
    bool is_le = true;
    if (dado_is_strlike_v(endian_v)) {
        const DadoStr* es = dado_as_str(endian_v);
        if (es->len == 2u && memcmp(es->data, "le", 2u) == 0) is_le = true;
        else if (es->len == 2u && memcmp(es->data, "be", 2u) == 0) is_le = false;
        else {
            dado_release(data); dado_release(offset_v); dado_release(width_v); dado_release(signed_v); dado_release(endian_v);
            return dado_val_err_msg("BYTES005", "bytes.read_int invalid endian (expected 'le' or 'be')");
        }
    } else if (!dado_is_none(endian_v)) {
        dado_release(data); dado_release(offset_v); dado_release(width_v); dado_release(signed_v); dado_release(endian_v);
        return dado_hard_err("ARG_ERR", "bytes.read_int expects endian: str");
    }
    int64_t offset = dado_as_int(offset_v);
    int64_t width = dado_as_int(width_v);
    dado_release(offset_v); dado_release(width_v); dado_release(signed_v); dado_release(endian_v);
    if (width != 1 && width != 2 && width != 4 && width != 8) {
        dado_release(data);
        return dado_val_err_msg("BYTES005", "bytes.read_int invalid width (expected 1, 2, 4, or 8)");
    }
    const DadoBytes* bv = dado_as_bytes(data);
    if (offset < 0 || (uint64_t)offset > (uint64_t)bv->len || (uint64_t)width > (uint64_t)bv->len - (uint64_t)offset) {
        char ebuf[128];
        snprintf(ebuf, sizeof(ebuf), "bytes.read_int out of bounds: offset=%lld, width=%lld, len=%zu",
                 (long long)offset, (long long)width, bv->len);
        dado_release(data);
        return dado_val_err_msg("BYTES005", ebuf);
    }
    const uint8_t* p = bv->buf->data + bv->offset + (size_t)offset;
    int64_t val = 0;
    if (width == 1) {
        if (is_signed) { int8_t s8 = 0; memcpy(&s8, &p[0], 1u); val = (int64_t)s8; }
        else val = (int64_t)p[0];
    } else if (width == 2) {
        uint16_t u16 = is_le
            ? (uint16_t)((uint16_t)p[0] | ((uint16_t)p[1] << 8))
            : (uint16_t)(((uint16_t)p[0] << 8) | (uint16_t)p[1]);
        if (is_signed) { int16_t s16 = 0; memcpy(&s16, &u16, 2u); val = (int64_t)s16; }
        else val = (int64_t)u16;
    } else if (width == 4) {
        uint32_t u32 = is_le
            ? ((uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24))
            : (((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) | ((uint32_t)p[2] << 8) | (uint32_t)p[3]);
        if (is_signed) { int32_t s32 = 0; memcpy(&s32, &u32, 4u); val = (int64_t)s32; }
        else val = (int64_t)u32;
    } else {
        uint64_t u64 = 0ULL;
        if (is_le) {
            for (int i = 0; i < 8; i++) u64 |= ((uint64_t)p[i]) << (unsigned)(i * 8);
        } else {
            for (int i = 0; i < 8; i++) u64 = (u64 << 8) | (uint64_t)p[i];
        }
        memcpy(&val, &u64, 8u);
    }
    dado_release(data);
    return dado_val_ok(dado_int(val));
}

static DadoVal dado_bytes_from_int(DadoVal value_v, DadoVal width_v, DadoVal endian_v) {
    if (dado_is_hard_err(value_v))  { dado_release(width_v); dado_release(endian_v); return value_v; }
    if (dado_is_hard_err(width_v))  { dado_release(value_v); dado_release(endian_v); return width_v; }
    if (dado_is_hard_err(endian_v)) { dado_release(value_v); dado_release(width_v);  return endian_v; }
    if (!dado_is_int(value_v) || !dado_is_int(width_v)) {
        dado_release(value_v); dado_release(width_v); dado_release(endian_v);
        return dado_hard_err("ARG_ERR", "bytes.from_int expects value: int and width: int");
    }
    bool is_le = true;
    if (dado_is_strlike_v(endian_v)) {
        const DadoStr* es = dado_as_str(endian_v);
        if (es->len == 2u && memcmp(es->data, "le", 2u) == 0) is_le = true;
        else if (es->len == 2u && memcmp(es->data, "be", 2u) == 0) is_le = false;
        else {
            dado_release(value_v); dado_release(width_v); dado_release(endian_v);
            return dado_val_err_msg("BYTES005", "bytes.from_int invalid endian (expected 'le' or 'be')");
        }
    } else if (!dado_is_none(endian_v)) {
        dado_release(value_v); dado_release(width_v); dado_release(endian_v);
        return dado_hard_err("ARG_ERR", "bytes.from_int expects endian: str");
    }
    int64_t value = dado_as_int(value_v);
    int64_t width = dado_as_int(width_v);
    dado_release(value_v); dado_release(width_v); dado_release(endian_v);
    if (width != 1 && width != 2 && width != 4 && width != 8) {
        return dado_val_err_msg("BYTES005", "bytes.from_int invalid width (expected 1, 2, 4, or 8)");
    }
    uint64_t u = (uint64_t)value;
    uint8_t tmp[8];
    int w = (int)width;
    if (is_le) {
        for (int i = 0; i < w; i++) tmp[i] = (uint8_t)(u >> (unsigned)(i * 8));
    } else {
        for (int i = 0; i < w; i++) tmp[i] = (uint8_t)(u >> (unsigned)((w - 1 - i) * 8));
    }
    return dado_val_ok(dado_val_bytes_copy(tmp, (size_t)w));
}

/* ============================================================================
 * SECTION 4B: Algebraic Effects — Unwind-on-Drop One-Shot Fiber Engine
 * (Physically stripped under DADO_EMBED_SELFHOST: zero OS Fiber dependency)
 * ============================================================================ */

#ifdef DADO_EMBED_SELFHOST

static void dado_cont_destroy(DadoCont* cont) {
    if (cont) dado_pool_free(cont, sizeof(DadoCont));
}

static DadoVal dado_cont_resume(DadoCont* cont, int argc, const DadoVal* argv) {
    (void)cont; (void)argc; (void)argv;
    return dado_hard_err("EFF003", "algebraic effects unavailable in embedded selfhost sandbox");
}

static DadoVal dado_perform(const char* eff_canon, const char* op_name, int argc, const DadoVal* argv) {
    (void)eff_canon; (void)op_name; (void)argc; (void)argv;
    return dado_hard_err("EFF001", "algebraic effects unavailable in embedded selfhost sandbox");
}

static DadoVal dado_handle_run(
    DadoHandleBodyFn body_fn,
    void* body_env,
    DadoHandleClauseFn clause_fn,
    void* clause_env,
    const DadoEffOpSpec* ops,
    int op_count
) {
    (void)body_fn; (void)body_env; (void)clause_fn; (void)clause_env; (void)ops; (void)op_count;
    return dado_hard_err("EFF001", "algebraic effects unavailable in embedded selfhost sandbox");
}

#else /* !DADO_EMBED_SELFHOST */

#ifndef DADO_FIBER_STACK_BYTES
#define DADO_FIBER_STACK_BYTES 262144u
#endif

typedef enum DadoFiberState {
    DADO_FIBER_READY = 0,
    DADO_FIBER_RUNNING,
    DADO_FIBER_SUSPENDED,
    DADO_FIBER_DONE
} DadoFiberState;

struct DadoFiber {
#ifdef _WIN32
    void* os_fiber;
    void* caller_os_fiber;
#else
    ucontext_t ctx;
    ucontext_t* caller_ctx;
    void* stack_mem;
    uint32_t started;
#endif
    DadoFiber* caller_dado_fiber;
    DadoHandleBodyFn body_fn;
    void* body_env;
    DadoFiberState state;
    uint32_t aborting;
    uint32_t entry_depth;
    uint32_t saved_depth_delta;
    DadoEffHandler* target_handler;
    int perform_op_idx;
    int perform_argc;
    const DadoVal* perform_argv;
    DadoVal resume_val;
    DadoVal result_val;
};

typedef struct DadoEffActiveNode {
    DadoEffHandler* handler;
    uint32_t hof_depth;
    struct DadoEffActiveNode* prev;
} DadoEffActiveNode;

static DadoFiber* dado_cur_fiber = NULL;
static DadoEffActiveNode* dado_eff_handler_top = NULL;
static uint64_t dado_next_handler_id = 1ULL;

static inline void dado_eff_handler_retain(DadoEffHandler* h) {
    if (h) h->rc++;
}

static inline void dado_eff_handler_release(DadoEffHandler* h) {
    if (h && --h->rc == 0u) {
        dado_pool_free(h, sizeof(DadoEffHandler));
    }
}

#ifdef _WIN32
static void* dado_ensure_thread_fiber(void) {
    if (!IsThreadAFiber()) {
        void* f = ConvertThreadToFiber(NULL);
        if (!f) dado_oom_abort();
        return f;
    }
    return GetCurrentFiber();
}

static VOID WINAPI dado_win32_fiber_trampoline(LPVOID param) {
    DadoFiber* f = (DadoFiber*)param;
    DadoVal res = f->body_fn(f->body_env);
    f->result_val = res;
    f->state = DADO_FIBER_DONE;
    /* Win32 Fiber iron law: NEVER call DeleteFiber(GetCurrentFiber()) inside child fiber! */
    void* back = f->caller_os_fiber;
    dado_cur_fiber = f->caller_dado_fiber;
    SwitchToFiber(back);
}
#else
#if defined(__APPLE__) && defined(__clang__)
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
#endif
static DadoFiber* dado_posix_starting_fiber = NULL;

static void dado_posix_fiber_trampoline(void) {
    DadoFiber* f = dado_posix_starting_fiber;
    dado_posix_starting_fiber = NULL;
    DadoVal res = f->body_fn(f->body_env);
    f->result_val = res;
    f->state = DADO_FIBER_DONE;
    ucontext_t* back = f->caller_ctx;
    dado_cur_fiber = f->caller_dado_fiber;
    swapcontext(&f->ctx, back);
}
#endif

static DadoFiber* dado_fiber_create(DadoHandleBodyFn body_fn, void* body_env) {
    DadoFiber* f = (DadoFiber*)dado_calloc(1u, sizeof(DadoFiber));
    f->body_fn = body_fn;
    f->body_env = body_env;
    f->state = DADO_FIBER_READY;
    f->saved_depth_delta = 1u;
    f->resume_val = DADO_VAL_NONE;
    f->result_val = DADO_VAL_NONE;
#ifdef _WIN32
    f->os_fiber = CreateFiber((SIZE_T)DADO_FIBER_STACK_BYTES, dado_win32_fiber_trampoline, (LPVOID)f);
    if (!f->os_fiber) {
        dado_free(f);
        dado_oom_abort();
    }
#else
    if (getcontext(&f->ctx) != 0) {
        dado_free(f);
        dado_oom_abort();
    }
    f->stack_mem = dado_malloc((size_t)DADO_FIBER_STACK_BYTES);
    f->ctx.uc_stack.ss_sp = f->stack_mem;
    f->ctx.uc_stack.ss_size = (size_t)DADO_FIBER_STACK_BYTES;
    f->ctx.uc_link = NULL;
    makecontext(&f->ctx, dado_posix_fiber_trampoline, 0);
#endif
    return f;
}

static void dado_fiber_delete(DadoFiber* f) {
    if (!f) return;
#ifdef _WIN32
    if (f->os_fiber) {
        DeleteFiber(f->os_fiber);
        f->os_fiber = NULL;
    }
#else
    if (f->stack_mem) {
        dado_free(f->stack_mem);
        f->stack_mem = NULL;
    }
#endif
    dado_free(f);
}

static void dado_fiber_switch_in(DadoFiber* f) {
    f->caller_dado_fiber = dado_cur_fiber;
#ifdef _WIN32
    f->caller_os_fiber = dado_ensure_thread_fiber();
    dado_cur_fiber = f;
    SwitchToFiber(f->os_fiber);
#else
    ucontext_t caller_ctx;
    f->caller_ctx = &caller_ctx;
    dado_cur_fiber = f;
    if (!f->started) {
        f->started = 1u;
        dado_posix_starting_fiber = f;
    }
    swapcontext(&caller_ctx, &f->ctx);
#endif
}

static void dado_fiber_switch_out(DadoFiber* f) {
    dado_cur_fiber = f->caller_dado_fiber;
#ifdef _WIN32
    SwitchToFiber(f->caller_os_fiber);
#else
    swapcontext(&f->ctx, f->caller_ctx);
#endif
}
#if !defined(_WIN32) && defined(__APPLE__) && defined(__clang__)
#pragma clang diagnostic pop
#endif

static DadoVal dado_val_cont(DadoFiber* fiber, DadoEffHandler* h) {
    DadoCont* c = (DadoCont*)dado_pool_alloc(sizeof(DadoCont));
    c->rc = 1u;
    c->used = 0u;
    c->handler_id = h->id;
    c->fiber = fiber;
    c->handler = h;
    c->owns_fiber = 1u;
    c->_pad = 0u;
    dado_eff_handler_retain(h);
    dado_rt_live_conts++;
    return DADO_TAG_OTHER | (uint64_t)(uintptr_t)c | DADO_SUB_CONT;
}

static void dado_cont_destroy(DadoCont* cont) {
    if (!cont) return;
    if (cont->owns_fiber && cont->fiber) {
        DadoFiber* fiber = cont->fiber;
        cont->owns_fiber = 0u;
        cont->fiber = NULL;
        if (fiber->state == DADO_FIBER_SUSPENDED) {
            uint32_t saved_depth = dado_rt_depth;
            bool saved_prop_err = dado_prop_err_active;
            dado_prop_err_active = false;
            fiber->aborting = 1u;
            dado_release(fiber->resume_val);
            fiber->resume_val = dado_hard_err("__DADO_EFF_ABORT__", "effect aborted");
            fiber->entry_depth = 0u;
            dado_rt_depth = 0u;
            dado_fiber_switch_in(fiber);
            dado_rt_depth = saved_depth;
            dado_prop_err_active = saved_prop_err;
            dado_release(fiber->result_val);
            fiber->result_val = DADO_VAL_NONE;
        }
        dado_fiber_delete(fiber);
    }
    if (cont->handler) {
        dado_eff_handler_release(cont->handler);
        cont->handler = NULL;
    }
    dado_pool_free(cont, sizeof(DadoCont));
}

static DadoVal dado_fiber_drive(DadoFiber* fiber, DadoEffHandler* h) {
    DadoEffActiveNode node;
    node.handler = h;
    node.hof_depth = dado_hof_depth;
    node.prev = dado_eff_handler_top;
    dado_eff_handler_top = &node;

    uint32_t caller_depth = dado_rt_depth;

    for (;;) {
        if (caller_depth + fiber->saved_depth_delta > dado_rt_max_depth) {
            dado_eff_handler_top = node.prev;
            dado_prop_err_active = false;
            if (fiber->state == DADO_FIBER_SUSPENDED) {
                fiber->aborting = 1u;
                dado_release(fiber->resume_val);
                fiber->resume_val = dado_hard_err("__DADO_EFF_ABORT__", "effect aborted");
                fiber->entry_depth = 0u;
                dado_rt_depth = 0u;
                dado_fiber_switch_in(fiber);
                dado_rt_depth = caller_depth;
                dado_release(fiber->result_val);
                fiber->result_val = DADO_VAL_NONE;
            } else {
                dado_release(fiber->resume_val);
                fiber->resume_val = DADO_VAL_NONE;
            }
            dado_fiber_delete(fiber);
            return dado_depth_fault();
        }
        fiber->entry_depth = caller_depth;
        dado_rt_depth = caller_depth + fiber->saved_depth_delta;
        fiber->state = DADO_FIBER_RUNNING;
        dado_prop_err_active = false;
        dado_fiber_switch_in(fiber);

        if (fiber->state == DADO_FIBER_DONE) {
            dado_rt_depth = caller_depth;
            dado_eff_handler_top = node.prev;
            DadoVal res = fiber->result_val;
            fiber->result_val = DADO_VAL_NONE;
            dado_fiber_delete(fiber);
            return res;
        }

        dado_rt_depth = caller_depth;
        dado_eff_handler_top = node.prev;

        if (fiber->target_handler == h) {
            int op_idx = fiber->perform_op_idx;
            int argc = fiber->perform_argc;
            const DadoVal* argv = fiber->perform_argv;
            DadoVal cont_val = dado_val_cont(fiber, h);
            dado_prop_err_active = false;
            DadoVal res = h->clause_fn(h->clause_env, op_idx, argc, argv, cont_val);
            dado_release(cont_val);
            return res;
        }

        /* Forward unhandled effect transparently to enclosing handler fiber */
        DadoFiber* cur = dado_cur_fiber;
        if (!cur) {
            dado_prop_err_active = false;
            fiber->aborting = 1u;
            dado_release(fiber->resume_val);
            fiber->resume_val = dado_hard_err("__DADO_EFF_ABORT__", "effect aborted");
            fiber->entry_depth = 0u;
            dado_rt_depth = 0u;
            dado_fiber_switch_in(fiber);
            dado_rt_depth = caller_depth;
            dado_release(fiber->result_val);
            fiber->result_val = DADO_VAL_NONE;
            dado_fiber_delete(fiber);
            return dado_hard_err("EFF001", "unhandled effect");
        }
        uint32_t prev_live = h->live;
        h->live = 0u;
        cur->state = DADO_FIBER_SUSPENDED;
        cur->target_handler = fiber->target_handler;
        cur->perform_op_idx = fiber->perform_op_idx;
        cur->perform_argc = fiber->perform_argc;
        cur->perform_argv = fiber->perform_argv;
        cur->saved_depth_delta = (dado_rt_depth >= cur->entry_depth) ? (dado_rt_depth - cur->entry_depth) : 1u;
        dado_prop_err_active = false;
        dado_fiber_switch_out(cur);

        caller_depth = dado_rt_depth;
        if (cur->aborting) {
            dado_prop_err_active = false;
            fiber->aborting = 1u;
            dado_release(fiber->resume_val);
            fiber->resume_val = cur->resume_val;
            cur->resume_val = DADO_VAL_NONE;
            fiber->entry_depth = 0u;
            dado_rt_depth = 0u;
            dado_fiber_switch_in(fiber);
            dado_rt_depth = caller_depth;
            DadoVal res = fiber->result_val;
            fiber->result_val = DADO_VAL_NONE;
            dado_fiber_delete(fiber);
            return res;
        }

        h->live = prev_live;
        node.prev = dado_eff_handler_top;
        node.hof_depth = dado_hof_depth;
        dado_eff_handler_top = &node;
        fiber->resume_val = cur->resume_val;
        cur->resume_val = DADO_VAL_NONE;
    }
}

static DadoVal dado_handle_run(
    DadoHandleBodyFn body_fn,
    void* body_env,
    DadoHandleClauseFn clause_fn,
    void* clause_env,
    const DadoEffOpSpec* ops,
    int op_count
) {
    if (!dado_step()) return dado_step_fault();
    DadoEffHandler* h = (DadoEffHandler*)dado_pool_alloc(sizeof(DadoEffHandler));
    h->rc = 1u;
    h->live = 1u;
    h->id = dado_next_handler_id++;
    h->clause_fn = clause_fn;
    h->clause_env = clause_env;
    h->ops = ops;
    h->op_count = op_count;
    h->_pad = 0;
    h->owner_fiber = dado_cur_fiber;

    DadoFiber* fiber = dado_fiber_create(body_fn, body_env);
    DadoVal res = dado_fiber_drive(fiber, h);
    h->live = 0u;
    h->owner_fiber = NULL;
    h->clause_fn = NULL;
    h->clause_env = NULL;
    dado_eff_handler_release(h);
    return res;
}

static DadoVal dado_cont_resume(DadoCont* cont, int argc, const DadoVal* argv) {
    if (!dado_step()) return dado_step_fault();
    if (argc != 1) {
        return dado_hard_err("VM002", "effect continuation expects 1 argument");
    }
    if (cont->used) {
        return dado_hard_err("EFF002", "effect continuation already resumed");
    }
    if (!cont->handler || !cont->handler->live) {
        return dado_hard_err("EFF003", "cannot resume expired effect continuation");
    }
    for (DadoFiber* of = cont->handler->owner_fiber; of != NULL; of = of->caller_dado_fiber) {
        if (of->state != DADO_FIBER_RUNNING) {
            return dado_hard_err("EFF003", "cannot resume continuation while enclosing handler fiber is suspended");
        }
    }
    if (!cont->owns_fiber || !cont->fiber || cont->fiber->state != DADO_FIBER_SUSPENDED) {
        return dado_hard_err("EFF002", "effect continuation already resumed");
    }
    cont->used = 1u;
    cont->owns_fiber = 0u;
    DadoFiber* fiber = cont->fiber;
    cont->fiber = NULL;
    DadoEffHandler* h = cont->handler;
    dado_eff_handler_retain(h);
    fiber->resume_val = dado_retain(argv[0]);
    DadoVal res = dado_fiber_drive(fiber, h);
    dado_eff_handler_release(h);
    return res;
}

static DadoVal dado_perform(const char* eff_canon, const char* op_name, int argc, const DadoVal* argv) {
    if (!dado_step()) return dado_step_fault();
    DadoEffActiveNode* node = dado_eff_handler_top;
    DadoEffHandler* matched_h = NULL;
    int matched_op = -1;
    uint32_t matched_hof_depth = 0u;
    while (node) {
        DadoEffHandler* h = node->handler;
        if (h && h->live) {
            for (int i = 0; i < h->op_count; i++) {
                if (strcmp(h->ops[i].eff_canon, eff_canon) == 0 &&
                    strcmp(h->ops[i].op_name, op_name) == 0) {
                    matched_h = h;
                    matched_op = i;
                    matched_hof_depth = node->hof_depth;
                    break;
                }
            }
            if (matched_h) break;
        }
        node = node->prev;
    }
    if (!matched_h) {
        char msg[256];
        const char* short_eff = eff_canon ? eff_canon : "";
        const char* sep = strstr(short_eff, "::");
        while (sep) {
            short_eff = sep + 2;
            sep = strstr(short_eff, "::");
        }
        snprintf(msg, sizeof(msg), "unhandled effect '%s.%s'", short_eff, op_name ? op_name : "");
        return dado_hard_err("EFF001", msg);
    }
    if (matched_hof_depth < dado_hof_depth) {
        return dado_hard_err("EFF003", "cannot suspend effect continuation across builtin HOF or isolation boundary");
    }
    DadoFiber* f = dado_cur_fiber;
    if (!f) {
        return dado_hard_err("EFF003", "cannot perform effect outside active handle block");
    }
    f->state = DADO_FIBER_SUSPENDED;
    f->target_handler = matched_h;
    f->perform_op_idx = matched_op;
    f->perform_argc = argc;
    f->perform_argv = argv;
    f->saved_depth_delta = (dado_rt_depth >= f->entry_depth) ? (dado_rt_depth - f->entry_depth) : 1u;
    dado_prop_err_active = false;
    dado_fiber_switch_out(f);
    DadoVal r = f->resume_val;
    f->resume_val = DADO_VAL_NONE;
    return r;
}

#endif /* DADO_EMBED_SELFHOST */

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

static DadoVal dado_hof_call_ref(const DadoClosure* cl, int argc, const DadoVal* argv) {
#ifndef DADO_EMBED_SELFHOST
    dado_hof_depth++;
#endif
    DadoVal r = dado_closure_call_ref(cl, argc, argv);
    dado_prop_err_active = false;
#ifndef DADO_EMBED_SELFHOST
    dado_hof_depth--;
#endif
    return r;
}

static DadoVal dado_closure_call(DadoVal cl_val, int argc, const DadoVal* argv) {
    if (dado_is_err(cl_val)) return cl_val;
    if (dado_is_cont(cl_val)) {
        DadoVal r = dado_cont_resume(dado_as_cont(cl_val), argc, argv);
        dado_release(cl_val);
        return r;
    }
    if (!dado_is_closure(cl_val)) {
        dado_release(cl_val);
        return dado_hard_err("CAL001", "unknown callable target");
    }
    DadoVal r = dado_closure_call_ref(dado_as_closure(cl_val), argc, argv);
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
    const char* cs = dado_is_strlike_v(code) ? dado_as_str(code)->data : "err";
    DadoVal out = dado_val_err(cs, detail);
    dado_release(code);
    return out;
}

/* Builtin str(x): matches vm.rs BuiltinId::Str (Str|Path => s, Bytes => unquoted Base64, other => compact JSON) */
static DadoVal dado_bi_str(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    if (dado_is_str(v)) return v;
    if (dado_is_path(v)) return dado_val_as_str_tag(v);
    if (dado_is_bytes(v)) return dado_bytes_to_base64(v);
    if (dado_is_handle(v)) {
        DadoBuf b;
        dado_buf_init(&b);
        dado_write_handle_display(&b, dado_as_handle(v));
        dado_release(v);
        return dado_val_from_str(dado_str_from_buf(&b));
    }
    if (dado_is_cont(v)) {
        dado_release(v);
        return dado_val_str("<continuation>");
    }
    DadoBuf b;
    dado_buf_init(&b);
    dado_json_write_val(&b, &v, false, 0);
    dado_release(v);
    return dado_val_from_str(dado_str_from_buf(&b));
}

/* Builtin int(x) -> int! */
static DadoVal dado_bi_int(DadoVal v) {
    if (dado_is_err(v)) return v;
    if (dado_is_int(v)) return dado_val_ok(v);
    if (dado_is_float(v)) {
        double f = dado_as_float(v);
        if (!isfinite(f) || f < (double)INT64_MIN || f >= 9223372036854775808.0) {
            return dado_val_err_msg("parse_int_err", "float out of int64 range");
        }
        return dado_val_ok(dado_int((int64_t)f));
    }
    if (dado_is_strlike_v(v)) {
        const DadoStr* ds = dado_as_str(v);
        const char* s = ds->data;
        size_t a = 0, z = ds->len;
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
    return dado_val_err("parse_int_err", DADO_VAL_NONE);
}

static bool dado_is_hex_float_str(const char* s, size_t len) {
    size_t i = 0;
    if (i < len && (s[i] == '+' || s[i] == '-')) i++;
    return (i + 1 < len && s[i] == '0' && (s[i + 1] == 'x' || s[i + 1] == 'X'));
}

/* Builtin float(x) -> float! */
static DadoVal dado_bi_float(DadoVal v) {
    if (dado_is_err(v)) return v;
    if (dado_is_float(v)) return dado_val_ok(v);
    if (dado_is_int(v)) {
        double d = (double)dado_as_int(v);
        dado_release(v);
        return dado_val_ok(dado_float(d));
    }
    if (dado_is_strlike_v(v)) {
        const DadoStr* ds = dado_as_str(v);
        const char* s = ds->data;
        size_t a = 0, z = ds->len;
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
    return dado_val_err("parse_float_err", DADO_VAL_NONE);
}

static inline DadoVal dado_to_int(DadoVal v)   { return dado_bi_int(v); }
static inline DadoVal dado_to_float(DadoVal v) { return dado_bi_float(v); }

/* Higher-Order Collection Builtins (with automatic T! lifting matching vm.rs) */
static DadoVal dado_bi_map(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (!dado_is_list(xs) || !dado_is_closure(cl)) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "map expects list and closure");
    }
    const DadoList* l = dado_as_list(xs);
    const DadoClosure* c = dado_as_closure(cl);
    bool fallible = c->has_try != 0u;
    DadoVal out = dado_val_list(l->len);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_hof_call_ref(c, 1, &l->items[i]);
        if (dado_is_err(r)) {
            dado_release(out); dado_release(xs); dado_release(cl);
            return r;
        }
        if (dado_is_ok(r)) {
            fallible = true;
            r = dado_unwrap_ok(r);
        }
        dado_list_push_raw(ol, r);
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(out) : out;
}

static DadoVal dado_bi_flat_map(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (!dado_is_list(xs) || !dado_is_closure(cl)) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "flat_map expects list and closure");
    }
    const DadoList* l = dado_as_list(xs);
    const DadoClosure* c = dado_as_closure(cl);
    bool fallible = c->has_try != 0u;
    DadoVal out = dado_val_list(0);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_hof_call_ref(c, 1, &l->items[i]);
        if (dado_is_err(r)) {
            dado_release(out); dado_release(xs); dado_release(cl);
            return r;
        }
        if (dado_is_ok(r)) {
            fallible = true;
            r = dado_unwrap_ok(r);
        }
        if (!dado_is_list(r)) {
            dado_release(r); dado_release(out); dado_release(xs); dado_release(cl);
            return dado_hard_err("TYP006", "flat_map closure must return list");
        }
        const DadoList* rl = dado_as_list(r);
        for (uint32_t j = 0; j < rl->len; j++) {
            dado_list_push_raw(ol, dado_retain(rl->items[j]));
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
    if (!dado_is_list(xs) || !dado_is_closure(cl)) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "filter_map expects list and closure");
    }
    const DadoList* l = dado_as_list(xs);
    const DadoClosure* c = dado_as_closure(cl);
    bool fallible = c->has_try != 0u;
    DadoVal out = dado_val_list(0);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_hof_call_ref(c, 1, &l->items[i]);
        if (dado_is_err(r)) {
            dado_release(out); dado_release(xs); dado_release(cl);
            return r;
        }
        if (dado_is_ok(r)) {
            fallible = true;
            r = dado_unwrap_ok(r);
        }
        if (!dado_is_none(r)) dado_list_push_raw(ol, r);
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(out) : out;
}

static DadoVal dado_bi_filter(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (!dado_is_list(xs) || !dado_is_closure(cl)) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "filter expects list and closure");
    }
    const DadoList* l = dado_as_list(xs);
    const DadoClosure* c = dado_as_closure(cl);
    bool fallible = c->has_try != 0u;
    DadoVal out = dado_val_list(0);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_hof_call_ref(c, 1, &l->items[i]);
        if (dado_is_err(r)) {
            dado_release(out); dado_release(xs); dado_release(cl);
            return r;
        }
        if (dado_is_ok(r)) {
            fallible = true;
            r = dado_unwrap_ok(r);
        }
        if (!dado_is_bool(r)) {
            dado_release(r); dado_release(out); dado_release(xs); dado_release(cl);
            return dado_hard_err("TYP006", "filter predicate must return bool");
        }
        if (dado_as_bool(r)) dado_list_push_raw(ol, dado_retain(l->items[i]));
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(out) : out;
}

static DadoVal dado_bi_fold(DadoVal xs, DadoVal init, DadoVal cl) {
    if (dado_is_err(xs))   { dado_release(init); dado_release(cl); return xs; }
    if (dado_is_err(init)) { dado_release(xs);   dado_release(cl); return init; }
    if (dado_is_err(cl))   { dado_release(xs);   dado_release(init); return cl; }
    if (!dado_is_list(xs) || !dado_is_closure(cl)) {
        dado_release(xs); dado_release(init); dado_release(cl);
        return dado_hard_err("TYP005", "fold expects list and closure");
    }
    const DadoList* l = dado_as_list(xs);
    const DadoClosure* c = dado_as_closure(cl);
    bool fallible = c->has_try != 0u;
    DadoVal acc = init;
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal args[2] = {acc, l->items[i]};
        DadoVal r = dado_hof_call_ref(c, 2, args);
        dado_release(acc);
        if (dado_is_err(r)) {
            dado_release(xs); dado_release(cl);
            return r;
        }
        if (dado_is_ok(r)) {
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
    if (!dado_is_list(xs) || !dado_is_closure(cl)) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "any expects list and closure");
    }
    const DadoList* l = dado_as_list(xs);
    const DadoClosure* c = dado_as_closure(cl);
    bool fallible = c->has_try != 0u;
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_hof_call_ref(c, 1, &l->items[i]);
        if (dado_is_err(r)) { dado_release(xs); dado_release(cl); return r; }
        if (dado_is_ok(r)) { fallible = true; r = dado_unwrap_ok(r); }
        if (!dado_is_bool(r)) {
            dado_release(r); dado_release(xs); dado_release(cl);
            return dado_hard_err("TYP006", "any predicate must return bool");
        }
        if (dado_as_bool(r)) {
            dado_release(xs); dado_release(cl);
            return fallible ? dado_val_ok(DADO_VAL_TRUE) : DADO_VAL_TRUE;
        }
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(DADO_VAL_FALSE) : DADO_VAL_FALSE;
}

static DadoVal dado_bi_all(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (!dado_is_list(xs) || !dado_is_closure(cl)) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "all expects list and closure");
    }
    const DadoList* l = dado_as_list(xs);
    const DadoClosure* c = dado_as_closure(cl);
    bool fallible = c->has_try != 0u;
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_hof_call_ref(c, 1, &l->items[i]);
        if (dado_is_err(r)) { dado_release(xs); dado_release(cl); return r; }
        if (dado_is_ok(r)) { fallible = true; r = dado_unwrap_ok(r); }
        if (!dado_is_bool(r)) {
            dado_release(r); dado_release(xs); dado_release(cl);
            return dado_hard_err("TYP006", "all predicate must return bool");
        }
        if (!dado_as_bool(r)) {
            dado_release(xs); dado_release(cl);
            return fallible ? dado_val_ok(DADO_VAL_FALSE) : DADO_VAL_FALSE;
        }
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(DADO_VAL_TRUE) : DADO_VAL_TRUE;
}

static DadoVal dado_bi_find(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (!dado_is_list(xs) || !dado_is_closure(cl)) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "find expects list and closure");
    }
    const DadoList* l = dado_as_list(xs);
    const DadoClosure* c = dado_as_closure(cl);
    bool fallible = c->has_try != 0u;
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_hof_call_ref(c, 1, &l->items[i]);
        if (dado_is_err(r)) { dado_release(xs); dado_release(cl); return r; }
        if (dado_is_ok(r)) { fallible = true; r = dado_unwrap_ok(r); }
        if (!dado_is_bool(r)) {
            dado_release(r); dado_release(xs); dado_release(cl);
            return dado_hard_err("TYP006", "find predicate must return bool");
        }
        if (dado_as_bool(r)) {
            DadoVal found = dado_retain(l->items[i]);
            dado_release(xs); dado_release(cl);
            return fallible ? dado_val_ok(found) : found;
        }
    }
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(DADO_VAL_NONE) : DADO_VAL_NONE;
}

static DadoVal dado_bi_group_by(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (!dado_is_list(xs) || !dado_is_closure(cl)) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "group_by expects list and closure");
    }
    const DadoList* l = dado_as_list(xs);
    const DadoClosure* c = dado_as_closure(cl);
    bool fallible = c->has_try != 0u;
    DadoVal out = dado_val_rec();
    DadoRec* or_rec = dado_as_rec(out);
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal kv = dado_hof_call_ref(c, 1, &l->items[i]);
        if (dado_is_err(kv)) { dado_release(out); dado_release(xs); dado_release(cl); return kv; }
        if (dado_is_ok(kv)) { fallible = true; kv = dado_unwrap_ok(kv); }
        DadoVal ks = dado_to_str(kv);
        DadoStr* ksp = dado_as_str(ks);
        int32_t idx = dado_rec_find_str(or_rec, ksp);
        if (idx >= 0) {
            dado_list_push_raw(dado_as_list(or_rec->entries[idx].val), dado_retain(l->items[i]));
            dado_release(ks);
        } else {
            DadoVal grp = dado_val_list(1);
            dado_list_push_raw(dado_as_list(grp), dado_retain(l->items[i]));
            dado_rec_put_owned(or_rec, ksp, grp);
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
    if (!dado_is_list(xs) || !dado_is_closure(by_cl)) {
        dado_release(xs); dado_release(by_cl); dado_release(desc_val);
        return dado_hard_err("TYP008", "sort_by expects list and 'by:' closure");
    }
    bool desc = dado_is_bool(desc_val) ? dado_as_bool(desc_val) : false;
    dado_release(desc_val);
    const DadoList* l = dado_as_list(xs);
    const DadoClosure* c = dado_as_closure(by_cl);
    if (l->len == 0) { dado_release(xs); dado_release(by_cl); return dado_val_list(0); }
    DadoSortPair* pairs = (DadoSortPair*)dado_malloc(dado_checked_mul_sz((size_t)l->len, sizeof(DadoSortPair)));
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal k = dado_hof_call_ref(c, 1, &l->items[i]);
        if (dado_is_err(k)) {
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
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < l->len; i++) {
        dado_release(pairs[i].key);
        ol->items[i] = pairs[i].item;
    }
    ol->len = l->len;
    dado_free(pairs);
    dado_release(xs);
    dado_release(by_cl);
    return out;
}

static DadoVal dado_bi_sum(DadoVal xs, DadoVal by_opt) {
    if (dado_is_err(xs))     { dado_release(by_opt); return xs; }
    if (dado_is_err(by_opt)) { dado_release(xs); return by_opt; }
    if (!dado_is_list(xs)) {
        dado_release(xs); dado_release(by_opt);
        return dado_hard_err("TYP005", "sum expects list");
    }
    const DadoList* l = dado_as_list(xs);
    const DadoClosure* c = dado_is_closure(by_opt) ? dado_as_closure(by_opt) : NULL;
    int64_t total_i = 0;
    double total_f = 0.0;
    bool is_float = false;
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal v = c ? dado_hof_call_ref(c, 1, &l->items[i]) : dado_retain(l->items[i]);
        if (dado_is_err(v)) { dado_release(xs); dado_release(by_opt); return v; }
        if (dado_is_int(v)) {
            int64_t iv = dado_as_int(v);
            dado_release(v);
            int64_t r = 0;
            if (dado_checked_i64_add(total_i, iv, &r)) total_i = r;
            else total_i = (iv > 0) ? INT64_MAX : INT64_MIN;
            total_f += (double)iv;
        } else if (dado_is_float(v)) {
            is_float = true;
            total_f += dado_as_float(v);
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
    if (!dado_is_list(xs)) { dado_release(xs); dado_release(n_val); return dado_hard_err("TYP005", "take expects list"); }
    int64_t n = (dado_is_int(n_val) && dado_as_int(n_val) > 0) ? dado_as_int(n_val) : 0;
    dado_release(n_val);
    const DadoList* l = dado_as_list(xs);
    uint32_t count = (uint64_t)n < (uint64_t)l->len ? (uint32_t)n : l->len;
    DadoVal out = dado_val_list(count);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < count; i++) ol->items[i] = dado_retain(l->items[i]);
    ol->len = count;
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_skip(DadoVal xs, DadoVal n_val) {
    if (dado_is_err(xs))    { dado_release(n_val); return xs; }
    if (dado_is_err(n_val)) { dado_release(xs); return n_val; }
    if (!dado_is_list(xs)) { dado_release(xs); dado_release(n_val); return dado_hard_err("TYP005", "skip expects list"); }
    int64_t n = (dado_is_int(n_val) && dado_as_int(n_val) > 0) ? dado_as_int(n_val) : 0;
    dado_release(n_val);
    const DadoList* l = dado_as_list(xs);
    uint32_t start = (uint64_t)n < (uint64_t)l->len ? (uint32_t)n : l->len;
    uint32_t count = l->len - start;
    DadoVal out = dado_val_list(count);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < count; i++) ol->items[i] = dado_retain(l->items[start + i]);
    ol->len = count;
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_slice(DadoVal target, DadoVal start_val, DadoVal end_val) {
    if (dado_is_hard_err(target))    { dado_release(start_val); dado_release(end_val); return target; }
    if (dado_is_hard_err(start_val)) { dado_release(target);    dado_release(end_val); return start_val; }
    if (dado_is_hard_err(end_val))   { dado_release(target);    dado_release(start_val); return end_val; }
    if (!dado_is_list(target) && !dado_is_strlike_v(target) && !dado_is_bytes(target)) {
        dado_release(target); dado_release(start_val); dado_release(end_val);
        return dado_hard_err("TYP005", "slice expects list, str, or bytes");
    }
    bool has_s = false, has_e = false;
    int64_t s = 0, e = 0;
    if (dado_is_int(start_val)) { has_s = true; s = dado_as_int(start_val); dado_release(start_val); }
    else if (!dado_is_none(start_val)) {
        dado_release(target); dado_release(start_val); dado_release(end_val);
        return dado_hard_err("TYP005", "slice 'start' expects int");
    }
    if (dado_is_int(end_val)) { has_e = true; e = dado_as_int(end_val); dado_release(end_val); }
    else if (!dado_is_none(end_val)) {
        dado_release(target); dado_release(end_val);
        return dado_hard_err("TYP005", "slice 'end' expects int");
    }
    return dado_slice(target, has_s, s, has_e, e);
}

static DadoVal dado_bi_reverse(DadoVal xs) {
    if (dado_is_err(xs)) return xs;
    if (!dado_is_list(xs)) { dado_release(xs); return dado_hard_err("TYP005", "reverse expects list"); }
    DadoList* l = dado_as_list(xs);
    if (l->rc == 1u) {
        for (uint32_t i = 0; i < l->len / 2u; i++) {
            DadoVal tmp = l->items[i];
            l->items[i] = l->items[l->len - 1u - i];
            l->items[l->len - 1u - i] = tmp;
        }
        return xs;
    }
    DadoVal out = dado_val_list(l->len);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < l->len; i++) {
        ol->items[i] = dado_retain(l->items[l->len - 1u - i]);
    }
    ol->len = l->len;
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_unique(DadoVal xs) {
    if (dado_is_err(xs)) return xs;
    if (!dado_is_list(xs)) { dado_release(xs); return dado_hard_err("TYP005", "unique expects list"); }
    const DadoList* l = dado_as_list(xs);
    DadoVal out = dado_val_list(0);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < l->len; i++) {
        bool dup = false;
        for (uint32_t j = 0; j < ol->len; j++) {
            if (dado_eq_ref(&ol->items[j], &l->items[i])) { dup = true; break; }
        }
        if (!dup) dado_list_push_raw(ol, dado_retain(l->items[i]));
    }
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_keys(DadoVal rec) {
    if (dado_is_err(rec)) return rec;
    if (!dado_is_rec(rec)) { dado_release(rec); return dado_hard_err("TYP005", "keys expects record"); }
    const DadoRec* r = dado_as_rec(rec);
    DadoVal out = dado_val_list(r->len);
    DadoList* ol = dado_as_list(out);
    if (r->len > 0) {
        const DadoRecEntry* stack_ptrs[32];
        const DadoRecEntry** sorted = (r->len <= 32u)
            ? stack_ptrs
            : (const DadoRecEntry**)dado_malloc(dado_checked_mul_sz((size_t)r->len, sizeof(const DadoRecEntry*)));
        dado_rec_sorted_entries(r, sorted);
        for (uint32_t i = 0; i < r->len; i++) {
            ol->items[i] = dado_val_from_str(dado_str_retain(sorted[i]->key));
        }
        if (sorted != stack_ptrs) dado_free(sorted);
    }
    ol->len = r->len;
    dado_release(rec);
    return out;
}

static DadoVal dado_bi_values(DadoVal rec) {
    if (dado_is_err(rec)) return rec;
    if (!dado_is_rec(rec)) { dado_release(rec); return dado_hard_err("TYP005", "values expects record"); }
    const DadoRec* r = dado_as_rec(rec);
    DadoVal out = dado_val_list(r->len);
    DadoList* ol = dado_as_list(out);
    if (r->len > 0) {
        const DadoRecEntry* stack_ptrs[32];
        const DadoRecEntry** sorted = (r->len <= 32u)
            ? stack_ptrs
            : (const DadoRecEntry**)dado_malloc(dado_checked_mul_sz((size_t)r->len, sizeof(const DadoRecEntry*)));
        dado_rec_sorted_entries(r, sorted);
        for (uint32_t i = 0; i < r->len; i++) {
            ol->items[i] = dado_retain(sorted[i]->val);
        }
        if (sorted != stack_ptrs) dado_free(sorted);
    }
    ol->len = r->len;
    dado_release(rec);
    return out;
}

static DadoVal dado_bi_entries(DadoVal rec) {
    if (dado_is_err(rec)) return rec;
    if (!dado_is_rec(rec)) { dado_release(rec); return dado_hard_err("TYP005", "entries expects record"); }
    const DadoRec* r = dado_as_rec(rec);
    DadoVal out = dado_val_list(r->len);
    DadoList* ol = dado_as_list(out);
    if (r->len > 0) {
        const DadoRecEntry* stack_ptrs[32];
        const DadoRecEntry** sorted = (r->len <= 32u)
            ? stack_ptrs
            : (const DadoRecEntry**)dado_malloc(dado_checked_mul_sz((size_t)r->len, sizeof(const DadoRecEntry*)));
        dado_rec_sorted_entries(r, sorted);
        for (uint32_t i = 0; i < r->len; i++) {
            DadoVal row = dado_val_rec_cap(2u);
            DadoRec* rr = dado_as_rec(row);
            dado_rec_push_new(rr, dado_str_new("key"), dado_val_from_str(dado_str_retain(sorted[i]->key)));
            dado_rec_push_new(rr, dado_str_new("value"), dado_retain(sorted[i]->val));
            ol->items[i] = row;
        }
        if (sorted != stack_ptrs) dado_free(sorted);
    }
    ol->len = r->len;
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
    if (!dado_is_list(xs) || !dado_is_closure(cl)) {
        dado_release(xs); dado_release(cl);
        return dado_hard_err("TYP005", "count expects list and closure");
    }
    const DadoList* l = dado_as_list(xs);
    const DadoClosure* c = dado_as_closure(cl);
    bool fallible = c->has_try != 0u;
    int64_t cnt = 0;
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal r = dado_hof_call_ref(c, 1, &l->items[i]);
        if (dado_is_err(r)) { dado_release(xs); dado_release(cl); return r; }
        if (dado_is_ok(r)) { fallible = true; r = dado_unwrap_ok(r); }
        if (!dado_is_bool(r)) {
            dado_release(r); dado_release(xs); dado_release(cl);
            return dado_hard_err("TYP006", "count predicate must return bool");
        }
        if (dado_as_bool(r)) cnt++;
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
    if (dado_is_list(col)) {
        const DadoList* l = dado_as_list(col);
        for (uint32_t i = 0; i < l->len; i++) {
            if (dado_eq_ref(&l->items[i], &item)) { found = true; break; }
        }
    } else if (dado_is_rec(col) && dado_is_strlike_v(item)) {
        found = dado_rec_find_str(dado_as_rec(col), dado_as_str(item)) >= 0;
    } else if (dado_is_strlike_v(col) && dado_is_strlike_v(item)) {
        const DadoStr* cs = dado_as_str(col);
        const DadoStr* is = dado_as_str(item);
        if (is->len == 0) found = true;
        else if (is->len <= cs->len) {
            found = dado_memmem(cs->data, cs->len, is->data, is->len) != NULL;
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
    if (!dado_is_int(start_v) || !dado_is_int(end_v)) {
        dado_release(start_v); dado_release(end_v);
        return dado_hard_err("TYP005", "range expects int bounds");
    }
    int64_t a = dado_as_int(start_v), b = dado_as_int(end_v);
    dado_release(start_v); dado_release(end_v);
    if (b <= a) return dado_val_list(0);
    uint64_t diff = (uint64_t)b - (uint64_t)a;
    if (diff > 10000000ULL) return dado_hard_err("VM005", "range size exceeds limit");
    DadoVal out = dado_val_list((uint32_t)diff);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < (uint32_t)diff; i++) ol->items[i] = dado_int(a + (int64_t)i);
    ol->len = (uint32_t)diff;
    return out;
}

static DadoVal dado_bi_sort(DadoVal xs) {
    if (dado_is_err(xs)) return xs;
    if (!dado_is_list(xs)) { dado_release(xs); return dado_hard_err("TYP005", "sort expects list"); }
    const DadoList* l = dado_as_list(xs);
    if (l->len == 0) { dado_release(xs); return dado_val_list(0); }
    DadoSortPair* pairs = (DadoSortPair*)dado_malloc(dado_checked_mul_sz((size_t)l->len, sizeof(DadoSortPair)));
    for (uint32_t i = 0; i < l->len; i++) {
        pairs[i].key = dado_retain(l->items[i]);
        pairs[i].item = pairs[i].key;
    }
    dado_stable_sort_pairs(pairs, l->len, false);
    DadoVal out = dado_val_list(l->len);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < l->len; i++) ol->items[i] = pairs[i].item;
    ol->len = l->len;
    dado_free(pairs);
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_flatten(DadoVal xs) {
    if (dado_is_err(xs)) return xs;
    if (!dado_is_list(xs)) { dado_release(xs); return dado_hard_err("TYP005", "flatten expects list"); }
    const DadoList* l = dado_as_list(xs);
    DadoVal out = dado_val_list(0);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal el = l->items[i];
        if (dado_is_list(el)) {
            const DadoList* sub = dado_as_list(el);
            for (uint32_t j = 0; j < sub->len; j++) {
                dado_list_push_raw(ol, dado_retain(sub->items[j]));
            }
        } else {
            dado_list_push_raw(ol, dado_retain(el));
        }
    }
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_abs(DadoVal v) {
    if (dado_is_err(v)) return v;
    if (dado_is_int(v)) {
        int64_t iv = dado_as_int(v);
        dado_release(v);
        if (iv == INT64_MIN) return dado_hard_err("OVF001", "abs(INT64_MIN) overflow");
        return dado_int(iv < 0 ? -iv : iv);
    }
    if (dado_is_float(v)) return dado_float(fabs(dado_as_float(v)));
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
    if (dado_is_int(v)) return v;
    if (dado_is_float(v)) return dado_float(round(dado_as_float(v)));
    dado_release(v);
    return dado_hard_err("TYP005", "round expects number");
}

static DadoVal dado_bi_floor(DadoVal v) {
    if (dado_is_err(v)) return v;
    if (dado_is_int(v)) return v;
    if (dado_is_float(v)) return dado_float(floor(dado_as_float(v)));
    dado_release(v);
    return dado_hard_err("TYP005", "floor expects number");
}

static DadoVal dado_bi_ceil(DadoVal v) {
    if (dado_is_err(v)) return v;
    if (dado_is_int(v)) return v;
    if (dado_is_float(v)) return dado_float(ceil(dado_as_float(v)));
    dado_release(v);
    return dado_hard_err("TYP005", "ceil expects number");
}

static DadoVal dado_bi_sqrt(DadoVal v) {
    if (dado_is_err(v)) return v;
    double d = 0.0;
    if (!dado_val_as_double(&v, &d)) { dado_release(v); return dado_hard_err("TYP005", "sqrt expects number"); }
    dado_release(v);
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
    dado_release(a); dado_release(b);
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
    bool r = dado_is_ok(v);
    dado_release(v);
    return dado_bool(r);
}

static DadoVal dado_bi_is_err(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    bool r = dado_is_err(v);
    dado_release(v);
    return dado_bool(r);
}

static DadoVal dado_bi_is_some(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    bool r = !dado_is_none(v);
    dado_release(v);
    return dado_bool(r);
}

static DadoVal dado_bi_is_none(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    bool r = dado_is_none(v);
    dado_release(v);
    return dado_bool(r);
}

static DadoVal dado_bi_unwrap_or(DadoVal v, DadoVal fallback) {
    if (dado_is_hard_err(v)) { dado_release(fallback); return v; }
    if (dado_is_none(v) || dado_is_err(v)) { dado_release(v); return fallback; }
    dado_release(fallback);
    return dado_unwrap_ok(v);
}

static DadoVal dado_bi_zip(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (!dado_is_list(a) || !dado_is_list(b)) {
        dado_release(a); dado_release(b);
        return dado_hard_err("TYP005", "zip expects lists");
    }
    const DadoList* la = dado_as_list(a);
    const DadoList* lb = dado_as_list(b);
    uint32_t n = la->len < lb->len ? la->len : lb->len;
    DadoVal out = dado_val_list(n);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < n; i++) {
        DadoVal pair = dado_val_list(2);
        DadoList* pl = dado_as_list(pair);
        dado_list_push_raw(pl, dado_retain(la->items[i]));
        dado_list_push_raw(pl, dado_retain(lb->items[i]));
        ol->items[i] = pair;
    }
    ol->len = n;
    dado_release(a); dado_release(b);
    return out;
}

static DadoVal dado_bi_enumerate(DadoVal xs) {
    if (dado_is_err(xs)) return xs;
    if (!dado_is_list(xs)) { dado_release(xs); return dado_hard_err("TYP005", "enumerate expects list"); }
    const DadoList* l = dado_as_list(xs);
    uint32_t n = l->len;
    DadoVal out = dado_val_list(n);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0; i < n; i++) {
        DadoVal pair = dado_val_list(2);
        DadoList* pl = dado_as_list(pair);
        dado_list_push_raw(pl, dado_int((int64_t)i));
        dado_list_push_raw(pl, dado_retain(l->items[i]));
        ol->items[i] = pair;
    }
    ol->len = n;
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_from_entries(DadoVal xs) {
    if (dado_is_err(xs)) return xs;
    if (!dado_is_list(xs)) { dado_release(xs); return dado_hard_err("TYP005", "from_entries expects list"); }
    const DadoList* l = dado_as_list(xs);
    DadoVal out = dado_val_rec();
    DadoRec* or_rec = dado_as_rec(out);
    for (uint32_t i = 0; i < l->len; i++) {
        DadoVal el = l->items[i];
        if (dado_is_rec(el)) {
            const DadoRec* er = dado_as_rec(el);
            const DadoVal* k = dado_rec_get_cstr(er, "key");
            const DadoVal* v = dado_rec_get_cstr(er, "value");
            if (k && dado_val_is_strlike(k)) {
                dado_rec_put_owned(or_rec, dado_str_retain(dado_as_str(*k)), v ? dado_retain(*v) : DADO_VAL_NONE);
            }
        } else if (dado_is_list(el)) {
            const DadoList* sub = dado_as_list(el);
            if (sub->len >= 2 && dado_is_strlike_v(sub->items[0])) {
                dado_rec_put_owned(or_rec, dado_str_retain(dado_as_str(sub->items[0])), dado_retain(sub->items[1]));
            }
        }
    }
    dado_release(xs);
    return out;
}

static DadoVal dado_bi_merge(DadoVal a, DadoVal b) {
    if (dado_is_err(a)) { dado_release(b); return a; }
    if (dado_is_err(b)) { dado_release(a); return b; }
    if (!dado_is_rec(a) || !dado_is_rec(b)) {
        dado_release(a); dado_release(b);
        return dado_hard_err("TYP005", "merge expects records");
    }
    DadoVal err = dado_rec_spread(&a, b);
    if (dado_is_err(err)) { dado_release(a); return err; }
    return a;
}

static DadoVal dado_bi_type_of(DadoVal v) {
    if (dado_is_hard_err(v)) return v;
    const char* tn = dado_type_name(dado_tag(v));
    dado_release(v);
    return dado_val_str(tn);
}

static DadoVal dado_bi_assert(DadoVal cond, DadoVal msg) {
    if (dado_is_err(cond)) { dado_release(msg); return cond; }
    if (dado_is_err(msg))  { dado_release(cond); return msg; }
    if (cond == DADO_VAL_TRUE) {
        dado_release(msg);
        return DADO_VAL_NONE;
    }
    const char* ms = dado_is_strlike_v(msg) ? dado_as_str(msg)->data : "assertion failed";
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
    if (!dado_is_strlike_v(text) || !dado_is_strlike_v(sub)) {
        dado_release(text); dado_release(sub);
        return dado_hard_err("ARG_ERR", "txt.contains expects str arguments");
    }
    const DadoStr* ts = dado_as_str(text);
    const DadoStr* ss = dado_as_str(sub);
    bool found = dado_memmem(ts->data, ts->len, ss->data, ss->len) != NULL;
    dado_release(text); dado_release(sub);
    return dado_bool(found);
}

static DadoVal dado_txt_count(DadoVal text, DadoVal sub) {
    if (dado_is_err(text)) { dado_release(sub); return text; }
    if (dado_is_err(sub))  { dado_release(text); return sub; }
    if (!dado_is_strlike_v(text) || !dado_is_strlike_v(sub)) {
        dado_release(text); dado_release(sub);
        return dado_hard_err("ARG_ERR", "txt.count expects str arguments");
    }
    int64_t cnt = 0;
    const DadoStr* ts = dado_as_str(text);
    const DadoStr* ss = dado_as_str(sub);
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
    if (!dado_is_strlike_v(text) || !dado_is_strlike_v(from) || !dado_is_strlike_v(to)) {
        dado_release(text); dado_release(from); dado_release(to);
        return dado_hard_err("ARG_ERR", "txt.replace expects str arguments");
    }
    const DadoStr* ts = dado_as_str(text);
    const DadoStr* fs = dado_as_str(from);
    const DadoStr* tos = dado_as_str(to);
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
    return dado_val_from_str(dado_str_from_buf(&b));
}

static DadoVal dado_txt_split(DadoVal text, DadoVal sep) {
    if (dado_is_err(text)) { dado_release(sep); return text; }
    if (dado_is_err(sep))  { dado_release(text); return sep; }
    if (!dado_is_strlike_v(text) || !dado_is_strlike_v(sep)) {
        dado_release(text); dado_release(sep);
        return dado_hard_err("ARG_ERR", "txt.split expects str arguments");
    }
    const DadoStr* ts = dado_as_str(text);
    const DadoStr* ss = dado_as_str(sep);
    DadoVal out = dado_val_list(0);
    DadoList* ol = dado_as_list(out);
    if (ss->len == 0) {
        /* Matches Rust str::split(""): ["", c1, c2, ..., ""] */
        dado_list_push_raw(ol, dado_val_str_static(dado_str_empty()));
        size_t pos = 0;
        while (pos < ts->len) {
            size_t st = pos;
            (void)dado_utf8_decode_one(ts->data, ts->len, &pos);
            dado_list_push_raw(ol, dado_val_str_len(ts->data + st, pos - st));
        }
        dado_list_push_raw(ol, dado_val_str_static(dado_str_empty()));
    } else {
        size_t pos = 0;
        for (;;) {
            const char* hit = dado_memmem(ts->data + pos, ts->len - pos, ss->data, ss->len);
            if (!hit) {
                dado_list_push_raw(ol, dado_val_str_len(ts->data + pos, ts->len - pos));
                break;
            }
            size_t hidx = (size_t)(hit - ts->data);
            dado_list_push_raw(ol, dado_val_str_len(ts->data + pos, hidx - pos));
            pos = hidx + ss->len;
        }
    }
    dado_release(text); dado_release(sep);
    return out;
}

static DadoVal dado_txt_join(DadoVal items, DadoVal sep) {
    if (dado_is_err(items)) { dado_release(sep); return items; }
    if (dado_is_err(sep))   { dado_release(items); return sep; }
    if (!dado_is_list(items) || !dado_is_strlike_v(sep)) {
        dado_release(items); dado_release(sep);
        return dado_hard_err("ARG_ERR", "txt.join expects items: list<str>, sep: str");
    }
    const DadoList* l = dado_as_list(items);
    const DadoStr* ss = dado_as_str(sep);
    DadoBuf b;
    dado_buf_init(&b);
    for (uint32_t i = 0; i < l->len; i++) {
        if (i > 0 && ss->len > 0) dado_buf_push_mem(&b, ss->data, ss->len);
        const DadoVal* el = &l->items[i];
        if (dado_val_is_strlike(el)) {
            const DadoStr* es = dado_as_str(*el);
            dado_buf_push_mem(&b, es->data, es->len);
        } else {
            dado_json_write_val(&b, el, false, 0);
        }
    }
    dado_release(items); dado_release(sep);
    return dado_val_from_str(dado_str_from_buf(&b));
}

static inline bool dado_is_unicode_ws(uint32_t cp) {
    return cp == ' ' || cp == '\t' || cp == '\n' || cp == '\r' || cp == '\v' || cp == '\f' ||
           cp == 0x85u || cp == 0xA0u || cp == 0x1680u ||
           (cp >= 0x2000u && cp <= 0x200Au) || cp == 0x2028u || cp == 0x2029u ||
           cp == 0x202Fu || cp == 0x205Fu || cp == 0x3000u || cp == 0xFEFFu;
}

static DadoVal dado_txt_trim(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.trim expects text: str");
    }
    const DadoStr* s = dado_as_str(text);
    size_t a = 0, z = s->len;
    if (dado_str_is_ascii(s)) {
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
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.lower expects text: str");
    }
    const DadoStr* s = dado_as_str(text);
    DadoBuf b;
    dado_buf_init(&b);
    dado_buf_reserve(&b, s->len);
    for (uint32_t i = 0; i < s->len; i++) {
        unsigned char c = (unsigned char)s->data[i];
        if (c >= 'A' && c <= 'Z') dado_buf_push_char(&b, (char)(c + 32));
        else dado_buf_push_char(&b, (char)c);
    }
    dado_release(text);
    return dado_val_from_str(dado_str_from_buf(&b));
}

static DadoVal dado_txt_upper(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.upper expects text: str");
    }
    const DadoStr* s = dado_as_str(text);
    DadoBuf b;
    dado_buf_init(&b);
    dado_buf_reserve(&b, s->len);
    for (uint32_t i = 0; i < s->len; i++) {
        unsigned char c = (unsigned char)s->data[i];
        if (c >= 'a' && c <= 'z') dado_buf_push_char(&b, (char)(c - 32));
        else dado_buf_push_char(&b, (char)c);
    }
    dado_release(text);
    return dado_val_from_str(dado_str_from_buf(&b));
}

static DadoVal dado_txt_lines(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.lines expects text: str");
    }
    const DadoStr* s = dado_as_str(text);
    DadoVal out = dado_val_list(0);
    DadoList* ol = dado_as_list(out);
    size_t pos = 0;
    while (pos < s->len) {
        size_t start = pos;
        while (pos < s->len && s->data[pos] != '\n') pos++;
        size_t end = pos;
        if (end > start && s->data[end - 1] == '\r') end--;
        dado_list_push_raw(ol, dado_val_str_len(s->data + start, end - start));
        if (pos < s->len && s->data[pos] == '\n') pos++;
    }
    dado_release(text);
    return out;
}

static DadoVal dado_txt_words(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.words expects text: str");
    }
    const DadoStr* s = dado_as_str(text);
    DadoVal out = dado_val_list(0);
    DadoList* ol = dado_as_list(out);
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
            dado_list_push_raw(ol, dado_val_str_len(s->data + start, pos - start));
        }
    }
    dado_release(text);
    return out;
}

static DadoVal dado_txt_starts_with(DadoVal text, DadoVal prefix) {
    if (dado_is_err(text))   { dado_release(prefix); return text; }
    if (dado_is_err(prefix)) { dado_release(text); return prefix; }
    if (!dado_is_strlike_v(text) || !dado_is_strlike_v(prefix)) {
        dado_release(text); dado_release(prefix);
        return dado_hard_err("ARG_ERR", "txt.starts_with expects str arguments");
    }
    const DadoStr* ts = dado_as_str(text);
    const DadoStr* ps = dado_as_str(prefix);
    bool ok = ps->len <= ts->len && dado_safe_memcmp(ts->data, ps->data, ps->len) == 0;
    dado_release(text); dado_release(prefix);
    return dado_bool(ok);
}

static DadoVal dado_txt_ends_with(DadoVal text, DadoVal suffix) {
    if (dado_is_err(text))   { dado_release(suffix); return text; }
    if (dado_is_err(suffix)) { dado_release(text); return suffix; }
    if (!dado_is_strlike_v(text) || !dado_is_strlike_v(suffix)) {
        dado_release(text); dado_release(suffix);
        return dado_hard_err("ARG_ERR", "txt.ends_with expects str arguments");
    }
    const DadoStr* ts = dado_as_str(text);
    const DadoStr* ss = dado_as_str(suffix);
    bool ok = ss->len <= ts->len &&
              dado_safe_memcmp(ts->data + (ts->len - ss->len), ss->data, ss->len) == 0;
    dado_release(text); dado_release(suffix);
    return dado_bool(ok);
}

static DadoVal dado_txt_chars(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.chars expects text: str");
    }
    const DadoStr* s = dado_as_str(text);
    if (dado_str_is_ascii(s)) {
        DadoVal out = dado_val_list(s->len);
        DadoList* ol = dado_as_list(out);
        if (!dado_str_ascii_inited) dado_str_init_ascii_table();
        for (uint32_t i = 0; i < s->len; i++) {
            ol->items[i] = dado_val_str_static(&dado_str_ascii_table[(uint8_t)s->data[i]]);
        }
        ol->len = s->len;
        dado_release(text);
        return out;
    }
    DadoVal out = dado_val_list((uint32_t)dado_utf8_char_count(s));
    DadoList* ol = dado_as_list(out);
    size_t pos = 0;
    while (pos < s->len) {
        size_t st = pos;
        (void)dado_utf8_decode_one(s->data, s->len, &pos);
        dado_list_push_raw(ol, dado_val_str_len(s->data + st, pos - st));
    }
    dado_release(text);
    return out;
}

static DadoVal dado_txt_slice(DadoVal text, DadoVal start_v, DadoVal end_v) {
    if (dado_is_err(text))    { dado_release(start_v); dado_release(end_v); return text; }
    if (dado_is_err(start_v)) { dado_release(text);    dado_release(end_v); return start_v; }
    if (dado_is_err(end_v))   { dado_release(text);    dado_release(start_v); return end_v; }
    if (!dado_is_strlike_v(text) || !dado_is_int(start_v)) {
        dado_release(text); dado_release(start_v); dado_release(end_v);
        return dado_hard_err("ARG_ERR", "txt.slice expects text: str, start: int");
    }
    int64_t start_i = dado_as_int(start_v);
    dado_release(start_v);
    bool has_end = false;
    int64_t end_i = 0;
    if (dado_is_int(end_v)) { has_end = true; end_i = dado_as_int(end_v); dado_release(end_v); }
    else if (!dado_is_none(end_v)) {
        dado_release(text); dado_release(end_v);
        return dado_hard_err("ARG_ERR", "txt.slice expects end: int");
    }
    DadoVal out = dado_str_slice_impl(dado_as_str(text), true, start_i, has_end, end_i);
    dado_release(text);
    return out;
}

static DadoVal dado_txt_index_of(DadoVal text, DadoVal sub) {
    if (dado_is_err(text)) { dado_release(sub); return text; }
    if (dado_is_err(sub))  { dado_release(text); return sub; }
    if (!dado_is_strlike_v(text) || !dado_is_strlike_v(sub)) {
        dado_release(text); dado_release(sub);
        return dado_hard_err("ARG_ERR", "txt.index_of expects str arguments");
    }
    const DadoStr* ts = dado_as_str(text);
    const DadoStr* ss = dado_as_str(sub);
    const char* hit = dado_memmem(ts->data, ts->len, ss->data, ss->len);
    int64_t res = -1;
    if (hit) {
        size_t byte_idx = (size_t)(hit - ts->data);
        res = dado_str_is_ascii(ts) ? (int64_t)byte_idx : (int64_t)dado_utf8_count_slice(ts->data, byte_idx);
    }
    dado_release(text); dado_release(sub);
    return dado_int(res);
}

static DadoVal dado_txt_char_code_slow_borrow(DadoVal ch) {
    if (dado_is_err(ch)) return dado_retain(ch);
    if (!dado_is_strlike_v(ch)) {
        return dado_hard_err("ARG_ERR", "txt.char_code expects ch: str");
    }
    const DadoStr* s = dado_as_str(ch);
    int64_t code = -1;
    if (s->len > 0) {
        size_t pos = 0;
        code = (int64_t)dado_utf8_decode_one(s->data, s->len, &pos);
    }
    return dado_int(code);
}

static inline DadoVal dado_txt_char_code_borrow(DadoVal ch) {
    if (dado_is_str(ch)) {
        const DadoStr* s = dado_as_str(ch);
        if (s->len > 0u && (unsigned char)s->data[0] < 0x80u) {
            return dado_sint((int64_t)(unsigned char)s->data[0]);
        }
    }
    return dado_txt_char_code_slow_borrow(ch);
}

static inline DadoVal dado_txt_char_code(DadoVal ch) {
    DadoVal r = dado_txt_char_code_borrow(ch);
    dado_release(ch);
    return r;
}

static DadoVal dado_txt_from_char_code(DadoVal code_v) {
    if (dado_is_err(code_v)) return code_v;
    if (!dado_is_int(code_v)) {
        dado_release(code_v);
        return dado_hard_err("ARG_ERR", "txt.from_char_code expects code: int");
    }
    int64_t code = dado_as_int(code_v);
    dado_release(code_v);
    if (code < 0 || code > 0x10FFFF || (code >= 0xD800 && code <= 0xDFFF)) {
        return dado_val_err_msg("char_code_err", "invalid unicode scalar value");
    }
    if (code < 128) return dado_val_ok(dado_val_str_static(dado_str_ascii_char((uint8_t)code)));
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
    if (!dado_is_strlike_v(text) || !dado_is_strlike_v(pattern)) {
        dado_release(text); dado_release(pattern);
        return dado_hard_err("ARG_ERR", "txt.regex_find expects str arguments");
    }
    DadoRxProg pr;
    const DadoStr* ps = dado_as_str(pattern);
    if (!dado_rx_compile(ps->data, ps->len, &pr)) {
        const char* err = pr.err ? pr.err : "invalid regex";
        dado_rx_free(&pr); dado_release(text); dado_release(pattern);
        return dado_val_err_msg("regex_err", err);
    }
    const DadoStr* ts = dado_as_str(text);
    const char* s = ts->data;
    size_t slen = ts->len;
    DadoVal out = dado_val_list(0);
    DadoList* ol = dado_as_list(out);
    size_t pos = 0;
    ptrdiff_t caps[20];
    while (pos <= slen && dado_rx_search(&pr, s, slen, pos, caps)) {
        size_t m0 = (size_t)caps[0];
        size_t m1 = (size_t)caps[1];
        dado_list_push_raw(ol, dado_val_str_len(s + m0, m1 - m0));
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
    if (!dado_is_strlike_v(text) || !dado_is_strlike_v(pattern) || !dado_is_strlike_v(to)) {
        dado_release(text); dado_release(pattern); dado_release(to);
        return dado_hard_err("ARG_ERR", "txt.regex_replace expects str arguments");
    }
    DadoRxProg pr;
    const DadoStr* ps = dado_as_str(pattern);
    if (!dado_rx_compile(ps->data, ps->len, &pr)) {
        const char* err = pr.err ? pr.err : "invalid regex";
        dado_rx_free(&pr); dado_release(text); dado_release(pattern); dado_release(to);
        return dado_val_err_msg("regex_err", err);
    }
    const DadoStr* ts = dado_as_str(text);
    const DadoStr* tos = dado_as_str(to);
    const char* s = ts->data;
    size_t slen = ts->len;
    const char* rep = tos->data;
    size_t rlen = tos->len;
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
    return dado_val_ok(dado_val_from_str(dado_str_from_buf(&b)));
}

/* ============================================================================
 * SECTION 7: path, fs, env, time, exec Packs (Win32 UTF-16 & POSIX)
 * ============================================================================ */

#if defined(_WIN32) && !defined(DADO_EMBED_SELFHOST)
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
    if (!dado_is_strlike_v(base) || !dado_is_strlike_v(child)) {
        dado_release(base); dado_release(child);
        return dado_hard_err("ARG_ERR", "path.join expects path/str arguments");
    }
    const DadoStr* bs = dado_as_str(base);
    const DadoStr* cs = dado_as_str(child);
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
    if (!dado_is_strlike_v(p)) { dado_release(p); return dado_hard_err("ARG_ERR", "path.dir expects path"); }
    DadoBuf b;
    dado_buf_init(&b);
    const DadoStr* ps = dado_as_str(p);
    dado_normalize_slashes_buf(&b, ps->data, ps->len);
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
    if (!dado_is_strlike_v(p)) { dado_release(p); return dado_hard_err("ARG_ERR", "path.name expects path"); }
    DadoBuf b;
    dado_buf_init(&b);
    const DadoStr* ps = dado_as_str(p);
    dado_normalize_slashes_buf(&b, ps->data, ps->len);
    dado_release(p);
    const char* ns = ""; size_t nlen = 0;
    dado_path_name_span(b.data ? b.data : "", b.len, &ns, &nlen);
    DadoVal out = dado_val_str_len(ns, nlen);
    dado_buf_free(&b);
    return out;
}

static DadoVal dado_path_stem(DadoVal p) {
    if (dado_is_err(p)) return p;
    if (!dado_is_strlike_v(p)) { dado_release(p); return dado_hard_err("ARG_ERR", "path.stem expects path"); }
    DadoBuf b;
    dado_buf_init(&b);
    const DadoStr* ps = dado_as_str(p);
    dado_normalize_slashes_buf(&b, ps->data, ps->len);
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
    if (!dado_is_strlike_v(p)) { dado_release(p); return dado_hard_err("ARG_ERR", "path.ext expects path"); }
    DadoBuf b;
    dado_buf_init(&b);
    const DadoStr* ps = dado_as_str(p);
    dado_normalize_slashes_buf(&b, ps->data, ps->len);
    dado_release(p);
    const char* ns = ""; size_t nlen = 0;
    dado_path_name_span(b.data ? b.data : "", b.len, &ns, &nlen);
    size_t dot = nlen;
    while (dot > 0 && ns[dot - 1] != '.') dot--;
    DadoVal out;
    if (dot <= 1 || dot >= nlen) out = dado_val_str_static(dado_str_empty());
    else out = dado_val_str_len(ns + dot, nlen - dot);
    dado_buf_free(&b);
    return out;
}

static DadoVal dado_path_is_abs(DadoVal p) {
    if (dado_is_err(p)) return p;
    if (!dado_is_strlike_v(p)) { dado_release(p); return dado_hard_err("ARG_ERR", "path.is_abs expects path"); }
    const DadoStr* ps = dado_as_str(p);
    bool r = dado_cstr_is_abs_path(ps->data, ps->len);
    dado_release(p);
    return dado_bool(r);
}

static DadoVal dado_path_normalize(DadoVal p) {
    if (dado_is_err(p)) return p;
    if (!dado_is_strlike_v(p)) { dado_release(p); return dado_hard_err("ARG_ERR", "path.normalize expects path"); }
    DadoBuf norm;
    dado_buf_init(&norm);
    const DadoStr* ps = dado_as_str(p);
    dado_normalize_slashes_buf(&norm, ps->data, ps->len);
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
    DadoList* sl = dado_as_list(stack);
    size_t pos = prefix_len;
    while (pos <= len) {
        size_t st = pos;
        while (pos < len && s[pos] != '/') pos++;
        size_t slen = pos - st;
        if (slen == 0 || (slen == 1 && s[st] == '.')) {
            /* skip */
        } else if (slen == 2 && s[st] == '.' && s[st + 1] == '.') {
            if (sl->len > 0 && !dado_str_eq_cstr(dado_as_str(sl->items[sl->len - 1]), "..", 2)) {
                dado_release(sl->items[--sl->len]);
            } else if (prefix_len == 0) {
                dado_list_push_raw(sl, dado_val_str(".."));
            }
        } else {
            dado_list_push_raw(sl, dado_val_str_len(s + st, slen));
        }
        if (pos == len) break;
        pos++;
    }
    DadoBuf out;
    dado_buf_init(&out);
    if (prefix_len > 0) dado_buf_push_mem(&out, s, prefix_len);
    for (uint32_t i = 0; i < sl->len; i++) {
        if (i > 0) dado_buf_push_char(&out, '/');
        const DadoStr* seg = dado_as_str(sl->items[i]);
        dado_buf_push_mem(&out, seg->data, seg->len);
    }
    dado_release(stack);
    dado_buf_free(&norm);
    DadoVal res = out.len > 0 ? dado_val_path_len(out.data, out.len) : dado_val_path(".");
    dado_buf_free(&out);
    return res;
}

#ifdef DADO_EMBED_SELFHOST
/* ============================================================================
 * EMBEDDED SELFHOST SANDBOX BRIDGE (DADO_EMBED_SELFHOST)
 * ============================================================================
 * Physical compile-time air-gap: zero OS filesystem/process/env/time syscalls.
 * Only fs.read / fs.exists / fs.stat / fs.write are routed to Rust host
 * SelfhostSandboxHost callbacks; every other side-effecting op is hard-wired
 * to return a non-swallowable SELFHOST_SANDBOX hard fault.
 * ============================================================================ */
typedef struct DadoHostSandbox {
    void* ctx;
    int (*fs_read)(
        void* ctx,
        const char* path, size_t path_len,
        char** out_data, size_t* out_len,
        char** err_code, size_t* err_code_len,
        char** err_msg, size_t* err_msg_len
    );
    int (*fs_exists)(
        void* ctx,
        const char* path, size_t path_len,
        int* out_exists,
        char** err_code, size_t* err_code_len,
        char** err_msg, size_t* err_msg_len
    );
    int (*fs_stat)(
        void* ctx,
        const char* path, size_t path_len,
        int* out_exists, int* out_is_dir, int64_t* out_size,
        char** err_code, size_t* err_code_len,
        char** err_msg, size_t* err_msg_len
    );
    int (*fs_write)(
        void* ctx,
        const char* path, size_t path_len,
        const char* data, size_t data_len,
        char** err_code, size_t* err_code_len,
        char** err_msg, size_t* err_msg_len
    );
    void (*free_host_buf)(char* ptr, size_t len);
} DadoHostSandbox;

char* dado_selfhost_invoke_json(
    const DadoHostSandbox* sandbox,
    const char* req_json,
    size_t req_len,
    size_t* out_len,
    int* out_is_err
);
void dado_selfhost_free_str(char* p);
void dado_selfhost_shutdown(void);

static const DadoHostSandbox* dado_active_sandbox = NULL;

static DadoVal dado_sandbox_make_err(
    const DadoHostSandbox* sb,
    int rc,
    const char* fallback_code,
    char* ec, size_t ecl,
    char* em, size_t eml
) {
    DadoStr* code_s = (ec && ecl > 0) ? dado_str_new_len(ec, ecl) : dado_str_new(fallback_code ? fallback_code : "SELFHOST_SANDBOX");
    DadoStr* msg_s = (em && eml > 0) ? dado_str_new_len(em, eml) : dado_str_empty();
    if (ec && sb && sb->free_host_buf) sb->free_host_buf(ec, ecl);
    if (em && sb && sb->free_host_buf) sb->free_host_buf(em, eml);
    bool is_hard = (rc < 0) || dado_is_hard_fault_code(code_s->data);
    DadoErr* e = (DadoErr*)dado_pool_alloc(sizeof(DadoErr));
    e->rc = 1u;
    e->code = code_s;
    e->msg = msg_s;
    e->detail = dado_val_from_str(dado_str_retain(msg_s));
    e->is_hard = is_hard ? 1u : 0u;
    return DADO_TAG_ERR | (uint64_t)(uintptr_t)e;
}

static DadoVal dado_fs_read(DadoVal path) {
    if (dado_is_err(path)) return path;
    if (!dado_is_strlike_v(path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.read expects path"); }
    const DadoHostSandbox* sb = dado_active_sandbox;
    if (!sb || !sb->fs_read) {
        dado_release(path);
        return dado_hard_err("SELFHOST_SANDBOX", "selfhost sandbox fs.read unavailable");
    }
    const DadoStr* ps = dado_as_str(path);
    char* out_data = NULL; size_t out_len = 0;
    char* ec = NULL; size_t ecl = 0;
    char* em = NULL; size_t eml = 0;
    int rc = sb->fs_read(sb->ctx, ps->data, (size_t)ps->len, &out_data, &out_len, &ec, &ecl, &em, &eml);
    dado_release(path);
    if (rc != 0) {
        if (out_data && sb->free_host_buf) sb->free_host_buf(out_data, out_len);
        return dado_sandbox_make_err(sb, rc, "fs_read_err", ec, ecl, em, eml);
    }
    if (ec && sb->free_host_buf) sb->free_host_buf(ec, ecl);
    if (em && sb->free_host_buf) sb->free_host_buf(em, eml);
    DadoVal s = (out_data && out_len > 0) ? dado_val_str_len(out_data, out_len) : dado_val_from_str(dado_str_empty());
    if (out_data && sb->free_host_buf) sb->free_host_buf(out_data, out_len);
    return dado_val_ok(s);
}

static DadoVal dado_fs_exists(DadoVal path) {
    if (dado_is_err(path)) return path;
    if (!dado_is_strlike_v(path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.exists expects path"); }
    const DadoHostSandbox* sb = dado_active_sandbox;
    if (!sb || !sb->fs_exists) {
        dado_release(path);
        return dado_hard_err("SELFHOST_SANDBOX", "selfhost sandbox fs.exists unavailable");
    }
    const DadoStr* ps = dado_as_str(path);
    int exists = 0;
    char* ec = NULL; size_t ecl = 0;
    char* em = NULL; size_t eml = 0;
    int rc = sb->fs_exists(sb->ctx, ps->data, (size_t)ps->len, &exists, &ec, &ecl, &em, &eml);
    dado_release(path);
    if (rc != 0) {
        return dado_sandbox_make_err(sb, rc, "SELFHOST_SANDBOX", ec, ecl, em, eml);
    }
    if (ec && sb->free_host_buf) sb->free_host_buf(ec, ecl);
    if (em && sb->free_host_buf) sb->free_host_buf(em, eml);
    return dado_bool(exists != 0);
}

static DadoVal dado_fs_stat(DadoVal path) {
    if (dado_is_err(path)) return path;
    if (!dado_is_strlike_v(path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.stat expects path"); }
    const DadoHostSandbox* sb = dado_active_sandbox;
    if (!sb || !sb->fs_stat) {
        dado_release(path);
        return dado_hard_err("SELFHOST_SANDBOX", "selfhost sandbox fs.stat unavailable");
    }
    const DadoStr* ps = dado_as_str(path);
    int exists = 0;
    int is_dir = 0;
    int64_t fsize = 0;
    char* ec = NULL; size_t ecl = 0;
    char* em = NULL; size_t eml = 0;
    int rc = sb->fs_stat(sb->ctx, ps->data, (size_t)ps->len, &exists, &is_dir, &fsize, &ec, &ecl, &em, &eml);
    dado_release(path);
    if (rc != 0) {
        return dado_sandbox_make_err(sb, rc, "SELFHOST_SANDBOX", ec, ecl, em, eml);
    }
    if (ec && sb->free_host_buf) sb->free_host_buf(ec, ecl);
    if (em && sb->free_host_buf) sb->free_host_buf(em, eml);
    DadoVal rec = dado_val_rec_cap(3u);
    DadoRec* rr = dado_as_rec(rec);
    dado_rec_push_new(rr, dado_str_new("exists"), dado_bool(exists != 0));
    dado_rec_push_new(rr, dado_str_new("is_dir"), dado_bool(is_dir != 0));
    dado_rec_push_new(rr, dado_str_new("size"), dado_int(fsize));
    return dado_val_ok(rec);
}

static DadoVal dado_fs_write(DadoVal path, DadoVal text) {
    if (dado_is_err(path)) { dado_release(text); return path; }
    if (dado_is_err(text)) { dado_release(path); return text; }
    if (!dado_is_strlike_v(path) || !dado_is_strlike_v(text)) {
        dado_release(path); dado_release(text);
        return dado_hard_err("ARG_ERR", "fs.write expects path and text");
    }
    const DadoHostSandbox* sb = dado_active_sandbox;
    if (!sb || !sb->fs_write) {
        dado_release(path); dado_release(text);
        return dado_hard_err("SELFHOST_SANDBOX", "selfhost sandbox fs.write unavailable");
    }
    const DadoStr* ps = dado_as_str(path);
    const DadoStr* ts = dado_as_str(text);
    char* ec = NULL; size_t ecl = 0;
    char* em = NULL; size_t eml = 0;
    int rc = sb->fs_write(sb->ctx, ps->data, (size_t)ps->len, ts->data, (size_t)ts->len, &ec, &ecl, &em, &eml);
    if (rc != 0) {
        dado_release(path); dado_release(text);
        return dado_sandbox_make_err(sb, rc, "SELFHOST_SANDBOX", ec, ecl, em, eml);
    }
    if (ec && sb->free_host_buf) sb->free_host_buf(ec, ecl);
    if (em && sb->free_host_buf) sb->free_host_buf(em, eml);
    DadoVal rec = dado_val_rec_cap(2u);
    DadoRec* rr = dado_as_rec(rec);
    DadoVal p_out = dado_val_path_len(ps->data, ps->len);
    dado_rec_push_new(rr, dado_str_new("bytes"), dado_int((int64_t)ts->len));
    dado_rec_push_new(rr, dado_str_new("path"), p_out);
    dado_release(path); dado_release(text);
    return dado_val_ok(rec);
}

static DadoVal dado_fs_append(DadoVal path, DadoVal text) {
    dado_release(path); dado_release(text);
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'fs.append'");
}
static DadoVal dado_fs_mkdir(DadoVal path) {
    dado_release(path);
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'fs.mkdir'");
}
static DadoVal dado_fs_move(DadoVal from, DadoVal to) {
    dado_release(from); dado_release(to);
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'fs.move'");
}
static DadoVal dado_fs_del(DadoVal path) {
    dado_release(path);
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'fs.del'");
}
static DadoVal dado_fs_find(DadoVal dir, DadoVal glob, DadoVal exclude_dirs) {
    dado_release(dir); dado_release(glob); dado_release(exclude_dirs);
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'fs.find'");
}
static DadoVal dado_fs_read_bytes(DadoVal path) {
    dado_release(path);
    return dado_hard_err("CAP001", "fs binary io disabled in embedded selfhost");
}
static DadoVal dado_fs_write_bytes(DadoVal path, DadoVal data) {
    dado_release(path); dado_release(data);
    return dado_hard_err("CAP001", "fs binary io disabled in embedded selfhost");
}
static DadoVal dado_env_get(DadoVal name) {
    dado_release(name);
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'env.get'");
}
static DadoVal dado_env_has(DadoVal name) {
    dado_release(name);
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'env.has'");
}
static DadoVal dado_env_cwd(void) {
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'env.cwd'");
}
static DadoVal dado_env_os(void) {
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'env.os'");
}
static DadoVal dado_env_arch(void) {
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'env.arch'");
}
static DadoVal dado_time_unix_ms(void) {
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'time.unix_ms'");
}
static DadoVal dado_time_now(void) {
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'time.now'");
}
static DadoVal dado_time_sleep_ms(DadoVal ms_val) {
    dado_release(ms_val);
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'time.sleep_ms'");
}
static DadoVal dado_exec_run(DadoVal bin, DadoVal args, DadoVal cwd, DadoVal timeout_ms_v, DadoVal env_v) {
    dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
    return dado_hard_err("SELFHOST_SANDBOX", "selfhost frontend is not permitted to invoke 'exec.run'");
}

#else /* !DADO_EMBED_SELFHOST */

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
    if (!dado_is_strlike_v(path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.read expects path"); }
    DadoBuf b;
    dado_buf_init(&b);
    char err_buf[256];
    bool ok = dado_fs_read_cstr_raw(dado_as_str(path)->data, &b, err_buf, sizeof(err_buf));
    dado_release(path);
    if (!ok) {
        dado_buf_free(&b);
        return dado_val_err_msg("fs_read_err", err_buf);
    }
    return dado_val_ok(dado_val_from_str(dado_str_from_buf(&b)));
}

static DadoVal dado_fs_exists(DadoVal path) {
    if (dado_is_err(path)) return path;
    if (!dado_is_strlike_v(path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.exists expects path"); }
    bool exists = false;
    const char* pstr = dado_as_str(path)->data;
#ifdef _WIN32
    wchar_t* wp = dado_utf8_to_wide(pstr);
    DWORD attr = GetFileAttributesW(wp);
    dado_free(wp);
    exists = (attr != INVALID_FILE_ATTRIBUTES);
#else
    struct stat st;
    exists = (stat(pstr, &st) == 0);
#endif
    dado_release(path);
    return dado_bool(exists);
}

static DadoVal dado_fs_stat(DadoVal path) {
    if (dado_is_err(path)) return path;
    if (!dado_is_strlike_v(path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.stat expects path"); }
    int64_t fsize = 0;
    bool is_dir = false;
    bool exists = false;
    const char* pstr = dado_as_str(path)->data;
#ifdef _WIN32
    wchar_t* wp = dado_utf8_to_wide(pstr);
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
    if (stat(pstr, &st) == 0) {
        exists = true;
        is_dir = S_ISDIR(st.st_mode);
        fsize = (int64_t)st.st_size;
    }
#endif
    dado_release(path);
    DadoVal rec = dado_val_rec_cap(3u);
    DadoRec* rr = dado_as_rec(rec);
    dado_rec_push_new(rr, dado_str_new("exists"), dado_bool(exists));
    dado_rec_push_new(rr, dado_str_new("is_dir"), dado_bool(is_dir));
    dado_rec_push_new(rr, dado_str_new("size"), dado_int(fsize));
    return dado_val_ok(rec);
}

static DadoVal dado_fs_write_impl(DadoVal path, DadoVal text, bool append) {
    if (dado_is_err(path)) { dado_release(text); return path; }
    if (dado_is_err(text)) { dado_release(path); return text; }
    if (!dado_is_strlike_v(path) || !dado_is_strlike_v(text)) {
        dado_release(path); dado_release(text);
        return dado_hard_err("ARG_ERR", "fs.write/append expects path and text");
    }
    const DadoStr* ps = dado_as_str(path);
    const DadoStr* ts = dado_as_str(text);
    const char* pstr = ps->data;
    if (!append) {
        DadoVal parent = dado_path_dir(dado_retain(path));
        if (dado_is_path(parent) && dado_as_str(parent)->len > 0) {
            (void)dado_fs_mkdir_p_cstr(dado_as_str(parent)->data);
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
    size_t n = ts->len;
    bool ok = (n == 0) || (fwrite(ts->data, 1, n, f) == n);
    if (fclose(f) != 0) ok = false;
    if (!ok) {
        dado_release(path); dado_release(text);
        return dado_val_err_msg(append ? "fs_append_err" : "fs_write_err", "write failed");
    }
    dado_rt_record_op(append ? "fs.append" : "fs.write");
    DadoVal rec = dado_val_rec_cap(2u);
    DadoRec* rr = dado_as_rec(rec);
    DadoVal p_out = dado_val_path_len(ps->data, ps->len);
    dado_rec_push_new(rr, dado_str_new("bytes"), dado_int((int64_t)n));
    dado_rec_push_new(rr, dado_str_new("path"), p_out);
    dado_release(path); dado_release(text);
    return dado_val_ok(rec);
}

static inline DadoVal dado_fs_write(DadoVal path, DadoVal text)  { return dado_fs_write_impl(path, text, false); }
static inline DadoVal dado_fs_append(DadoVal path, DadoVal text) { return dado_fs_write_impl(path, text, true); }

static DadoVal dado_fs_read_bytes(DadoVal path) {
    if (dado_is_hard_err(path)) return path;
    if (!dado_is_strlike_v(path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.read_bytes expects path"); }
    const char* pstr = dado_as_str(path)->data;
#ifdef _WIN32
    wchar_t* wp = dado_utf8_to_wide(pstr);
    FILE* f = _wfopen(wp, L"rb");
    dado_free(wp);
#else
    FILE* f = fopen(pstr, "rb");
#endif
    if (!f) {
        char ebuf[256];
        snprintf(ebuf, sizeof(ebuf), "%s: %s", pstr, strerror(errno));
        dado_release(path);
        return dado_val_err_msg("fs_read_err", ebuf);
    }
    uint8_t* data = NULL;
    size_t len = 0u, cap = 0u;
    uint8_t chunk[8192];
    for (;;) {
        size_t n = fread(chunk, 1u, sizeof(chunk), f);
        if (n > 0u) {
            size_t need = dado_checked_add_sz(len, n);
            if (need > cap) {
                size_t nc = cap ? cap : 4096u;
                while (nc < need) {
                    if (nc > SIZE_MAX / 2u) { nc = need; break; }
                    nc *= 2u;
                }
                data = (uint8_t*)dado_realloc(data, nc);
                cap = nc;
            }
            memcpy(data + len, chunk, n);
            len += n;
        }
        if (n < sizeof(chunk)) {
            if (ferror(f)) {
                fclose(f);
                if (data) dado_free(data);
                char ebuf[256];
                snprintf(ebuf, sizeof(ebuf), "%s: read error", pstr);
                dado_release(path);
                return dado_val_err_msg("fs_read_err", ebuf);
            }
            break;
        }
    }
    fclose(f);
    dado_release(path);
    if (len == 0u) {
        if (data) dado_free(data);
        return dado_val_ok(dado_val_bytes_empty());
    }
    DadoBytesBuf* bb = dado_bytes_buf_adopt(data, len, cap);
    return dado_val_ok(dado_val_bytes_from_buf(bb, 0u, len));
}

static DadoVal dado_fs_write_bytes(DadoVal path, DadoVal data) {
    if (dado_is_hard_err(path)) { dado_release(data); return path; }
    if (dado_is_hard_err(data)) { dado_release(path); return data; }
    if (!dado_is_strlike_v(path) || !dado_is_bytes(data)) {
        dado_release(path); dado_release(data);
        return dado_hard_err("ARG_ERR", "fs.write_bytes expects path and data: bytes");
    }
    const DadoStr* ps = dado_as_str(path);
    const DadoBytes* bv = dado_as_bytes(data);
    const char* pstr = ps->data;
    DadoVal parent = dado_path_dir(dado_retain(path));
    if (dado_is_path(parent) && dado_as_str(parent)->len > 0) {
        (void)dado_fs_mkdir_p_cstr(dado_as_str(parent)->data);
    }
    dado_release(parent);
#ifdef _WIN32
    wchar_t* wp = dado_utf8_to_wide(pstr);
    FILE* f = _wfopen(wp, L"wb");
    dado_free(wp);
#else
    FILE* f = fopen(pstr, "wb");
#endif
    if (!f) {
        char ebuf[256];
        snprintf(ebuf, sizeof(ebuf), "%s: %s", pstr, strerror(errno));
        dado_release(path); dado_release(data);
        return dado_val_err_msg("fs_write_err", ebuf);
    }
    size_t n = bv->len;
    bool ok = (n == 0u) || (fwrite(bv->buf->data + bv->offset, 1u, n, f) == n);
    if (fclose(f) != 0) ok = false;
    if (!ok) {
        dado_release(path); dado_release(data);
        return dado_val_err_msg("fs_write_err", "write failed");
    }
    dado_rt_record_op("fs.write_bytes");
    DadoVal rec = dado_val_rec_cap(2u);
    DadoRec* rr = dado_as_rec(rec);
    DadoVal p_out = dado_val_path_len(ps->data, ps->len);
    dado_rec_push_new(rr, dado_str_new("bytes"), dado_int((int64_t)n));
    dado_rec_push_new(rr, dado_str_new("path"), p_out);
    dado_release(path); dado_release(data);
    return dado_val_ok(rec);
}

static DadoVal dado_fs_mkdir(DadoVal path) {
    if (dado_is_err(path)) return path;
    if (!dado_is_strlike_v(path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.mkdir expects path"); }
    bool ok = dado_fs_mkdir_p_cstr(dado_as_str(path)->data);
    dado_release(path);
    if (!ok) return dado_val_err_msg("fs_mkdir_err", "failed to create directory");
    dado_rt_record_op("fs.mkdir");
    return dado_val_ok(DADO_VAL_TRUE);
}

static DadoVal dado_fs_move(DadoVal from, DadoVal to) {
    if (dado_is_err(from)) { dado_release(to); return from; }
    if (dado_is_err(to))   { dado_release(from); return to; }
    if (!dado_is_strlike_v(from) || !dado_is_strlike_v(to)) {
        dado_release(from); dado_release(to);
        return dado_hard_err("ARG_ERR", "fs.move expects from/to paths");
    }
    bool ok = false;
#ifdef _WIN32
    wchar_t* wf = dado_utf8_to_wide(dado_as_str(from)->data);
    wchar_t* wt = dado_utf8_to_wide(dado_as_str(to)->data);
    ok = MoveFileExW(wf, wt, MOVEFILE_REPLACE_EXISTING | MOVEFILE_COPY_ALLOWED) != 0;
    dado_free(wf); dado_free(wt);
#else
    ok = (rename(dado_as_str(from)->data, dado_as_str(to)->data) == 0);
#endif
    dado_release(from); dado_release(to);
    if (!ok) return dado_val_err_msg("fs_move_err", "failed to move file");
    dado_rt_record_op("fs.move");
    return dado_val_ok(DADO_VAL_TRUE);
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
    if (!dado_is_strlike_v(path)) { dado_release(path); return dado_hard_err("ARG_ERR", "fs.del expects path"); }
    bool ok = dado_fs_del_recursive(dado_as_str(path)->data);
    dado_release(path);
    if (!ok) return dado_val_err_msg("fs_del_err", "failed to delete path");
    dado_rt_record_op("fs.del");
    return dado_val_ok(DADO_VAL_TRUE);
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
        const char* ex = dado_as_str(excl->items[i])->data;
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
    if (!dado_is_strlike_v(dir) || !dado_is_strlike_v(glob)) {
        dado_release(dir); dado_release(glob); dado_release(exclude_dirs);
        return dado_hard_err("ARG_ERR", "fs.find expects dir: path, glob: str");
    }
    const DadoList* excl = NULL;
    if (!dado_is_none(exclude_dirs)) {
        if (!dado_is_list(exclude_dirs)) {
            dado_release(dir); dado_release(glob); dado_release(exclude_dirs);
            return dado_hard_err("ARG_ERR", "fs.find 'exclude_dirs' must be list<str>");
        }
        excl = dado_as_list(exclude_dirs);
        for (uint32_t i = 0; i < excl->len; i++) {
            if (!dado_is_strlike_v(excl->items[i])) {
                dado_release(dir); dado_release(glob); dado_release(exclude_dirs);
                return dado_hard_err("ARG_ERR", "invalid exclude_dirs entry");
            }
            const DadoStr* es = dado_as_str(excl->items[i]);
            if (es->len == 0 || strchr(es->data, '/') || strchr(es->data, '\\')) {
                dado_release(dir); dado_release(glob); dado_release(exclude_dirs);
                return dado_hard_err("ARG_ERR", "invalid exclude_dirs entry");
            }
        }
    }
    DadoBuf base_norm;
    dado_buf_init(&base_norm);
    const DadoStr* ds = dado_as_str(dir);
    dado_normalize_slashes_buf(&base_norm, ds->data, ds->len);
    while (base_norm.len > 1 && base_norm.data[base_norm.len - 1] == '/') {
        base_norm.data[--base_norm.len] = '\0';
    }
    DadoVal out = dado_val_list(0);
    DadoList* ol = dado_as_list(out);
    dado_fs_walk(base_norm.data ? base_norm.data : ".", base_norm.data ? base_norm.data : ".",
                 dado_as_str(glob)->data, excl, ol, 0);
    dado_buf_free(&base_norm);
    dado_release(dir); dado_release(glob); dado_release(exclude_dirs);
    /* Sort paths deterministically */
    if (ol->len > 1) {
        DadoVal sorted = dado_bi_sort(out);
        return dado_val_ok(sorted);
    }
    return dado_val_ok(out);
}

/* env pack (3 canonical ops + has, arch) */
static DadoVal dado_env_get(DadoVal name) {
    if (dado_is_err(name)) return name;
    if (!dado_is_strlike_v(name)) { dado_release(name); return dado_hard_err("ARG_ERR", "env.get expects name: str"); }
#ifdef _WIN32
    wchar_t* wn = dado_utf8_to_wide(dado_as_str(name)->data);
    const wchar_t* wv = _wgetenv(wn);
    dado_free(wn);
    dado_release(name);
    if (!wv) return DADO_VAL_NONE;
    char* u8 = dado_wide_to_utf8(wv);
    DadoVal out = dado_val_str(u8);
    dado_free(u8);
    return out;
#else
    const char* v = getenv(dado_as_str(name)->data);
    dado_release(name);
    if (!v) return DADO_VAL_NONE;
    return dado_val_str(v);
#endif
}

static DadoVal dado_env_has(DadoVal name) {
    DadoVal v = dado_env_get(name);
    if (dado_is_err(v)) return v;
    bool has = !dado_is_none(v);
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
    int64_t ms = (dado_is_int(ms_val) && dado_as_int(ms_val) > 0) ? dado_as_int(ms_val) : 0;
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
    return DADO_VAL_NONE;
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
    DadoRec* mr = dado_as_rec(merged);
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
                    dado_rec_put_owned(mr, k, v);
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
        for (uint32_t j = 0; j < mr->len; j++) {
            if (_stricmp(mr->entries[j].key->data, nk) == 0) {
                dado_assign(&mr->entries[j].val, dado_retain(env_rec->entries[i].val));
                replaced = true;
                break;
            }
        }
        if (!replaced) {
            dado_rec_put_owned(mr, dado_str_retain(env_rec->entries[i].key),
                               dado_retain(env_rec->entries[i].val));
        }
    }
    size_t total_wchars = 1;
    wchar_t** items = (wchar_t**)dado_malloc(dado_checked_mul_sz((size_t)mr->len, sizeof(wchar_t*)));
    for (uint32_t i = 0; i < mr->len; i++) {
        DadoBuf line;
        dado_buf_init(&line);
        dado_buf_push_mem(&line, mr->entries[i].key->data, mr->entries[i].key->len);
        dado_buf_push_char(&line, '=');
        const DadoVal* ev = &mr->entries[i].val;
        if (dado_val_is_strlike(ev)) {
            const DadoStr* es = dado_as_str(*ev);
            dado_buf_push_mem(&line, es->data, es->len);
        }
        items[i] = dado_utf8_to_wide(line.data);
        total_wchars += wcslen(items[i]) + 1;
        dado_buf_free(&line);
    }
    if (mr->len > 1) {
        qsort(items, (size_t)mr->len, sizeof(wchar_t*), dado_win_env_cmp);
    }
    wchar_t* block = (wchar_t*)dado_malloc(total_wchars * sizeof(wchar_t));
    size_t pos = 0;
    for (uint32_t i = 0; i < mr->len; i++) {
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

    if (!dado_is_strlike_v(bin) || !dado_is_list(args)) {
        dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
        return dado_hard_err("ARG_ERR", "exec.run expects bin: str, args: list<str>");
    }
    const DadoStr* bin_s = dado_as_str(bin);
    const DadoList* args_l = dado_as_list(args);
    bool has_timeout = false;
    uint64_t timeout_ms = 0;
    if (dado_is_int(timeout_ms_v)) {
        has_timeout = true;
        int64_t t = dado_as_int(timeout_ms_v);
        if (t < 100) t = 100;
        if (t > 300000) t = 300000;
        timeout_ms = (uint64_t)t;
    }
    const DadoRec* env_rec = NULL;
    if (!dado_is_none(env_v)) {
        if (!dado_is_rec(env_v)) {
            dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
            return dado_hard_err("ARG_ERR", "exec.run 'env' must be map<str,str>");
        }
        env_rec = dado_as_rec(env_v);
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
    dado_win_append_quoted_arg(&cmdline, bin_s->data, bin_s->len);
    for (uint32_t i = 0; i < args_l->len; i++) {
        dado_buf_push_char(&cmdline, ' ');
        const DadoVal* av = &args_l->items[i];
        if (dado_val_is_strlike(av)) {
            const DadoStr* as = dado_as_str(*av);
            dado_win_append_quoted_arg(&cmdline, as->data, as->len);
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
    wchar_t* wcwd = dado_is_strlike_v(cwd) ? dado_utf8_to_wide(dado_as_str(cwd)->data) : NULL;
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
        snprintf(ebuf, sizeof(ebuf), "%s: CreateProcessW failed (err %lu)", bin_s->data, (unsigned long)GetLastError());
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
        snprintf(ebuf, sizeof(ebuf), "'%s' exceeded %llums timeout", bin_s->data, (unsigned long long)timeout_ms);
        dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
        return dado_val_err_msg("exec_timeout", ebuf);
    }

    DadoVal v_stdout = dado_val_str_len(r_out.data ? r_out.data : "", r_out.len);
    DadoVal v_stderr = dado_val_str_len(r_err.data ? r_err.data : "", r_err.len);
    free(r_out.data); free(r_err.data);
    dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);

    dado_rt_record_op("exec.run");
    DadoVal rec = dado_val_rec_cap(3u);
    DadoRec* rr = dado_as_rec(rec);
    dado_rec_push_new(rr, dado_str_new("code"), dado_int((int64_t)(int32_t)exit_code));
    dado_rec_push_new(rr, dado_str_new("stderr"), v_stderr);
    dado_rec_push_new(rr, dado_str_new("stdout"), v_stdout);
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
    uint32_t nargs = args_l->len;
    char** argv_c = (char**)dado_malloc(dado_checked_mul_sz((size_t)(nargs + 2), sizeof(char*)));
    DadoBuf* arg_bufs = nargs > 0 ? (DadoBuf*)dado_calloc(nargs, sizeof(DadoBuf)) : NULL;
    argv_c[0] = (char*)bin_s->data;
    for (uint32_t i = 0; i < nargs; i++) {
        const DadoVal* av = &args_l->items[i];
        if (dado_val_is_strlike(av)) {
            argv_c[i + 1] = (char*)dado_as_str(*av)->data;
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
        if (dado_is_strlike_v(cwd)) {
            if (chdir(dado_as_str(cwd)->data) != 0) _exit(127);
        }
        if (env_rec) {
            for (uint32_t i = 0; i < env_rec->len; i++) {
                setenv(env_rec->entries[i].key->data, dado_as_str(env_rec->entries[i].val)->data, 1);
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
        snprintf(ebuf, sizeof(ebuf), "'%s' exceeded %llums timeout", bin_s->data, (unsigned long long)timeout_ms);
        dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
        return dado_val_err_msg("exec_timeout", ebuf);
    }
    int code = WIFEXITED(status) ? WEXITSTATUS(status) : -1;
    DadoVal v_out = dado_val_from_str(dado_str_from_buf(&b_out));
    DadoVal v_err = dado_val_from_str(dado_str_from_buf(&b_err));
    dado_release(bin); dado_release(args); dado_release(cwd); dado_release(timeout_ms_v); dado_release(env_v);
    dado_rt_record_op("exec.run");
    DadoVal rec = dado_val_rec_cap(3u);
    DadoRec* rr = dado_as_rec(rec);
    dado_rec_push_new(rr, dado_str_new("code"), dado_int((int64_t)code));
    dado_rec_push_new(rr, dado_str_new("stderr"), v_err);
    dado_rec_push_new(rr, dado_str_new("stdout"), v_out);
    return dado_val_ok(rec);
#endif
}

#endif /* !DADO_EMBED_SELFHOST */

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

static const char* dado_td_trim_slice(const char* s, size_t raw_len, size_t* out_len) {
    size_t a = 0, z = raw_len;
    while (a < z && isspace((unsigned char)s[a])) a++;
    while (z > a && isspace((unsigned char)s[z - 1])) z--;
    *out_len = z - a;
    return s + a;
}

static const char* dado_td_trim(const char* s, size_t* out_len) {
    return dado_td_trim_slice(s, strlen(s), out_len);
}

static const char* dado_td_find_dots(const char* s, size_t len) {
    if (len < 2) return NULL;
    for (size_t i = 0; i + 1 < len; i++) {
        if (s[i] == '.' && s[i + 1] == '.') return s + i;
    }
    return NULL;
}

static bool dado_parse_i64_slice(const char* s, size_t len, int64_t* out) {
    size_t i = 0;
    while (i < len && isspace((unsigned char)s[i])) i++;
    while (len > i && isspace((unsigned char)s[len - 1])) len--;
    if (i >= len) return false;
    bool neg = false;
    if (s[i] == '-') { neg = true; i++; }
    else if (s[i] == '+') { i++; }
    if (i >= len || !isdigit((unsigned char)s[i])) return false;
    uint64_t acc = 0;
    uint64_t limit = neg ? ((uint64_t)INT64_MAX + 1ULL) : (uint64_t)INT64_MAX;
    while (i < len && isdigit((unsigned char)s[i])) {
        uint64_t d = (uint64_t)(s[i] - '0');
        if (acc > (limit - d) / 10ULL) return false;
        acc = acc * 10ULL + d;
        i++;
    }
    if (i != len) return false;
    if (neg) {
        *out = (acc == ((uint64_t)INT64_MAX + 1ULL)) ? INT64_MIN : -(int64_t)acc;
    } else {
        *out = (int64_t)acc;
    }
    return true;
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

static bool dado_td_is_optional_slice(const char* td_raw, size_t raw_len) {
    const char* cur = td_raw;
    size_t cur_len = raw_len;
    for (int hop = 0; hop < 32 && cur; hop++) {
        size_t len = 0;
        const char* td = dado_td_trim_slice(cur, cur_len, &len);
        if (len == 0) return false;
        if (td[len - 1] == '?') return true;
        if (len > 5 && memcmp(td, "opt<", 4) == 0 && td[len - 1] == '>') return true;
        const char* next = dado_td_resolve_named(td, len);
        if (!next) return false;
        cur = next;
        cur_len = strlen(next);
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

/* Pre-parsed record schema for fast list<{...}> coercion & validation (zero per-element descriptor parsing) */
enum {
    DADO_TD_PRIM_GENERAL = 0,
    DADO_TD_PRIM_ANY = 1,
    DADO_TD_PRIM_INT = 2,
    DADO_TD_PRIM_STR = 3,
    DADO_TD_PRIM_BOOL = 4,
    DADO_TD_PRIM_OPT_INT = 5,
    DADO_TD_PRIM_OPT_STR = 6,
    DADO_TD_PRIM_OPT_BOOL = 7
};

typedef struct DadoTdRecField {
    const char* key;
    size_t klen;
    const char* ftd;
    size_t ftlen;
    bool is_opt;
    uint8_t prim;
} DadoTdRecField;

static uint8_t dado_td_classify_prim(const char* ftd, size_t ftlen) {
    if (ftlen == 3 && memcmp(ftd, "any", 3) == 0) return DADO_TD_PRIM_ANY;
    if (ftlen == 3 && memcmp(ftd, "int", 3) == 0) return DADO_TD_PRIM_INT;
    if (ftlen == 3 && memcmp(ftd, "str", 3) == 0) return DADO_TD_PRIM_STR;
    if (ftlen == 4 && memcmp(ftd, "bool", 4) == 0) return DADO_TD_PRIM_BOOL;
    if ((ftlen == 4 && memcmp(ftd, "int?", 4) == 0) ||
        (ftlen == 8 && memcmp(ftd, "opt<int>", 8) == 0)) return DADO_TD_PRIM_OPT_INT;
    if ((ftlen == 4 && memcmp(ftd, "str?", 4) == 0) ||
        (ftlen == 8 && memcmp(ftd, "opt<str>", 8) == 0)) return DADO_TD_PRIM_OPT_STR;
    if ((ftlen == 5 && memcmp(ftd, "bool?", 5) == 0) ||
        (ftlen == 9 && memcmp(ftd, "opt<bool>", 9) == 0)) return DADO_TD_PRIM_OPT_BOOL;
    return DADO_TD_PRIM_GENERAL;
}

static bool dado_td_parse_rec_fields(const char* td, size_t len, DadoTdRecField* out, size_t max_fields, size_t* out_count) {
    if (len < 2 || td[0] != '{' || td[len - 1] != '}') return false;
    const char* p = td + 1;
    const char* end = td + len - 1;
    size_t cnt = 0;
    while (p < end) {
        const char* comma = dado_td_find_delim(p, (size_t)(end - p), ',');
        const char* seg_end = comma ? comma : end;
        const char* colon = dado_td_find_delim(p, (size_t)(seg_end - p), ':');
        if (colon) {
            if (cnt >= max_fields) return false;
            const char* ka = p;
            const char* kz = colon;
            while (ka < kz && isspace((unsigned char)*ka)) ka++;
            while (kz > ka && isspace((unsigned char)kz[-1])) kz--;
            size_t ftlen = 0;
            const char* ftd = dado_td_trim_slice(colon + 1, (size_t)(seg_end - (colon + 1)), &ftlen);
            out[cnt].key = ka;
            out[cnt].klen = (size_t)(kz - ka);
            out[cnt].ftd = ftd;
            out[cnt].ftlen = ftlen;
            out[cnt].is_opt = dado_td_is_optional_slice(ftd, ftlen);
            out[cnt].prim = dado_td_classify_prim(ftd, ftlen);
            cnt++;
        }
        if (!comma) break;
        p = comma + 1;
    }
    *out_count = cnt;
    return true;
}

static inline int32_t dado_rec_find_cstr_hint(const DadoRec* r, const char* key, size_t klen, uint32_t hint) {
    if (hint < r->len) {
        const DadoStr* ek = r->entries[hint].key;
        if (ek->len == klen && dado_safe_memcmp(ek->data, key, klen) == 0) return (int32_t)hint;
    }
    return dado_rec_find_cstr(r, key, klen);
}

static DadoVal dado_coerce_value_slice_ex(DadoVal val, const char* td_raw, size_t raw_len, int depth, bool* out_failed);

static DadoVal dado_coerce_value_slice(DadoVal val, const char* td_raw, size_t raw_len, int depth) {
    bool failed = false;
    return dado_coerce_value_slice_ex(val, td_raw, raw_len, depth, &failed);
}

static DadoVal dado_coerce_input(DadoVal val, const char* type_desc, bool* out_failed) {
    if (out_failed) *out_failed = false;
    if (!type_desc) {
        if (dado_is_hard_err(val) && out_failed) *out_failed = true;
        return val;
    }
    bool failed = false;
    DadoVal r = dado_coerce_value_slice_ex(val, type_desc, strlen(type_desc), 0, &failed);
    if (out_failed) *out_failed = failed;
    return r;
}

static DadoVal dado_coerce_value(DadoVal val, const char* type_desc) {
    bool ignored = false;
    return dado_coerce_input(val, type_desc, &ignored);
}

/* Zero-copy, zero-type-string-alloc value coercion.
 * Hard faults always propagate (*out_failed = true); soft errors are accepted by `any` and `T!`
 * (*out_failed = false) and rejected with IN003 (*out_failed = true) for all other types. */
static DadoVal dado_coerce_value_slice_ex(DadoVal val, const char* td_raw, size_t raw_len, int depth, bool* out_failed) {
    *out_failed = false;
    if (dado_is_hard_err(val)) {
        *out_failed = true;
        return val;
    }
    if (!td_raw) return val;
    if (depth > 256) {
        dado_release(val);
        *out_failed = true;
        return dado_val_err_msg("IN003", "type validation exceeded maximum nesting depth");
    }
    size_t len = 0;
    const char* td = dado_td_trim_slice(td_raw, raw_len, &len);
    if (len == 0 || (len == 3 && memcmp(td, "any", 3) == 0)) return val;

    /* Named recursive type reference $T_<id> */
    const char* resolved_named = dado_td_resolve_named(td, len);
    if (resolved_named) {
        return dado_coerce_value_slice_ex(val, resolved_named, strlen(resolved_named), depth + 1, out_failed);
    }

    /* T? or opt<T> */
    if (td[len - 1] == '?') {
        if (dado_is_none(val)) return val;
        return dado_coerce_value_slice_ex(val, td, len - 1, depth + 1, out_failed);
    }
    if (len > 5 && memcmp(td, "opt<", 4) == 0 && td[len - 1] == '>') {
        if (dado_is_none(val)) return val;
        return dado_coerce_value_slice_ex(val, td + 4, len - 5, depth + 1, out_failed);
    }
    /* T! */
    if (td[len - 1] == '!') {
        if (dado_is_err(val)) {
            /* Soft error (hard fault already propagated above): valid input for Fallible T! */
            return val;
        }
        if (dado_is_ok(val)) {
            bool sub_failed = false;
            DadoVal c = dado_coerce_value_slice_ex(dado_unwrap_ok(val), td, len - 1, depth + 1, &sub_failed);
            if (sub_failed) {
                *out_failed = true;
                return c;
            }
            return dado_val_ok(c);
        }
        return dado_coerce_value_slice_ex(val, td, len - 1, depth + 1, out_failed);
    }

    /* Soft error reaching any non-Any / non-Fallible target -> IN003 */
    if (dado_is_err(val)) {
        dado_release(val);
        *out_failed = true;
        return dado_val_err_msg("IN003", "expected value, got err");
    }

    /* int and int(lo..hi) */
    if (len == 3 && memcmp(td, "int", 3) == 0) {
        if (dado_is_int(val)) return val;
        dado_release(val);
        *out_failed = true;
        return dado_val_err_msg("IN003", "expected int");
    }
    if (len > 5 && memcmp(td, "int(", 4) == 0 && td[len - 1] == ')') {
        if (!dado_is_int(val)) { dado_release(val); *out_failed = true; return dado_val_err_msg("IN003", "expected int"); }
        const char* body = td + 4;
        size_t blen = len - 5;
        const char* dots = dado_td_find_dots(body, blen);
        if (dots) {
            int64_t lo = 0, hi = 0;
            if (dado_parse_i64_slice(body, (size_t)(dots - body), &lo) &&
                dado_parse_i64_slice(dots + 2, (size_t)((body + blen) - (dots + 2)), &hi)) {
                int64_t iv = dado_as_int(val);
                if (iv < lo || iv > hi) {
                    char msg[96];
                    snprintf(msg, sizeof(msg), "value %lld out of range %lld..%lld",
                             (long long)iv, (long long)lo, (long long)hi);
                    dado_release(val);
                    *out_failed = true;
                    return dado_val_err_msg("IN003", msg);
                }
            }
        }
        return val;
    }
    if (len == 5 && memcmp(td, "float", 5) == 0) {
        if (dado_is_float(val)) return val;
        if (dado_is_int(val)) {
            double d = (double)dado_as_int(val);
            dado_release(val);
            return dado_float(d);
        }
        dado_release(val);
        *out_failed = true;
        return dado_val_err_msg("IN003", "expected float");
    }
    if (len == 4 && memcmp(td, "bool", 4) == 0) {
        if (dado_is_bool(val)) return val;
        dado_release(val);
        *out_failed = true;
        return dado_val_err_msg("IN003", "expected bool");
    }
    if (len == 3 && memcmp(td, "str", 3) == 0) {
        if (dado_is_str(val)) return val;
        if (dado_is_path(val)) return dado_val_as_str_tag(val);
        dado_release(val);
        *out_failed = true;
        return dado_val_err_msg("IN003", "expected str");
    }
    if (len == 14 && memcmp(td, "str(non_empty)", 14) == 0) {
        if (!dado_is_strlike_v(val)) { dado_release(val); *out_failed = true; return dado_val_err_msg("IN003", "expected str"); }
        if (dado_as_str(val)->len == 0) { dado_release(val); *out_failed = true; return dado_val_err_msg("IN003", "expected non_empty str"); }
        return dado_is_path(val) ? dado_val_as_str_tag(val) : val;
    }
    if (len == 4 && memcmp(td, "path", 4) == 0) {
        if (dado_is_path(val)) return val;
        if (dado_is_str(val)) return dado_val_as_path_tag(val);
        dado_release(val);
        *out_failed = true;
        return dado_val_err_msg("IN003", "expected path");
    }
    if (len > 8 && memcmp(td, "handle<", 7) == 0 && td[len - 1] == '>') {
        size_t tlen = len - 8u;
        if (!dado_is_handle(val)) {
            char msg[128];
            snprintf(msg, sizeof(msg), "expected handle<%.*s>, got %s", (int)tlen, td + 7, dado_type_name(dado_tag(val)));
            dado_release(val);
            *out_failed = true;
            return dado_val_err_msg("IN003", msg);
        }
        const DadoHandle* h = dado_as_handle(val);
        if (strlen(h->tag) != tlen || memcmp(h->tag, td + 7, tlen) != 0) {
            char msg[128];
            snprintf(msg, sizeof(msg), "expected handle<%.*s>, got handle<%s>", (int)tlen, td + 7, h->tag);
            dado_release(val);
            *out_failed = true;
            return dado_val_err_msg("IN003", msg);
        }
        if (h->closed) {
            char msg[128];
            snprintf(msg, sizeof(msg), "use-after-close on handle '%s'", h->tag);
            dado_release(val);
            *out_failed = true;
            return dado_hard_err("EXT002", msg);
        }
        return val;
    }
    if (len == 5 && memcmp(td, "bytes", 5) == 0) {
        if (dado_is_bytes(val)) return val;
        if (dado_is_str(val)) {
            const DadoStr* s = dado_as_str(val);
            uint8_t* dec = NULL;
            size_t dlen = 0u;
            char ebuf[128];
            if (!dado_b64_decode_raw(s->data, (size_t)s->len, &dec, &dlen, ebuf, sizeof(ebuf))) {
                dado_release(val);
                *out_failed = true;
                return dado_val_err_msg("IN003", ebuf);
            }
            dado_release(val);
            if (dlen == 0u) {
                if (dec) dado_free(dec);
                return dado_val_bytes_empty();
            }
            DadoBytesBuf* bb = dado_bytes_buf_adopt(dec, dlen, dlen);
            return dado_val_bytes_from_buf(bb, 0u, dlen);
        }
        dado_release(val);
        *out_failed = true;
        return dado_val_err_msg("IN003", "expected bytes");
    }

    /* list<T> — zero-copy fast path + pre-parsed record schema for list<{...}> */
    if (len > 6 && memcmp(td, "list<", 5) == 0 && td[len - 1] == '>') {
        if (!dado_is_list(val)) { dado_release(val); *out_failed = true; return dado_val_err_msg("IN003", "expected list"); }
        if (dado_as_list(val)->len == 0) return val;
        size_t etlen = 0;
        const char* et = dado_td_trim_slice(td + 5, len - 6, &etlen);
        if (etlen == 3 && memcmp(et, "any", 3) == 0) return val;
        const char* res_et = dado_td_resolve_named(et, etlen);
        const char* eff_et = res_et ? res_et : et;
        size_t eff_etlen = res_et ? strlen(res_et) : etlen;
        uint32_t n = dado_as_list(val)->len;
        DadoTdRecField rec_fields[32];
        size_t rec_fcount = 0;
        if (eff_etlen >= 2 && eff_et[0] == '{' && eff_et[eff_etlen - 1] == '}' &&
            dado_td_parse_rec_fields(eff_et, eff_etlen, rec_fields, 32, &rec_fcount)) {
            for (uint32_t i = 0; i < n; i++) {
                DadoVal elem = dado_as_list(val)->items[i];
                if (!dado_is_rec(elem)) {
                    DadoVal herr = dado_is_hard_err(elem) ? dado_retain(elem) : dado_val_err_msg("IN003", "expected record");
                    dado_release(val);
                    *out_failed = true;
                    return herr;
                }
                DadoVal cur_elem = elem;
                bool elem_changed = false;
                uint32_t rlen = dado_as_rec(cur_elem)->len;
                for (size_t f = 0; f < rec_fcount; f++) {
                    const DadoTdRecField* rf = &rec_fields[f];
                    uint32_t hint = (uint32_t)f < rlen ? (uint32_t)f : 0u;
                    int32_t fidx = dado_rec_find_cstr_hint(dado_as_rec(cur_elem), rf->key, rf->klen, hint);
                    if (fidx < 0) {
                        if (!rf->is_opt) {
                            if (elem_changed) dado_release(cur_elem);
                            dado_release(val);
                            *out_failed = true;
                            return dado_val_err_msg("IN003", "missing required record field");
                        }
                        continue;
                    }
                    if (rf->prim == DADO_TD_PRIM_ANY) continue;
                    DadoVal orig = dado_as_rec(cur_elem)->entries[fidx].val;
                    if (rf->prim == DADO_TD_PRIM_INT) {
                        if (dado_is_int(orig)) continue;
                        DadoVal ferr = dado_is_hard_err(orig) ? dado_retain(orig) : dado_val_err_msg("IN003", "expected int");
                        if (elem_changed) dado_release(cur_elem);
                        dado_release(val);
                        *out_failed = true;
                        return ferr;
                    }
                    if (rf->prim == DADO_TD_PRIM_STR) {
                        if (dado_is_str(orig)) continue;
                        if (!dado_is_path(orig)) {
                            DadoVal ferr = dado_is_hard_err(orig) ? dado_retain(orig) : dado_val_err_msg("IN003", "expected str");
                            if (elem_changed) dado_release(cur_elem);
                            dado_release(val);
                            *out_failed = true;
                            return ferr;
                        }
                    }
                    if (rf->prim == DADO_TD_PRIM_BOOL) {
                        if (dado_is_bool(orig)) continue;
                        DadoVal ferr = dado_is_hard_err(orig) ? dado_retain(orig) : dado_val_err_msg("IN003", "expected bool");
                        if (elem_changed) dado_release(cur_elem);
                        dado_release(val);
                        *out_failed = true;
                        return ferr;
                    }
                    if (rf->prim == DADO_TD_PRIM_OPT_INT) {
                        if (dado_is_none(orig) || dado_is_int(orig)) continue;
                        DadoVal ferr = dado_is_hard_err(orig) ? dado_retain(orig) : dado_val_err_msg("IN003", "expected int");
                        if (elem_changed) dado_release(cur_elem);
                        dado_release(val);
                        *out_failed = true;
                        return ferr;
                    }
                    if (rf->prim == DADO_TD_PRIM_OPT_STR) {
                        if (dado_is_none(orig) || dado_is_str(orig)) continue;
                        if (!dado_is_path(orig)) {
                            DadoVal ferr = dado_is_hard_err(orig) ? dado_retain(orig) : dado_val_err_msg("IN003", "expected str");
                            if (elem_changed) dado_release(cur_elem);
                            dado_release(val);
                            *out_failed = true;
                            return ferr;
                        }
                    }
                    if (rf->prim == DADO_TD_PRIM_OPT_BOOL) {
                        if (dado_is_none(orig) || dado_is_bool(orig)) continue;
                        DadoVal ferr = dado_is_hard_err(orig) ? dado_retain(orig) : dado_val_err_msg("IN003", "expected bool");
                        if (elem_changed) dado_release(cur_elem);
                        dado_release(val);
                        *out_failed = true;
                        return ferr;
                    }
                    bool sub_failed = false;
                    DadoVal cf = dado_coerce_value_slice_ex(dado_retain(orig), rf->ftd, rf->ftlen, depth + 2, &sub_failed);
                    if (sub_failed) {
                        if (elem_changed) dado_release(cur_elem);
                        dado_release(val);
                        *out_failed = true;
                        return cf;
                    }
                    if (cf == orig) {
                        dado_release(cf);
                    } else {
                        if (!elem_changed) {
                            cur_elem = dado_retain(elem);
                            elem_changed = true;
                        }
                        DadoRec* ur = dado_rec_make_unique(&cur_elem);
                        dado_assign(&ur->entries[fidx].val, cf);
                    }
                }
                if (elem_changed) {
                    DadoList* ul = dado_list_make_unique(&val);
                    dado_assign(&ul->items[i], cur_elem);
                }
            }
            return val;
        }
        for (uint32_t i = 0; i < n; i++) {
            DadoVal orig = dado_as_list(val)->items[i];
            bool sub_failed = false;
            DadoVal c = dado_coerce_value_slice_ex(dado_retain(orig), eff_et, eff_etlen, depth + 1, &sub_failed);
            if (sub_failed) { dado_release(val); *out_failed = true; return c; }
            if (c == orig) {
                dado_release(c);
            } else {
                DadoList* ul = dado_list_make_unique(&val);
                dado_assign(&ul->items[i], c);
            }
        }
        return val;
    }

    /* map<K,V> — zero-copy fast path when all entries stay unchanged */
    if (len > 5 && memcmp(td, "map<", 4) == 0 && td[len - 1] == '>') {
        if (!dado_is_rec(val)) { dado_release(val); *out_failed = true; return dado_val_err_msg("IN003", "expected map/record"); }
        if (dado_as_rec(val)->len == 0) return val;
        const char* inner = td + 4;
        size_t ilen = len - 5;
        const char* comma = dado_td_find_delim(inner, ilen, ',');
        if (!comma) return val;
        size_t vtlen = 0;
        const char* vt = dado_td_trim_slice(comma + 1, (size_t)((inner + ilen) - (comma + 1)), &vtlen);
        if (vtlen == 3 && memcmp(vt, "any", 3) == 0) return val;
        uint32_t n = dado_as_rec(val)->len;
        for (uint32_t i = 0; i < n; i++) {
            DadoVal orig = dado_as_rec(val)->entries[i].val;
            bool sub_failed = false;
            DadoVal c = dado_coerce_value_slice_ex(dado_retain(orig), vt, vtlen, depth + 1, &sub_failed);
            if (sub_failed) { dado_release(val); *out_failed = true; return c; }
            if (c == orig) {
                dado_release(c);
            } else {
                DadoRec* ur = dado_rec_make_unique(&val);
                dado_assign(&ur->entries[i].val, c);
            }
        }
        return val;
    }

    /* enum("a"|"b") or enum(a|b) */
    if (len > 6 && memcmp(td, "enum(", 5) == 0 && td[len - 1] == ')') {
        if (!dado_is_strlike_v(val)) { dado_release(val); *out_failed = true; return dado_val_err_msg("IN003", "expected enum string"); }
        const DadoStr* vs = dado_as_str(val);
        const char* p = td + 5;
        const char* end = td + len - 1;
        while (p < end) {
            const char* bar = dado_td_find_delim(p, (size_t)(end - p), '|');
            const char* seg_end = bar ? bar : end;
            const char* a = p;
            const char* z = seg_end;
            while (a < z && isspace((unsigned char)*a)) a++;
            while (z > a && isspace((unsigned char)z[-1])) z--;
            if (dado_td_enum_lit_eq(vs, a, z)) return val;
            if (!bar) break;
            p = bar + 1;
        }
        dado_release(val);
        *out_failed = true;
        return dado_val_err_msg("IN003", "value not in enum");
    }

    /* tagged(Int(int)|Add({left:any,right:any})|Empty) — externally-tagged JSON -> DadoVar */
    if (len > 8 && memcmp(td, "tagged(", 7) == 0 && td[len - 1] == ')') {
        const char* body = td + 7;
        const char* bend = td + len - 1;
        const char* tag_s = NULL;
        size_t tag_len = 0;
        bool has_p = false;
        bool already_var = false;
        DadoVal payload = DADO_VAL_NONE;
        DadoVal orig_payload = DADO_VAL_NONE;
        if (dado_is_variant(val)) {
            const DadoVar* vd = dado_as_var(val);
            already_var = true;
            tag_s = vd->tag->data;
            tag_len = vd->tag->len;
            has_p = vd->has_payload != 0u;
            if (has_p) {
                orig_payload = vd->payload;
                payload = dado_retain(orig_payload);
            }
        } else if (dado_is_str(val)) {
            const DadoStr* vs = dado_as_str(val);
            tag_s = vs->data;
            tag_len = vs->len;
            has_p = false;
        } else if (dado_is_rec(val) && dado_as_rec(val)->len == 1u) {
            const DadoRec* r = dado_as_rec(val);
            tag_s = r->entries[0].key->data;
            tag_len = r->entries[0].key->len;
            has_p = true;
            payload = dado_retain(r->entries[0].val);
        } else {
            dado_release(val);
            *out_failed = true;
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
                        *out_failed = true;
                        return dado_val_err_msg("IN003", "variant requires payload");
                    }
                    size_t ptd_len = (size_t)((z - 1) - (lp + 1));
                    bool sub_failed = false;
                    DadoVal cp = dado_coerce_value_slice_ex(payload, lp + 1, ptd_len, depth + 1, &sub_failed);
                    if (sub_failed) { dado_release(val); *out_failed = true; return cp; }
                    if (already_var && cp == orig_payload) {
                        dado_release(cp);
                        return val;
                    }
                    DadoStr* ts = dado_str_new_len(tag_s, tag_len);
                    DadoVal out = dado_val_variant_str(ts, true, cp);
                    dado_str_release(ts);
                    dado_release(val);
                    return out;
                } else {
                    if (has_p) {
                        dado_release(payload); dado_release(val);
                        *out_failed = true;
                        return dado_val_err_msg("IN003", "unit variant does not take payload");
                    }
                    if (already_var) return val;
                    DadoStr* ts = dado_str_new_len(tag_s, tag_len);
                    DadoVal out = dado_val_variant_str(ts, false, DADO_VAL_NONE);
                    dado_str_release(ts);
                    dado_release(val);
                    return out;
                }
            }
            if (!bar) break;
            p = bar + 1;
        }
        dado_release(payload);
        dado_release(val);
        *out_failed = true;
        return dado_val_err_msg("IN003", "unknown tagged enum variant");
    }

    /* Record {k:T, ...} — zero-copy fast path: ZERO COW clones when all fields already match! */
    if (len >= 2 && td[0] == '{' && td[len - 1] == '}') {
        if (!dado_is_rec(val)) { dado_release(val); *out_failed = true; return dado_val_err_msg("IN003", "expected record"); }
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
                size_t ftlen = 0;
                const char* ftd = dado_td_trim_slice(colon + 1, (size_t)(seg_end - (colon + 1)), &ftlen);
                int32_t fidx = dado_rec_find_cstr(dado_as_rec(val), ka, klen);
                if (fidx < 0) {
                    if (!dado_td_is_optional_slice(ftd, ftlen)) {
                        dado_release(val);
                        *out_failed = true;
                        return dado_val_err_msg("IN003", "missing required record field");
                    }
                } else if (!(ftlen == 3 && memcmp(ftd, "any", 3) == 0)) {
                    DadoVal orig = dado_as_rec(val)->entries[fidx].val;
                    bool sub_failed = false;
                    DadoVal cf = dado_coerce_value_slice_ex(dado_retain(orig), ftd, ftlen, depth + 1, &sub_failed);
                    if (sub_failed) { dado_release(val); *out_failed = true; return cf; }
                    if (cf == orig) {
                        dado_release(cf);
                    } else {
                        DadoRec* ur = dado_rec_make_unique(&val);
                        dado_assign(&ur->entries[fidx].val, cf);
                    }
                }
            }
            if (!comma) break;
            p = comma + 1;
        }
        return val;
    }

    return val;
}

/* 100% Zero-Allocation Read-Only Validator for cell/wire `out { ... }` contracts (OUT001) */
static bool dado_validate_ref_slice(const DadoVal* vp, const char* td_raw, size_t raw_len, int depth, char* err_buf, size_t err_cap) {
    if (!td_raw) return true;
    if (depth > 256) {
        snprintf(err_buf, err_cap, "output validation exceeded maximum nesting depth");
        return false;
    }
    size_t len = 0;
    const char* td = dado_td_trim_slice(td_raw, raw_len, &len);
    if (len == 0 || (len == 3 && memcmp(td, "any", 3) == 0)) return true;

    const char* resolved_named = dado_td_resolve_named(td, len);
    if (resolved_named) {
        return dado_validate_ref_slice(vp, resolved_named, strlen(resolved_named), depth + 1, err_buf, err_cap);
    }
    DadoVal v = *vp;
    if (td[len - 1] == '?') {
        if (dado_is_none(v)) return true;
        return dado_validate_ref_slice(vp, td, len - 1, depth + 1, err_buf, err_cap);
    }
    if (len > 5 && memcmp(td, "opt<", 4) == 0 && td[len - 1] == '>') {
        if (dado_is_none(v)) return true;
        return dado_validate_ref_slice(vp, td + 4, len - 5, depth + 1, err_buf, err_cap);
    }
    if (td[len - 1] == '!') {
        if (dado_is_err(v)) return true;
        const DadoVal* target = dado_is_ok(v) ? &dado_as_ok(v)->val : vp;
        return dado_validate_ref_slice(target, td, len - 1, depth + 1, err_buf, err_cap);
    }
    if (len == 3 && memcmp(td, "int", 3) == 0) {
        if (dado_is_int(v)) return true;
        snprintf(err_buf, err_cap, "expected int, got %s", dado_type_name(dado_tag(v)));
        return false;
    }
    if (len > 5 && memcmp(td, "int(", 4) == 0 && td[len - 1] == ')') {
        if (!dado_is_int(v)) {
            snprintf(err_buf, err_cap, "expected int, got %s", dado_type_name(dado_tag(v)));
            return false;
        }
        const char* body = td + 4;
        size_t blen = len - 5;
        const char* dots = dado_td_find_dots(body, blen);
        if (dots) {
            int64_t lo = 0, hi = 0;
            if (dado_parse_i64_slice(body, (size_t)(dots - body), &lo) &&
                dado_parse_i64_slice(dots + 2, (size_t)((body + blen) - (dots + 2)), &hi)) {
                int64_t iv = dado_as_int(v);
                if (iv < lo || iv > hi) {
                    snprintf(err_buf, err_cap, "value %lld out of range %lld..%lld",
                             (long long)iv, (long long)lo, (long long)hi);
                    return false;
                }
            }
        }
        return true;
    }
    if (len == 5 && memcmp(td, "float", 5) == 0) {
        if (dado_is_float(v) || dado_is_int(v)) return true;
        snprintf(err_buf, err_cap, "expected float, got %s", dado_type_name(dado_tag(v)));
        return false;
    }
    if (len == 4 && memcmp(td, "bool", 4) == 0) {
        if (dado_is_bool(v)) return true;
        snprintf(err_buf, err_cap, "expected bool, got %s", dado_type_name(dado_tag(v)));
        return false;
    }
    if (len == 3 && memcmp(td, "str", 3) == 0) {
        if (dado_is_strlike_v(v)) return true;
        snprintf(err_buf, err_cap, "expected str, got %s", dado_type_name(dado_tag(v)));
        return false;
    }
    if (len == 14 && memcmp(td, "str(non_empty)", 14) == 0) {
        if (!dado_is_strlike_v(v)) {
            snprintf(err_buf, err_cap, "expected str, got %s", dado_type_name(dado_tag(v)));
            return false;
        }
        if (dado_as_str(v)->len == 0) {
            snprintf(err_buf, err_cap, "expected non_empty str");
            return false;
        }
        return true;
    }
    if (len == 4 && memcmp(td, "path", 4) == 0) {
        if (dado_is_strlike_v(v)) return true;
        snprintf(err_buf, err_cap, "expected path, got %s", dado_type_name(dado_tag(v)));
        return false;
    }
    if (len == 5 && memcmp(td, "bytes", 5) == 0) {
        if (dado_is_bytes(v)) return true;
        snprintf(err_buf, err_cap, "expected bytes, got %s", dado_type_name(dado_tag(v)));
        return false;
    }
    if (len > 8 && memcmp(td, "handle<", 7) == 0 && td[len - 1] == '>') {
        size_t tlen = len - 8u;
        if (!dado_is_handle(v)) {
            snprintf(err_buf, err_cap, "expected handle<%.*s>, got %s", (int)tlen, td + 7, dado_type_name(dado_tag(v)));
            return false;
        }
        const DadoHandle* h = dado_as_handle(v);
        if (strlen(h->tag) != tlen || memcmp(h->tag, td + 7, tlen) != 0) {
            snprintf(err_buf, err_cap, "expected handle<%.*s>, got handle<%s>", (int)tlen, td + 7, h->tag);
            return false;
        }
        if (h->closed) {
            snprintf(err_buf, err_cap, "EXT002: use-after-close on handle '%s'", h->tag);
            return false;
        }
        return true;
    }
    if (len > 6 && memcmp(td, "list<", 5) == 0 && td[len - 1] == '>') {
        if (!dado_is_list(v)) {
            snprintf(err_buf, err_cap, "expected list, got %s", dado_type_name(dado_tag(v)));
            return false;
        }
        const DadoList* l = dado_as_list(v);
        if (l->len == 0) return true;
        size_t etlen = 0;
        const char* et = dado_td_trim_slice(td + 5, len - 6, &etlen);
        if (etlen == 3 && memcmp(et, "any", 3) == 0) return true;
        const char* res_et = dado_td_resolve_named(et, etlen);
        const char* eff_et = res_et ? res_et : et;
        size_t eff_etlen = res_et ? strlen(res_et) : etlen;
        DadoTdRecField rec_fields[32];
        size_t rec_fcount = 0;
        if (eff_etlen >= 2 && eff_et[0] == '{' && eff_et[eff_etlen - 1] == '}' &&
            dado_td_parse_rec_fields(eff_et, eff_etlen, rec_fields, 32, &rec_fcount)) {
            for (uint32_t i = 0; i < l->len; i++) {
                DadoVal elem = l->items[i];
                if (!dado_is_rec(elem)) {
                    snprintf(err_buf, err_cap, "expected record, got %s", dado_type_name(dado_tag(elem)));
                    return false;
                }
                const DadoRec* r = dado_as_rec(elem);
                for (size_t f = 0; f < rec_fcount; f++) {
                    const DadoTdRecField* rf = &rec_fields[f];
                    uint32_t hint = (uint32_t)f < r->len ? (uint32_t)f : 0u;
                    int32_t fidx = dado_rec_find_cstr_hint(r, rf->key, rf->klen, hint);
                    if (fidx < 0) {
                        if (!rf->is_opt) {
                            snprintf(err_buf, err_cap, "missing required record field '%.*s'", (int)rf->klen, rf->key);
                            return false;
                        }
                        continue;
                    }
                    if (rf->prim == DADO_TD_PRIM_ANY) continue;
                    DadoVal fv = r->entries[fidx].val;
                    if (rf->prim == DADO_TD_PRIM_INT) {
                        if (dado_is_int(fv)) continue;
                        snprintf(err_buf, err_cap, "expected int, got %s", dado_type_name(dado_tag(fv)));
                        return false;
                    }
                    if (rf->prim == DADO_TD_PRIM_STR) {
                        if (dado_is_strlike_v(fv)) continue;
                        snprintf(err_buf, err_cap, "expected str, got %s", dado_type_name(dado_tag(fv)));
                        return false;
                    }
                    if (rf->prim == DADO_TD_PRIM_BOOL) {
                        if (dado_is_bool(fv)) continue;
                        snprintf(err_buf, err_cap, "expected bool, got %s", dado_type_name(dado_tag(fv)));
                        return false;
                    }
                    if (rf->prim == DADO_TD_PRIM_OPT_INT) {
                        if (dado_is_none(fv) || dado_is_int(fv)) continue;
                        snprintf(err_buf, err_cap, "expected int, got %s", dado_type_name(dado_tag(fv)));
                        return false;
                    }
                    if (rf->prim == DADO_TD_PRIM_OPT_STR) {
                        if (dado_is_none(fv) || dado_is_strlike_v(fv)) continue;
                        snprintf(err_buf, err_cap, "expected str, got %s", dado_type_name(dado_tag(fv)));
                        return false;
                    }
                    if (rf->prim == DADO_TD_PRIM_OPT_BOOL) {
                        if (dado_is_none(fv) || dado_is_bool(fv)) continue;
                        snprintf(err_buf, err_cap, "expected bool, got %s", dado_type_name(dado_tag(fv)));
                        return false;
                    }
                    if (!dado_validate_ref_slice(&r->entries[fidx].val, rf->ftd, rf->ftlen, depth + 2, err_buf, err_cap)) {
                        return false;
                    }
                }
            }
            return true;
        }
        for (uint32_t i = 0; i < l->len; i++) {
            if (!dado_validate_ref_slice(&l->items[i], eff_et, eff_etlen, depth + 1, err_buf, err_cap)) {
                return false;
            }
        }
        return true;
    }
    if (len > 5 && memcmp(td, "map<", 4) == 0 && td[len - 1] == '>') {
        if (!dado_is_rec(v)) {
            snprintf(err_buf, err_cap, "expected map/record, got %s", dado_type_name(dado_tag(v)));
            return false;
        }
        const DadoRec* r = dado_as_rec(v);
        if (r->len == 0) return true;
        const char* inner = td + 4;
        size_t ilen = len - 5;
        const char* comma = dado_td_find_delim(inner, ilen, ',');
        if (!comma) return true;
        size_t vtlen = 0;
        const char* vt = dado_td_trim_slice(comma + 1, (size_t)((inner + ilen) - (comma + 1)), &vtlen);
        if (vtlen == 3 && memcmp(vt, "any", 3) == 0) return true;
        for (uint32_t i = 0; i < r->len; i++) {
            if (!dado_validate_ref_slice(&r->entries[i].val, vt, vtlen, depth + 1, err_buf, err_cap)) {
                return false;
            }
        }
        return true;
    }
    if (len > 6 && memcmp(td, "enum(", 5) == 0 && td[len - 1] == ')') {
        if (!dado_is_strlike_v(v)) {
            snprintf(err_buf, err_cap, "expected enum string, got %s", dado_type_name(dado_tag(v)));
            return false;
        }
        const DadoStr* vs = dado_as_str(v);
        const char* p = td + 5;
        const char* end = td + len - 1;
        while (p < end) {
            const char* bar = dado_td_find_delim(p, (size_t)(end - p), '|');
            const char* seg_end = bar ? bar : end;
            const char* a = p;
            const char* z = seg_end;
            while (a < z && isspace((unsigned char)*a)) a++;
            while (z > a && isspace((unsigned char)z[-1])) z--;
            if (dado_td_enum_lit_eq(vs, a, z)) return true;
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
        if (dado_is_variant(v)) {
            const DadoVar* vd = dado_as_var(v);
            tag_s = vd->tag->data;
            tag_len = vd->tag->len;
            has_p = vd->has_payload != 0u;
            if (has_p) payload = &vd->payload;
        } else if (dado_is_str(v)) {
            const DadoStr* vs = dado_as_str(v);
            tag_s = vs->data;
            tag_len = vs->len;
        } else if (dado_is_rec(v) && dado_as_rec(v)->len == 1u) {
            const DadoRec* r = dado_as_rec(v);
            tag_s = r->entries[0].key->data;
            tag_len = r->entries[0].key->len;
            has_p = true;
            payload = &r->entries[0].val;
        } else {
            snprintf(err_buf, err_cap, "expected tagged enum variant, got %s", dado_type_name(dado_tag(v)));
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
                    return dado_validate_ref_slice(payload, lp + 1, ptd_len, depth + 1, err_buf, err_cap);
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
        if (!dado_is_rec(v)) {
            snprintf(err_buf, err_cap, "expected record, got %s", dado_type_name(dado_tag(v)));
            return false;
        }
        const DadoRec* r = dado_as_rec(v);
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
                size_t ftlen = 0;
                const char* ftd = dado_td_trim_slice(colon + 1, (size_t)(seg_end - (colon + 1)), &ftlen);
                int32_t fidx = dado_rec_find_cstr(r, ka, klen);
                if (fidx < 0) {
                    if (!dado_td_is_optional_slice(ftd, ftlen)) {
                        snprintf(err_buf, err_cap, "missing required output field '%.*s'", (int)klen, ka);
                        return false;
                    }
                } else if (!(ftlen == 3 && memcmp(ftd, "any", 3) == 0)) {
                    if (!dado_validate_ref_slice(&r->entries[fidx].val, ftd, ftlen, depth + 1, err_buf, err_cap)) {
                        return false;
                    }
                }
            }
            if (!comma) break;
            p = comma + 1;
        }
        return true;
    }
    return true;
}

static bool dado_validate_ref(const DadoVal* val, const char* td_raw, int depth, char* err_buf, size_t err_cap) {
    if (!td_raw) return true;
    return dado_validate_ref_slice(val, td_raw, strlen(td_raw), depth, err_buf, err_cap);
}

static DadoVal dado_check_out(DadoVal val, const char* out_desc) {
    if (dado_is_hard_err(val)) return val;
    if (dado_contains_handle(val)) {
        dado_release(val);
        return dado_hard_err("ISO005", "opaque handle cannot cross cell/wire boundary");
    }
    if (dado_contains_cont(val)) {
        dado_release(val);
        return dado_hard_err("EFF003", "effect continuation cannot cross cell/wire boundary");
    }
    if (dado_contains_closure(&val)) {
        dado_release(val);
        return dado_hard_err("ISO004", "cannot return closure across cell/wire boundary");
    }
    if (dado_is_err(val)) return val;
    if (!out_desc || !out_desc[0]) return val;
    char err_buf[256];
    err_buf[0] = '\0';
    if (!dado_validate_ref_slice(&val, out_desc, strlen(out_desc), 0, err_buf, sizeof(err_buf))) {
        dado_release(val);
        return dado_val_err_msg("OUT001", err_buf[0] ? err_buf : "output does not match declared out schema");
    }
    return val;
}

static DadoVal dado_data_from_json_typed(DadoVal text, const char* type_desc) {
    DadoVal res = dado_data_from_json(text);
    if (!dado_is_ok(res) || !type_desc || !type_desc[0]) return res;
    DadoVal inner = dado_unwrap_ok(res);
    bool failed = false;
    DadoVal coerced = dado_coerce_input(inner, type_desc, &failed);
    if (failed) {
        const DadoErr* e = dado_as_err(coerced);
        if (e->is_hard) return coerced;
        DadoVal out = dado_val_err_msg("schema_mismatch", e->msg->data);
        dado_release(coerced);
        return out;
    }
    return dado_val_ok(coerced);
}

#ifdef DADO_EMBED_SELFHOST
static char* dado_embed_invoke_json_impl(
    const DadoHostSandbox* sandbox,
    const char* req_json,
    size_t req_len,
    DadoEntryFn entry_fn,
    size_t* out_len,
    int* out_is_err
) {
    if (out_len) *out_len = 0;
    if (out_is_err) *out_is_err = 0;
    dado_rt_init();
    dado_utf8_slice_cache.str = NULL;
    dado_active_sandbox = sandbox;

    DadoVal in_val = DADO_VAL_NONE;
    const char* jerr = NULL;
    DadoBuf out;
    dado_buf_init(&out);

    bool invalid_req_ptr = (!req_json && req_len > 0);
    if (invalid_req_ptr) {
        jerr = "null request JSON pointer with non-zero length";
    }
    if (invalid_req_ptr || !dado_json_parse_cstr(req_json ? req_json : "", req_len, &in_val, &jerr) || !dado_is_rec(in_val)) {
        dado_release(in_val);
        dado_active_sandbox = NULL;
        dado_utf8_slice_cache.str = NULL;
        dado_rt_reset_guards();
        if (out_is_err) *out_is_err = 1;
        const char* msg = jerr ? jerr : "request JSON must be an object";
        dado_buf_push_cstr(&out, "{\"code\":\"SELFHOST_JSON\",\"msg\":");
        dado_json_write_str(&out, msg, strlen(msg));
        dado_buf_push_char(&out, '}');
    } else {
        DadoVal res = entry_fn(in_val);
        dado_active_sandbox = NULL;
        dado_utf8_slice_cache.str = NULL;
        dado_rt_reset_guards();
        if (dado_is_err(res)) {
            if (out_is_err) *out_is_err = 1;
            const DadoErr* e = dado_as_err(res);
            const char* code_s = (e && e->code && e->code->len > 0) ? e->code->data : "VM001";
            size_t code_l = (e && e->code && e->code->len > 0) ? (size_t)e->code->len : strlen(code_s);
            const char* msg_s = (e && e->msg) ? e->msg->data : "";
            size_t msg_l = (e && e->msg) ? (size_t)e->msg->len : 0u;
            dado_buf_push_cstr(&out, "{\"code\":");
            dado_json_write_str(&out, code_s, code_l);
            dado_buf_push_cstr(&out, ",\"msg\":");
            dado_json_write_str(&out, msg_s, msg_l);
            dado_buf_push_char(&out, '}');
            dado_release(res);
        } else {
            if (out_is_err) *out_is_err = 0;
            DadoVal val = dado_unwrap_ok(res);
            res = DADO_VAL_NONE;
            dado_json_write_val(&out, &val, false, 0);
            dado_release(val);
        }
    }

    char* ret = (char*)malloc(out.len + 1u);
    if (!ret) {
        dado_buf_free(&out);
        dado_oom_abort();
    }
    if (out.len > 0 && out.data) {
        memcpy(ret, out.data, out.len);
    }
    ret[out.len] = '\0';
    if (out_len) *out_len = out.len;
    dado_buf_free(&out);
    return ret;
}
#else /* !DADO_EMBED_SELFHOST */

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

static DadoVal dado_cli_coerce_str_slice(const char* s, size_t slen, const char* td_raw, size_t td_raw_len) {
    const char* cur_td = td_raw ? td_raw : "any";
    size_t cur_len = td_raw ? td_raw_len : 3u;
    size_t len = 0;
    const char* td = dado_td_trim_slice(cur_td, cur_len, &len);
    for (int hop = 0; hop < 32; hop++) {
        const char* next = dado_td_resolve_named(td, len);
        if (!next) break;
        cur_td = next;
        cur_len = strlen(next);
        td = dado_td_trim_slice(cur_td, cur_len, &len);
    }
    if (len > 0 && td[len - 1] == '?') {
        if ((slen == 4 && memcmp(s, "none", 4) == 0) || (slen == 4 && memcmp(s, "null", 4) == 0)) {
            return DADO_VAL_NONE;
        }
        return dado_cli_coerce_str_slice(s, slen, td, len - 1);
    }
    if (len > 5 && memcmp(td, "opt<", 4) == 0 && td[len - 1] == '>') {
        if ((slen == 4 && memcmp(s, "none", 4) == 0) || (slen == 4 && memcmp(s, "null", 4) == 0)) {
            return DADO_VAL_NONE;
        }
        return dado_cli_coerce_str_slice(s, slen, td + 4, len - 5);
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
        return dado_coerce_value_slice(dado_int((int64_t)iv), td, len, 0);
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
        if ((slen == 4 && memcmp(s, "true", 4) == 0) || (slen == 1 && s[0] == '1')) return DADO_VAL_TRUE;
        if ((slen == 5 && memcmp(s, "false", 5) == 0) || (slen == 1 && s[0] == '0')) return DADO_VAL_FALSE;
        return dado_val_err_msg("IN_ARG", "expected bool");
    }
    if ((len == 3 && memcmp(td, "str", 3) == 0) || (len > 4 && memcmp(td, "str(", 4) == 0) ||
        (len > 5 && memcmp(td, "enum(", 5) == 0)) {
        return dado_coerce_value_slice(dado_val_str_len(s, slen), td, len, 0);
    }
    if (len == 4 && memcmp(td, "path", 4) == 0) {
        return dado_val_path_len(s, slen);
    }
    if (len == 5 && memcmp(td, "bytes", 5) == 0) {
        return dado_coerce_value_slice(dado_val_str_len(s, slen), td, len, 0);
    }
    /* Structured / tagged / any -> JSON parse with fallback */
    DadoVal parsed = DADO_VAL_NONE;
    const char* jerr = NULL;
    if (dado_json_parse_cstr(s, slen, &parsed, &jerr)) {
        return dado_coerce_value_slice(parsed, td, len, 0);
    }
    if (len == 3 && memcmp(td, "any", 3) == 0) {
        return dado_val_str_len(s, slen);
    }
    if (len > 7 && memcmp(td, "tagged(", 7) == 0) {
        return dado_coerce_value_slice(dado_val_str_len(s, slen), td, len, 0);
    }
    return dado_val_err_msg("IN_ARG", jerr ? jerr : "expected JSON for structured input");
}

static DadoVal dado_cli_coerce_str(const char* s, size_t slen, const char* td_raw) {
    return dado_cli_coerce_str_slice(s, slen, td_raw, td_raw ? strlen(td_raw) : 0u);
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
                    dado_rt_shutdown_pools();
                    fputs("{\"ok\":false,\"code\":\"CLI_ARG\",\"msg\":\"invalid '--max-chars' value\"}\n", stdout);
                    return 2;
                }
                has_max_chars = true; max_chars = (size_t)v; i++; continue;
            }
            if (strcmp(a, "--max-chars") == 0) {
                if (i + 1 >= argc) {
                    dado_release(inputs);
                    dado_rt_shutdown_pools();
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
                    dado_rt_shutdown_pools();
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
            dado_rt_shutdown_pools();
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
                    dado_rec_put_owned(dado_as_rec(inputs), dado_str_new(bp->name), DADO_VAL_FALSE);
                    i++;
                    continue;
                }
            }
            pspec = dado_find_param(spec, body, blen);
            if (pspec && pspec->is_bool &&
                (i + 1 >= argc || strncmp(argv[i + 1], "--", 2) == 0)) {
                dado_rec_put_owned(dado_as_rec(inputs), dado_str_new(pspec->name), DADO_VAL_TRUE);
                i++;
                continue;
            }
            if (!pspec) {
                char msg[256];
                snprintf(msg, sizeof(msg), "unknown input flag '--%s'", body);
                dado_cli_emit_in_arg_err(msg, spec);
                dado_release(inputs);
                dado_rt_shutdown_pools();
                return 2;
            }
            if (i + 1 >= argc) {
                char msg[256];
                snprintf(msg, sizeof(msg), "missing value for '--%s'", body);
                dado_cli_emit_in_arg_err(msg, spec);
                dado_release(inputs);
                dado_rt_shutdown_pools();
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
            dado_rt_shutdown_pools();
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
                    dado_rt_shutdown_pools();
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
                    dado_rt_shutdown_pools();
                    return 2;
                }
                resolved = file_buf.data ? file_buf.data : "";
                resolved_len = file_buf.len;
            }
        }
        DadoVal coerced = dado_cli_coerce_str(resolved, resolved_len, pspec->type_desc);
        dado_buf_free(&file_buf);
        if (dado_is_err(coerced)) {
            const DadoErr* ce = dado_as_err(coerced);
            const char* ecode = (ce && ce->code && ce->code->len > 0) ? ce->code->data : "IN_ARG";
            const char* emsg = (ce && ce->msg) ? ce->msg->data : "invalid argument";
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
            dado_rt_shutdown_pools();
            return err_exit;
        }
        dado_rec_put_owned(dado_as_rec(inputs), dado_str_new(pspec->name), coerced);
        i++;
    }

    if (flag_schema) {
        dado_release(inputs);
        dado_rt_shutdown_pools();
        const char* sj = (spec->schema_json && spec->schema_json[0]) ? spec->schema_json : "{}";
        dado_cli_emit_json_str(sj, strlen(sj), has_max_chars, max_chars);
        return 0;
    }

    /* Check required inputs */
    for (size_t k = 0; k < spec->param_count; k++) {
        if (spec->params[k].required && dado_rec_get_cstr(dado_as_rec(inputs), spec->params[k].name) == NULL) {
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
            dado_rt_shutdown_pools();
            return 1;
        }
    }

    DadoVal res = spec->entry_fn(inputs);
    DadoBuf out;
    dado_buf_init(&out);
    int exit_code = 0;
    if (dado_is_err(res)) {
        exit_code = 1;
        const DadoErr* e = dado_as_err(res);
        dado_buf_push_cstr(&out, "{\"ok\":false,\"code\":");
        dado_json_write_str(&out, e->code->data, e->code->len);
        dado_buf_push_cstr(&out, ",\"cell\":");
        dado_json_write_str(&out, spec->tool_name ? spec->tool_name : "", strlen(spec->tool_name ? spec->tool_name : ""));
        dado_buf_push_cstr(&out, ",\"line\":0,\"msg\":");
        dado_json_write_str(&out, e->msg->data, e->msg->len);
        if (!dado_is_none(e->detail)) {
            dado_buf_push_cstr(&out, ",\"detail\":");
            dado_json_write_val(&out, &e->detail, false, 0);
        }
        dado_buf_printf(&out, ",\"locals\":{},\"committed_ops\":%zu}", dado_rt_committed_ops);
    } else {
        DadoVal val = dado_unwrap_ok(res);
        res = DADO_VAL_NONE;
        dado_buf_push_cstr(&out, "{\"ok\":true,\"mode\":\"run\",\"out\":");
        dado_json_write_val(&out, &val, false, 0);
        if (dado_rt_committed_ops > 0) {
            dado_buf_push_cstr(&out, ",\"ops\":{");
            bool first_op = true;
            for (size_t oi = 0; oi < 7; oi++) {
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
    dado_rt_shutdown_pools();
#ifdef DADO_RT_DEBUG_ALLOC
    if (dado_debug_live_allocs != 0) {
        fprintf(stderr, "DADO_RT_LEAK: %zu live allocations\n", dado_debug_live_allocs);
        return 99;
    }
#endif
    return exit_code;
}

/* ============================================================================
 * SECTION 9: Exported C99 FFI Bridge ABI (`dado_extern.h` implementation)
 * ============================================================================
 * Exported ONLY in normal native binaries (stripped under DADO_EMBED_SELFHOST).
 * Signatures match `crates/dado-cli/src/runtime_c/dado_extern.h` 1:1.
 * ============================================================================ */

DadoVal        dado_ext_retain(DadoVal v);
void           dado_ext_release(DadoVal v);
DadoVal        dado_ext_none(void);
DadoVal        dado_ext_bool(bool b);
DadoVal        dado_ext_int(int64_t n);
DadoVal        dado_ext_float(double f);
DadoVal        dado_ext_str(const char* utf8, size_t len);
DadoVal        dado_ext_cstr(const char* cstr);
DadoVal        dado_ext_bytes(const uint8_t* data, size_t len);
DadoVal        dado_ext_ok(DadoVal inner);
DadoVal        dado_ext_err(const char* code, const char* msg);
DadoVal        dado_ext_hard_err(const char* code, const char* msg);
bool           dado_ext_is_none(DadoVal v);
bool           dado_ext_is_bool(DadoVal v);
bool           dado_ext_is_int(DadoVal v);
bool           dado_ext_is_float(DadoVal v);
bool           dado_ext_is_str(DadoVal v);
bool           dado_ext_is_bytes(DadoVal v);
bool           dado_ext_is_list(DadoVal v);
bool           dado_ext_is_rec(DadoVal v);
bool           dado_ext_is_handle(DadoVal v, const char* expected_tag);
bool           dado_ext_as_bool(DadoVal v);
int64_t        dado_ext_as_int(DadoVal v);
double         dado_ext_as_float(DadoVal v);
const char*    dado_ext_as_str(DadoVal v, size_t* out_len);
const uint8_t* dado_ext_as_bytes(DadoVal v, size_t* out_len);
DadoVal        dado_ext_list_new(size_t cap);
void           dado_ext_list_push(DadoVal* list_slot, DadoVal elem);
size_t         dado_ext_list_len(DadoVal list);
DadoVal        dado_ext_list_get(DadoVal list, size_t idx);
DadoVal        dado_ext_rec_new(void);
void           dado_ext_rec_set(DadoVal* rec_slot, const char* key, DadoVal val);
bool           dado_ext_rec_has(DadoVal rec, const char* key);
DadoVal        dado_ext_rec_get(DadoVal rec, const char* key);
DadoVal        dado_ext_handle_new(const char* tag, void* ptr, DadoHandleDestructor dtor);
void*          dado_ext_handle_get(DadoVal h, const char* expected_tag);
bool           dado_ext_handle_is_closed(DadoVal h);
bool           dado_ext_handle_close(DadoVal h, const char* expected_tag);

DadoVal dado_ext_retain(DadoVal v) { return dado_retain(v); }
void    dado_ext_release(DadoVal v) { dado_release(v); }

DadoVal dado_ext_none(void) { return dado_none(); }
DadoVal dado_ext_bool(bool b) { return dado_bool(b); }
DadoVal dado_ext_int(int64_t n) { return dado_int(n); }
DadoVal dado_ext_float(double f) { return dado_float(f); }
DadoVal dado_ext_str(const char* utf8, size_t len) { return dado_val_str_len(utf8 ? utf8 : "", utf8 ? len : 0u); }
DadoVal dado_ext_cstr(const char* cstr) { return dado_val_str(cstr ? cstr : ""); }
DadoVal dado_ext_bytes(const uint8_t* data, size_t len) { return dado_val_bytes_copy(data, data ? len : 0u); }
DadoVal dado_ext_ok(DadoVal inner) { return dado_val_ok(inner); }
DadoVal dado_ext_err(const char* code, const char* msg) { return dado_val_err_msg(code, msg); }
DadoVal dado_ext_hard_err(const char* code, const char* msg) { return dado_hard_err(code, msg); }

bool dado_ext_is_none(DadoVal v)  { return dado_is_none(v); }
bool dado_ext_is_bool(DadoVal v)  { return dado_is_bool(v); }
bool dado_ext_is_int(DadoVal v)   { return dado_is_int(v); }
bool dado_ext_is_float(DadoVal v) { return dado_is_float(v); }
bool dado_ext_is_str(DadoVal v)   { return dado_is_strlike_v(v); }
bool dado_ext_is_bytes(DadoVal v) { return dado_is_bytes(v); }
bool dado_ext_is_list(DadoVal v)  { return dado_is_list(v); }
bool dado_ext_is_rec(DadoVal v)   { return dado_is_rec(v); }

bool dado_ext_is_handle(DadoVal v, const char* expected_tag) {
    if (!dado_is_handle(v)) return false;
    const DadoHandle* h = dado_as_handle(v);
    if (expected_tag && strcmp(h->tag, expected_tag) != 0) return false;
    return true;
}

bool dado_ext_as_bool(DadoVal v) {
    return dado_is_bool(v) ? dado_as_bool(v) : false;
}

int64_t dado_ext_as_int(DadoVal v) {
    return dado_is_int(v) ? dado_as_int(v) : 0;
}

double dado_ext_as_float(DadoVal v) {
    if (dado_is_float(v)) return dado_as_float(v);
    if (dado_is_int(v)) return (double)dado_as_int(v);
    return 0.0;
}

const char* dado_ext_as_str(DadoVal v, size_t* out_len) {
    if (!dado_is_strlike_v(v)) {
        if (out_len) *out_len = 0u;
        return NULL;
    }
    const DadoStr* s = dado_as_str(v);
    if (out_len) *out_len = (size_t)s->len;
    return s->data;
}

const uint8_t* dado_ext_as_bytes(DadoVal v, size_t* out_len) {
    if (!dado_is_bytes(v)) {
        if (out_len) *out_len = 0u;
        return NULL;
    }
    const DadoBytes* bv = dado_as_bytes(v);
    if (out_len) *out_len = bv->len;
    return (bv->len > 0u) ? (bv->buf->data + bv->offset) : (const uint8_t*)"";
}

DadoVal dado_ext_list_new(size_t cap) {
    return dado_val_list((uint32_t)(cap > UINT32_MAX ? UINT32_MAX : cap));
}

void dado_ext_list_push(DadoVal* list_slot, DadoVal elem) {
    if (!list_slot || !dado_is_list(*list_slot)) {
        dado_release(elem);
        return;
    }
    DadoVal r = dado_list_push(list_slot, elem);
    dado_release(r);
}

size_t dado_ext_list_len(DadoVal list) {
    return dado_is_list(list) ? (size_t)dado_as_list(list)->len : 0u;
}

DadoVal dado_ext_list_get(DadoVal list, size_t idx) {
    if (!dado_is_list(list)) return DADO_VAL_NONE;
    const DadoList* l = dado_as_list(list);
    if (idx >= (size_t)l->len) return DADO_VAL_NONE;
    return l->items[idx];
}

DadoVal dado_ext_rec_new(void) {
    return dado_val_rec();
}

void dado_ext_rec_set(DadoVal* rec_slot, const char* key, DadoVal val) {
    if (!rec_slot || !key || !dado_is_rec(*rec_slot)) {
        dado_release(val);
        return;
    }
    DadoVal r = dado_rec_set_cstr(rec_slot, key, val);
    dado_release(r);
}

bool dado_ext_rec_has(DadoVal rec, const char* key) {
    if (!dado_is_rec(rec) || !key) return false;
    return dado_rec_get_cstr(dado_as_rec(rec), key) != NULL;
}

DadoVal dado_ext_rec_get(DadoVal rec, const char* key) {
    if (!dado_is_rec(rec) || !key) return DADO_VAL_NONE;
    const DadoVal* vp = dado_rec_get_cstr(dado_as_rec(rec), key);
    return vp ? *vp : DADO_VAL_NONE;
}

DadoVal dado_ext_handle_new(const char* tag, void* ptr, DadoHandleDestructor dtor) {
    return dado_val_handle(tag, ptr, dtor);
}

void* dado_ext_handle_get(DadoVal h, const char* expected_tag) {
    if (!dado_is_handle(h)) return NULL;
    const DadoHandle* hd = dado_as_handle(h);
    if (hd->closed) return NULL;
    if (expected_tag && strcmp(hd->tag, expected_tag) != 0) return NULL;
    return hd->ptr;
}

bool dado_ext_handle_is_closed(DadoVal h) {
    if (!dado_is_handle(h)) return true;
    return dado_as_handle(h)->closed != 0u;
}

bool dado_ext_handle_close(DadoVal h, const char* expected_tag) {
    return dado_handle_close(h, expected_tag);
}
#endif /* !DADO_EMBED_SELFHOST */

#endif /* DADO_RT_H */
