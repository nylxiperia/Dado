/* ============================================================================
 * SECTION 2: Containers with Perceus In-Place Reuse (rc == 1) & Mutable Paths
 * ============================================================================ */

static DadoList* dado_list_clone(const DadoList* src) {
    uint32_t cap = src->len > 0 ? src->len : 0u;
    DadoList* dst = (DadoList*)dado_pool_alloc(sizeof(DadoList));
    dst->rc = 1u;
    dst->len = src->len;
    dst->cap = cap;
    dst->all_non_rc = src->all_non_rc;
    if (cap > 0) {
        size_t bytes = dado_checked_mul_sz((size_t)cap, sizeof(DadoVal));
        dst->items = (DadoVal*)dado_pool_alloc(bytes);
        if (src->all_non_rc) {
            memcpy(dst->items, src->items, bytes);
        } else {
            for (uint32_t i = 0; i < src->len; i++) {
                dst->items[i] = dado_retain(src->items[i]);
            }
        }
    } else {
        dst->items = NULL;
    }
    return dst;
}

static DadoList* dado_list_make_unique_keep_flags(DadoVal* slot) {
    DadoVal old = *slot;
    DadoList* l = dado_as_list(old);
    if (dado_rc_is_unique(&l->rc)) return l;
    DadoList* cloned = dado_list_clone(l);
    *slot = DADO_TAG_LIST | (uint64_t)(uintptr_t)cloned;
    dado_release(old);
    return cloned;
}

static DadoList* dado_list_make_unique(DadoVal* slot) {
    DadoList* l = dado_list_make_unique_keep_flags(slot);
    l->all_non_rc = 0u;
    return l;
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
    l->all_non_rc &= (uint8_t)(item < DADO_RC_MIN);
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
    if (dado_rc_is_unique(&b->rc)) {
        if (dado_rc_is_unique(&b->buf->rc)) {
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
    if (dado_rc_is_unique(&b->rc)) {
        if (dado_rc_is_unique(&b->buf->rc) && b->offset + b->len == b->buf->len) {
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
    if (dado_rc_is_unique(&b->rc)) {
        bool at_tail = (dado_rc_is_unique(&b->buf->rc) && b->offset + b->len == b->buf->len);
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
    if (dado_rc_is_unique(&va->rc) && dado_rc_is_unique(&va->buf->rc) && va->offset + va->len == va->buf->len) {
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
    if (dado_rc_is_unique(&va->rc) && dado_rc_is_unique(&va->buf->rc) && va->offset + va->len == va->buf->len) {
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

static DadoVal dado_list_push_slow(DadoVal* slot, DadoVal item) {
    if (dado_is_hard_err(item)) return item;
    if (dado_is_bytes(*slot)) return dado_bytes_push(slot, item);
    if (!dado_is_list(*slot)) {
        dado_release(item);
        return dado_hard_err("TYP005", "push expects list");
    }
    DadoList* l = dado_list_make_unique_keep_flags(slot);
    dado_list_push_raw(l, item);
    return DADO_VAL_NONE;
}

static inline DadoVal dado_list_push(DadoVal* slot, DadoVal item) {
    DadoVal sv = *slot;
    if (DADO_LIKELY(dado_is_list(sv) && !dado_is_hard_err(item))) {
        DadoList* l = dado_as_list(sv);
        if (DADO_LIKELY(dado_rc_is_unique(&l->rc) && l->len < l->cap)) {
            l->all_non_rc &= (uint8_t)(item < DADO_RC_MIN);
            l->items[l->len++] = item;
            return DADO_VAL_NONE;
        }
    }
    return dado_list_push_slow(slot, item);
}

static DadoVal dado_list_pop(DadoVal* slot) {
    if (dado_is_bytes(*slot)) return dado_bytes_pop(slot);
    if (!dado_is_list(*slot)) {
        return dado_hard_err("TYP005", "pop expects list");
    }
    DadoList* l = dado_list_make_unique_keep_flags(slot);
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
    l = dado_list_make_unique_keep_flags(slot);
    l->all_non_rc &= (uint8_t)(val < DADO_RC_MIN);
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
    if (dado_rc_is_unique(&la->rc) && la != lb) {
        dado_list_grow(la, total);
        la->all_non_rc &= lb->all_non_rc;
        if (dado_rc_is_unique(&lb->rc)) {
            memcpy(&la->items[la->len], lb->items, (size_t)lb->len * sizeof(DadoVal));
            la->len += lb->len;
            lb->len = 0;
            if (lb->items) dado_pool_free(lb->items, (size_t)lb->cap * sizeof(DadoVal));
            dado_pool_free(lb, sizeof(DadoList));
        } else if (lb->all_non_rc) {
            memcpy(&la->items[la->len], lb->items, (size_t)lb->len * sizeof(DadoVal));
            la->len += lb->len;
            dado_release(b);
        } else {
            for (uint32_t i = 0; i < lb->len; i++) {
                la->items[la->len++] = dado_retain(lb->items[i]);
            }
            dado_release(b);
        }
        return a;
    }
    DadoVal out = dado_val_list(total);
    DadoList* lo = dado_as_list(out);
    lo->all_non_rc = (uint8_t)(la->all_non_rc & lb->all_non_rc);
    if (la->all_non_rc) {
        memcpy(lo->items, la->items, (size_t)la->len * sizeof(DadoVal));
        lo->len = la->len;
    } else {
        for (uint32_t i = 0; i < la->len; i++) lo->items[lo->len++] = dado_retain(la->items[i]);
    }
    if (lb->all_non_rc) {
        memcpy(&lo->items[lo->len], lb->items, (size_t)lb->len * sizeof(DadoVal));
        lo->len += lb->len;
    } else {
        for (uint32_t i = 0; i < lb->len; i++) lo->items[lo->len++] = dado_retain(lb->items[i]);
    }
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
    int32_t* buckets = (int32_t*)dado_pool_alloc(dado_checked_mul_sz((size_t)bcap, sizeof(int32_t)));
    for (uint32_t i = 0; i < bcap; i++) buckets[i] = -1;
    uint32_t mask = bcap - 1u;
    for (uint32_t i = 0; i < r->len; i++) {
        uint32_t slot = dado_str_hash(r->entries[i].key) & mask;
        while (buckets[slot] >= 0) slot = (slot + 1u) & mask;
        buckets[slot] = (int32_t)i;
    }
    if (r->buckets) {
        dado_pool_free(r->buckets, (size_t)r->bucket_cap * sizeof(int32_t));
    }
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
        uint32_t klen = key->len;
        uint32_t khash = key->hash;
        for (uint32_t i = 0; i < n; i++) {
            const DadoStr* ek = e[i].key;
            if (ek == key) return (int32_t)i;
            if (ek->len == klen &&
                (khash == 0u || ek->hash == 0u || ek->hash == khash) &&
                dado_safe_memcmp(ek->data, key->data, klen) == 0) {
                return (int32_t)i;
            }
        }
        return -1;
    }
    uint32_t mask = r->bucket_cap - 1u;
    uint32_t slot = dado_str_hash(key) & mask;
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
    if (src->bucket_cap > 0u && src->buckets != NULL) {
        size_t bsz = dado_checked_mul_sz((size_t)src->bucket_cap, sizeof(int32_t));
        dst->buckets = (int32_t*)dado_pool_alloc(bsz);
        memcpy(dst->buckets, src->buckets, bsz);
        dst->bucket_cap = src->bucket_cap;
    } else {
        dst->bucket_cap = 0u;
        dst->buckets = NULL;
        if (src->len > DADO_REC_HASH_THRESHOLD) {
            dado_rec_rebuild_index(dst, src->len * 2u);
        }
    }
    return dst;
}

static DadoRec* dado_rec_make_unique(DadoVal* slot) {
    DadoVal old = *slot;
    DadoRec* r = dado_as_rec(old);
    if (dado_rc_is_unique(&r->rc)) return r;
    DadoRec* cloned = dado_rec_clone(r);
    *slot = DADO_TAG_REC | (uint64_t)(uintptr_t)cloned;
    dado_release(old);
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

static DadoVal dado_rec_set_str_ic_slow(DadoVal* slot, DadoStr* key, DadoVal val, uint32_t* ic) {
    if (dado_is_hard_err(val)) return val;
    if (!dado_is_rec(*slot)) {
        dado_release(val);
        return dado_hard_err("FLD003", "cannot assign field on non-record");
    }
    DadoRec* r = dado_rec_make_unique(slot);
    int32_t idx = dado_rec_find_str(r, key);
    if (idx >= 0) {
        *ic = (uint32_t)idx;
        dado_assign(&r->entries[idx].val, val);
        return DADO_VAL_NONE;
    }
    if (r->len >= r->cap) dado_rec_grow(r);
    uint32_t new_idx = r->len++;
    r->entries[new_idx].key = dado_str_retain(key);
    r->entries[new_idx].val = val;
    if (r->len > DADO_REC_HASH_THRESHOLD) {
        dado_rec_index_insert(r, key, new_idx);
    }
    *ic = new_idx;
    return DADO_VAL_NONE;
}

static inline DadoVal dado_rec_set_str_ic(DadoVal* slot, DadoStr* key, DadoVal val, uint32_t* ic) {
    DadoVal sv = *slot;
    if (DADO_LIKELY(dado_is_rec(sv) && !dado_is_hard_err(val))) {
        DadoRec* r = dado_as_rec(sv);
        uint32_t h = *ic;
        if (DADO_LIKELY(dado_rc_is_unique(&r->rc) && h < r->len && r->entries[h].key == key)) {
            dado_assign(&r->entries[h].val, val);
            return DADO_VAL_NONE;
        }
    }
    return dado_rec_set_str_ic_slow(slot, key, val, ic);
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
        if (r->buckets) {
            dado_pool_free(r->buckets, (size_t)r->bucket_cap * sizeof(int32_t));
            r->buckets = NULL;
            r->bucket_cap = 0u;
        }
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
    DadoVal dst_old = *dst_slot;
    DadoRec* dst0 = dado_as_rec(dst_old);
    DadoRec* sr = dado_as_rec(src);
    if (DADO_LIKELY(dst0->len == 0u)) {
        if (dado_rc_is_unique(&sr->rc)) {
            *dst_slot = src;
            dado_release(dst_old);
            return DADO_VAL_NONE;
        }
        DadoRec* cloned = dado_rec_clone(sr);
        *dst_slot = DADO_TAG_REC | (uint64_t)(uintptr_t)cloned;
        dado_release(src);
        dado_release(dst_old);
        return DADO_VAL_NONE;
    }
    DadoRec* dst = dado_rec_make_unique(dst_slot);
    if (dado_rc_is_unique(&sr->rc)) {
        for (uint32_t i = 0; i < sr->len; i++) {
            dado_rec_put_owned(dst, sr->entries[i].key, sr->entries[i].val);
        }
        sr->len = 0;
        dado_rec_free_shell(sr);
    } else {
        for (uint32_t i = 0; i < sr->len; i++) {
            dado_rec_put_owned(dst, dado_str_retain(sr->entries[i].key), dado_retain(sr->entries[i].val));
        }
        dado_release(src);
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

static DadoVal* dado_mut_field_str_ic_slow(DadoVal* slot, const DadoStr* key, DadoVal* out_err, uint32_t* ic) {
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
    *ic = (uint32_t)idx;
    DadoRec* r = dado_rec_make_unique(slot);
    return &r->entries[idx].val;
}

static inline DadoVal* dado_mut_field_str_ic(DadoVal* slot, const DadoStr* key, DadoVal* out_err, uint32_t* ic) {
    DadoVal sv = *slot;
    if (DADO_LIKELY(dado_is_rec(sv))) {
        DadoRec* r = dado_as_rec(sv);
        uint32_t h = *ic;
        if (DADO_LIKELY(dado_rc_is_unique(&r->rc) && h < r->len && r->entries[h].key == key)) {
            *out_err = DADO_VAL_NONE;
            return &r->entries[h].val;
        }
    }
    return dado_mut_field_str_ic_slow(slot, key, out_err, ic);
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

static DadoVal dado_index_set_slow(DadoVal* slot, DadoVal idx, DadoVal val) {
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

static inline DadoVal dado_index_set(DadoVal* slot, DadoVal idx, DadoVal val) {
    DadoVal sv = *slot;
    if (DADO_LIKELY(dado_is_sint(idx))) {
        int64_t i = dado_as_sint(idx);
        if (DADO_LIKELY(dado_is_list(sv) && !dado_is_hard_err(val))) {
            DadoList* l = dado_as_list(sv);
            if (DADO_LIKELY(dado_rc_is_unique(&l->rc) && i >= 0 && (uint64_t)i < (uint64_t)l->len)) {
                l->all_non_rc &= (uint8_t)(val < DADO_RC_MIN);
                dado_assign(&l->items[(uint32_t)i], val);
                return DADO_VAL_NONE;
            }
        } else if (dado_is_bytes(sv) && dado_is_sint(val)) {
            DadoBytes* b = dado_as_bytes(sv);
            int64_t n = dado_as_sint(val);
            if (DADO_LIKELY(dado_rc_is_unique(&b->rc) && dado_rc_is_unique(&b->buf->rc) &&
                            i >= 0 && (uint64_t)i < (uint64_t)b->len &&
                            (uint64_t)n <= 255ULL)) {
                b->buf->data[b->offset + (size_t)i] = (uint8_t)n;
                return DADO_VAL_NONE;
            }
        }
    }
    return dado_index_set_slow(slot, idx, val);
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
    if (dado_both_sint(a, b)) return DADO_VAL_FALSE;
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
    if (dado_both_sint(a, b)) return DADO_VAL_TRUE;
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
    if (DADO_LIKELY(dado_both_sint(a, b))) return dado_bool(dado_as_sint(a) < dado_as_sint(b));
    return dado_cmp_op_slow_borrow(a, b, 0);
}

static inline DadoVal dado_le_borrow(DadoVal a, DadoVal b) {
    if (DADO_LIKELY(dado_both_sint(a, b))) return dado_bool(dado_as_sint(a) <= dado_as_sint(b));
    return dado_cmp_op_slow_borrow(a, b, 1);
}

static inline DadoVal dado_gt_borrow(DadoVal a, DadoVal b) {
    if (DADO_LIKELY(dado_both_sint(a, b))) return dado_bool(dado_as_sint(a) > dado_as_sint(b));
    return dado_cmp_op_slow_borrow(a, b, 2);
}

static inline DadoVal dado_ge_borrow(DadoVal a, DadoVal b) {
    if (DADO_LIKELY(dado_both_sint(a, b))) return dado_bool(dado_as_sint(a) >= dado_as_sint(b));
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
#if (defined(__GNUC__) && __GNUC__ >= 5) || defined(__clang__)
    return !__builtin_add_overflow(a, b, out);
#else
    if ((b > 0 && a > INT64_MAX - b) || (b < 0 && a < INT64_MIN - b)) return false;
    *out = a + b;
    return true;
#endif
}

static inline bool dado_checked_i64_sub(int64_t a, int64_t b, int64_t* out) {
#if (defined(__GNUC__) && __GNUC__ >= 5) || defined(__clang__)
    return !__builtin_sub_overflow(a, b, out);
#else
    if ((b < 0 && a > INT64_MAX + b) || (b > 0 && a < INT64_MIN + b)) return false;
    *out = a - b;
    return true;
#endif
}

static inline bool dado_checked_i64_mul(int64_t a, int64_t b, int64_t* out) {
#if (defined(__GNUC__) && __GNUC__ >= 5) || defined(__clang__)
    return !__builtin_mul_overflow(a, b, out);
#else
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
#endif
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
        if (dado_rc_is_unique(&sa->rc) && sa->cap > 0u && sa != sb) {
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
    if (DADO_LIKELY(dado_both_sint(a, b))) {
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
        if (dado_rc_is_unique(&sa->rc) && sa->cap > 0u && sa != sb) {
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
    if (DADO_LIKELY(dado_both_sint(a, b))) {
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
    if (DADO_LIKELY(dado_both_sint(a, b))) {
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
    if (DADO_LIKELY(dado_both_sint(a, b))) {
        return dado_int(dado_as_sint(a) - dado_as_sint(b));
    }
    return dado_sub_borrow_slow(a, b);
}

static inline DadoVal dado_sub(DadoVal a, DadoVal b) {
    if (DADO_LIKELY(dado_both_sint(a, b))) {
        return dado_int(dado_as_sint(a) - dado_as_sint(b));
    }
    DadoVal r = dado_sub_borrow_slow(a, b);
    dado_release(a);
    dado_release(b);
    return r;
}

static inline DadoVal dado_sub_owned_borrow(DadoVal a, DadoVal b) {
    if (DADO_LIKELY(dado_both_sint(a, b))) {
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
    if (DADO_LIKELY(dado_both_sint(a, b))) {
        int64_t ia = dado_as_sint(a);
        int64_t ib = dado_as_sint(b);
        if (DADO_LIKELY((int64_t)(int32_t)ia == ia && (int64_t)(int32_t)ib == ib)) {
            return dado_int(ia * ib);
        }
    }
    return dado_mul_borrow_slow(a, b);
}

static inline DadoVal dado_mul(DadoVal a, DadoVal b) {
    if (DADO_LIKELY(dado_both_sint(a, b))) {
        int64_t ia = dado_as_sint(a);
        int64_t ib = dado_as_sint(b);
        if (DADO_LIKELY((int64_t)(int32_t)ia == ia && (int64_t)(int32_t)ib == ib)) {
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
    if (DADO_LIKELY(dado_is_sint(a))) return dado_int(-dado_as_sint(a));
    return dado_neg_borrow_slow(a);
}

static inline DadoVal dado_neg(DadoVal a) {
    if (DADO_LIKELY(dado_is_sint(a))) return dado_int(-dado_as_sint(a));
    DadoVal r = dado_neg_borrow_slow(a);
    dado_release(a);
    return r;
}

static DadoVal dado_not_borrow_slow(DadoVal a) {
    if (dado_is_err(a)) return dado_retain(a);
    return dado_hard_err("TYP002", "invalid unary '!' operand");
}

static inline DadoVal dado_not_borrow(DadoVal a) {
    if (DADO_LIKELY(dado_is_bool(a))) return a ^ 1ULL;
    return dado_not_borrow_slow(a);
}

static inline DadoVal dado_not(DadoVal a) {
    if (DADO_LIKELY(dado_is_bool(a))) return a ^ 1ULL;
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
    if (DADO_LIKELY(dado_both_sint(a, b))) return dado_int(dado_bit_and_i64(dado_as_sint(a), dado_as_sint(b)));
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
    if (DADO_LIKELY(dado_both_sint(a, b))) return dado_int(dado_bit_or_i64(dado_as_sint(a), dado_as_sint(b)));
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
    if (DADO_LIKELY(dado_both_sint(a, b))) return dado_int(dado_bit_xor_i64(dado_as_sint(a), dado_as_sint(b)));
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
    if (DADO_LIKELY(dado_is_bool(v))) { *out_err = DADO_VAL_NONE; return (int)(v & 1ULL); }
    return dado_expect_bool_slow(v, code, msg, out_err, false);
}

static inline int dado_expect_bool(DadoVal v, const char* code, const char* msg, DadoVal* out_err) {
    if (DADO_LIKELY(dado_is_bool(v))) { *out_err = DADO_VAL_NONE; return (int)(v & 1ULL); }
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
    int32_t idx = -1;
    if (r->bucket_cap == 0u) {
        const DadoRecEntry* e = r->entries;
        uint32_t n = r->len;
        uint32_t klen = key->len;
        uint32_t khash = key->hash;
        for (uint32_t i = 0; i < n; i++) {
            const DadoStr* ek = e[i].key;
            if (ek->len == klen &&
                (khash == 0u || ek->hash == 0u || ek->hash == khash) &&
                dado_safe_memcmp(ek->data, key->data, klen) == 0) {
                idx = (int32_t)i;
                break;
            }
        }
    } else {
        idx = dado_rec_find_str(r, key);
    }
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
    if (DADO_LIKELY(dado_is_rec(obj))) {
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

static DadoVal dado_get_field_str_borrow_ic_slow(DadoVal obj, const DadoStr* key, uint32_t* ic) {
    if (dado_is_rec(obj)) {
        const DadoRec* r = dado_as_rec(obj);
        int32_t idx = dado_rec_find_str(r, key);
        if (idx >= 0) {
            *ic = (uint32_t)idx;
            return dado_retain(r->entries[idx].val);
        }
        if (key->len == 3 && memcmp(key->data, "len", 3) == 0) {
            return dado_int((int64_t)r->len);
        }
        return dado_hard_err("FLD002", "record has no such field");
    }
    return dado_get_field_str_slow_borrow(obj, key);
}

static inline DadoVal dado_get_field_str_borrow_ic(DadoVal obj, const DadoStr* key, uint32_t* ic) {
    if (DADO_LIKELY(dado_is_rec(obj))) {
        const DadoRec* r = dado_as_rec(obj);
        uint32_t h = *ic;
        if (DADO_LIKELY(h < r->len && r->entries[h].key == key)) {
            return dado_retain(r->entries[h].val);
        }
    }
    return dado_get_field_str_borrow_ic_slow(obj, key, ic);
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
    if (DADO_LIKELY(dado_is_list(obj) && dado_is_sint(idx))) {
        const DadoList* l = dado_as_list(obj);
        int64_t i = dado_as_sint(idx);
        if (DADO_LIKELY((uint64_t)i < (uint64_t)l->len)) {
            return dado_retain(l->items[(uint32_t)i]);
        }
        return dado_hard_err("IDX001", "index out of bounds");
    }
    if (dado_is_bytes(obj) && dado_is_sint(idx)) {
        const DadoBytes* b = dado_as_bytes(obj);
        int64_t i = dado_as_sint(idx);
        if (DADO_LIKELY(i >= 0 && (uint64_t)i < (uint64_t)b->len)) {
            return dado_sint((int64_t)b->buf->data[b->offset + (size_t)i]);
        }
    }
    if (dado_is_str(obj) && dado_is_sint(idx)) {
        const DadoStr* s = dado_as_str(obj);
        int64_t i = dado_as_sint(idx);
        if (DADO_LIKELY(s->is_ascii == 1u && i >= 0 && (uint64_t)i < (uint64_t)s->len)) {
            return dado_val_str_static(&dado_str_ascii_table[(uint8_t)s->data[(uint32_t)i]]);
        }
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
        return dado_val_str_len_ex(s->data + s_idx, e_idx - s_idx, 1u);
    }
    size_t slen = s->len;
    const unsigned char* bytes = (const unsigned char*)s->data;
    bool cacheable = ((dado_rc_load(&s->rc) & DADO_RC_SHARED_BIT) == 0u);
    size_t pos = 0;
    int64_t ch_idx = 0;
    if (cacheable && dado_utf8_slice_cache.str == (const void*)s && s_clamped >= dado_utf8_slice_cache.ch_idx) {
        pos = dado_utf8_slice_cache.byte_pos;
        ch_idx = dado_utf8_slice_cache.ch_idx;
    }
    while (pos < slen && ch_idx < s_clamped) {
        if (bytes[pos] < 0x80u) pos++;
        else (void)dado_utf8_decode_one(s->data, slen, &pos);
        ch_idx++;
    }
    if (pos >= slen) {
        if (cacheable) {
            dado_utf8_slice_cache.str = (const void*)s;
            dado_utf8_slice_cache.ch_idx = ch_idx;
            dado_utf8_slice_cache.byte_pos = pos;
        }
        return dado_val_str_static(dado_str_empty());
    }
    size_t start_byte = pos;
    if (!has_end) {
        if (cacheable) {
            dado_utf8_slice_cache.str = (const void*)s;
            dado_utf8_slice_cache.ch_idx = ch_idx;
            dado_utf8_slice_cache.byte_pos = pos;
        }
        return dado_val_str_len(s->data + start_byte, slen - start_byte);
    }
    while (pos < slen && ch_idx < end) {
        if (bytes[pos] < 0x80u) pos++;
        else (void)dado_utf8_decode_one(s->data, slen, &pos);
        ch_idx++;
    }
    if (cacheable) {
        dado_utf8_slice_cache.str = (const void*)s;
        dado_utf8_slice_cache.ch_idx = ch_idx;
        dado_utf8_slice_cache.byte_pos = pos;
    }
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
        ol->all_non_rc = l->all_non_rc;
        if (count > 0u) {
            if (l->all_non_rc) {
                memcpy(ol->items, &l->items[(uint32_t)s_i], (size_t)count * sizeof(DadoVal));
            } else {
                for (uint32_t i = 0; i < count; i++) {
                    ol->items[i] = dado_retain(l->items[(uint32_t)s_i + i]);
                }
            }
        }
        ol->len = count;
        dado_release(obj);
        return out;
    }
    if (dado_is_strlike_v(obj)) {
        const DadoStr* s = dado_as_str(obj);
        if (dado_is_str(obj) && (!has_start || start <= 0) &&
            (!has_end || end >= (int64_t)s->len)) {
            return obj;
        }
        DadoVal out = dado_str_slice_impl(s, has_start, start, has_end, end);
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
                if (dado_rc_is_unique(&vd->rc)) {
                    *out_payload = vd->payload;
                    dado_str_release(vd->tag);
                    dado_pool_free(vd, sizeof(DadoVar));
                } else {
                    *out_payload = dado_retain(vd->payload);
                    dado_release(v);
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
                if (dado_rc_is_unique(&vd->rc)) {
                    *out_payload = vd->payload;
                    dado_str_release(vd->tag);
                    dado_pool_free(vd, sizeof(DadoVar));
                } else {
                    *out_payload = dado_retain(vd->payload);
                    dado_release(v);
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

