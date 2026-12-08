/* ============================================================================
 * dado_extern.h — Stable C99 FFI Bridge ABI for Dado `@extern(abi: "c", ...)`
 * ============================================================================
 * Zero third-party dependencies. 100% ISO C99 compliant:
 *   clang -std=c99 -Wall -Wextra -Werror -c bridge.c
 *
 * MULTI-TU ARCHITECTURE:
 *   External C bridge files (`[extern] c_sources` in `dado.toml`) include ONLY
 *   `"dado_extern.h"`. All `dado_ext_*` symbols are exported once by the main
 *   generated translation unit (`dado_rt.h`), sharing a single Perceus memory
 *   pool and debug allocation counter (`-DDADO_RT_DEBUG_ALLOC` 0-leak parity).
 *
 * OWNERSHIP & BORROWING CONTRACT:
 *   1. Parameters (`DadoVal`) passed to an `@extern(abi: "c")` function are
 *      BORROWED: the bridge function MUST NOT call `dado_ext_release()` on
 *      its input parameters. If it needs to keep or return an input value, it
 *      must call `dado_ext_retain(v)` first.
 *   2. The return value (`DadoVal`) of an `@extern(abi: "c")` function is
 *      OWNED: ownership transfers to the Dado caller, which releases it via
 *      Perceus RC.
 *   3. `dado_ext_ok(inner)`, `dado_ext_list_push(&list, elem)`, and
 *      `dado_ext_rec_set(&rec, key, val)` CONSUME ownership of `inner`/`elem`/
 *      `val`.
 *   4. `dado_ext_list_get()` and `dado_ext_rec_get()` return BORROWED values
 *      (call `dado_ext_retain()` if returning or storing them).
 *   5. `dado_ext_handle_new(tag, ptr, dtor)` wraps a native pointer in a
 *      Perceus RC-managed `handle<Tag>`. When the last reference drops (RC->0)
 *      and the handle has not been explicitly closed, `dtor(ptr)` runs
 *      automatically. Explicit close via `dado_ext_handle_close()` is
 *      idempotent and prevents double-free / use-after-close (`EXT002`).
 * ============================================================================ */

#ifndef DADO_EXTERN_H
#define DADO_EXTERN_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#ifndef DADO_RT_H
typedef uint64_t DadoVal;
#endif

#ifndef DADO_HANDLE_DESTRUCTOR_DEFINED
#define DADO_HANDLE_DESTRUCTOR_DEFINED 1
typedef void (*DadoHandleDestructor)(void* ptr);
#endif

/* --- Reference Counting --- */
DadoVal dado_ext_retain(DadoVal v);
void    dado_ext_release(DadoVal v);

/* --- Primitive & Result Constructors (return OWNED DadoVal) --- */
DadoVal dado_ext_none(void);
DadoVal dado_ext_bool(bool b);
DadoVal dado_ext_int(int64_t n);
DadoVal dado_ext_float(double f);
DadoVal dado_ext_str(const char* utf8, size_t len);
DadoVal dado_ext_cstr(const char* cstr);
DadoVal dado_ext_bytes(const uint8_t* data, size_t len);
DadoVal dado_ext_ok(DadoVal inner);
DadoVal dado_ext_err(const char* code, const char* msg);
DadoVal dado_ext_hard_err(const char* code, const char* msg);

/* --- Type Predicates & Borrowed Extractors (BORROW v) --- */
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

/* --- Container Helpers --- */
DadoVal dado_ext_list_new(size_t cap);
void    dado_ext_list_push(DadoVal* list_slot, DadoVal elem);
size_t  dado_ext_list_len(DadoVal list);
DadoVal dado_ext_list_get(DadoVal list, size_t idx);

DadoVal dado_ext_rec_new(void);
void    dado_ext_rec_set(DadoVal* rec_slot, const char* key, DadoVal val);
bool    dado_ext_rec_has(DadoVal rec, const char* key);
DadoVal dado_ext_rec_get(DadoVal rec, const char* key);

/* --- Linear Opaque Resource Handles (handle<Tag>) --- */
DadoVal dado_ext_handle_new(const char* tag, void* ptr, DadoHandleDestructor dtor);
void*   dado_ext_handle_get(DadoVal h, const char* expected_tag);
bool    dado_ext_handle_is_closed(DadoVal h);
bool    dado_ext_handle_close(DadoVal h, const char* expected_tag);

#ifdef __cplusplus
}
#endif

#endif /* DADO_EXTERN_H */
