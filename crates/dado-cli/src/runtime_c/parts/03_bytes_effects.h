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
#ifndef DADO_FIBER_POOL_MAX
#define DADO_FIBER_POOL_MAX 16u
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
    struct DadoFiber* next_free;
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
static DadoFiber* dado_fiber_pool_head = NULL;
static uint32_t dado_fiber_pool_count = 0u;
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
static void* dado_main_os_fiber = NULL;

static void* dado_ensure_thread_fiber(void) {
    if (DADO_LIKELY(dado_main_os_fiber != NULL)) {
        return dado_main_os_fiber;
    }
    if (!IsThreadAFiber()) {
        void* f = ConvertThreadToFiber(NULL);
        if (!f) dado_oom_abort();
        dado_main_os_fiber = f;
        return f;
    }
    dado_main_os_fiber = GetCurrentFiber();
    return dado_main_os_fiber;
}

static VOID WINAPI dado_win32_fiber_trampoline(LPVOID param) {
    DadoFiber* f = (DadoFiber*)param;
    for (;;) {
        DadoVal res = f->body_fn(f->body_env);
        f->result_val = res;
        f->state = DADO_FIBER_DONE;
        /* Win32 Fiber iron law: NEVER call DeleteFiber(GetCurrentFiber()) inside child fiber! */
        void* back = f->caller_os_fiber;
        dado_cur_fiber = f->caller_dado_fiber;
        SwitchToFiber(back);
    }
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
    for (;;) {
        DadoVal res = f->body_fn(f->body_env);
        f->result_val = res;
        f->state = DADO_FIBER_DONE;
        ucontext_t* back = f->caller_ctx;
        dado_cur_fiber = f->caller_dado_fiber;
        swapcontext(&f->ctx, back);
    }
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

static DadoFiber* dado_fiber_acquire(DadoHandleBodyFn body_fn, void* body_env) {
    if (DADO_LIKELY(dado_fiber_pool_head != NULL)) {
        DadoFiber* f = dado_fiber_pool_head;
        dado_fiber_pool_head = f->next_free;
        dado_fiber_pool_count--;
        f->next_free = NULL;
        f->body_fn = body_fn;
        f->body_env = body_env;
        f->state = DADO_FIBER_READY;
        f->saved_depth_delta = 1u;
        return f;
    }
    return dado_fiber_create(body_fn, body_env);
}

static void dado_fiber_recycle(DadoFiber* f) {
    if (!f) return;
    if ((f->state != DADO_FIBER_DONE && f->state != DADO_FIBER_READY) ||
        dado_fiber_pool_count >= DADO_FIBER_POOL_MAX) {
        dado_fiber_delete(f);
        return;
    }
    dado_release(f->resume_val);
    dado_release(f->result_val);
#ifdef _WIN32
    f->caller_os_fiber = NULL;
#else
    f->caller_ctx = NULL;
#endif
    f->caller_dado_fiber = NULL;
    f->body_fn = NULL;
    f->body_env = NULL;
    f->state = DADO_FIBER_READY;
    f->aborting = 0u;
    f->entry_depth = 0u;
    f->saved_depth_delta = 1u;
    f->target_handler = NULL;
    f->perform_op_idx = 0;
    f->perform_argc = 0;
    f->perform_argv = NULL;
    f->resume_val = DADO_VAL_NONE;
    f->result_val = DADO_VAL_NONE;
    f->next_free = dado_fiber_pool_head;
    dado_fiber_pool_head = f;
    dado_fiber_pool_count++;
}

static void dado_fiber_pool_shutdown(void) {
    DadoFiber* f = dado_fiber_pool_head;
    dado_fiber_pool_head = NULL;
    dado_fiber_pool_count = 0u;
    while (f) {
        DadoFiber* next = f->next_free;
        f->next_free = NULL;
        dado_fiber_delete(f);
        f = next;
    }
}

static void dado_fiber_switch_in(DadoFiber* f) {
    f->caller_dado_fiber = dado_cur_fiber;
#ifdef _WIN32
    f->caller_os_fiber = dado_cur_fiber ? dado_cur_fiber->os_fiber : dado_ensure_thread_fiber();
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
        dado_fiber_recycle(fiber);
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
            dado_fiber_recycle(fiber);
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
            dado_fiber_recycle(fiber);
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
            dado_fiber_recycle(fiber);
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
            dado_fiber_recycle(fiber);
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

    DadoFiber* fiber = dado_fiber_acquire(body_fn, body_env);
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
                const char* op_eff = h->ops[i].eff_canon;
                const char* op_nm = h->ops[i].op_name;
                if ((op_eff == eff_canon || strcmp(op_eff, eff_canon) == 0) &&
                    (op_nm == op_name || strcmp(op_nm, op_name) == 0)) {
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

