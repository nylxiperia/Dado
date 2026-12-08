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

