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
    dado_hof_depth++;
    DadoVal r = dado_closure_call_ref(cl, argc, argv);
    dado_prop_err_active = false;
    dado_hof_depth--;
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
        if (rl->len > 0u) {
            if (ol->len > UINT32_MAX - rl->len) dado_oom_abort();
            dado_list_grow(ol, ol->len + rl->len);
            ol->all_non_rc &= rl->all_non_rc;
            if (rl->all_non_rc) {
                memcpy(&ol->items[ol->len], rl->items, (size_t)rl->len * sizeof(DadoVal));
                ol->len += rl->len;
            } else {
                for (uint32_t j = 0; j < rl->len; j++) {
                    ol->items[ol->len++] = dado_retain(rl->items[j]);
                }
            }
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
        pairs[i].item = l->all_non_rc ? l->items[i] : dado_retain(l->items[i]);
    }
    dado_stable_sort_pairs(pairs, l->len, desc);
    DadoVal out = dado_val_list(l->len);
    DadoList* ol = dado_as_list(out);
    ol->all_non_rc = l->all_non_rc;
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
    ol->all_non_rc = l->all_non_rc;
    if (count > 0u) {
        if (l->all_non_rc) {
            memcpy(ol->items, l->items, (size_t)count * sizeof(DadoVal));
        } else {
            for (uint32_t i = 0; i < count; i++) ol->items[i] = dado_retain(l->items[i]);
        }
    }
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
    ol->all_non_rc = l->all_non_rc;
    if (count > 0u) {
        if (l->all_non_rc) {
            memcpy(ol->items, &l->items[start], (size_t)count * sizeof(DadoVal));
        } else {
            for (uint32_t i = 0; i < count; i++) ol->items[i] = dado_retain(l->items[start + i]);
        }
    }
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
    if (dado_rc_is_unique(&l->rc)) {
        for (uint32_t i = 0; i < l->len / 2u; i++) {
            DadoVal tmp = l->items[i];
            l->items[i] = l->items[l->len - 1u - i];
            l->items[l->len - 1u - i] = tmp;
        }
        return xs;
    }
    DadoVal out = dado_val_list(l->len);
    DadoList* ol = dado_as_list(out);
    ol->all_non_rc = l->all_non_rc;
    if (l->all_non_rc) {
        for (uint32_t i = 0; i < l->len; i++) {
            ol->items[i] = l->items[l->len - 1u - i];
        }
    } else {
        for (uint32_t i = 0; i < l->len; i++) {
            ol->items[i] = dado_retain(l->items[l->len - 1u - i]);
        }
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
            DadoVal kv = dado_val_from_str(dado_str_retain(sorted[i]->key));
            if (kv >= DADO_RC_MIN) ol->all_non_rc = 0u;
            ol->items[i] = kv;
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
            DadoVal vv = dado_retain(sorted[i]->val);
            if (vv >= DADO_RC_MIN) ol->all_non_rc = 0u;
            ol->items[i] = vv;
        }
        if (sorted != stack_ptrs) dado_free(sorted);
    }
    ol->len = r->len;
    dado_release(rec);
    return out;
}

static DadoStr dado_str_kw_key = {
    UINT32_MAX, 3u, 0u, 0x6815C86Cu, 1u, "key"
};
static DadoStr dado_str_kw_value = {
    UINT32_MAX, 5u, 0u, 0x425ED3CAu, 1u, "value"
};

static DadoVal dado_bi_entries(DadoVal rec) {
    if (dado_is_err(rec)) return rec;
    if (!dado_is_rec(rec)) { dado_release(rec); return dado_hard_err("TYP005", "entries expects record"); }
    const DadoRec* r = dado_as_rec(rec);
    DadoVal out = dado_val_list(r->len);
    DadoList* ol = dado_as_list(out);
    if (r->len > 0) {
        ol->all_non_rc = 0u;
        const DadoRecEntry* stack_ptrs[32];
        const DadoRecEntry** sorted = (r->len <= 32u)
            ? stack_ptrs
            : (const DadoRecEntry**)dado_malloc(dado_checked_mul_sz((size_t)r->len, sizeof(const DadoRecEntry*)));
        dado_rec_sorted_entries(r, sorted);
        for (uint32_t i = 0; i < r->len; i++) {
            DadoVal row = dado_val_rec_cap(2u);
            DadoRec* rr = dado_as_rec(row);
            dado_rec_push_new(rr, &dado_str_kw_key, dado_val_from_str(dado_str_retain(sorted[i]->key)));
            dado_rec_push_new(rr, &dado_str_kw_value, dado_retain(sorted[i]->val));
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
    if (DADO_LIKELY(a >= DADO_SINT_MIN && (b - 1) <= DADO_SINT_MAX)) {
        for (uint32_t i = 0; i < (uint32_t)diff; i++) ol->items[i] = dado_sint(a + (int64_t)i);
    } else {
        for (uint32_t i = 0; i < (uint32_t)diff; i++) {
            DadoVal iv = dado_int(a + (int64_t)i);
            if (iv >= DADO_RC_MIN) ol->all_non_rc = 0u;
            ol->items[i] = iv;
        }
    }
    ol->len = (uint32_t)diff;
    return out;
}

static DadoVal dado_bi_sort(DadoVal xs) {
    if (dado_is_err(xs)) return xs;
    if (!dado_is_list(xs)) { dado_release(xs); return dado_hard_err("TYP005", "sort expects list"); }
    const DadoList* l = dado_as_list(xs);
    if (l->len == 0) { dado_release(xs); return dado_val_list(0); }
    DadoSortPair* pairs = (DadoSortPair*)dado_malloc(dado_checked_mul_sz((size_t)l->len, sizeof(DadoSortPair)));
    if (l->all_non_rc) {
        for (uint32_t i = 0; i < l->len; i++) {
            pairs[i].key = l->items[i];
            pairs[i].item = l->items[i];
        }
    } else {
        for (uint32_t i = 0; i < l->len; i++) {
            pairs[i].key = dado_retain(l->items[i]);
            pairs[i].item = pairs[i].key;
        }
    }
    dado_stable_sort_pairs(pairs, l->len, false);
    DadoVal out = dado_val_list(l->len);
    DadoList* ol = dado_as_list(out);
    ol->all_non_rc = l->all_non_rc;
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
    if (n > 0u) ol->all_non_rc = 0u;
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
    if (n > 0u) ol->all_non_rc = 0u;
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

