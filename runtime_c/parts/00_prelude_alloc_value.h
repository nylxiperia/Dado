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

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#if !defined(_WIN32_WINNT) || _WIN32_WINNT < 0x0600
#undef _WIN32_WINNT
#define _WIN32_WINNT 0x0600
#endif
#include <direct.h>
#include <fcntl.h>
#include <io.h>
#if defined(_MSC_VER) && !defined(__clang__)
#include <intrin.h>
#endif
#include <sys/stat.h>
#include <windows.h>
#else
#ifdef __APPLE__
#include <mach-o/dyld.h>
#endif
#include <dirent.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <sys/select.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <ucontext.h>
#include <unistd.h>
#endif

/* ============================================================================
 * SECTION 0: Safe Allocators, Freelist Pool, Debug Leak Tracking & Byte Buffer
 * ============================================================================ */

#if defined(__GNUC__) || defined(__clang__)
#define DADO_LIKELY(x)   __builtin_expect(!!(x), 1)
#define DADO_UNLIKELY(x) __builtin_expect(!!(x), 0)
#define DADO_COLD        __attribute__((cold, noinline))
#else
#define DADO_LIKELY(x)   (x)
#define DADO_UNLIKELY(x) (x)
#define DADO_COLD
#endif

/* Portable Thread-Local Storage (0 warnings under -std=c99 -Wall -Wextra -Werror) */
#if defined(_MSC_VER) && !defined(__clang__)
#define DADO_TLS __declspec(thread)
#elif defined(__GNUC__) || defined(__clang__)
#define DADO_TLS __thread
#else
#define DADO_TLS _Thread_local
#endif

/* Portable lock-free atomics (zero C11 <stdatomic.h> dependency) */
#if defined(__GNUC__) || defined(__clang__)
static inline uint32_t dado_atomic_load_u32(const uint32_t* p) {
    return __atomic_load_n(p, __ATOMIC_ACQUIRE);
}
static inline uint32_t dado_atomic_load_u32_relaxed(const uint32_t* p) {
    return __atomic_load_n(p, __ATOMIC_RELAXED);
}
static inline void dado_atomic_store_u32(uint32_t* p, uint32_t v) {
    __atomic_store_n(p, v, __ATOMIC_RELEASE);
}
static inline uint32_t dado_atomic_inc_u32_relaxed(uint32_t* p) {
    return __atomic_add_fetch(p, 1u, __ATOMIC_RELAXED);
}
static inline uint32_t dado_atomic_dec_u32_acq_rel(uint32_t* p) {
    return __atomic_sub_fetch(p, 1u, __ATOMIC_ACQ_REL);
}
static inline uint32_t dado_atomic_fetch_add_u32(uint32_t* p, uint32_t d) {
    return __atomic_fetch_add(p, d, __ATOMIC_ACQ_REL);
}
static inline bool dado_atomic_cas_u32(uint32_t* p, uint32_t* expected, uint32_t desired) {
    return __atomic_compare_exchange_n(p, expected, desired, false, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE);
}
static inline uint64_t dado_atomic_fetch_add_u64(uint64_t* p, uint64_t d) {
    return __atomic_fetch_add(p, d, __ATOMIC_RELAXED);
}
static inline size_t dado_atomic_load_sz(const size_t* p) {
    return __atomic_load_n(p, __ATOMIC_ACQUIRE);
}
static inline void dado_atomic_store_sz(size_t* p, size_t v) {
    __atomic_store_n(p, v, __ATOMIC_RELEASE);
}
static inline size_t dado_atomic_fetch_add_sz(size_t* p, size_t d) {
    return __atomic_fetch_add(p, d, __ATOMIC_RELAXED);
}
static inline size_t dado_atomic_fetch_sub_sz(size_t* p, size_t d) {
    return __atomic_fetch_sub(p, d, __ATOMIC_ACQ_REL);
}
#else
static inline uint32_t dado_atomic_load_u32(const uint32_t* p) {
    uint32_t v = *(const volatile uint32_t*)p;
    MemoryBarrier();
    return v;
}
static inline uint32_t dado_atomic_load_u32_relaxed(const uint32_t* p) {
    return *(const volatile uint32_t*)p;
}
static inline void dado_atomic_store_u32(uint32_t* p, uint32_t v) {
    MemoryBarrier();
    *(volatile uint32_t*)p = v;
}
static inline uint32_t dado_atomic_inc_u32_relaxed(uint32_t* p) {
    return (uint32_t)_InterlockedIncrement((volatile long*)p);
}
static inline uint32_t dado_atomic_dec_u32_acq_rel(uint32_t* p) {
    return (uint32_t)_InterlockedDecrement((volatile long*)p);
}
static inline uint32_t dado_atomic_fetch_add_u32(uint32_t* p, uint32_t d) {
    return (uint32_t)_InterlockedExchangeAdd((volatile long*)p, (long)d);
}
static inline bool dado_atomic_cas_u32(uint32_t* p, uint32_t* expected, uint32_t desired) {
    uint32_t exp = *expected;
    uint32_t prev = (uint32_t)_InterlockedCompareExchange((volatile long*)p, (long)desired, (long)exp);
    if (prev == exp) return true;
    *expected = prev;
    return false;
}
static inline uint64_t dado_atomic_fetch_add_u64(uint64_t* p, uint64_t d) {
    return (uint64_t)_InterlockedExchangeAdd64((volatile long long*)p, (long long)d);
}
static inline size_t dado_atomic_load_sz(const size_t* p) {
    size_t v = *(const volatile size_t*)p;
    MemoryBarrier();
    return v;
}
static inline void dado_atomic_store_sz(size_t* p, size_t v) {
    MemoryBarrier();
    *(volatile size_t*)p = v;
}
static inline size_t dado_atomic_fetch_add_sz(size_t* p, size_t d) {
    return (size_t)_InterlockedExchangeAdd64((volatile long long*)p, (long long)d);
}
static inline size_t dado_atomic_fetch_sub_sz(size_t* p, size_t d) {
    return (size_t)_InterlockedExchangeAdd64((volatile long long*)p, -(long long)d);
}
#endif

static inline void dado_atomic_sat_dec_u32(uint32_t* p) {
    uint32_t cur = dado_atomic_load_u32_relaxed(p);
    while (cur > 0u) {
        if (dado_atomic_cas_u32(p, &cur, cur - 1u)) return;
    }
}

/* Portable lightweight mutex & condition variable (static-initializable) */
#ifdef _WIN32
typedef SRWLOCK DadoMutex;
typedef CONDITION_VARIABLE DadoCond;
#define DADO_MUTEX_INIT SRWLOCK_INIT
#define DADO_COND_INIT  CONDITION_VARIABLE_INIT
static inline void dado_mutex_lock(DadoMutex* m) { AcquireSRWLockExclusive(m); }
static inline void dado_mutex_unlock(DadoMutex* m) { ReleaseSRWLockExclusive(m); }
static inline void dado_cond_wait(DadoCond* c, DadoMutex* m) {
    (void)SleepConditionVariableSRW(c, m, INFINITE, 0);
}
static inline void dado_cond_signal(DadoCond* c) { WakeConditionVariable(c); }
static inline void dado_cond_broadcast(DadoCond* c) { WakeAllConditionVariable(c); }
#else
typedef pthread_mutex_t DadoMutex;
typedef pthread_cond_t DadoCond;
#define DADO_MUTEX_INIT PTHREAD_MUTEX_INITIALIZER
#define DADO_COND_INIT  PTHREAD_COND_INITIALIZER
static inline void dado_mutex_lock(DadoMutex* m) { (void)pthread_mutex_lock(m); }
static inline void dado_mutex_unlock(DadoMutex* m) { (void)pthread_mutex_unlock(m); }
static inline void dado_cond_wait(DadoCond* c, DadoMutex* m) { (void)pthread_cond_wait(c, m); }
static inline void dado_cond_signal(DadoCond* c) { (void)pthread_cond_signal(c); }
static inline void dado_cond_broadcast(DadoCond* c) { (void)pthread_cond_broadcast(c); }
#endif

/* Lean 4-style 1-bit biased reference counting:
 *   bit 31 == 0           : single-thread private RC (zero-atomic ++/--, COW iff rc == 1u)
 *   bit 31 == 1, != MAX   : cross-thread shared RC (atomic inc/dec, always COW on mutation)
 *   UINT32_MAX (0xFFFFFFFF): static immortal constant (no-op retain/release) */
#define DADO_RC_SHARED_BIT 0x80000000u
#define DADO_RC_COUNT_MASK 0x7FFFFFFFu

static inline uint32_t dado_rc_load(const uint32_t* rcp) {
    return dado_atomic_load_u32_relaxed(rcp);
}

static inline bool dado_rc_is_unique(const uint32_t* rcp) {
    return dado_rc_load(rcp) == 1u;
}

static inline void dado_rc_inc(uint32_t* rcp) {
    uint32_t cur = dado_rc_load(rcp);
    if (DADO_LIKELY((cur & DADO_RC_SHARED_BIT) == 0u)) {
        *rcp = cur + 1u;
    } else if (cur != UINT32_MAX) {
        (void)dado_atomic_inc_u32_relaxed(rcp);
    }
}

static inline bool dado_rc_dec(uint32_t* rcp) {
    uint32_t cur = dado_rc_load(rcp);
    if (DADO_LIKELY((cur & DADO_RC_SHARED_BIT) == 0u)) {
        *rcp = cur - 1u;
        return cur == 1u;
    }
    if (cur == UINT32_MAX) return false;
    uint32_t nv = dado_atomic_dec_u32_acq_rel(rcp);
    return (nv & DADO_RC_COUNT_MASK) == 0u;
}

#ifdef DADO_RT_DEBUG_ALLOC
static size_t dado_debug_live_allocs = 0;
#endif

static DADO_COLD void dado_oom_abort(void) {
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
    (void)dado_atomic_fetch_add_sz(&dado_debug_live_allocs, 1u);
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
    (void)dado_atomic_fetch_add_sz(&dado_debug_live_allocs, 1u);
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
    size_t prev = dado_atomic_fetch_sub_sz(&dado_debug_live_allocs, 1u);
    if (prev == 0u) {
        fputs("DADO_RT_DOUBLE_FREE: dado_free called with live_allocs == 0\n", stderr);
        abort();
    }
#endif
    free(p);
}

/* Lock-free TLS slab-backed small-object freelist pool (32B / 64B / 128B / 160B / 256B).
 * 160B exactly matches sizeof(DadoRec) (32B header + 8 * 16B inline entries) with zero waste.
 * 64KB slabs are registered under dado_pool_slab_lock only on cold refill and reclaimed in bulk
 * by dado_rt_shutdown_pools() AFTER all worker threads are joined (zero UAF across threads). */
typedef struct DadoPoolNode {
    struct DadoPoolNode* next;
} DadoPoolNode;

typedef struct DadoPoolSlab {
    struct DadoPoolSlab* next;
    uint64_t _align_pad;
} DadoPoolSlab;

enum {
    DADO_POOL_CLASSES = 5,
    DADO_POOL_SLAB_BYTES = 65536,
    DADO_POOL_TLS_MAX_NODES = 512,
    DADO_POOL_BATCH_NODES = 256
};

static const size_t dado_pool_class_sizes[DADO_POOL_CLASSES] = { 32u, 64u, 128u, 160u, 256u };
static DADO_TLS DadoPoolNode* dado_pool_heads[DADO_POOL_CLASSES] = { NULL, NULL, NULL, NULL, NULL };
static DADO_TLS size_t dado_pool_counts[DADO_POOL_CLASSES] = { 0u, 0u, 0u, 0u, 0u };
static DadoPoolNode* dado_pool_central_heads[DADO_POOL_CLASSES] = { NULL, NULL, NULL, NULL, NULL };
static DadoPoolSlab* dado_pool_slabs = NULL;
static DadoMutex dado_pool_slab_lock = DADO_MUTEX_INIT;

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
    char* base = (char*)(slab + 1);
    dado_check_ptr(base);
    dado_check_ptr(base + (count - 1u) * sz);
    /* Keep at most DADO_POOL_BATCH_NODES in TLS to avoid immediate flush churn on 32B/64B/128B slabs */
    size_t tls_limit = (count - 1u) < (size_t)DADO_POOL_BATCH_NODES
        ? (count - 1u)
        : (size_t)DADO_POOL_BATCH_NODES;
    DadoPoolNode* tls_head = dado_pool_heads[cls];
    for (size_t i = tls_limit; i >= 1u; i--) {
        DadoPoolNode* node = (DadoPoolNode*)(base + i * sz);
        node->next = tls_head;
        tls_head = node;
    }
    dado_pool_heads[cls] = tls_head;
    dado_pool_counts[cls] += tls_limit;
    DadoPoolNode* central_head = NULL;
    DadoPoolNode* central_tail = NULL;
    if (count - 1u > tls_limit) {
        central_tail = (DadoPoolNode*)(base + (count - 1u) * sz);
        central_head = central_tail;
        central_tail->next = NULL;
        for (size_t i = count - 2u; i > tls_limit; i--) {
            DadoPoolNode* node = (DadoPoolNode*)(base + i * sz);
            node->next = central_head;
            central_head = node;
        }
    }
    dado_mutex_lock(&dado_pool_slab_lock);
    slab->next = dado_pool_slabs;
    dado_pool_slabs = slab;
    if (central_head != NULL) {
        central_tail->next = dado_pool_central_heads[cls];
        dado_pool_central_heads[cls] = central_head;
    }
    dado_mutex_unlock(&dado_pool_slab_lock);
#ifdef DADO_RT_DEBUG_ALLOC
    (void)dado_atomic_fetch_add_sz(&dado_debug_live_allocs, 1u);
#endif
    return (void*)base;
}

static DADO_COLD void dado_pool_flush_central(int cls) {
    DadoPoolNode* head = dado_pool_heads[cls];
    if (!head) return;
    DadoPoolNode* tail = head;
    size_t moved = 1u;
    while (moved < (size_t)DADO_POOL_BATCH_NODES && tail->next != NULL) {
        tail = tail->next;
        moved++;
    }
    dado_pool_heads[cls] = tail->next;
    dado_pool_counts[cls] = (dado_pool_counts[cls] >= moved) ? (dado_pool_counts[cls] - moved) : 0u;
    dado_mutex_lock(&dado_pool_slab_lock);
    tail->next = dado_pool_central_heads[cls];
    dado_pool_central_heads[cls] = head;
    dado_mutex_unlock(&dado_pool_slab_lock);
}

static DADO_COLD void* dado_pool_alloc_slow(int cls) {
    DadoPoolNode* batch_head = NULL;
    size_t batch_count = 0u;
    dado_mutex_lock(&dado_pool_slab_lock);
    DadoPoolNode* c = dado_pool_central_heads[cls];
    if (c != NULL) {
        batch_head = c;
        DadoPoolNode* tail = c;
        batch_count = 1u;
        while (batch_count < (size_t)DADO_POOL_BATCH_NODES && tail->next != NULL) {
            tail = tail->next;
            batch_count++;
        }
        dado_pool_central_heads[cls] = tail->next;
        tail->next = NULL;
    }
    dado_mutex_unlock(&dado_pool_slab_lock);
    if (batch_head != NULL) {
        dado_pool_heads[cls] = batch_head->next;
        dado_pool_counts[cls] = batch_count - 1u;
#ifdef DADO_RT_DEBUG_ALLOC
        (void)dado_atomic_fetch_add_sz(&dado_debug_live_allocs, 1u);
#endif
        return (void*)batch_head;
    }
    return dado_pool_refill(cls);
}

static inline void* dado_pool_alloc(size_t n) {
    int cls = dado_pool_class_of(n);
    if (cls >= 0) {
        DadoPoolNode* head = dado_pool_heads[cls];
        if (DADO_LIKELY(head != NULL)) {
            dado_pool_heads[cls] = head->next;
            if (dado_pool_counts[cls] > 0u) dado_pool_counts[cls]--;
#ifdef DADO_RT_DEBUG_ALLOC
            (void)dado_atomic_fetch_add_sz(&dado_debug_live_allocs, 1u);
#endif
            return (void*)head;
        }
        return dado_pool_alloc_slow(cls);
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
        dado_pool_counts[cls]++;
        if (DADO_UNLIKELY(dado_pool_counts[cls] >= (size_t)DADO_POOL_TLS_MAX_NODES)) {
            dado_pool_flush_central(cls);
        }
#ifdef DADO_RT_DEBUG_ALLOC
        size_t prev = dado_atomic_fetch_sub_sz(&dado_debug_live_allocs, 1u);
        if (prev == 0u) {
            fputs("DADO_RT_DOUBLE_FREE: dado_pool_free called with live_allocs == 0\n", stderr);
            abort();
        }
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

static DADO_TLS DadoUtf8SliceCache dado_utf8_slice_cache = { NULL, 0, 0 };

static inline void dado_utf8_slice_cache_invalidate(const void* s) {
    if (dado_utf8_slice_cache.str == s) {
        dado_utf8_slice_cache.str = NULL;
    }
}

static void dado_par_pool_shutdown(void);
static void dado_fiber_pool_shutdown(void);

static void dado_rt_shutdown_pools(void) {
    /* 1. Join all worker threads (each calls dado_rt_thread_cleanup()) BEFORE freeing slabs */
    dado_par_pool_shutdown();
    /* 2. Clean up main thread's fiber pool and UTF-8 slice cache */
    dado_fiber_pool_shutdown();
    dado_utf8_slice_cache.str = NULL;
    /* 3. Reclaim all 64KB slabs allocated by main + worker threads */
    dado_mutex_lock(&dado_pool_slab_lock);
    DadoPoolSlab* slab = dado_pool_slabs;
    dado_pool_slabs = NULL;
    for (int cls = 0; cls < DADO_POOL_CLASSES; cls++) {
        dado_pool_central_heads[cls] = NULL;
    }
    dado_mutex_unlock(&dado_pool_slab_lock);
    while (slab) {
        DadoPoolSlab* next = slab->next;
        free(slab);
        slab = next;
    }
    for (int cls = 0; cls < DADO_POOL_CLASSES; cls++) {
        dado_pool_heads[cls] = NULL;
        dado_pool_counts[cls] = 0u;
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

/* Dynamic byte buffer with 256B small-buffer stack inline storage */
typedef struct DadoBuf {
    char* data;
    size_t len;
    size_t cap;
    char inline_buf[256];
} DadoBuf;

static inline void dado_buf_init(DadoBuf* b) {
    b->data = b->inline_buf;
    b->len = 0;
    b->cap = sizeof(b->inline_buf);
    b->inline_buf[0] = '\0';
}

static inline void dado_buf_free(DadoBuf* b) {
    if (b->data && b->data != b->inline_buf) {
        dado_free(b->data);
    }
    b->data = NULL;
    b->len = 0;
    b->cap = 0;
}

static void dado_buf_grow(DadoBuf* b, size_t need) {
    if (!b->data && need <= sizeof(b->inline_buf)) {
        b->data = b->inline_buf;
        b->cap = sizeof(b->inline_buf);
        b->inline_buf[0] = '\0';
        return;
    }
    size_t new_cap = b->cap ? b->cap : sizeof(b->inline_buf);
    while (new_cap < need) {
        if (new_cap > SIZE_MAX / 2) {
            new_cap = need;
            break;
        }
        new_cap *= 2;
    }
    if (!b->data || b->data == b->inline_buf) {
        char* nb = (char*)dado_malloc(new_cap);
        if (b->len > 0) memcpy(nb, b->inline_buf, b->len);
        nb[b->len] = '\0';
        b->data = nb;
    } else {
        b->data = (char*)dado_realloc(b->data, new_cap);
    }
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
static inline bool dado_both_sint(DadoVal a, DadoVal b) {
    return (((a ^ DADO_TAG_SINT) | (b ^ DADO_TAG_SINT)) >> 48) == 0ULL;
}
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
static uint32_t dado_str_ascii_inited = 0u;
static DadoMutex dado_str_ascii_lock = DADO_MUTEX_INIT;

static void dado_str_init_ascii_table(void) {
    if (DADO_LIKELY(dado_atomic_load_u32(&dado_str_ascii_inited) != 0u)) return;
    dado_mutex_lock(&dado_str_ascii_lock);
    if (dado_atomic_load_u32_relaxed(&dado_str_ascii_inited) == 0u) {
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
        dado_atomic_store_u32(&dado_str_ascii_inited, 1u);
    }
    dado_mutex_unlock(&dado_str_ascii_lock);
}

static inline void dado_str_ensure_ascii_table(void) {
    if (DADO_UNLIKELY(dado_atomic_load_u32(&dado_str_ascii_inited) == 0u)) {
        dado_str_init_ascii_table();
    }
}

static inline DadoStr* dado_str_empty(void) {
    return &dado_str_empty_obj;
}

static inline DadoStr* dado_str_ascii_char(uint8_t b) {
    dado_str_ensure_ascii_table();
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
    /* Never mutate shared/immortal DadoStr in read paths (shared strings are materialized upfront) */
    if (DADO_LIKELY((dado_rc_load(&s->rc) & DADO_RC_SHARED_BIT) == 0u)) {
        s->hash = h;
        if (s->is_ascii == 2u) s->is_ascii = asc;
    }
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
    if (DADO_LIKELY((dado_rc_load(&s->rc) & DADO_RC_SHARED_BIT) == 0u)) {
        s->is_ascii = asc;
    }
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
    if (b->data == b->inline_buf || b->len <= 128u) {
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
    if (s) dado_rc_inc(&s->rc);
    return s;
}

static inline void dado_str_release(DadoStr* s) {
    if (s && DADO_UNLIKELY(dado_rc_dec(&s->rc))) dado_str_free_obj(s);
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
static DADO_COLD void dado_destroy_heap(DadoVal v);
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
    if (DADO_LIKELY(((uint64_t)i - (uint64_t)DADO_SINT_MIN) <= DADO_PAYLOAD_MASK)) {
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
    return (dado_rc_load(&ds->rc) == UINT32_MAX ? DADO_TAG_ISTR : DADO_TAG_HSTR) | (uint64_t)(uintptr_t)ds;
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
    if (b) dado_rc_inc(&b->rc);
    return b;
}

static inline void dado_bytes_buf_release(DadoBytesBuf* b) {
    if (b && DADO_UNLIKELY(dado_rc_dec(&b->rc))) {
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

static DADO_COLD DadoVal dado_hard_err(const char* code, const char* msg) {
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
    (void)dado_atomic_inc_u32_relaxed(&dado_rt_live_closures);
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
    h->id = dado_atomic_fetch_add_u64(&dado_next_handle_id, 1ULL);
    h->ptr = ptr;
    h->tag = tcopy;
    h->dtor = dtor;
    (void)dado_atomic_inc_u32_relaxed(&dado_rt_live_handles);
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

/* Ultra-lean biased Perceus RC primitives (zero-atomic private fast path, atomic shared path) */
static inline DadoVal dado_retain(DadoVal v) {
    if (v >= DADO_RC_MIN) {
        uint32_t* rcp = (uint32_t*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED);
        dado_rc_inc(rcp);
    }
    return v;
}

static inline void dado_rec_free_shell(DadoRec* r) {
    if (r->entries != r->inline_entries) {
        dado_pool_free(r->entries, (size_t)r->cap * sizeof(DadoRecEntry));
    }
    if (r->buckets) {
        dado_pool_free(r->buckets, (size_t)r->bucket_cap * sizeof(int32_t));
    }
    dado_pool_free(r, sizeof(DadoRec));
}

static DADO_COLD void dado_destroy_heap(DadoVal v) {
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
                    dado_atomic_sat_dec_u32(&dado_rt_live_closures);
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
                    dado_atomic_sat_dec_u32(&dado_rt_live_handles);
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
                    dado_atomic_sat_dec_u32(&dado_rt_live_conts);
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
        if (DADO_UNLIKELY(dado_rc_dec(rcp))) {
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
    if (!v || dado_atomic_load_u32_relaxed(&dado_rt_live_closures) == 0u) return false;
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
    if (dado_atomic_load_u32_relaxed(&dado_rt_live_handles) == 0u) return false;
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
    if (dado_atomic_load_u32_relaxed(&dado_rt_live_conts) == 0u) return false;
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
    if (dado_atomic_load_u32_relaxed(&dado_rt_live_handles) == 0u) return false;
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

static DADO_TLS uint32_t dado_rt_depth = 0u;
static uint32_t dado_rt_max_depth = DADO_DEFAULT_MAX_DEPTH;
static uint64_t dado_rt_max_steps = DADO_DEFAULT_MAX_STEPS;
static DADO_TLS uint64_t dado_rt_steps_rem = DADO_DEFAULT_MAX_STEPS;
static DADO_TLS bool dado_prop_err_active = false;
static inline void dado_set_prop_err(bool v) { dado_prop_err_active = v; }
static inline bool dado_take_prop_err(void) {
    bool v = dado_prop_err_active;
    dado_prop_err_active = false;
    return v;
}
static DADO_TLS uint32_t dado_hof_depth = 0u;
static inline void dado_enter_isolation(void) { dado_hof_depth++; }
static inline void dado_leave_isolation(void) { if (dado_hof_depth > 0u) dado_hof_depth--; }
static size_t dado_rt_committed_ops = 0;
static struct {
    const char* name;
    size_t count;
} dado_rt_ops_table[7] = {
    {"fs.write", 0}, {"fs.write_bytes", 0}, {"fs.append", 0}, {"fs.mkdir", 0},
    {"fs.move", 0},  {"fs.del", 0},         {"exec.run", 0}
};

static void dado_rt_record_op(const char* op_name) {
    (void)dado_atomic_fetch_add_sz(&dado_rt_committed_ops, 1u);
    for (size_t i = 0; i < 7; i++) {
        if (strcmp(dado_rt_ops_table[i].name, op_name) == 0) {
            (void)dado_atomic_fetch_add_sz(&dado_rt_ops_table[i].count, 1u);
            return;
        }
    }
}

static void dado_rt_reset_guards(void) {
    dado_rt_depth = 0u;
    dado_prop_err_active = false;
    dado_hof_depth = 0u;
    dado_atomic_store_u32(&dado_rt_live_closures, 0u);
    dado_atomic_store_u32(&dado_rt_live_handles, 0u);
    dado_atomic_store_u32(&dado_rt_live_conts, 0u);
    dado_next_handle_id = 1ULL;
    dado_atomic_store_sz(&dado_rt_committed_ops, 0u);
    for (size_t i = 0; i < 7; i++) dado_atomic_store_sz(&dado_rt_ops_table[i].count, 0u);
    dado_rt_steps_rem = dado_rt_max_steps;
}

static void dado_rt_init(void) {
    dado_str_init_ascii_table();
    dado_rt_reset_guards();
#ifdef DADO_CLI_RAW_MAIN
    dado_rt_max_steps = UINT64_MAX;
    dado_rt_steps_rem = UINT64_MAX;
    dado_rt_max_depth = 1024u;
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
    dado_rt_steps_rem = dado_rt_max_steps;
}

static inline bool dado_enter_frame(void) {
    if (DADO_UNLIKELY(dado_rt_depth >= dado_rt_max_depth)) return false;
    dado_rt_depth++;
    return true;
}

static inline void dado_leave_frame(void) {
    if (dado_rt_depth > 0) dado_rt_depth--;
}

static DADO_COLD DadoVal dado_depth_fault(void) {
    return dado_hard_err("VM004", "maximum call depth exceeded");
}

static inline bool dado_step(void) {
    if (DADO_LIKELY(dado_rt_steps_rem > 0ULL)) {
        dado_rt_steps_rem--;
        return true;
    }
    return false;
}

static DADO_COLD DadoVal dado_step_fault(void) {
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
    if (dado_rc_is_unique(&b->rc)) {
        DadoVal inner = b->val;
        dado_pool_free(b, sizeof(DadoBox));
        return inner;
    }
    DadoVal inner = dado_retain(b->val);
    dado_release(v);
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
    if (dado_rc_is_unique(&e->rc)) {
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

