/* ============================================================================
 * SECTION 6: txt Pack (All 19 Canonical Ops + Self-Contained C99 Regex Engine)
 * ============================================================================ */

static const char* dado_memmem(const char* hay, size_t hlen, const char* needle, size_t nlen) {
    if (nlen == 0) return hay;
    if (nlen > hlen) return NULL;
    unsigned char first = (unsigned char)needle[0];
    if (nlen == 1) {
        return (const char*)memchr(hay, (int)first, hlen);
    }
    const char* p = hay;
    size_t rem = hlen - nlen + 1;
    while (rem > 0) {
        const char* hit = (const char*)memchr(p, (int)first, rem);
        if (!hit) return NULL;
        if (memcmp(hit + 1, needle + 1, nlen - 1) == 0) {
            return hit;
        }
        size_t adv = (size_t)(hit - p) + 1;
        p += adv;
        rem -= adv;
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
    if (ss->len == 1u) {
        int needle_c = (unsigned char)ss->data[0];
        const char* p = ts->data;
        const char* end = ts->data + ts->len;
        while (p < end) {
            const char* hit = (const char*)memchr(p, needle_c, (size_t)(end - p));
            if (!hit) break;
            cnt++;
            p = hit + 1;
        }
    } else if (ss->len > 0u && ss->len <= ts->len) {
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
    uint8_t out_ascii = (ts->is_ascii == 1u && tos->is_ascii == 1u) ? 1u : 2u;
    if (fs->len > 0u) {
        const char* first_hit = (fs->len == 1u)
            ? (const char*)memchr(ts->data, (unsigned char)fs->data[0], ts->len)
            : dado_memmem(ts->data, ts->len, fs->data, fs->len);
        if (!first_hit) {
            dado_release(from); dado_release(to);
            return dado_is_str(text) ? text : dado_val_as_str_tag(text);
        }
        DadoBuf b;
        dado_buf_init(&b);
        dado_buf_reserve(&b, ts->len);
        size_t pos = 0;
        const char* hit = first_hit;
        for (;;) {
            size_t hidx = (size_t)(hit - ts->data);
            if (hidx > pos) dado_buf_push_mem(&b, ts->data + pos, hidx - pos);
            if (tos->len > 0u) dado_buf_push_mem(&b, tos->data, tos->len);
            pos = hidx + fs->len;
            if (pos >= ts->len) break;
            hit = (fs->len == 1u)
                ? (const char*)memchr(ts->data + pos, (unsigned char)fs->data[0], ts->len - pos)
                : dado_memmem(ts->data + pos, ts->len - pos, fs->data, fs->len);
            if (!hit) {
                dado_buf_push_mem(&b, ts->data + pos, ts->len - pos);
                break;
            }
        }
        dado_release(text); dado_release(from); dado_release(to);
        DadoStr* ds = dado_str_from_buf(&b);
        if (out_ascii == 1u && ds->rc == 1u) ds->is_ascii = 1u;
        return dado_val_from_str(ds);
    }
    DadoBuf b;
    dado_buf_init(&b);
    /* Matches Rust str::replace("", to): insert `to` before each char and at end */
    dado_buf_push_mem(&b, tos->data, tos->len);
    size_t pos = 0;
    while (pos < ts->len) {
        size_t start = pos;
        (void)dado_utf8_decode_one(ts->data, ts->len, &pos);
        dado_buf_push_mem(&b, ts->data + start, pos - start);
        dado_buf_push_mem(&b, tos->data, tos->len);
    }
    dado_release(text); dado_release(from); dado_release(to);
    DadoStr* ds = dado_str_from_buf(&b);
    if (out_ascii == 1u && ds->rc == 1u) ds->is_ascii = 1u;
    return dado_val_from_str(ds);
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
    if (ss->len == 0u) {
        /* Matches Rust str::split(""): ["", c1, c2, ..., ""] */
        if (dado_str_is_ascii(ts)) {
            if (ts->len > UINT32_MAX - 2u) dado_oom_abort();
            uint32_t out_n = ts->len + 2u;
            DadoVal out = dado_val_list(out_n);
            DadoList* ol = dado_as_list(out);
            ol->items[0] = dado_val_str_static(dado_str_empty());
            for (uint32_t i = 0u; i < ts->len; i++) {
                ol->items[i + 1u] = dado_val_str_static(&dado_str_ascii_table[(uint8_t)ts->data[i]]);
            }
            ol->items[ts->len + 1u] = dado_val_str_static(dado_str_empty());
            ol->len = out_n;
            dado_release(text); dado_release(sep);
            return out;
        }
        size_t char_cnt = (size_t)dado_utf8_char_count(ts);
        if (char_cnt > (size_t)(UINT32_MAX - 2u)) dado_oom_abort();
        DadoVal out = dado_val_list((uint32_t)char_cnt + 2u);
        DadoList* ol = dado_as_list(out);
        dado_list_push_raw(ol, dado_val_str_static(dado_str_empty()));
        size_t pos = 0;
        while (pos < ts->len) {
            size_t st = pos;
            (void)dado_utf8_decode_one(ts->data, ts->len, &pos);
            dado_list_push_raw(ol, dado_val_str_len(ts->data + st, pos - st));
        }
        dado_list_push_raw(ol, dado_val_str_static(dado_str_empty()));
        dado_release(text); dado_release(sep);
        return out;
    }
    const char* first_hit = (ss->len == 1u)
        ? (const char*)memchr(ts->data, (unsigned char)ss->data[0], ts->len)
        : dado_memmem(ts->data, ts->len, ss->data, ss->len);
    if (!first_hit) {
        DadoVal out = dado_val_list(1u);
        DadoList* ol = dado_as_list(out);
        dado_list_push_raw(ol, dado_is_str(text) ? text : dado_val_as_str_tag(text));
        dado_release(sep);
        return out;
    }
    uint8_t ascii_hint = (ts->is_ascii == 1u) ? 1u : 2u;
    DadoVal out = dado_val_list(4u);
    DadoList* ol = dado_as_list(out);
    size_t pos = 0;
    const char* hit = first_hit;
    for (;;) {
        size_t hidx = (size_t)(hit - ts->data);
        dado_list_push_raw(ol, dado_val_str_len_ex(ts->data + pos, hidx - pos, ascii_hint));
        pos = hidx + ss->len;
        hit = (ss->len == 1u)
            ? (const char*)memchr(ts->data + pos, (unsigned char)ss->data[0], ts->len - pos)
            : dado_memmem(ts->data + pos, ts->len - pos, ss->data, ss->len);
        if (!hit) {
            dado_list_push_raw(ol, dado_val_str_len_ex(ts->data + pos, ts->len - pos, ascii_hint));
            break;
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
    if (l->len == 0u) {
        dado_release(items); dado_release(sep);
        return dado_val_str_static(dado_str_empty());
    }
    if (l->len == 1u && dado_is_str(l->items[0])) {
        DadoVal single = dado_retain(l->items[0]);
        dado_release(items); dado_release(sep);
        return single;
    }
    size_t total = 0;
    if (l->len > 1u && ss->len > 0u) {
        total = dado_checked_mul_sz((size_t)(l->len - 1u), (size_t)ss->len);
    }
    bool all_strlike = true;
    bool all_ascii = (ss->len == 0u || ss->is_ascii == 1u);
    for (uint32_t i = 0; i < l->len; i++) {
        const DadoVal* el = &l->items[i];
        if (dado_val_is_strlike(el)) {
            const DadoStr* es = dado_as_str(*el);
            total = dado_checked_add_sz(total, (size_t)es->len);
            if (es->is_ascii != 1u) all_ascii = false;
        } else {
            all_strlike = false;
            all_ascii = false;
        }
    }
    if (all_strlike) {
        if (total == 0u) {
            dado_release(items); dado_release(sep);
            return dado_val_str_static(dado_str_empty());
        }
        if (total == 1u) {
            unsigned char ch = 0u;
            bool found_ch = false;
            for (uint32_t i = 0; i < l->len; i++) {
                const DadoStr* es = dado_as_str(l->items[i]);
                if (es->len > 0u) { ch = (unsigned char)es->data[0]; found_ch = true; break; }
            }
            if (!found_ch && ss->len > 0u) ch = (unsigned char)ss->data[0];
            if (ch < 128u) {
                dado_release(items); dado_release(sep);
                return dado_val_str_static(&dado_str_ascii_table[ch]);
            }
        }
        DadoStr* ds = dado_str_alloc_uninit(total, all_ascii ? 1u : 2u);
        char* dst = (char*)(ds + 1);
        size_t off = 0u;
        for (uint32_t i = 0; i < l->len; i++) {
            if (i > 0u && ss->len > 0u) {
                memcpy(dst + off, ss->data, ss->len);
                off += ss->len;
            }
            const DadoStr* es = dado_as_str(l->items[i]);
            if (es->len > 0u) {
                memcpy(dst + off, es->data, es->len);
                off += es->len;
            }
        }
        dado_release(items); dado_release(sep);
        return DADO_TAG_HSTR | (uint64_t)(uintptr_t)ds;
    }
    DadoBuf b;
    dado_buf_init(&b);
    if (total > 0u) dado_buf_reserve(&b, total);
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
    bool asc = dado_str_is_ascii(s);
    if (asc) {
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
    if (a == 0u && z == s->len) {
        return dado_is_str(text) ? text : dado_val_as_str_tag(text);
    }
    DadoVal out = dado_val_str_len_ex(s->data + a, z - a, asc ? 1u : 2u);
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
    uint32_t first_upper = s->len;
    for (uint32_t i = 0; i < s->len; i++) {
        unsigned char c = (unsigned char)s->data[i];
        if (c >= 'A' && c <= 'Z') { first_upper = i; break; }
    }
    if (first_upper == s->len) {
        return dado_is_str(text) ? text : dado_val_as_str_tag(text);
    }
    if (s->len == 1u) {
        uint8_t lc = (uint8_t)((unsigned char)s->data[0] + 32u);
        dado_release(text);
        return dado_val_str_static(&dado_str_ascii_table[lc]);
    }
    DadoStr* ds = dado_str_alloc_uninit(s->len, s->is_ascii);
    char* dst = (char*)(ds + 1);
    if (first_upper > 0u) {
        memcpy(dst, s->data, first_upper);
    }
    for (uint32_t i = first_upper; i < s->len; i++) {
        unsigned char c = (unsigned char)s->data[i];
        dst[i] = (c >= 'A' && c <= 'Z') ? (char)(c + 32) : (char)c;
    }
    dado_release(text);
    return DADO_TAG_HSTR | (uint64_t)(uintptr_t)ds;
}

static DadoVal dado_txt_upper(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.upper expects text: str");
    }
    const DadoStr* s = dado_as_str(text);
    uint32_t first_lower = s->len;
    for (uint32_t i = 0; i < s->len; i++) {
        unsigned char c = (unsigned char)s->data[i];
        if (c >= 'a' && c <= 'z') { first_lower = i; break; }
    }
    if (first_lower == s->len) {
        return dado_is_str(text) ? text : dado_val_as_str_tag(text);
    }
    if (s->len == 1u) {
        uint8_t uc = (uint8_t)((unsigned char)s->data[0] - 32u);
        dado_release(text);
        return dado_val_str_static(&dado_str_ascii_table[uc]);
    }
    DadoStr* ds = dado_str_alloc_uninit(s->len, s->is_ascii);
    char* dst = (char*)(ds + 1);
    if (first_lower > 0u) {
        memcpy(dst, s->data, first_lower);
    }
    for (uint32_t i = first_lower; i < s->len; i++) {
        unsigned char c = (unsigned char)s->data[i];
        dst[i] = (c >= 'a' && c <= 'z') ? (char)(c - 32) : (char)c;
    }
    dado_release(text);
    return DADO_TAG_HSTR | (uint64_t)(uintptr_t)ds;
}

static DadoVal dado_txt_lines(DadoVal text) {
    if (dado_is_err(text)) return text;
    if (!dado_is_strlike_v(text)) {
        dado_release(text);
        return dado_hard_err("ARG_ERR", "txt.lines expects text: str");
    }
    const DadoStr* s = dado_as_str(text);
    uint8_t ascii_hint = (s->is_ascii == 1u) ? 1u : 2u;
    DadoVal out = dado_val_list(0);
    DadoList* ol = dado_as_list(out);
    size_t pos = 0;
    while (pos < s->len) {
        const char* nl = (const char*)memchr(s->data + pos, '\n', s->len - pos);
        size_t end = nl ? (size_t)(nl - s->data) : (size_t)s->len;
        size_t line_end = end;
        if (line_end > pos && s->data[line_end - 1] == '\r') line_end--;
        dado_list_push_raw(ol, dado_val_str_len_ex(s->data + pos, line_end - pos, ascii_hint));
        pos = nl ? (end + 1u) : (size_t)s->len;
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
    if (dado_str_is_ascii(s)) {
        size_t pos = 0;
        while (pos < s->len) {
            while (pos < s->len && isspace((unsigned char)s->data[pos])) pos++;
            size_t start = pos;
            while (pos < s->len && !isspace((unsigned char)s->data[pos])) pos++;
            if (pos > start) {
                dado_list_push_raw(ol, dado_val_str_len_ex(s->data + start, pos - start, 1u));
            }
        }
        dado_release(text);
        return out;
    }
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
    const DadoStr* s = dado_as_str(text);
    if (dado_is_str(text) && start_i <= 0 && (!has_end || end_i >= (int64_t)s->len)) {
        return text;
    }
    DadoVal out = dado_str_slice_impl(s, true, start_i, has_end, end_i);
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

