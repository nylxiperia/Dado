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
    size_t leaked_allocs = dado_atomic_load_sz(&dado_debug_live_allocs);
    if (leaked_allocs != 0) {
        fprintf(stderr, "DADO_RT_LEAK: %zu live allocations\n", leaked_allocs);
        return 99;
    }
#endif
    return exit_code;
}

#ifdef DADO_CLI_RAW_MAIN
static DadoVal dado_cli_raw_collect_exe_path(int argc, char** argv) {
    const char* fallback = (argc > 0 && argv && argv[0]) ? argv[0] : "";
#ifdef _WIN32
    DWORD cap = 512u;
    wchar_t* wbuf = NULL;
    for (;;) {
        wbuf = (wchar_t*)dado_malloc((size_t)cap * sizeof(wchar_t));
        DWORD got = GetModuleFileNameW(NULL, wbuf, cap);
        if (got == 0u) {
            dado_free(wbuf);
            return dado_val_str(fallback);
        }
        if (got < cap - 1u) {
            wbuf[got] = L'\0';
            break;
        }
        dado_free(wbuf);
        if (cap >= 32768u) {
            return dado_val_str(fallback);
        }
        cap *= 2u;
    }
    char* u8 = dado_wide_to_utf8(wbuf);
    dado_free(wbuf);
    if (!u8) return dado_val_str(fallback);
    const char* p = u8;
    DadoVal out = DADO_VAL_NONE;
    if (strncmp(p, "\\\\?\\UNC\\", 8) == 0) {
        DadoBuf b;
        dado_buf_init(&b);
        dado_buf_push_mem(&b, "\\\\", 2);
        dado_buf_push_cstr(&b, p + 8);
        out = dado_val_str_len(b.data ? b.data : "", b.len);
        dado_buf_free(&b);
    } else if (strncmp(p, "\\\\?\\", 4) == 0) {
        out = dado_val_str(p + 4);
    } else {
        out = dado_val_str(p);
    }
    dado_free(u8);
    return out;
#elif defined(__linux__)
    size_t cap = 512u;
    for (;;) {
        char* buf = (char*)dado_malloc(cap);
        ssize_t n = readlink("/proc/self/exe", buf, cap - 1u);
        if (n < 0) {
            dado_free(buf);
            return dado_val_str(fallback);
        }
        if ((size_t)n < cap - 1u) {
            buf[n] = '\0';
            DadoVal out = dado_val_str_len(buf, (size_t)n);
            dado_free(buf);
            return out;
        }
        dado_free(buf);
        if (cap >= 65536u) return dado_val_str(fallback);
        cap *= 2u;
    }
#elif defined(__APPLE__)
    uint32_t sz = 1024u;
    char* buf = (char*)dado_malloc((size_t)sz);
    if (_NSGetExecutablePath(buf, &sz) == -1) {
        dado_free(buf);
        buf = (char*)dado_malloc((size_t)sz + 1u);
        if (_NSGetExecutablePath(buf, &sz) != 0) {
            dado_free(buf);
            return dado_val_str(fallback);
        }
    }
    DadoVal out = dado_val_str(buf);
    dado_free(buf);
    return out;
#else
    return dado_val_str(fallback);
#endif
}

static DadoVal dado_cli_raw_collect_argv(int argc, char** argv) {
#ifdef _WIN32
    typedef LPWSTR* (WINAPI *DadoCmdToArgvWFn)(LPCWSTR, int*);
    HMODULE h_shell = LoadLibraryW(L"shell32.dll");
    if (h_shell) {
        FARPROC proc = GetProcAddress(h_shell, "CommandLineToArgvW");
        if (proc) {
            DadoCmdToArgvWFn cmd_to_argv = NULL;
            memcpy(&cmd_to_argv, &proc, sizeof(cmd_to_argv));
            int wargc = 0;
            LPWSTR* wargv = cmd_to_argv(GetCommandLineW(), &wargc);
            if (wargv) {
                DadoVal list = dado_val_list(wargc > 1 ? (uint32_t)(wargc - 1) : 0u);
                DadoList* dl = dado_as_list(list);
                for (int i = 1; i < wargc; i++) {
                    char* u8 = dado_wide_to_utf8(wargv[i]);
                    dado_list_push_raw(dl, dado_val_str(u8 ? u8 : ""));
                    dado_free(u8);
                }
                LocalFree(wargv);
                FreeLibrary(h_shell);
                return list;
            }
        }
        FreeLibrary(h_shell);
    }
#endif
    DadoVal list = dado_val_list(argc > 1 ? (uint32_t)(argc - 1) : 0u);
    DadoList* dl = dado_as_list(list);
    for (int i = 1; i < argc; i++) {
        dado_list_push_raw(dl, dado_val_str((argv && argv[i]) ? argv[i] : ""));
    }
    return list;
}

static int dado_cli_raw_main(int argc, char** argv, DadoEntryFn entry_fn) {
    dado_rt_init();
#ifdef _WIN32
    (void)_setmode(_fileno(stdin), _O_BINARY);
    (void)_setmode(_fileno(stdout), _O_BINARY);
    (void)_setmode(_fileno(stderr), _O_BINARY);
#endif
    DadoVal argv_list = dado_cli_raw_collect_argv(argc, argv);
    DadoVal exe_val = dado_cli_raw_collect_exe_path(argc, argv);
    DadoVal in_rec = dado_val_rec_cap(2u);
    DadoRec* ir = dado_as_rec(in_rec);
    dado_rec_push_new(ir, dado_str_new("argv"), argv_list);
    dado_rec_push_new(ir, dado_str_new("exe_path"), exe_val);

    DadoVal res = entry_fn(in_rec);
    int exit_code = 0;
    if (dado_is_err(res)) {
        exit_code = 1;
        const DadoErr* e = dado_as_err(res);
        DadoBuf out;
        dado_buf_init(&out);
        dado_buf_push_cstr(&out, "{\"ok\":false,\"code\":");
        dado_json_write_str(&out, (e && e->code) ? e->code->data : "VM001",
                            (e && e->code) ? (size_t)e->code->len : 5u);
        dado_buf_push_cstr(&out, ",\"msg\":");
        dado_json_write_str(&out, (e && e->msg) ? e->msg->data : "",
                            (e && e->msg) ? (size_t)e->msg->len : 0u);
        if (e && !dado_is_none(e->detail)) {
            dado_buf_push_cstr(&out, ",\"detail\":");
            dado_json_write_val(&out, &e->detail, false, 0);
        }
        dado_buf_push_mem(&out, "}\n", 2);
        fwrite(out.data, 1, out.len, stdout);
        fflush(stdout);
        dado_buf_free(&out);
        dado_release(res);
    } else {
        DadoVal val = dado_unwrap_ok(res);
        res = DADO_VAL_NONE;
        if (dado_is_rec(val)) {
            const DadoRec* rr = dado_as_rec(val);
            const DadoVal* v_out = dado_rec_get_cstr(rr, "stdout");
            if (v_out && dado_is_strlike_v(*v_out)) {
                const DadoStr* s = dado_as_str(*v_out);
                if (s->len > 0u) {
                    fwrite(s->data, 1, (size_t)s->len, stdout);
                    fflush(stdout);
                }
            }
            const DadoVal* v_err = dado_rec_get_cstr(rr, "stderr");
            if (v_err && dado_is_strlike_v(*v_err)) {
                const DadoStr* s = dado_as_str(*v_err);
                if (s->len > 0u) {
                    fwrite(s->data, 1, (size_t)s->len, stderr);
                    fflush(stderr);
                }
            }
            const DadoVal* v_code = dado_rec_get_cstr(rr, "exit_code");
            if (v_code && dado_is_int(*v_code)) {
                exit_code = (int)dado_as_int(*v_code);
            }
        }
        dado_release(val);
    }
    dado_rt_shutdown_pools();
#ifdef DADO_RT_DEBUG_ALLOC
    size_t leaked_allocs = dado_atomic_load_sz(&dado_debug_live_allocs);
    if (leaked_allocs != 0) {
        fprintf(stderr, "DADO_RT_LEAK: %zu live allocations\n", leaked_allocs);
        return 99;
    }
#endif
    return exit_code;
}
#endif /* DADO_CLI_RAW_MAIN */

/* ============================================================================
 * SECTION 9: Exported C99 FFI Bridge ABI (`dado_extern.h` implementation)
 * ============================================================================
 * Exported when DADO_ENABLE_EXTERN is defined (programs using `@extern`).
 * Signatures match `runtime_c/dado_extern.h` 1:1.
 * ============================================================================ */

#ifdef DADO_ENABLE_EXTERN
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
bool           dado_ext_is_err(DadoVal v);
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
bool dado_ext_is_err(DadoVal v)   { return dado_is_err(v); }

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
#endif /* DADO_ENABLE_EXTERN */
