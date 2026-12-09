/* ============================================================================
 * mcp_stdio.c — Minimal C99 Line-Delimited Stdio Bridge for Dado `@mcp`
 * ============================================================================
 * Zero third-party dependencies. Strict ISO C99 (-std=c99 -O2 -Wall -Wextra -Werror).
 * Obeys `dado_extern.h` ownership contract:
 *   - Incoming `DadoVal` arguments are BORROWED.
 *   - Returned `DadoVal` values are OWNED.
 * ============================================================================ */

#include "dado_extern.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define MCP_MAX_LINE_BYTES ((size_t)(16u * 1024u * 1024u))

DadoVal mcp_stdio_read_line(void);
DadoVal mcp_stdio_write_line(DadoVal line);

DadoVal mcp_stdio_read_line(void) {
    size_t cap = 256u;
    size_t len = 0u;
    char* buf = (char*)malloc(cap);
    if (!buf) {
        return dado_ext_hard_err("VM_OOM", "mcp_stdio_read_line: out of memory");
    }

    int ch = 0;
    while ((ch = fgetc(stdin)) != EOF) {
        if (ch == '\n') {
            break;
        }
        if (ch == 0) {
            free(buf);
            while ((ch = fgetc(stdin)) != EOF && ch != '\n') {
                /* drain remainder of line containing embedded NUL */
            }
            if (ferror(stdin)) {
                clearerr(stdin);
                return dado_ext_err("MCP_IO_ERR", "stdin read error");
            }
            return dado_ext_err("MCP_NUL_BYTE", "embedded NUL byte in JSON-RPC line");
        }
        if (len >= MCP_MAX_LINE_BYTES) {
            free(buf);
            while ((ch = fgetc(stdin)) != EOF && ch != '\n') {
                /* drain overlong line */
            }
            if (ferror(stdin)) {
                clearerr(stdin);
                return dado_ext_err("MCP_IO_ERR", "stdin read error");
            }
            return dado_ext_err("MCP_LINE_TOO_LONG", "JSON-RPC line exceeds 16 MB limit");
        }
        if (len == cap) {
            size_t next_cap = (cap <= MCP_MAX_LINE_BYTES / 2u) ? (cap * 2u) : MCP_MAX_LINE_BYTES;
            char* next_buf = (char*)realloc(buf, next_cap);
            if (!next_buf) {
                free(buf);
                return dado_ext_hard_err("VM_OOM", "mcp_stdio_read_line: out of memory");
            }
            buf = next_buf;
            cap = next_cap;
        }
        buf[len++] = (char)ch;
    }

    if (ferror(stdin)) {
        free(buf);
        clearerr(stdin);
        return dado_ext_err("MCP_IO_ERR", "stdin read error");
    }

    if (len == 0u && ch == EOF) {
        free(buf);
        return dado_ext_ok(dado_ext_none());
    }
    if (len > 0u && buf[len - 1u] == '\r') {
        len--;
    }

    DadoVal res = dado_ext_str(buf, len);
    free(buf);
    return dado_ext_ok(res);
}

DadoVal mcp_stdio_write_line(DadoVal line) {
    if (!dado_ext_is_str(line)) {
        return dado_ext_bool(false);
    }
    size_t len = 0u;
    const char* ptr = dado_ext_as_str(line, &len);
    bool ok = true;
    if (len > 0u && ptr != NULL) {
        if (fwrite(ptr, 1u, len, stdout) != len) {
            ok = false;
        }
    }
    if (ok && fputc('\n', stdout) == EOF) {
        ok = false;
    }
    if (ok && fflush(stdout) != 0) {
        ok = false;
    }
    return dado_ext_bool(ok);
}
