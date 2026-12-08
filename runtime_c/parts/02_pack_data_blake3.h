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

