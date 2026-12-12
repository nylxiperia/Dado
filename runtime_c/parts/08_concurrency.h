
/* ============================================================================
 * SECTION 10: Structured Concurrency, Biased-RC Sharing & Work Thread Pool
 * ============================================================================
 * Zero third-party dependencies:
 *   - Windows: Win32 CreateThread + SRWLOCK + CONDITION_VARIABLE
 *   - POSIX:   pthreads (pthread_create + pthread_mutex_t + pthread_cond_t)
 *
 * Guarantees:
 *   1. Single-threaded zero regression: if DADO_THREADS=1 or concurrency is
 *      never invoked, zero OS threads are created and all paths stay serial.
 *   2. Lean 4-style 1-bit biased RC (`dado_mark_shared`): iterative workstack
 *      publishes immutable subgraphs with DADO_RC_SHARED_BIT, eagerly
 *      materializing lazy DadoStr hash/is_ascii fields before cross-thread
 *      reads, and enforcing ISO004 / ISO005 / EFF003 isolation boundaries.
 *   3. Mathematical deadlock freedom: nested parallel calls on worker threads
 *      or while the calling thread participates in an active batch execute
 *      inline sequentially via TLS `dado_in_worker_thread`.
 *   4. Deterministic results & minimum-index error reporting: identical to
 *      serial `DADO_THREADS=1` execution regardless of thread scheduling.
 *   5. Zero leaks & zero cross-thread UAF: worker threads clean up TLS fiber
 *      pools & caches before exiting in `dado_par_pool_shutdown()`, which runs
 *      strictly BEFORE `dado_rt_shutdown_pools()` frees global 64KB slabs.
 * ============================================================================ */

static DADO_TLS bool dado_in_worker_thread = false;

static void dado_rt_thread_init(void) {
    dado_rt_depth = 0u;
    dado_rt_steps_rem = dado_rt_max_steps;
    dado_prop_err_active = false;
    dado_hof_depth = 0u;
    dado_utf8_slice_cache.str = NULL;
    dado_utf8_slice_cache.ch_idx = 0;
    dado_utf8_slice_cache.byte_pos = 0;
    dado_cur_fiber = NULL;
    dado_fiber_pool_head = NULL;
    dado_fiber_pool_count = 0u;
    dado_eff_handler_top = NULL;
#ifdef _WIN32
    dado_main_os_fiber = NULL;
#else
    dado_posix_starting_fiber = NULL;
#endif
}

static void dado_rt_thread_cleanup(void) {
    dado_fiber_pool_shutdown();
#ifdef _WIN32
    if (dado_main_os_fiber != NULL) {
        (void)ConvertFiberToThread();
        dado_main_os_fiber = NULL;
    }
#else
    dado_posix_starting_fiber = NULL;
#endif
    dado_cur_fiber = NULL;
    dado_eff_handler_top = NULL;
    dado_utf8_slice_cache.str = NULL;
    dado_utf8_slice_cache.ch_idx = 0;
    dado_utf8_slice_cache.byte_pos = 0;
    dado_rt_depth = 0u;
    dado_prop_err_active = false;
    dado_hof_depth = 0u;
    /* Return worker TLS freelists to central cache; slabs are freed by main after join */
    for (int cls = 0; cls < DADO_POOL_CLASSES; cls++) {
        DadoPoolNode* head = dado_pool_heads[cls];
        if (head != NULL) {
            DadoPoolNode* tail = head;
            while (tail->next != NULL) tail = tail->next;
            dado_mutex_lock(&dado_pool_slab_lock);
            tail->next = dado_pool_central_heads[cls];
            dado_pool_central_heads[cls] = head;
            dado_mutex_unlock(&dado_pool_slab_lock);
            dado_pool_heads[cls] = NULL;
        }
        dado_pool_counts[cls] = 0u;
    }
}

/* ----------------------------------------------------------------------------
 * 1. Explicit Iterative `dado_mark_shared(v, allow_pure_closure)`
 * ---------------------------------------------------------------------------- */

typedef struct DadoMarkLog {
    uint32_t*  local[64];
    uint32_t** data;
    size_t     len;
    size_t     cap;
} DadoMarkLog;

static inline void dado_mark_log_init(DadoMarkLog* log) {
    log->data = log->local;
    log->len = 0u;
    log->cap = 64u;
}

static inline void dado_mark_log_free(DadoMarkLog* log) {
    if (log->data && log->data != log->local) {
        dado_free(log->data);
    }
    log->data = NULL;
    log->len = 0u;
    log->cap = 0u;
}

static inline void dado_mark_log_push(DadoMarkLog* log, uint32_t* rcp) {
    if (log->len >= log->cap) {
        size_t new_cap = dado_checked_mul_sz(log->cap, 2u);
        size_t bytes = dado_checked_mul_sz(new_cap, sizeof(uint32_t*));
        if (log->data == log->local) {
            uint32_t** heap = (uint32_t**)dado_malloc(bytes);
            memcpy(heap, log->local, log->len * sizeof(uint32_t*));
            log->data = heap;
        } else {
            log->data = (uint32_t**)dado_realloc(log->data, bytes);
        }
        log->cap = new_cap;
    }
    log->data[log->len++] = rcp;
}

static inline void dado_mark_log_rollback(const DadoMarkLog* log) {
    for (size_t i = 0u; i < log->len; i++) {
        uint32_t* rcp = log->data[i];
        uint32_t rc = dado_rc_load(rcp);
        if (rc != UINT32_MAX) {
            dado_atomic_store_u32(rcp, rc & DADO_RC_COUNT_MASK);
        }
    }
}

static inline bool dado_rc_try_mark_shared(uint32_t* rcp, DadoMarkLog* log) {
    uint32_t rc = dado_rc_load(rcp);
    if ((rc & DADO_RC_SHARED_BIT) != 0u) return false; /* already shared or UINT32_MAX */
    dado_atomic_store_u32(rcp, rc | DADO_RC_SHARED_BIT);
    dado_mark_log_push(log, rcp);
    return true;
}

static inline void dado_str_mark_shared_ptr(DadoStr* s, DadoMarkLog* log) {
    if (!s) return;
    uint32_t rc = dado_rc_load(&s->rc);
    if ((rc & DADO_RC_SHARED_BIT) != 0u) return; /* already shared or UINT32_MAX immortal */
    /* Materialize lazy hash and is_ascii BEFORE publishing across threads */
    if (s->hash == 0u) (void)dado_str_compute_hash(s);
    if (s->is_ascii == 2u) (void)dado_str_compute_ascii(s);
    dado_utf8_slice_cache_invalidate(s);
    dado_atomic_store_u32(&s->rc, rc | DADO_RC_SHARED_BIT);
    dado_mark_log_push(log, &s->rc);
}

static inline void dado_bytes_buf_mark_shared_ptr(DadoBytesBuf* b, DadoMarkLog* log) {
    if (!b) return;
    (void)dado_rc_try_mark_shared(&b->rc, log);
}

/* Monotonic flag indicating whether any closure has ever been marked shared via
 * allow_pure_closure=true (used to avoid redundant pre-scans on fresh graphs). */
static uint32_t dado_rt_shared_closures_seen = 0u;

/* Marks `root` and every reachable heap object as cross-thread shared in a single pass.
 * Atomic transactional semantics: if any forbidden node is found, ALL shared
 * bits set during this call are rolled back before returning the hard fault,
 * preserving the invariant that SHARED_BIT implies a completely valid subgraph.
 * Enforces deterministic fault priority (ISO005 > EFF003 > ISO004) without a
 * redundant second graph traversal. */
static DadoVal dado_mark_shared(DadoVal root, bool allow_pure_closure) {
    if (root < DADO_RC_MIN) return DADO_VAL_NONE;

    const bool has_live_handles = dado_atomic_load_u32_relaxed(&dado_rt_live_handles) > 0u;
    const bool has_live_conts = dado_atomic_load_u32_relaxed(&dado_rt_live_conts) > 0u;
    const bool check_shared_closures =
        !allow_pure_closure &&
        dado_atomic_load_u32_relaxed(&dado_rt_live_closures) > 0u &&
        dado_atomic_load_u32_relaxed(&dado_rt_shared_closures_seen) > 0u;

    DadoValWorkstack ws;
    DadoMarkLog log;
    dado_ws_init(&ws);
    dado_mark_log_init(&log);
    dado_ws_push(&ws, root);
    int fault_prio = 0; /* 3 = ISO005, 2 = EFF003, 1 = ISO004 */
    bool marked_any_closure = false;

    while (ws.len > 0u) {
        DadoVal v = ws.data[--ws.len];
        if (v < DADO_RC_MIN) continue;

        switch (v >> 48) {
            case 0xFFFBu: { /* Heap DadoStr */
                dado_str_mark_shared_ptr(dado_as_str(v), &log);
                break;
            }
            case 0xFFFCu: { /* DadoList */
                DadoList* l = dado_as_list(v);
                if (!dado_rc_try_mark_shared(&l->rc, &log)) {
                    if (check_shared_closures && !l->all_non_rc && fault_prio < 1 && dado_contains_closure_iter(v)) {
                        fault_prio = 1;
                    }
                    break;
                }
                if (!l->all_non_rc) {
                    for (uint32_t i = 0u; i < l->len; i++) {
                        dado_ws_push(&ws, l->items[i]);
                    }
                }
                break;
            }
            case 0xFFFDu: { /* DadoRec */
                DadoRec* r = dado_as_rec(v);
                if (!dado_rc_try_mark_shared(&r->rc, &log)) {
                    if (check_shared_closures && fault_prio < 1 && dado_contains_closure_iter(v)) {
                        fault_prio = 1;
                    }
                    break;
                }
                for (uint32_t i = 0u; i < r->len; i++) {
                    dado_str_mark_shared_ptr(r->entries[i].key, &log);
                    dado_ws_push(&ws, r->entries[i].val);
                }
                break;
            }
            case 0xFFFEu: { /* DadoErr */
                DadoErr* e = dado_as_err(v);
                if (!dado_rc_try_mark_shared(&e->rc, &log)) {
                    if (check_shared_closures && fault_prio < 1 && dado_contains_closure_iter(v)) {
                        fault_prio = 1;
                    }
                    break;
                }
                dado_str_mark_shared_ptr(e->code, &log);
                dado_str_mark_shared_ptr(e->msg, &log);
                dado_ws_push(&ws, e->detail);
                break;
            }
            default: { /* 0xFFFF: subtagged heap objects */
                switch (v & 7u) {
                    case DADO_SUB_PATH:
                        dado_str_mark_shared_ptr(dado_as_str(v), &log);
                        break;
                    case DADO_SUB_BYTES: {
                        DadoBytes* bv = dado_as_bytes(v);
                        if (!dado_rc_try_mark_shared(&bv->rc, &log)) break;
                        dado_bytes_buf_mark_shared_ptr(bv->buf, &log);
                        break;
                    }
                    case DADO_SUB_VARIANT: {
                        DadoVar* vd = dado_as_var(v);
                        if (!dado_rc_try_mark_shared(&vd->rc, &log)) {
                            if (check_shared_closures && fault_prio < 1 && dado_contains_closure_iter(v)) {
                                fault_prio = 1;
                            }
                            break;
                        }
                        dado_str_mark_shared_ptr(vd->tag, &log);
                        if (vd->has_payload != 0u) dado_ws_push(&ws, vd->payload);
                        break;
                    }
                    case DADO_SUB_OK: {
                        DadoBox* b = dado_as_ok(v);
                        if (!dado_rc_try_mark_shared(&b->rc, &log)) {
                            if (check_shared_closures && fault_prio < 1 && dado_contains_closure_iter(v)) {
                                fault_prio = 1;
                            }
                            break;
                        }
                        dado_ws_push(&ws, b->val);
                        break;
                    }
                    case DADO_SUB_BIGINT: {
                        DadoIntBox* ib = (DadoIntBox*)(uintptr_t)(v & DADO_PTR_MASK_ALIGNED);
                        (void)dado_rc_try_mark_shared(&ib->rc, &log);
                        break;
                    }
                    case DADO_SUB_CLOSURE: {
                        /* Always enforce ISO004 even if closure was previously marked shared */
                        DadoClosure* cl = dado_as_closure(v);
                        if (!allow_pure_closure) {
                            if (fault_prio < 1) fault_prio = 1;
                            if (!has_live_handles && !has_live_conts) break;
                        }
                        /* On rejection, still walk captures for ISO005/EFF003. Use
                         * the transactional bit as a visited set for aliased closures.
                         * A fault rolls back every new mark before returning. */
                        if (!dado_rc_try_mark_shared(&cl->rc, &log)) break;
                        marked_any_closure = true;
                        if (cl->env) {
                            for (uint32_t i = 0u; i < cl->env_len; i++) {
                                dado_ws_push(&ws, cl->env[i]);
                            }
                        }
                        break;
                    }
                    case DADO_SUB_HANDLE:
                        fault_prio = 3;
                        break;
                    case DADO_SUB_CONT:
                        if (fault_prio < 2) fault_prio = 2;
                        break;
                    default:
                        break;
                }
                break;
            }
        }
        if (fault_prio == 3) break;
        if (fault_prio == 2 && !has_live_handles) break;
        if (fault_prio == 1 && !has_live_handles && !has_live_conts) break;
    }

    DadoVal fault = DADO_VAL_NONE;
    if (fault_prio > 0) {
        dado_mark_log_rollback(&log);
        if (fault_prio == 3) {
            fault = dado_hard_err("ISO005", "opaque handle cannot cross thread boundary");
        } else if (fault_prio == 2) {
            fault = dado_hard_err("EFF003", "effect continuation cannot cross thread boundary");
        } else {
            fault = dado_hard_err("ISO004", "closure cannot cross isolation or thread boundary");
        }
    } else if (marked_any_closure) {
        dado_atomic_store_u32(&dado_rt_shared_closures_seen, 1u);
    }
    dado_mark_log_free(&log);
    dado_ws_free(&ws);
    return fault;
}

/* ----------------------------------------------------------------------------
 * 2. Cross-Platform Zero-Dependency Fork-Join Work Thread Pool
 * ---------------------------------------------------------------------------- */

enum {
    DADO_PAR_DEFAULT_MAX_THREADS = 16,
    DADO_PAR_HARD_MAX_THREADS    = 64,
    DADO_PAR_MAX_WORKERS         = DADO_PAR_HARD_MAX_THREADS - 1
};

typedef DadoVal (*DadoParFn)(void* env);

typedef struct DadoParTask {
    DadoParFn fn;
    void* env;
    bool fail_on_soft_err;
} DadoParTask;

typedef void (*DadoParBatchWorkerFn)(void* batch_ctx);

typedef struct DadoParPool {
    DadoMutex            lock;
    DadoCond             work_cv;
    DadoCond             done_cv;
    bool                 initialized;
    bool                 shutdown;
    int                  worker_count;
#ifdef _WIN32
    HANDLE               threads[DADO_PAR_MAX_WORKERS];
#else
    pthread_t            threads[DADO_PAR_MAX_WORKERS];
#endif
    uint64_t             generation;
    DadoParBatchWorkerFn active_fn;
    void*                active_ctx;
    uint32_t             active_base_depth;
    int                  active_workers_needed;
    int                  active_workers_claimed;
    int                  active_workers_done;
    bool                 batch_busy;
} DadoParPool;

static DadoParPool dado_par_pool = {
    DADO_MUTEX_INIT,
    DADO_COND_INIT,
    DADO_COND_INIT,
    false,
    false,
    0,
    { 0 },
    0ULL,
    NULL,
    NULL,
    0u,
    0,
    0,
    0,
    false
};

static int dado_par_detect_cores(void) {
#ifdef _WIN32
    SYSTEM_INFO si;
    GetSystemInfo(&si);
    int n = (int)si.dwNumberOfProcessors;
    return n > 0 ? n : 1;
#else
    long n = sysconf(_SC_NPROCESSORS_ONLN);
    return n > 0 ? (int)n : 1;
#endif
}

static uint32_t dado_par_cached_threads = 0u;

static int dado_par_effective_threads(void) {
    uint32_t cached = dado_atomic_load_u32_relaxed(&dado_par_cached_threads);
    if (DADO_LIKELY(cached != 0u)) return (int)cached;
    int res = 0;
    const char* env = getenv("DADO_THREADS");
    if (env && env[0]) {
        char* endp = NULL;
        long v = strtol(env, &endp, 10);
        if (endp && *endp == '\0' && v >= 1L) {
            if (v > (long)DADO_PAR_HARD_MAX_THREADS) v = (long)DADO_PAR_HARD_MAX_THREADS;
            res = (int)v;
        }
    }
    if (res <= 0) {
        int cores = dado_par_detect_cores();
        if (cores > DADO_PAR_DEFAULT_MAX_THREADS) cores = DADO_PAR_DEFAULT_MAX_THREADS;
        res = cores > 0 ? cores : 1;
    }
    dado_atomic_store_u32(&dado_par_cached_threads, (uint32_t)res);
    return res;
}

static void dado_par_worker_loop(void) {
    dado_rt_thread_init();
    dado_in_worker_thread = true;

    uint64_t seen_gen = 0ULL;
    dado_mutex_lock(&dado_par_pool.lock);
    for (;;) {
        while (!dado_par_pool.shutdown &&
               !(dado_par_pool.batch_busy &&
                 dado_par_pool.generation != seen_gen &&
                 dado_par_pool.active_workers_claimed < dado_par_pool.active_workers_needed)) {
            dado_cond_wait(&dado_par_pool.work_cv, &dado_par_pool.lock);
        }
        if (dado_par_pool.shutdown) {
            dado_mutex_unlock(&dado_par_pool.lock);
            break;
        }
        seen_gen = dado_par_pool.generation;
        DadoParBatchWorkerFn fn = dado_par_pool.active_fn;
        void* ctx = dado_par_pool.active_ctx;
        uint32_t base_depth = dado_par_pool.active_base_depth;
        dado_par_pool.active_workers_claimed++;
        dado_mutex_unlock(&dado_par_pool.lock);

        /* Fresh per-batch TLS guards for worker execution (retain TLS slab & fiber pools) */
        dado_rt_depth = base_depth;
        dado_rt_steps_rem = dado_rt_max_steps;
        dado_prop_err_active = false;
        dado_hof_depth = 0u;
        dado_utf8_slice_cache.str = NULL;

        fn(ctx);

        dado_utf8_slice_cache.str = NULL;
        dado_rt_depth = 0u;

        dado_mutex_lock(&dado_par_pool.lock);
        dado_par_pool.active_workers_done++;
        if (dado_par_pool.active_workers_done >= dado_par_pool.active_workers_claimed &&
            dado_par_pool.active_workers_claimed >= dado_par_pool.active_workers_needed) {
            dado_cond_signal(&dado_par_pool.done_cv);
        }
    }

    dado_in_worker_thread = false;
    dado_rt_thread_cleanup();
}

#ifdef _WIN32
static DWORD WINAPI dado_par_worker_entry(LPVOID arg) {
    (void)arg;
    dado_par_worker_loop();
    return 0;
}
#else
static void* dado_par_worker_entry(void* arg) {
    (void)arg;
    dado_par_worker_loop();
    return NULL;
}
#endif

static void dado_par_pool_ensure_locked(int eff_threads) {
    if (dado_par_pool.initialized) return;
    int want = eff_threads - 1;
    if (want < 0) want = 0;
    if (want > DADO_PAR_MAX_WORKERS) want = DADO_PAR_MAX_WORKERS;
    dado_par_pool.shutdown = false;
    int created = 0;
    for (int i = 0; i < want; i++) {
#ifdef _WIN32
        HANDLE th = CreateThread(NULL, 0, dado_par_worker_entry, NULL, 0, NULL);
        if (!th) break;
        dado_par_pool.threads[created++] = th;
#else
        pthread_attr_t attr;
        bool has_attr = (pthread_attr_init(&attr) == 0);
        if (has_attr) {
            (void)pthread_attr_setstacksize(&attr, (size_t)(8u * 1024u * 1024u));
        }
        pthread_t th;
        int rc = pthread_create(&th, has_attr ? &attr : NULL, dado_par_worker_entry, NULL);
        if (has_attr) (void)pthread_attr_destroy(&attr);
        if (rc != 0) break;
        dado_par_pool.threads[created++] = th;
#endif
    }
    dado_par_pool.worker_count = created;
    dado_par_pool.initialized = true;
}

static void dado_par_pool_shutdown(void) {
#ifdef _WIN32
    HANDLE to_join[DADO_PAR_MAX_WORKERS];
#else
    pthread_t to_join[DADO_PAR_MAX_WORKERS];
#endif
    int count = 0;

    dado_mutex_lock(&dado_par_pool.lock);
    if (!dado_par_pool.initialized) {
        dado_mutex_unlock(&dado_par_pool.lock);
        return;
    }
    dado_par_pool.shutdown = true;
    count = dado_par_pool.worker_count;
    for (int i = 0; i < count; i++) {
        to_join[i] = dado_par_pool.threads[i];
    }
    dado_par_pool.worker_count = 0;
    dado_par_pool.initialized = false;
    dado_par_pool.batch_busy = false;
    dado_par_pool.active_fn = NULL;
    dado_par_pool.active_ctx = NULL;
    dado_par_pool.active_base_depth = 0u;
    dado_par_pool.active_workers_needed = 0;
    dado_par_pool.active_workers_claimed = 0;
    dado_par_pool.active_workers_done = 0;
    dado_cond_broadcast(&dado_par_pool.work_cv);
    dado_mutex_unlock(&dado_par_pool.lock);

    for (int i = 0; i < count; i++) {
#ifdef _WIN32
        (void)WaitForSingleObject(to_join[i], INFINITE);
        (void)CloseHandle(to_join[i]);
#else
        (void)pthread_join(to_join[i], NULL);
#endif
    }
}

/* Fork-join structured dispatch: main thread actively participates alongside up to
 * (desired_parallelism - 1) worker threads. Nested calls run inline sequentially. */
static void dado_par_dispatch(DadoParBatchWorkerFn worker_fn, void* batch_ctx, int desired_parallelism) {
    if (desired_parallelism <= 1 || dado_in_worker_thread) {
        worker_fn(batch_ctx);
        return;
    }
    int eff = dado_par_effective_threads();
    if (eff <= 1) {
        worker_fn(batch_ctx);
        return;
    }

    dado_mutex_lock(&dado_par_pool.lock);
    dado_par_pool_ensure_locked(eff);
    if (dado_par_pool.worker_count <= 0 || dado_par_pool.batch_busy) {
        dado_mutex_unlock(&dado_par_pool.lock);
        worker_fn(batch_ctx);
        return;
    }
    int helpers = desired_parallelism - 1;
    if (helpers > dado_par_pool.worker_count) helpers = dado_par_pool.worker_count;
    if (helpers > eff - 1) helpers = eff - 1;
    if (helpers <= 0) {
        dado_mutex_unlock(&dado_par_pool.lock);
        worker_fn(batch_ctx);
        return;
    }

    dado_par_pool.batch_busy = true;
    dado_par_pool.active_fn = worker_fn;
    dado_par_pool.active_ctx = batch_ctx;
    dado_par_pool.active_base_depth = dado_rt_depth;
    dado_par_pool.active_workers_needed = helpers;
    dado_par_pool.active_workers_claimed = 0;
    dado_par_pool.active_workers_done = 0;
    dado_par_pool.generation++;
    if (helpers == 1) dado_cond_signal(&dado_par_pool.work_cv);
    else dado_cond_broadcast(&dado_par_pool.work_cv);
    dado_mutex_unlock(&dado_par_pool.lock);

    /* Calling thread also executes tasks (guarding against nested parallel deadlock) */
    dado_utf8_slice_cache.str = NULL;
    dado_in_worker_thread = true;
    worker_fn(batch_ctx);
    dado_in_worker_thread = false;

    /* Join all claimed worker helpers before stack-allocated batch_ctx goes out of scope */
    dado_mutex_lock(&dado_par_pool.lock);
    dado_par_pool.active_workers_needed = dado_par_pool.active_workers_claimed;
    while (dado_par_pool.active_workers_done < dado_par_pool.active_workers_claimed) {
        dado_cond_wait(&dado_par_pool.done_cv, &dado_par_pool.lock);
    }
    dado_par_pool.active_fn = NULL;
    dado_par_pool.active_ctx = NULL;
    dado_par_pool.active_base_depth = 0u;
    dado_par_pool.batch_busy = false;
    dado_mutex_unlock(&dado_par_pool.lock);
    dado_utf8_slice_cache.str = NULL;
}

static inline void dado_atomic_min_u32(uint32_t* target, uint32_t candidate) {
    uint32_t cur = dado_atomic_load_u32_relaxed(target);
    while (candidate < cur) {
        if (dado_atomic_cas_u32(target, &cur, candidate)) return;
    }
}

/* ----------------------------------------------------------------------------
 * 3. Structured Task Batch: `dado_par_run(n, tasks, out_results)`
 * ---------------------------------------------------------------------------- */

typedef struct DadoParRunCtx {
    uint32_t           n;
    const DadoParTask* tasks;
    DadoVal*           out_results;
    uint32_t           next_idx;
    uint32_t           min_err_idx;
} DadoParRunCtx;

static void dado_par_run_worker(void* raw_ctx) {
    DadoParRunCtx* ctx = (DadoParRunCtx*)raw_ctx;
    uint32_t n = ctx->n;
    for (;;) {
        if (dado_atomic_load_u32_relaxed(&ctx->min_err_idx) < n) break;
        uint32_t idx = dado_atomic_fetch_add_u32(&ctx->next_idx, 1u);
        if (idx >= n) break;
        if (idx >= dado_atomic_load_u32_relaxed(&ctx->min_err_idx)) break;

        DadoVal r = ctx->tasks[idx].fn(ctx->tasks[idx].env);
        ctx->out_results[idx] = r;
        if (dado_is_hard_err(r) || (ctx->tasks[idx].fail_on_soft_err && dado_is_err(r))) {
            dado_atomic_min_u32(&ctx->min_err_idx, idx);
        }
    }
}

/* Runs `tasks[0..n-1]` in parallel and stores results in `out_results[0..n-1]`.
 * Returns DADO_VAL_NONE if no task produced an early-abort error.
 * If any task produces a hard fault or (when `fail_on_soft_err` is true) a soft
 * error, cancels unstarted tasks beyond it, releases all other results (setting
 * out_results[0..n-1] = DADO_VAL_NONE), and returns the deterministic
 * minimum-index error. */
static DadoVal dado_par_run(int n, const DadoParTask* tasks, DadoVal* out_results) {
    if (n <= 0) return DADO_VAL_NONE;
    for (int i = 0; i < n; i++) {
        out_results[i] = DADO_VAL_NONE;
    }

    if (n == 1 || dado_in_worker_thread || dado_par_effective_threads() <= 1) {
        for (int i = 0; i < n; i++) {
            DadoVal r = tasks[i].fn(tasks[i].env);
            if (dado_is_hard_err(r) || (tasks[i].fail_on_soft_err && dado_is_err(r))) {
                for (int j = 0; j < i; j++) {
                    dado_release(out_results[j]);
                    out_results[j] = DADO_VAL_NONE;
                }
                return r;
            }
            out_results[i] = r;
        }
        return DADO_VAL_NONE;
    }

    DadoParRunCtx ctx;
    ctx.n = (uint32_t)n;
    ctx.tasks = tasks;
    ctx.out_results = out_results;
    ctx.next_idx = 0u;
    ctx.min_err_idx = (uint32_t)n;

    dado_par_dispatch(dado_par_run_worker, &ctx, n);

    uint32_t err_idx = dado_atomic_load_u32(&ctx.min_err_idx);
    if (err_idx < (uint32_t)n) {
        DadoVal first_err = out_results[err_idx];
        if (dado_is_hard_err(first_err) || (tasks[err_idx].fail_on_soft_err && dado_is_err(first_err))) {
            out_results[err_idx] = DADO_VAL_NONE;
            for (int i = 0; i < n; i++) {
                dado_release(out_results[i]);
                out_results[i] = DADO_VAL_NONE;
            }
            return first_err;
        }
    }
    return DADO_VAL_NONE;
}

/* ----------------------------------------------------------------------------
 * 4. Data-Parallel Builtin: `dado_bi_par_map(items, fn_val)`
 * ---------------------------------------------------------------------------- */

typedef struct DadoParMapCtx {
    const DadoVal*     in_items;
    DadoVal*           out_items;
    const DadoClosure* closure;
    uint32_t           len;
    uint32_t           chunk_sz;
    uint32_t           num_chunks;
    uint32_t           next_chunk;
    uint32_t           min_err_idx;
    uint32_t           saw_ok;
    uint32_t           saw_rc;
} DadoParMapCtx;

static void dado_par_map_worker(void* raw_ctx) {
    DadoParMapCtx* ctx = (DadoParMapCtx*)raw_ctx;
    uint32_t len = ctx->len;
    uint32_t num_chunks = ctx->num_chunks;
    uint32_t chunk_sz = ctx->chunk_sz;
    const DadoClosure* c = ctx->closure;

    for (;;) {
        uint32_t cur_err = dado_atomic_load_u32_relaxed(&ctx->min_err_idx);
        uint32_t ch = dado_atomic_fetch_add_u32(&ctx->next_chunk, 1u);
        if (ch >= num_chunks) break;
        uint32_t start = ch * chunk_sz;
        if (start >= cur_err) break;
        uint32_t end = start + chunk_sz;
        if (end > len) end = len;

        bool local_saw_ok = false;
        bool local_saw_rc = false;
        for (uint32_t i = start; i < end; i++) {
            if (i >= dado_atomic_load_u32_relaxed(&ctx->min_err_idx)) break;
            DadoVal r = dado_hof_call_ref(c, 1, &ctx->in_items[i]);
            if (dado_is_err(r)) {
                local_saw_rc = true;
                ctx->out_items[i] = r;
                dado_atomic_min_u32(&ctx->min_err_idx, i);
                break;
            }
            if (dado_is_ok(r)) {
                local_saw_ok = true;
                r = dado_unwrap_ok(r);
            }
            if (r >= DADO_RC_MIN) local_saw_rc = true;
            ctx->out_items[i] = r;
        }
        if (local_saw_ok) {
            dado_atomic_store_u32(&ctx->saw_ok, 1u);
        }
        if (local_saw_rc) {
            dado_atomic_store_u32(&ctx->saw_rc, 1u);
        }
    }
}

static DadoVal dado_bi_par_map(DadoVal xs, DadoVal cl) {
    if (dado_is_err(xs)) { dado_release(cl); return xs; }
    if (dado_is_err(cl)) { dado_release(xs); return cl; }
    if (!dado_is_list(xs) || !dado_is_closure(cl)) {
        dado_release(xs);
        dado_release(cl);
        return dado_hard_err("TYP005", "par_map expects list and closure");
    }

    /* Always enforce thread-isolation invariants (ISO004/ISO005/EFF003) before
     * checking serial fast-path thresholds so DADO_THREADS=1 is 100% consistent. */
    DadoVal m_err = dado_mark_shared(xs, false);
    if (!dado_is_none(m_err)) {
        dado_release(xs);
        dado_release(cl);
        return m_err;
    }
    m_err = dado_mark_shared(cl, true);
    if (!dado_is_none(m_err)) {
        dado_release(xs);
        dado_release(cl);
        return m_err;
    }

    const DadoList* l = dado_as_list(xs);
    const DadoClosure* c = dado_as_closure(cl);
    int eff = dado_par_effective_threads();

    /* Isolate par_map callbacks from any outer effect handlers on the calling thread
     * so single-threaded, len<4, multi-core, and interpreter all deterministically
     * raise EFF001 on outer effects (while inner handle blocks still work). */
    DadoEffActiveNode* saved_eff_top = dado_eff_handler_top;
    dado_eff_handler_top = NULL;

    if (l->len < 4u || eff <= 1 || dado_in_worker_thread) {
        DadoVal serial_res = dado_bi_map(xs, cl);
        dado_eff_handler_top = saved_eff_top;
        return serial_res;
    }

    uint32_t len = l->len;
    DadoVal out = dado_val_list(len);
    DadoList* ol = dado_as_list(out);
    for (uint32_t i = 0u; i < len; i++) {
        ol->items[i] = DADO_VAL_NONE;
    }
    ol->len = len;

    uint32_t target_chunks = (uint32_t)eff * 4u;
    uint32_t chunk_sz = (len <= target_chunks) ? 1u : ((len + target_chunks - 1u) / target_chunks);
    uint32_t num_chunks = (len + chunk_sz - 1u) / chunk_sz;

    DadoParMapCtx ctx;
    ctx.in_items = l->items;
    ctx.out_items = ol->items;
    ctx.closure = c;
    ctx.len = len;
    ctx.chunk_sz = chunk_sz;
    ctx.num_chunks = num_chunks;
    ctx.next_chunk = 0u;
    ctx.min_err_idx = len;
    ctx.saw_ok = 0u;
    ctx.saw_rc = 0u;

    dado_par_dispatch(dado_par_map_worker, &ctx, (int)num_chunks);
    dado_eff_handler_top = saved_eff_top;

    if (dado_atomic_load_u32(&ctx.saw_rc) != 0u) {
        ol->all_non_rc = 0u;
    }

    uint32_t err_idx = dado_atomic_load_u32(&ctx.min_err_idx);
    if (err_idx < len) {
        DadoVal first_err = ol->items[err_idx];
        ol->items[err_idx] = DADO_VAL_NONE;
        dado_release(out);
        dado_release(xs);
        dado_release(cl);
        return first_err;
    }

    bool fallible = (c->has_try != 0u) || (dado_atomic_load_u32(&ctx.saw_ok) != 0u);
    dado_release(xs);
    dado_release(cl);
    return fallible ? dado_val_ok(out) : out;
}

#endif /* DADO_RT_H */
