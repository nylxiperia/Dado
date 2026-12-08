mod common;
use common::*;

#[test]
fn test_v081_http_package_check_and_pure_fn_unit_tests() {
    let root = workspace_root();
    let http_mod = root.join("packages/http/mod.dado").to_string_lossy().to_string();
    let fetch_main = root.join("examples/http_fetch/main.dado").to_string_lossy().to_string();

    // 1. Strict static check: 0 diagnostics, 0 repairs, minimal `exec` capability only.
    let (ok_pkg, chk_pkg) = run_dado(&["check", &http_mod]);
    assert!(ok_pkg, "packages/http/mod.dado check failed: {}", chk_pkg);
    assert_eq!(chk_pkg["ok"], true);
    assert_eq!(chk_pkg["diagnostics"].as_array().unwrap().len(), 0);
    assert_eq!(chk_pkg["repairs"].as_array().unwrap().len(), 0);
    assert_eq!(chk_pkg["caps"], serde_json::json!(["exec"]));

    let (ok_ex, chk_ex) = run_dado(&["check", &fetch_main]);
    assert!(ok_ex, "examples/http_fetch/main.dado check failed: {}", chk_ex);
    assert_eq!(chk_ex["ok"], true);
    assert_eq!(chk_ex["diagnostics"].as_array().unwrap().len(), 0);
    assert_eq!(chk_ex["repairs"].as_array().unwrap().len(), 0);
    assert_eq!(chk_ex["caps"], serde_json::json!(["exec"]));

    // 2. Offline pure-fn unit tests via `dado test --fn`
    let tmp = tempfile::tempdir().unwrap();

    let url_cases = tmp.path().join("url_cases.json");
    std::fs::write(
        &url_cases,
        serde_json::to_string(&serde_json::json!([
            {"name": "http_local", "args": ["http://127.0.0.1:8080/hello"], "expect": true},
            {"name": "https_upper", "args": ["HTTPS://example.com/a?x=1&y=2"], "expect": true},
            {"name": "reject_file", "args": ["file:///etc/passwd"], "expect": false},
            {"name": "reject_gopher", "args": ["gopher://127.0.0.1/"], "expect": false},
            {"name": "reject_leading_dash", "args": ["--config /tmp/x"], "expect": false},
            {"name": "reject_short_flag", "args": ["-K"], "expect": false},
            {"name": "reject_space", "args": ["http://example.com/a b"], "expect": false},
            {"name": "reject_crlf", "args": ["http://example.com/a\r\nX-Inject: 1"], "expect": false},
            {"name": "reject_nul", "args": ["http://example.com/a\u{0000}b"], "expect": false},
            {"name": "reject_empty_host", "args": ["http:///path"], "expect": false},
            {"name": "reject_empty", "args": [""], "expect": false}
        ]))
        .unwrap(),
    )
    .unwrap();
    let (ok_u, tu) = run_dado(&[
        "test",
        &http_mod,
        "--fn",
        "validate_http_url",
        "--cases",
        &url_cases.to_string_lossy(),
    ]);
    assert!(ok_u, "validate_http_url unit tests failed: {}", tu);
    assert_eq!(tu["passed"], 11);
    assert_eq!(tu["failed"], 0);

    let hdr_cases = tmp.path().join("hdr_cases.json");
    std::fs::write(
        &hdr_cases,
        serde_json::to_string(&serde_json::json!([
            {"name": "custom_ok", "args": ["X-Custom-Header", "hello world"], "expect": true},
            {"name": "auth_ok", "args": ["Authorization", "Bearer tok_123"], "expect": true},
            {"name": "empty_val_ok", "args": ["X-Empty", ""], "expect": true},
            {"name": "empty_name", "args": ["", "v"], "expect": false},
            {"name": "space_in_name", "args": ["Bad Name", "v"], "expect": false},
            {"name": "colon_in_name", "args": ["Bad:Name", "v"], "expect": false},
            {"name": "crlf_in_val", "args": ["X-Bad", "a\r\nb"], "expect": false},
            {"name": "lf_in_val", "args": ["X-Bad", "a\nb"], "expect": false},
            {"name": "nul_in_val", "args": ["X-Bad", "a\u{0000}b"], "expect": false}
        ]))
        .unwrap(),
    )
    .unwrap();
    let (ok_h, th) = run_dado(&[
        "test",
        &http_mod,
        "--fn",
        "validate_header_pair",
        "--cases",
        &hdr_cases.to_string_lossy(),
    ]);
    assert!(ok_h, "validate_header_pair unit tests failed: {}", th);
    assert_eq!(th["passed"], 9);
    assert_eq!(th["failed"], 0);

    // 3. `parse_curl_response`: 100 Continue + 302 redirect + final 200 OK headers, literal HTTP/ body, and HTTP_TOO_LARGE
    let multi_raw = concat!(
        "HTTP/1.1 100 Continue\r\n\r\n",
        "HTTP/1.1 302 Found\r\nLocation: /final\r\nX-Stale: old\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Trace: abc\r\nX-Multi: one\r\nX-Multi: two\r\n\r\n",
        "{\"ok\":true}\n__DADO_HTTP_META__:200"
    );
    let (ok_p1, tp1) = run_dado(&[
        "test",
        &http_mod,
        "--fn",
        "parse_curl_response",
        "--args",
        &serde_json::to_string(&serde_json::json!([multi_raw, 1024])).unwrap(),
    ]);
    assert!(ok_p1, "parse_curl_response redirect test failed: {}", tp1);
    assert_eq!(tp1["out"]["ok"], true);
    assert_eq!(tp1["out"]["status"], 200);
    assert_eq!(tp1["out"]["body"], "{\"ok\":true}");
    assert_eq!(tp1["out"]["headers"]["content-type"], "application/json");
    assert_eq!(tp1["out"]["headers"]["x-trace"], "abc");
    assert_eq!(tp1["out"]["headers"]["x-multi"], "one, two");
    assert!(tp1["out"]["headers"].get("x-stale").is_none());

    let literal_http_body = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\nHTTP/1.1 literal body\n__DADO_HTTP_META__:200";
    let (ok_p2, tp2) = run_dado(&[
        "test",
        &http_mod,
        "--fn",
        "parse_curl_response",
        "--args",
        &serde_json::to_string(&serde_json::json!([literal_http_body, 1024])).unwrap(),
    ]);
    assert!(ok_p2, "parse_curl_response literal HTTP body failed: {}", tp2);
    assert_eq!(tp2["out"]["body"], "HTTP/1.1 literal body");

    let oversized_raw = "HTTP/1.1 200 OK\r\n\r\n0123456789\n__DADO_HTTP_META__:200";
    let (ok_p3, tp3) = run_dado(&[
        "test",
        &http_mod,
        "--fn",
        "parse_curl_response",
        "--args",
        &serde_json::to_string(&serde_json::json!([oversized_raw, 5])).unwrap(),
    ]);
    assert!(ok_p3, "parse_curl_response max_bytes test failed: {}", tp3);
    assert_eq!(tp3["out"]["err"], "HTTP_TOO_LARGE");
}

#[test]
fn test_v081_http_fetch_local_server_vm_and_native_aot() {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    fn read_http_req(stream: &mut TcpStream) -> Option<(String, String, Vec<(String, String)>, String)> {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            match stream.read(&mut chunk) {
                Ok(0) => return None,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) => return None,
            }
        };
        let header_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
        let mut lines = header_str.split("\r\n");
        let req_line = lines.next()?;
        let mut parts = req_line.split_whitespace();
        let method = parts.next()?.to_string();
        let path = parts.next()?.to_string();

        let mut headers = Vec::new();
        let mut content_len: usize = 0;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                let vt = v.trim().to_string();
                if kl == "content-length" {
                    content_len = vt.parse::<usize>().unwrap_or(0);
                }
                headers.push((kl, vt));
            }
        }
        let body_start = header_end + 4;
        while buf.len() < body_start + content_len {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) => break,
            }
        }
        let end = (body_start + content_len).min(buf.len());
        let body = String::from_utf8_lossy(&buf[body_start..end]).to_string();
        Some((method, path, headers, body))
    }

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local test http server");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let hits = Arc::new(AtomicUsize::new(0));
    let stop_bg = Arc::clone(&stop);
    let hits_bg = Arc::clone(&hits);

    let server_thread = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_bg.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else { continue };
            if stop_bg.load(Ordering::SeqCst) {
                break;
            }
            let Some((method, path, req_headers, req_body)) = read_http_req(&mut stream) else {
                continue;
            };
            hits_bg.fetch_add(1, Ordering::SeqCst);

            let resp = match (method.as_str(), path.as_str()) {
                ("GET", "/hello") => {
                    let body = r#"{"greeting":"hello","pkg":"@http"}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Dado-Test: from-local\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                }
                ("HEAD", "/hello") => {
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Head-Only: yes\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                }
                ("GET", "/redirect") => {
                    "HTTP/1.1 302 Found\r\nLocation: /hello\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                }
                ("POST", "/echo") => {
                    let tag = req_headers
                        .iter()
                        .find(|(k, _)| k == "x-client-tag")
                        .map(|(_, v)| v.as_str())
                        .unwrap_or("none");
                    let ct = req_headers
                        .iter()
                        .find(|(k, _)| k == "content-type")
                        .map(|(_, v)| v.as_str())
                        .unwrap_or("");
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Echo-Tag: {}\r\nX-Req-Ct: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        tag,
                        ct,
                        req_body.len(),
                        req_body
                    )
                }
                _ => {
                    let body = r#"{"error":"not_found"}"#;
                    format!(
                        "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                }
            };
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Write);
        }
    });

    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let fetch_main = workspace_root()
        .join("examples/http_fetch/main.dado")
        .to_string_lossy()
        .to_string();

    // 1. VM (`dado run`): GET /hello, GET /redirect, POST /echo, HEAD /hello
    let url_hello = format!("{}/hello", base_url);
    let url_redir = format!("{}/redirect", base_url);
    let url_echo = format!("{}/echo", base_url);
    let post_body = r#"{"msg":"dado","n":42}"#;
    let post_headers = r#"{"X-Client-Tag":"parity-check"}"#;

    let (ok_g, vm_get) = run_dado(&["run", &fetch_main, "--url", &url_hello]);
    assert!(ok_g, "VM GET /hello failed: {}", vm_get);
    assert_eq!(vm_get["out"]["ok"], true);
    assert_eq!(vm_get["out"]["status"], 200);
    assert_eq!(vm_get["out"]["headers"]["x-dado-test"], "from-local");
    assert_eq!(vm_get["out"]["json"]["greeting"], "hello");
    assert_eq!(vm_get["out"]["json"]["pkg"], "@http");

    let (ok_r, vm_redir) = run_dado(&["run", &fetch_main, "--url", &url_redir]);
    assert!(ok_r, "VM GET /redirect failed: {}", vm_redir);
    assert_eq!(vm_redir["out"]["ok"], true);
    assert_eq!(vm_redir["out"]["status"], 200);
    assert_eq!(vm_redir["out"]["headers"]["x-dado-test"], "from-local");
    assert_eq!(vm_redir["out"]["json"]["greeting"], "hello");

    let (ok_p, vm_post) = run_dado(&[
        "run",
        &fetch_main,
        "--url",
        &url_echo,
        "--method",
        "POST",
        "--body",
        post_body,
        "--headers",
        post_headers,
    ]);
    assert!(ok_p, "VM POST /echo failed: {}", vm_post);
    assert_eq!(vm_post["out"]["ok"], true);
    assert_eq!(vm_post["out"]["status"], 200);
    assert_eq!(vm_post["out"]["headers"]["x-echo-tag"], "parity-check");
    assert_eq!(vm_post["out"]["headers"]["x-req-ct"], "application/json");
    assert_eq!(vm_post["out"]["json"], serde_json::json!({"msg": "dado", "n": 42}));

    let (ok_hd, vm_head) = run_dado(&[
        "run",
        &fetch_main,
        "--url",
        &url_hello,
        "--method",
        "HEAD",
    ]);
    assert!(ok_hd, "VM HEAD /hello failed: {}", vm_head);
    assert_eq!(vm_head["out"]["ok"], true);
    assert_eq!(vm_head["out"]["status"], 200);
    assert_eq!(vm_head["out"]["headers"]["x-head-only"], "yes");
    assert_eq!(vm_head["out"]["body"], "");

    // 2. Security guards (must reject BEFORE hitting local server / curl)
    let hits_before_guard = hits.load(Ordering::SeqCst);
    let (ok_file, v_file) = run_dado(&["run", &fetch_main, "--url", "file:///etc/passwd"]);
    assert!(!ok_file);
    assert_eq!(v_file["code"], "HTTP_INVALID_URL", "expected HTTP_INVALID_URL: {}", v_file);

    let (ok_flag, v_flag) = run_dado(&["run", &fetch_main, "--url", "--config /tmp/x"]);
    assert!(!ok_flag);
    assert_eq!(v_flag["code"], "HTTP_INVALID_URL", "expected HTTP_INVALID_URL: {}", v_flag);

    let (ok_crlf, v_crlf) = run_dado(&[
        "run",
        &fetch_main,
        "--url",
        &url_hello,
        "--headers",
        "{\"X-Bad\":\"a\\r\\nb\"}",
    ]);
    assert!(!ok_crlf);
    assert_eq!(v_crlf["code"], "HTTP_INVALID_HEADER", "expected HTTP_INVALID_HEADER: {}", v_crlf);
    assert_eq!(
        hits.load(Ordering::SeqCst),
        hits_before_guard,
        "rejected URL/header must never reach the HTTP server"
    );

    // 3. Native C99 AOT build (`dado build --native`) -> 100% parity against the same local server!
    let tmp = tempfile::tempdir().unwrap();
    let bin_path = tmp.path().join(if cfg!(windows) { "http_fetch.exe" } else { "http_fetch" });
    let (ok_b, bres) = run_dado(&[
        "build",
        &fetch_main,
        "--native",
        "-o",
        &bin_path.to_string_lossy(),
    ]);
    assert!(ok_b, "http_fetch --native build failed: {}", bres);
    assert_eq!(bres["mode"], "native");
    assert_eq!(bres["modules"], 2);

    let (ok_ng, nat_get, _) = run_native_bin(&bin_path, &["--url", &url_hello]);
    assert!(ok_ng, "native GET /hello failed: {}", nat_get);
    assert_eq!(nat_get["out"], vm_get["out"]);

    let (ok_nr, nat_redir, _) = run_native_bin(&bin_path, &["--url", &url_redir]);
    assert!(ok_nr, "native GET /redirect failed: {}", nat_redir);
    assert_eq!(nat_redir["out"], vm_redir["out"]);

    let (ok_np, nat_post, _) = run_native_bin(
        &bin_path,
        &[
            "--url",
            &url_echo,
            "--method",
            "POST",
            "--body",
            post_body,
            "--headers",
            post_headers,
        ],
    );
    assert!(ok_np, "native POST /echo failed: {}", nat_post);
    assert_eq!(nat_post["out"], vm_post["out"]);

    let hits_before_nat_guard = hits.load(Ordering::SeqCst);
    let (ok_nfile, vn_file, _) = run_native_bin(&bin_path, &["--url", "file:///etc/passwd"]);
    assert!(!ok_nfile);
    assert_eq!(vn_file["code"], "HTTP_INVALID_URL", "native expected HTTP_INVALID_URL: {}", vn_file);

    let (ok_ncrlf, vn_crlf, _) = run_native_bin(
        &bin_path,
        &["--url", &url_hello, "--headers", "{\"X-Bad\":\"a\\r\\nb\"}"],
    );
    assert!(!ok_ncrlf);
    assert_eq!(vn_crlf["code"], "HTTP_INVALID_HEADER", "native expected HTTP_INVALID_HEADER: {}", vn_crlf);
    assert_eq!(hits.load(Ordering::SeqCst), hits_before_nat_guard);

    // Cleanly shut down background test server
    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server_thread.join();
}

#[test]
fn test_v014_algebraic_effects_vm_vs_native_full_parity() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    let eff_p = root.join("eff.dado");
    std::fs::write(
        &eff_p,
        r#"effect Log {
  emit(msg: str) -> any
}

effect Config {
  get(key: str) -> str
}

effect Abort {
  stop(reason: str) -> int
}

effect Task {
  yield_val(v: int) -> int
}
"#,
    )
    .unwrap();

    let main_p = root.join("main.dado");
    std::fs::write(
        &main_p,
        r#"use "./eff.dado" { Log, Config, Abort, Task }

fn greet_worker(name: str) -> str with Log, Config {
  let prefix = Config.get(key: "prefix")
  f"start:{name}" |> Log.emit()
  Log.emit(msg: f"prefix={prefix}")
  f"{prefix}:{name}"
}

fn task_a() -> int with Task {
  let x1 = Task.yield_val(10)
  let x2 = Task.yield_val(30)
  x1 + x2
}

fn task_b() -> int with Task {
  let y1 = Task.yield_val(20)
  let y2 = Task.yield_val(40)
  y1 + y2
}

cell effects_suite {
  in  { user: str = "ada" }
  out {
    nested_res: str,
    nested_logs: list<str>,
    around_val: int,
    around_logs: list<str>,
    abort_val: int,
    abort_logs: list<str>,
    sched_trace: list<int>,
    sched_total: int,
    ctx_ok: int
  }
  run {
    // 1. Nested 2-layer handle (inner Config, outer Log) + colorless fn with + pipe + !? inside body
    let mut nested_logs: list<str> = []
    let nested_res = handle {
      let inner_r = handle {
        let g = greet_worker(user)
        let recovered = (err("soft_err", "ok") !? "fallback")
        f"{g}|{recovered}"
      } with {
        Config.get(key, resume) => {
          Log.emit(f"cfg:{key}")
          resume("HELLO")
        }
      }
      Log.emit("outer_done")
      inner_r
    } with {
      Log.emit(msg, resume) => {
        nested_logs.push(msg)
        resume(none)
      }
    }

    // 2. Around-interception (before + resume + after transform)
    let mut around_logs: list<str> = []
    let around_val = handle {
      let a = Config.get("x")
      let b = Config.get("y")
      if a == "X" && b == "Y" { 7 } else { 0 }
    } with {
      Config.get(k, resume) => {
        around_logs.push(f"before:{k}")
        let r = resume(txt.upper(k))
        around_logs.push(f"after:{k}:{r}")
        r * 10
      }
    }

    // 3. Early abort (omitting resume)
    let mut abort_logs: list<str> = []
    let abort_val = handle {
      let mut local_x = 1
      local_x = local_x + 1
      let _never = Abort.stop(f"halt:{local_x}")
      999
    } with {
      Abort.stop(reason, _resume) => {
        abort_logs.push(reason)
        ret -42
      }
    }

    // 4. Mini colorless cooperative multi-task event-loop scheduler (zero async/await!)
    let mut sched_trace: list<int> = []
    let mut queue: list<any> = []
    let mut started_b = false
    let sched_total = handle {
      task_a()
    } with {
      Task.yield_val(v, resume) => {
        sched_trace.push(v)
        queue.push(resume)
        if !started_b {
          started_b = true
          handle {
            task_b()
          } with {
            Task.yield_val(vb, resumeb) => {
              sched_trace.push(vb)
              queue.push(resumeb)
              let next_k = queue[0]
              queue = queue[1..]
              let ra = next_k(vb + 1)
              if queue.len > 0 {
                let rem_k = queue[0]
                queue = queue[1..]
                ra + rem_k(100)
              } else {
                ra
              }
            }
          }
        } else {
          let next_k = queue[0]
          queue = queue[1..]
          next_k(v + 1)
        }
      }
    }

    // 5. Contextual keyword non-regression: `handle`, `effect`, `with` as ordinary variables & fields
    let handle = true
    let effect = 7
    let with = 3
    let rec = { handle:, effect:, with: }
    let ctx_ok = if handle { rec.effect + rec.with } else { 0 }

    {
      nested_res:,
      nested_logs:,
      around_val:,
      around_logs:,
      abort_val:,
      abort_logs:,
      sched_trace:,
      sched_total:,
      ctx_ok:
    }
  }
}
"#,
    )
    .unwrap();

    let main_s = main_p.to_string_lossy().to_string();

    // 1. Static check passes
    let (ok_c, chk) = run_dado(&["check", &main_s]);
    assert!(ok_c && chk["ok"] == true, "effects_suite check failed: {}", chk);

    // 2. Run on Rust VM
    let (ok_vm, vm_v) = run_dado(&["run", &main_s, "--user", "grace"]);
    assert!(ok_vm && vm_v["ok"] == true, "VM run failed: {}", vm_v);
    let vm_out = &vm_v["out"];
    assert_eq!(vm_out["nested_res"], "HELLO:grace|fallback");
    assert_eq!(
        vm_out["nested_logs"],
        serde_json::json!(["cfg:prefix", "start:grace", "prefix=HELLO", "outer_done"])
    );
    assert_eq!(vm_out["around_val"], 700);
    assert_eq!(
        vm_out["around_logs"],
        serde_json::json!(["before:x", "before:y", "after:y:7", "after:x:70"])
    );
    assert_eq!(vm_out["abort_val"], -42);
    assert_eq!(vm_out["abort_logs"], serde_json::json!(["halt:2"]));
    assert_eq!(vm_out["sched_trace"], serde_json::json!([10, 20, 30, 40]));
    assert_eq!(vm_out["sched_total"], 193);
    assert_eq!(vm_out["ctx_ok"], 10);

    // 3. Emit C99 + compile with strict `-Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC`
    let emitted_c = root.join("effects_suite.c");
    let (em_ok, em_v) = run_dado(&["build", &main_s, "--emit-c", &emitted_c.to_string_lossy()]);
    assert!(em_ok && em_v["ok"] == true, "emit-c failed: {}", em_v);

    let cc = find_test_c_compiler();
    let dbg_bin = root.join(if cfg!(windows) {
        "effects_suite_dbg.exe"
    } else {
        "effects_suite_dbg"
    });
    let mut cmd = Command::new(&cc);
    cmd.args([
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    #[cfg(windows)]
    cmd.arg("-Wl,--stack,16777216");
    cmd.arg("-o").arg(&dbg_bin).arg(&emitted_c);
    #[cfg(not(windows))]
    cmd.arg("-lm");
    let cc_out = cmd.output().expect("failed to compile effects_suite_dbg");
    assert!(
        cc_out.status.success(),
        "effects_suite -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let (ok_dbg, dbg_v, dbg_err) = run_native_bin(&dbg_bin, &["--user", "grace"]);
    assert!(
        !dbg_err.contains("DADO_RT_LEAK") && !dbg_err.contains("DADO_RT_DOUBLE_FREE"),
        "memory bug under DADO_RT_DEBUG_ALLOC:\n{}",
        dbg_err
    );
    assert!(ok_dbg && dbg_v["ok"] == true, "native dbg run failed: {}", dbg_v);
    assert_eq!(
        dbg_v["out"], vm_v["out"],
        "VM vs Native AOT mismatch!\nVM: {}\nNative: {}",
        vm_v["out"], dbg_v["out"]
    );

    // 4. Also verify `dado build --native` end-to-end
    let nat_bin = root.join(if cfg!(windows) {
        "effects_suite_nat.exe"
    } else {
        "effects_suite_nat"
    });
    let (bn_ok, bn_v) = run_dado(&["build", &main_s, "--native", "-o", &nat_bin.to_string_lossy()]);
    assert!(bn_ok && bn_v["ok"] == true, "dado build --native failed: {}", bn_v);
    let (ok_nat, nat_v, _) = run_native_bin(&nat_bin, &["--user", "grace"]);
    assert!(ok_nat && nat_v["out"] == vm_v["out"], "native parity mismatch: {}", nat_v);
}

#[test]
fn test_v014_effects_raii_abort_errors_ide_and_debug_alloc() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // =========================================================================
    // 1. Early abort deterministic RAII DadoHandle dtor + nested abort + runtime errors
    //    under strict `-Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC` (0 leaks, 0 double-free)
    // =========================================================================
    let raii_dir = root.join("raii_proj");
    let pkg_dir = raii_dir.join("packages").join("raiiext");
    let nat_dir = pkg_dir.join("native");
    std::fs::create_dir_all(&nat_dir).unwrap();

    std::fs::write(
        raii_dir.join("dado.toml"),
        r#"[project]
name = "raii-eff"
entry = "main.dado"

[packages]
raiiext = { path = "./packages/raiiext" }
"#,
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join("dado.toml"),
        r#"[project]
name = "raiiext"
entry = "mod.dado"

[extern]
c_sources = ["./native/raiiext.c"]
"#,
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join("mod.dado"),
        r#"@extern(abi: "c", symbol: "eff_open_counter", cap: "host.raii")
fn eff_open_counter() -> handle<Counter>!

@extern(abi: "c", symbol: "eff_drop_count", cap: "host.raii")
fn eff_drop_count() -> int
"#,
    )
    .unwrap();
    let raii_c = nat_dir.join("raiiext.c");
    std::fs::write(
        &raii_c,
        r#"#include "dado_extern.h"
#include <stdlib.h>

static int64_t g_eff_drops = 0;

static void eff_counter_dtor(void* p) {
    g_eff_drops++;
    free(p);
}

DadoVal eff_open_counter(void) {
    int* p = (int*)malloc(sizeof(int));
    *p = 42;
    return dado_ext_ok(dado_ext_handle_new("Counter", p, eff_counter_dtor));
}

DadoVal eff_drop_count(void) {
    return dado_ext_int(g_eff_drops);
}
"#,
    )
    .unwrap();

    let raii_main = raii_dir.join("main.dado");
    std::fs::write(
        &raii_main,
        r#"use "@raiiext" { eff_open_counter, eff_drop_count }

effect Abort {
  stop(msg: str) -> int
}

effect Inner {
  ping() -> int
}

cell raii_abort_cell {
  cap host.raii
  out {
    drops_before: int,
    drops_after_abort: int,
    drops_after_nested_abort: int,
    abort_code: int
  }
  run {
    let drops_before = eff_drop_count()
    let abort_code = handle {
      let h = eff_open_counter()?
      let _tag = str(h)
      let _x = Abort.stop("early")
      1
    } with {
      Abort.stop(_m, _k) => -7
    }
    let drops_after_abort = eff_drop_count()

    let _nested = handle {
      let h_outer = eff_open_counter()?
      let _so = str(h_outer)
      handle {
        let h_inner = eff_open_counter()?
        let _si = str(h_inner)
        let _y = Abort.stop("deep_abort")
        2
      } with {
        Inner.ping(k) => k(10)
      }
    } with {
      Abort.stop(_m, _k) => -9
    }
    let drops_after_nested_abort = eff_drop_count()

    {
      drops_before:,
      drops_after_abort:,
      drops_after_nested_abort:,
      abort_code:
    }
  }
}
"#,
    )
    .unwrap();

    let raii_c_out = raii_dir.join("raii_emitted.c");
    let (em_ok, em_v) = run_dado_in(
        &raii_dir,
        &[
            "build",
            &raii_main.to_string_lossy(),
            "--emit-c",
            &raii_c_out.to_string_lossy(),
        ],
    );
    assert!(em_ok && em_v["ok"] == true, "raii emit-c failed: {}", em_v);

    let rt_include = workspace_root().join("crates/dado-cli/src/runtime_c");
    let cc = find_test_c_compiler();
    let raii_bin = raii_dir.join(if cfg!(windows) {
        "raii_dbg.exe"
    } else {
        "raii_dbg"
    });
    let mut cmd = Command::new(&cc);
    cmd.args([
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    cmd.arg("-I").arg(&rt_include);
    #[cfg(windows)]
    cmd.arg("-Wl,--stack,16777216");
    cmd.arg("-o").arg(&raii_bin).arg(&raii_c_out).arg(&raii_c);
    #[cfg(not(windows))]
    cmd.arg("-lm");
    let cc_out = cmd.output().expect("failed to compile raii_dbg");
    assert!(
        cc_out.status.success(),
        "raii_dbg -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let (ok_r, rv, rerr) = run_native_bin(&raii_bin, &[]);
    assert!(
        !rerr.contains("DADO_RT_LEAK") && !rerr.contains("DADO_RT_DOUBLE_FREE"),
        "DADO_RT_DEBUG_ALLOC leak/double-free on abort:\n{}",
        rerr
    );
    assert!(ok_r && rv["ok"] == true, "raii_dbg run failed: {}", rv);
    assert_eq!(rv["out"]["drops_before"], 0);
    assert_eq!(rv["out"]["drops_after_abort"], 1);
    assert_eq!(rv["out"]["drops_after_nested_abort"], 3);
    assert_eq!(rv["out"]["abort_code"], -7);

    // =========================================================================
    // 2. Runtime hard-fault parity (VM vs Native AOT + -DDADO_RT_DEBUG_ALLOC):
    //    EFF001 (unhandled), EFF002 (double resume, not swallowed by !?),
    //    EFF003 (expired resume, HOF map suspend, to_json(any_cont), cell boundary)
    // =========================================================================
    let rt_err_p = root.join("rt_eff_errors.dado");
    std::fs::write(
        &rt_err_p,
        r#"effect Log {
  emit(msg: str) -> int
}

fn box_any(x: any) -> any { x }

cell err_cases {
  cap Log
  in  { mode: str = "unhandled" }
  out { v: any }
  run {
    if mode == "unhandled" {
      let x = Log.emit("oops") !? 0
      ret { v: x }
    }
    if mode == "double_resume" {
      let x = handle {
        Log.emit("hi")
      } with {
        Log.emit(_m, resume) => {
          let a = resume(1)
          let b = (resume(2) !? 0)
          a + b
        }
      }
      ret { v: x }
    }
    if mode == "expired" {
      let mut saved: any = none
      let _r = handle {
        Log.emit("save")
      } with {
        Log.emit(_m, resume) => {
          saved = resume
          0
        }
      }
      let out = (saved(42) !? 0)
      ret { v: out }
    }
    if mode == "hof_map" {
      let x = handle {
        let ys = [1, 2] |> map(n => Log.emit(str(n)))
        ys.len
      } with {
        Log.emit(_m, resume) => resume(1)
      }
      ret { v: x }
    }
    if mode == "to_json" {
      let x = handle {
        Log.emit("ser")
      } with {
        Log.emit(_m, resume) => {
          let wrapped = box_any(resume)
          let _j = data.to_json(wrapped) !? "swallowed"
          0
        }
      }
      ret { v: x }
    }
    if mode == "cell_boundary" {
      let mut leaked: any = none
      let _r = handle {
        Log.emit("leak")
      } with {
        Log.emit(_m, resume) => {
          leaked = box_any(resume)
          0
        }
      }
      ret { v: leaked }
    }
    { v: "ok" }
  }
}
"#,
    )
    .unwrap();
    let rt_err_s = rt_err_p.to_string_lossy().to_string();
    let (ok_chk_rt, chk_rt) = run_dado(&["check", &rt_err_s]);
    assert!(ok_chk_rt && chk_rt["ok"] == true, "rt_eff_errors check failed: {}", chk_rt);

    let rt_c_out = root.join("rt_eff_errors.c");
    let (ok_em_rt, em_rt) = run_dado(&["build", &rt_err_s, "--emit-c", &rt_c_out.to_string_lossy()]);
    assert!(ok_em_rt && em_rt["ok"] == true, "rt_eff_errors emit-c failed: {}", em_rt);
    let rt_bin = root.join(if cfg!(windows) {
        "rt_eff_errors_dbg.exe"
    } else {
        "rt_eff_errors_dbg"
    });
    let mut cmd2 = Command::new(&cc);
    cmd2.args([
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    #[cfg(windows)]
    cmd2.arg("-Wl,--stack,16777216");
    cmd2.arg("-o").arg(&rt_bin).arg(&rt_c_out);
    #[cfg(not(windows))]
    cmd2.arg("-lm");
    let cc2 = cmd2.output().expect("failed to compile rt_eff_errors_dbg");
    assert!(
        cc2.status.success(),
        "rt_eff_errors_dbg compile failed:\n{}",
        String::from_utf8_lossy(&cc2.stderr)
    );

    for (mode, want_code) in [
        ("unhandled", "EFF001"),
        ("double_resume", "EFF002"),
        ("expired", "EFF003"),
        ("hof_map", "EFF003"),
        ("to_json", "EFF003"),
        ("cell_boundary", "EFF003"),
    ] {
        let (ok_vm, vm_v) = run_dado(&["run", &rt_err_s, "--mode", mode]);
        assert!(
            !ok_vm && vm_v["ok"] == false && vm_v["code"] == want_code,
            "VM mode '{}' expected {}, got: {}",
            mode,
            want_code,
            vm_v
        );
        let (ok_n, nat_v, nat_err) = run_native_bin(&rt_bin, &["--mode", mode]);
        assert!(
            !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
            "leak/double-free in mode '{}':\n{}",
            mode,
            nat_err
        );
        assert!(
            !ok_n && nat_v["ok"] == false && nat_v["code"] == want_code,
            "Native mode '{}' expected {}, got: {}",
            mode,
            want_code,
            nat_v
        );
    }

    // =========================================================================
    // 3. Static diagnostic checks: EFF001, MUT001, ISO002, ISO003, EFF003, DUP001, TYP002, SYN005
    // =========================================================================
    let static_cases = [
        (
            "st_eff001.dado",
            "effect Log { emit(m: str) -> any }\ncell c { out { x: int } run { Log.emit(\"a\")\n { x: 1 } } }\n",
            "EFF001",
        ),
        (
            "st_mut001.dado",
            "effect Log { emit(m: str) -> any }\ncell c { out { x: int } run { let mut n = 0\n handle { n = 1\n Log.emit(\"a\")\n n } with { Log.emit(_m, k) => k(none) }\n { x: n } } }\n",
            "MUT001",
        ),
        (
            "st_iso002.dado",
            "effect Log { emit(m: str) -> any }\nwire w { out { x: int } Log.emit(\"a\")\n { x: 1 } }\n",
            "ISO002",
        ),
        (
            "st_iso003_fn.dado",
            "effect Log { emit(m: str) -> any }\nfn pure_bad() -> int { Log.emit(\"a\")\n 1 }\ncell c { out { x: int } run { { x: pure_bad() } } }\n",
            "ISO003",
        ),
        (
            "st_iso003_def.dado",
            "effect Config { get(k: str) -> int }\ncell c { in { x: int = Config.get(\"a\") } out { y: int } run { { y: x } } }\n",
            "ISO003",
        ),
        (
            "st_eff003_json.dado",
            "effect Log { emit(m: str) -> any }\ncell c { out { s: str } run { let r = handle { Log.emit(\"a\")\n \"ok\" } with { Log.emit(_m, k) => data.to_json(k) !? \"\" }\n { s: r } } }\n",
            "EFF003",
        ),
        (
            "st_dup001.dado",
            "effect Log { emit(m: str) -> any }\ncell c { out { x: int } run { let r = handle { Log.emit(\"a\")\n 1 } with { Log.emit(_m, k) => k(none), Log.emit(_m2, k2) => k2(none) }\n { x: r } } }\n",
            "DUP001",
        ),
        (
            "st_typ002_resume.dado",
            "effect Config { get(k: str) -> int }\ncell c { out { x: int } run { let r = handle { Config.get(\"a\") } with { Config.get(_k, resume) => resume(\"not_int\") }\n { x: r } } }\n",
            "TYP002",
        ),
        (
            "st_syn005_ext.dado",
            "effect Log { emit(m: str) -> any }\n@extern(abi: \"c\", symbol: \"foo_ext\", cap: \"host.x\")\nfn foo_ext() -> int with Log\n",
            "SYN005",
        ),
    ];
    for (fname, src, want_code) in static_cases {
        let p = root.join(fname);
        std::fs::write(&p, src).unwrap();
        let (ok, res) = run_dado(&["check", &p.to_string_lossy()]);
        assert!(!ok && res["ok"] == false, "{} should fail check: {}", fname, res);
        let diags = res["diagnostics"].as_array().expect("diagnostics array");
        assert!(
            diags.iter().any(|d| d["code"] == want_code),
            "{} expected {}, got: {}",
            fname,
            want_code,
            res
        );
    }

    // =========================================================================
    // 4. Toolchain & IDE closed loop: `dado fix` idempotency, `map`, `def`, `refs`, `inspect`, `refactor rename`
    // =========================================================================
    let ide_dir = root.join("ide_eff_proj");
    std::fs::create_dir_all(&ide_dir).unwrap();
    let ide_eff = ide_dir.join("eff.dado");
    let ide_main = ide_dir.join("main.dado");
    std::fs::write(
        &ide_eff,
        "effect Log {\n  emit(msg: str) -> any\n}\n",
    )
    .unwrap();
    std::fs::write(
        &ide_main,
        r#"use "./eff.dado" { Log }

fn say(s: str) -> int with Log {
  Log.emit(s)
  s.len
}

cell demo {
  out { n: int, logs: list<str> }
  run {
    let mut logs: list<str> = []
    let n = handle {
      say("hello")
    } with {
      Log.emit(msg, resume) => {
        logs.push(msg)
        resume(none)
      }
    }
    { n:, logs: }
  }
}
"#,
    )
    .unwrap();
    let ide_main_s = ide_main.to_string_lossy().to_string();

    // 4a. `dado fix` idempotency
    let (ok_f1, f1) = run_dado(&["fix", &ide_main_s]);
    assert!(ok_f1 && f1["ok"] == true, "dado fix #1 failed: {}", f1);
    let src_after_1 = std::fs::read_to_string(&ide_main).unwrap();
    let eff_after_1 = std::fs::read_to_string(&ide_eff).unwrap();
    let (ok_f2, f2) = run_dado(&["fix", &ide_main_s]);
    assert!(ok_f2 && f2["ok"] == true, "dado fix #2 failed: {}", f2);
    assert_eq!(std::fs::read_to_string(&ide_main).unwrap(), src_after_1, "dado fix main not idempotent");
    assert_eq!(std::fs::read_to_string(&ide_eff).unwrap(), eff_after_1, "dado fix eff not idempotent");

    // 4b. `dado map`, `def`, `refs`, `inspect`
    let (ok_m, map_v) = run_dado(&["map", &ide_main_s]);
    assert!(ok_m, "map failed: {}", map_v);
    assert!(
        map_v["effects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap_or("").contains("Log(emit)")),
        "map missing Log(emit): {}",
        map_v
    );

    let (ok_d1, d1) = run_dado(&["def", &ide_main_s, "Log"]);
    assert!(ok_d1 && d1["defs"][0]["kind"] == "effect", "def Log failed: {}", d1);
    let (ok_d2, d2) = run_dado(&["def", &ide_main_s, "Log.emit"]);
    assert!(ok_d2 && d2["defs"][0]["kind"] == "effect_op", "def Log.emit failed: {}", d2);

    let (ok_rf, rf_v) = run_dado(&["refs", &ide_main_s, "Log"]);
    assert!(
        ok_rf && rf_v["count"].as_u64().unwrap_or(0) >= 4,
        "refs Log expected >=4 hits (use, with, perform, handle_clause), got: {}",
        rf_v
    );

    let (ok_i1, i1) = run_dado(&["inspect", &ide_main_s, "Log"]);
    assert!(ok_i1 && i1["kind"] == "effect", "inspect Log failed: {}", i1);
    let (ok_i2, i2) = run_dado(&["inspect", &ide_main_s, "Log.emit"]);
    assert!(ok_i2 && i2["kind"] == "effect_op", "inspect Log.emit failed: {}", i2);
    let (ok_i3, i3) = run_dado(&["inspect", &ide_main_s, "say"]);
    assert!(
        ok_i3 && i3["kind"] == "fn" && i3["effects"] == serde_json::json!(["Log"]),
        "inspect say failed: {}",
        i3
    );

    // 4c. `dado refactor rename Log AuditLog --apply` + post-rename check & run
    let (ok_rn, rn_v) = run_dado(&["refactor", "rename", &ide_main_s, "Log", "AuditLog", "--apply"]);
    assert!(ok_rn && rn_v["mode"] == "apply", "rename Log->AuditLog failed: {}", rn_v);
    assert!(std::fs::read_to_string(&ide_eff).unwrap().contains("effect AuditLog"));
    let main_renamed = std::fs::read_to_string(&ide_main).unwrap();
    assert!(main_renamed.contains("with AuditLog"), "fn with not renamed: {}", main_renamed);
    assert!(main_renamed.contains("AuditLog.emit"), "effect op / handle clause not renamed: {}", main_renamed);

    let (ok_rc, rc_v) = run_dado(&["check", &ide_main_s]);
    assert!(ok_rc && rc_v["ok"] == true, "post-rename check failed: {}", rc_v);
    let (ok_rr, rr_v) = run_dado(&["run", &ide_main_s]);
    assert!(
        ok_rr && rr_v["out"]["n"] == 5 && rr_v["out"]["logs"] == serde_json::json!(["hello"]),
        "post-rename run failed: {}",
        rr_v
    );
}

#[test]
fn test_v014_audit_p0_p1_p2_all_regressions() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let cc = find_test_c_compiler();

    let compile_dbg = |src_path: &std::path::Path, stem: &str| -> std::path::PathBuf {
        let src_s = src_path.to_string_lossy().to_string();
        let (ok_chk, chk_v) = run_dado(&["check", &src_s]);
        assert!(ok_chk && chk_v["ok"] == true, "{} check failed: {}", stem, chk_v);

        let c_out = root.join(format!("{}.c", stem));
        let (ok_em, em_v) = run_dado(&["build", &src_s, "--emit-c", &c_out.to_string_lossy()]);
        assert!(ok_em && em_v["ok"] == true, "{} emit-c failed: {}", stem, em_v);

        let bin = root.join(if cfg!(windows) {
            format!("{}_dbg.exe", stem)
        } else {
            format!("{}_dbg", stem)
        });
        let mut cmd = Command::new(&cc);
        cmd.args([
            "-std=c99",
            "-O2",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-Wno-unused-function",
            "-DDADO_RT_DEBUG_ALLOC",
        ]);
        #[cfg(windows)]
        cmd.arg("-Wl,--stack,16777216");
        cmd.arg("-o").arg(&bin).arg(&c_out);
        #[cfg(not(windows))]
        cmd.arg("-lm");
        let out = cmd.output().expect("failed to compile debug C99 binary");
        assert!(
            out.status.success(),
            "{} C99 compile failed:\n{}",
            stem,
            String::from_utf8_lossy(&out.stderr)
        );
        bin
    };

    // =========================================================================
    // 1. [P0-1] Nested E1/E2 clause suspends outer Fiber F1; resuming inner F2
    //    continuation from outer clause MUST return EFF003 (zero UAF / leak)
    // =========================================================================
    let p01_p = root.join("reg_p01_uaf.dado");
    std::fs::write(
        &p01_p,
        r#"effect E1 { pause(k: any) -> int }
effect E2 { step() -> int }

cell p01_uaf {
  out { out: int }
  run {
    let mut x = 10
    let res = handle {
      let mut y = 20
      handle {
        E2.step() + 1
      } with {
        E2.step(r2) => {
          y = y + 1
          E1.pause(r2)
        }
      }
    } with {
      E1.pause(k2, _r1) => {
        x = x + 1
        k2(5)
      }
    }
    { out: res + x }
  }
}
"#,
    )
    .unwrap();
    let p01_bin = compile_dbg(&p01_p, "reg_p01");
    let (ok_vm, vm_v) = run_dado(&["run", &p01_p.to_string_lossy()]);
    assert!(
        !ok_vm && vm_v["ok"] == false && vm_v["code"] == "EFF003",
        "P0-1 VM expected EFF003, got: {}",
        vm_v
    );
    let (ok_n, nat_v, nat_err) = run_native_bin(&p01_bin, &[]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P0-1 leak/double-free:\n{}",
        nat_err
    );
    assert!(
        !ok_n && nat_v["ok"] == false && nat_v["code"] == "EFF003",
        "P0-1 Native expected EFF003, got: {}",
        nat_v
    );

    // =========================================================================
    // 2. [P0-2] E0/E1/E2 3-level nesting + deep_resume(5, r0) frame relocation:
    //    clause owner_frame_idx stays exact (zero Panic, zero wrong-frame R/W)
    // =========================================================================
    let p02_p = root.join("reg_p02_reloc.dado");
    std::fs::write(
        &p02_p,
        r#"effect E0 { shift() -> int }
effect E1 { bump(d: int) -> int }
effect E2 { ping(v: int) -> int }

fn deep_resume(n: int, k: any, v: int) -> int {
  if n <= 0 {
    k(v)
  } else {
    1 + deep_resume(n: n - 1, k:, v:)
  }
}

cell p02_reloc {
  out { total: int, c0: int }
  run {
    let mut c0 = 100
    let total = handle {
      let mut c1 = 10
      let inner = handle {
        let mut c2 = 1
        let leaf = handle {
          let a = E1.bump(3)
          let b = E2.ping(a)
          c2 + b
        } with {
          E2.ping(v, r2) => {
            c2 = c2 + 2
            let extra = E1.bump(v)
            c2 = c2 + 5
            r2(extra + c2)
          }
        }
        leaf + c1
      } with {
        E1.bump(d, r1) => {
          c1 = c1 + d
          let shifted = E0.shift()
          c1 = c1 + 1
          r1(shifted + d + c1)
        }
      }
      inner + c1
    } with {
      E0.shift(r0) => {
        c0 = c0 + 10
        deep_resume(n: 5, k: r0, v: 7)
      }
    }
    { total:, c0: }
  }
}
"#,
    )
    .unwrap();
    let p02_bin = compile_dbg(&p02_p, "reg_p02");
    let (ok_vm, vm_v) = run_dado(&["run", &p02_p.to_string_lossy()]);
    assert!(ok_vm && vm_v["ok"] == true, "P0-2 VM failed: {}", vm_v);
    let (ok_n, nat_v, nat_err) = run_native_bin(&p02_bin, &[]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P0-2 leak/double-free:\n{}",
        nat_err
    );
    assert!(ok_n && nat_v["ok"] == true, "P0-2 Native failed: {}", nat_v);
    assert_eq!(vm_v["out"], nat_v["out"], "P0-2 VM vs Native mismatch");

    // =========================================================================
    // 3. [P0-3] Closure-wrapped handle clause read-before-shadow (`let x = x + 1`)
    //    and conditional branch shadow (`if c { let x = 1 } else { x }`)
    // =========================================================================
    let p03_p = root.join("reg_p03_shadow.dado");
    std::fs::write(
        &p03_p,
        r#"effect E { ask(c: bool) -> int }

cell p03_shadow {
  out { a: int, b: int }
  run {
    let x = 40
    let make = flag => handle {
      E.ask(flag)
    } with {
      E.ask(c, r) => {
        let y = if c {
          let x = 1
          x
        } else {
          x
        }
        let x = x + 2
        r(y + x)
      }
    }
    { a: make(false), b: make(true) }
  }
}
"#,
    )
    .unwrap();
    let p03_bin = compile_dbg(&p03_p, "reg_p03");
    let (ok_vm, vm_v) = run_dado(&["run", &p03_p.to_string_lossy()]);
    assert!(ok_vm && vm_v["ok"] == true, "P0-3 VM failed: {}", vm_v);
    assert_eq!(vm_v["out"]["a"], 82, "P0-3 VM a mismatch: {}", vm_v);
    assert_eq!(vm_v["out"]["b"], 43, "P0-3 VM b mismatch: {}", vm_v);
    let (ok_n, nat_v, nat_err) = run_native_bin(&p03_bin, &[]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P0-3 leak/double-free:\n{}",
        nat_err
    );
    assert!(ok_n && nat_v["ok"] == true, "P0-3 Native failed: {}", nat_v);
    assert_eq!(vm_v["out"], nat_v["out"], "P0-3 VM vs Native mismatch");

    // =========================================================================
    // 4. [P1-1] Soft error `?` propagation inside handle body & clauses:
    //    direct passthrough, outer `!?` catch, Around `let v = r(none); v + 1`,
    //    clause `?` abort cleanup, and plain value return `err("x")` untouched
    // =========================================================================
    let p11_p = root.join("reg_p11_try.dado");
    std::fs::write(
        &p11_p,
        r#"effect Ping { ping() -> any }

cell p11_try {
  in  { mode: str = "all_ok" }
  out { out: any }
  run {
    if mode == "body_direct" {
      let v = handle {
        let _x = err("E_BODY")?
        1
      } with {
        Ping.ping(r) => r(none)
      }
      ret { out: v + 100 }
    }
    if mode == "around_direct" {
      let v = handle {
        let _p = Ping.ping()
        let _x = err("E_AROUND")?
        1
      } with {
        Ping.ping(r) => {
          let w = r(none)
          w + 10
        }
      }
      ret { out: v }
    }
    if mode == "clause_direct" {
      let v = handle {
        let _p = Ping.ping()
        1
      } with {
        Ping.ping(_r) => {
          let _x = err("E_CLAUSE")?
          2
        }
      }
      ret { out: v }
    }
    let caught_body = (handle {
      let _x = err("E_CATCH")?
      1
    } with {
      Ping.ping(r) => r(none)
    }) !? 77
    let caught_around = (handle {
      let _p = Ping.ping()
      let _x = err("E_AROUND_C")?
      1
    } with {
      Ping.ping(r) => {
        let w = r(none)
        w + 1
      }
    }) !? 88
    let caught_clause = (handle {
      let _p = Ping.ping()
      1
    } with {
      Ping.ping(_r) => {
        let _x = err("E_CLAUSE_C")?
        2
      }
    }) !? 99
    let plain_around_res = handle {
      let _p = Ping.ping()
      if false { ok("ok") } else { err("E_PLAIN") }
    } with {
      Ping.ping(r) => {
        let w = r(none)
        match w {
          err(e) => ok(f"plain:{e.code}"),
          _ => ok("unexpected")
        }
      }
    }
    let plain_val = match plain_around_res {
      ok(s) => s,
      err(e) => f"err:{e.code}"
    }
    let plain_direct_res = handle {
      err("E_PLAIN2")
    } with {
      Ping.ping(r) => r(none)
    }
    let plain_direct = match plain_direct_res {
      err(e) => f"direct:{e.code}",
      _ => "unexpected"
    }
    {
      out: {
        caught_body:,
        caught_around:,
        caught_clause:,
        plain_val:,
        plain_direct:
      }
    }
  }
}
"#,
    )
    .unwrap();
    let p11_bin = compile_dbg(&p11_p, "reg_p11");
    let p11_s = p11_p.to_string_lossy().to_string();

    let (ok_vm, vm_v) = run_dado(&["run", &p11_s, "--mode", "all_ok"]);
    assert!(ok_vm && vm_v["ok"] == true, "P1-1 all_ok VM failed: {}", vm_v);
    assert_eq!(vm_v["out"]["out"]["caught_body"], 77);
    assert_eq!(vm_v["out"]["out"]["caught_around"], 88);
    assert_eq!(vm_v["out"]["out"]["caught_clause"], 99);
    assert_eq!(vm_v["out"]["out"]["plain_val"], "plain:E_PLAIN");
    assert_eq!(vm_v["out"]["out"]["plain_direct"], "direct:E_PLAIN2");
    let (ok_n, nat_v, nat_err) = run_native_bin(&p11_bin, &["--mode", "all_ok"]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P1-1 all_ok leak/double-free:\n{}",
        nat_err
    );
    assert!(ok_n && nat_v["ok"] == true, "P1-1 all_ok Native failed: {}", nat_v);
    assert_eq!(vm_v["out"], nat_v["out"], "P1-1 all_ok VM vs Native mismatch");

    for (mode, want_code) in [
        ("body_direct", "E_BODY"),
        ("around_direct", "E_AROUND"),
        ("clause_direct", "E_CLAUSE"),
    ] {
        let (ok_vm, vm_v) = run_dado(&["run", &p11_s, "--mode", mode]);
        assert!(
            !ok_vm && vm_v["ok"] == false && vm_v["code"] == want_code,
            "P1-1 VM mode '{}' expected {}, got: {}",
            mode,
            want_code,
            vm_v
        );
        let (ok_n, nat_v, nat_err) = run_native_bin(&p11_bin, &["--mode", mode]);
        assert!(
            !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
            "P1-1 mode '{}' leak/double-free:\n{}",
            mode,
            nat_err
        );
        assert!(
            !ok_n && nat_v["ok"] == false && nat_v["code"] == want_code,
            "P1-1 Native mode '{}' expected {}, got: {}",
            mode,
            want_code,
            nat_v
        );
    }

    // =========================================================================
    // 5. [P1-2] `wire` handle calling child `cell` that performs effect MUST
    //    fail EFF003 (cannot penetrate cell/wire isolation boundary)
    // =========================================================================
    let p12_p = root.join("reg_p12_iso.dado");
    std::fs::write(
        &p12_p,
        r#"effect Log { emit(m: str) -> int }

cell leaf {
  cap Log
  out { v: int }
  run {
    let n = Log.emit("from_cell")
    { v: n }
  }
}

wire main_wire {
  out { v: int }
  run {
    let r = handle {
      let c = leaf()?
      c.v
    } with {
      Log.emit(_m, r) => r(42)
    }
    { v: r }
  }
}
"#,
    )
    .unwrap();
    let p12_bin = compile_dbg(&p12_p, "reg_p12");
    let (ok_vm, vm_v) = run_dado(&["run", &p12_p.to_string_lossy()]);
    assert!(
        !ok_vm && vm_v["ok"] == false && vm_v["code"] == "EFF003",
        "P1-2 VM expected EFF003, got: {}",
        vm_v
    );
    let (ok_n, nat_v, nat_err) = run_native_bin(&p12_bin, &[]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P1-2 leak/double-free:\n{}",
        nat_err
    );
    assert!(
        !ok_n && nat_v["ok"] == false && nat_v["code"] == "EFF003",
        "P1-2 Native expected EFF003, got: {}",
        nat_v
    );

    // =========================================================================
    // 6. [P1-3] `s = s + r(tag)` inside handle clause evaluates strictly
    //    left-to-right (outputs "A2", never "B2")
    // =========================================================================
    let p13_p = root.join("reg_p13_eval_order.dado");
    std::fs::write(
        &p13_p,
        r#"effect E { emit(tag: str) -> str }

cell p13_order {
  out { out: str }
  run {
    let mut s = "A"
    let _res = handle {
      let _x = E.emit("1")
      E.emit("2")
    } with {
      E.emit(tag, r) => {
        if tag == "1" {
          s = s + r("x")
          s
        } else {
          s = "B"
          r("2")
        }
      }
    }
    { out: s }
  }
}
"#,
    )
    .unwrap();
    let p13_bin = compile_dbg(&p13_p, "reg_p13");
    let (ok_vm, vm_v) = run_dado(&["run", &p13_p.to_string_lossy()]);
    assert!(ok_vm && vm_v["ok"] == true, "P1-3 VM failed: {}", vm_v);
    assert_eq!(vm_v["out"]["out"], "A2", "P1-3 VM expected A2: {}", vm_v);
    let (ok_n, nat_v, nat_err) = run_native_bin(&p13_bin, &[]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P1-3 leak/double-free:\n{}",
        nat_err
    );
    assert!(ok_n && nat_v["ok"] == true, "P1-3 Native failed: {}", nat_v);
    assert_eq!(nat_v["out"]["out"], "A2", "P1-3 Native expected A2: {}", nat_v);

    // =========================================================================
    // 7. [P2-1] Nested Fiber forwarding deep-stack resume triggers VM004
    //    in both VM and Native (zero leaks / double-free)
    // =========================================================================
    let p21_p = root.join("reg_p21_depth.dado");
    std::fs::write(
        &p21_p,
        r#"effect Outer { ping() -> int }
effect Inner { noop() -> int }

fn dive(n: int) -> int with Outer {
  if n <= 0 {
    Outer.ping()
  } else {
    1 + dive(n - 1)
  }
}

fn deep_resume(n: int, k: any) -> int {
  if n <= 0 {
    k(1)
  } else {
    1 + deep_resume(n: n - 1, k:)
  }
}

cell p21_depth {
  out { out: int }
  run {
    let r = handle {
      handle {
        dive(60)
      } with {
        Inner.noop(k) => k(0)
      }
    } with {
      Outer.ping(k) => deep_resume(n: 60, k:)
    }
    { out: r }
  }
}
"#,
    )
    .unwrap();
    let p21_bin = compile_dbg(&p21_p, "reg_p21");
    let (ok_vm, vm_v) = run_dado(&["run", &p21_p.to_string_lossy()]);
    assert!(
        !ok_vm && vm_v["ok"] == false && vm_v["code"] == "VM004",
        "P2-1 VM expected VM004, got: {}",
        vm_v
    );
    let (ok_n, nat_v, nat_err) = run_native_bin(&p21_bin, &[]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P2-1 leak/double-free:\n{}",
        nat_err
    );
    assert!(
        !ok_n && nat_v["ok"] == false && nat_v["code"] == "VM004",
        "P2-1 Native expected VM004, got: {}",
        nat_v
    );

    // =========================================================================
    // 8. [P2-2] Duplicate handle clause parameter names emit static DUP001
    //    (both duplicate op params `E.op(x, x, r)` and param == resume `E.op(x, x)`)
    // =========================================================================
    for (fname, src) in [
        (
            "reg_p22_dup_params.dado",
            "effect E { op(a: int, b: int) -> int }\ncell c { out { v: int } run { let r = handle { E.op(a: 1, b: 2) } with { E.op(x, x, r) => r(x) }\n { v: r } } }\n",
        ),
        (
            "reg_p22_dup_resume.dado",
            "effect E { op(a: int) -> int }\ncell c { out { v: int } run { let r = handle { E.op(1) } with { E.op(x, x) => x(1) }\n { v: r } } }\n",
        ),
    ] {
        let p = root.join(fname);
        std::fs::write(&p, src).unwrap();
        let (ok, res) = run_dado(&["check", &p.to_string_lossy()]);
        assert!(!ok && res["ok"] == false, "{} should fail DUP001: {}", fname, res);
        let diags = res["diagnostics"].as_array().expect("diagnostics array");
        assert!(
            diags.iter().any(|d| d["code"] == "DUP001"),
            "{} expected DUP001, got: {}",
            fname,
            res
        );
    }
}

#[test]
fn test_v014_official_lens_package_check_unit_and_native() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = workspace_root();
    let lens_mod = ws.join("packages/lens/mod.dado").to_string_lossy().to_string();
    let scanner_mod = ws.join("packages/lens/scanner.dado").to_string_lossy().to_string();

    // 1. Strict `dado check` on `packages/lens/mod.dado` (0 diagnostics, 0 repairs)
    let (ok_chk, chk_v) = run_dado(&["check", &lens_mod]);
    assert!(ok_chk && chk_v["ok"] == true, "packages/lens/mod.dado check failed: {}", chk_v);
    assert_eq!(chk_v["diagnostics"].as_array().unwrap().len(), 0, "lens diags: {}", chk_v);
    assert_eq!(chk_v["repairs"].as_array().unwrap().len(), 0, "lens repairs: {}", chk_v);

    // 2. Pure-fn unit tests on `packages/lens/scanner.dado`
    // 2a. `scan_line_braces`: Rust lifetimes ('a / '_ / 'static), char literals ('{', '\''), strings, comments
    let brace_cases = tmp.path().join("brace_cases.json");
    std::fs::write(
        &brace_cases,
        serde_json::to_string(&serde_json::json!([
            {
                "name": "rust_lifetime_not_char",
                "args": ["fn foo<'a>(s: &'a str, st: &mut VmState<'_>) {", false],
                "expect": {"delta": 1, "opens": 1, "closes": 0, "in_block_comment": false}
            },
            {
                "name": "char_brace_and_escape",
                "args": ["if ch == '{' || ch == '\\'' { /* { */ }", false],
                "expect": {"delta": 0, "opens": 1, "closes": 1, "in_block_comment": false}
            },
            {
                "name": "string_braces_and_open_block_comment",
                "args": ["let s = \"{{{\"; /* unclosed {", false],
                "expect": {"delta": 0, "opens": 0, "closes": 0, "in_block_comment": true}
            },
            {
                "name": "close_block_comment_then_brace",
                "args": ["still comment } */ }", true],
                "expect": {"delta": -1, "opens": 0, "closes": 1, "in_block_comment": false}
            }
        ]))
        .unwrap(),
    )
    .unwrap();
    let (ok_br, br_v) = run_dado(&[
        "test",
        &scanner_mod,
        "--fn",
        "scan_line_braces",
        "--cases",
        &brace_cases.to_string_lossy(),
    ]);
    assert!(ok_br && br_v["failed"] == 0 && br_v["passed"] == 4, "scan_line_braces failed: {}", br_v);

    // 2b. `scan_outline` across .dado, .rs, .c
    let dado_sample = "// ===\n// Core API\n// ===\ntype Box<T> = { v: T }\neffect Log {\n  emit(m: str) -> any\n}\n@extern(abi: \"c\", symbol: \"c_ping\", cap: \"host.p\")\nfn ping() -> int\nfn helper(x: int) -> int {\n  x + 1\n}\ncell run_it {\n  out { v: int }\n  run {\n    { v: 1 }\n  }\n}\n";
    let (ok_od, od_v) = run_dado(&[
        "test",
        &scanner_mod,
        "--fn",
        "scan_outline",
        "--args",
        &serde_json::to_string(&serde_json::json!([dado_sample, "dado", "", ""])).unwrap(),
    ]);
    assert!(ok_od && od_v["ok"] == true, "dado outline test failed: {}", od_v);
    let od_syms = od_v["out"].as_array().unwrap();
    assert!(od_syms.iter().any(|s| s["kind"] == "section" && s["name"] == "Core API"), "missing section: {:?}", od_syms);
    assert!(od_syms.iter().any(|s| s["kind"] == "type" && s["name"] == "Box"), "missing type Box: {:?}", od_syms);
    assert!(od_syms.iter().any(|s| s["kind"] == "effect" && s["name"] == "Log" && s["start_line"] == 5 && s["end_line"] == 7), "missing effect Log: {:?}", od_syms);
    assert!(od_syms.iter().any(|s| s["kind"] == "extern_fn" && s["name"] == "ping" && s["start_line"] == 8 && s["end_line"] == 9), "missing extern_fn ping: {:?}", od_syms);
    assert!(od_syms.iter().any(|s| s["kind"] == "fn" && s["name"] == "helper" && s["start_line"] == 10 && s["end_line"] == 12), "missing fn helper: {:?}", od_syms);
    assert!(od_syms.iter().any(|s| s["kind"] == "cell" && s["name"] == "run_it" && s["start_line"] == 13 && s["end_line"] == 18), "missing cell run_it: {:?}", od_syms);

    let rust_sample = "struct Unit;\ntrait T {\n    fn decl_only(&self) -> i32;\n}\nimpl T for Unit {\n    #[inline]\n    fn decl_only(&self) -> i32 {\n        let _s = r#\"fn fake_inside_raw() {}\"#;\n        42\n    }\n}\nmacro_rules! mk {\n    () => { 1 };\n}\n";
    let (ok_or, or_v) = run_dado(&[
        "test",
        &scanner_mod,
        "--fn",
        "scan_outline",
        "--args",
        &serde_json::to_string(&serde_json::json!([rust_sample, "rust", "", ""])).unwrap(),
    ]);
    assert!(ok_or && or_v["ok"] == true, "rust outline test failed: {}", or_v);
    let or_syms = or_v["out"].as_array().unwrap();
    assert!(or_syms.iter().any(|s| s["kind"] == "struct" && s["name"] == "Unit" && s["end_line"] == 1), "missing Unit: {:?}", or_syms);
    assert!(or_syms.iter().any(|s| s["kind"] == "fn" && s["name"] == "decl_only" && s["start_line"] == 6 && s["end_line"] == 10), "missing impl fn decl_only: {:?}", or_syms);
    assert!(!or_syms.iter().any(|s| s["name"] == "fake_inside_raw"), "raw string leaked fn: {:?}", or_syms);
    assert!(or_syms.iter().any(|s| s["kind"] == "macro" && s["name"] == "mk" && s["start_line"] == 12 && s["end_line"] == 14), "missing macro mk: {:?}", or_syms);

    let c_sample = "/* ===\n * SECTION 1: Demo\n * === */\ntypedef struct Node {\n    int v;\n} Node;\nstatic int fwd_only(int x);\nstatic inline int real_fn(int x) {\n    return x + 1;\n}\n";
    let (ok_oc, oc_v) = run_dado(&[
        "test",
        &scanner_mod,
        "--fn",
        "scan_outline",
        "--args",
        &serde_json::to_string(&serde_json::json!([c_sample, "c", "", ""])).unwrap(),
    ]);
    assert!(ok_oc && oc_v["ok"] == true, "c outline test failed: {}", oc_v);
    let oc_syms = oc_v["out"].as_array().unwrap();
    assert!(oc_syms.iter().any(|s| s["kind"] == "section" && s["name"] == "SECTION 1: Demo"), "missing C section: {:?}", oc_syms);
    assert!(oc_syms.iter().any(|s| s["kind"] == "struct" && s["name"] == "Node" && s["start_line"] == 4 && s["end_line"] == 6), "missing C struct Node: {:?}", oc_syms);
    assert!(!oc_syms.iter().any(|s| s["name"] == "fwd_only"), "forward decl should be skipped: {:?}", oc_syms);
    assert!(oc_syms.iter().any(|s| s["kind"] == "fn" && s["name"] == "real_fn" && s["start_line"] == 8 && s["end_line"] == 10), "missing C fn real_fn: {:?}", oc_syms);

    // 2c. `find_refs`: strict word-boundary match
    let ref_src = "let foo_bar = 1\nlet x = foo(foo_bar)\nlet bar_foo = 2\n";
    let (ok_rf, rf_v) = run_dado(&[
        "test",
        &scanner_mod,
        "--fn",
        "find_refs",
        "--args",
        &serde_json::to_string(&serde_json::json!([ref_src, "foo", 10])).unwrap(),
        "--expect",
        &serde_json::to_string(&serde_json::json!([{"line": 2, "text": "let x = foo(foo_bar)"}])).unwrap(),
    ]);
    assert!(ok_rf && rf_v["passed"] == 1 && rf_v["failed"] == 0, "find_refs failed: {}", rf_v);

    // 2d. `replace_symbol`: rejects unbalanced braces & unclosed block comments
    let (ok_bad, bad_v) = run_dado(&[
        "test",
        &scanner_mod,
        "--fn",
        "replace_symbol",
        "--args",
        &serde_json::to_string(&serde_json::json!([dado_sample, "dado", "helper", 1, "fn helper(x: int) -> int {\n  x + 2"])).unwrap(),
    ]);
    assert!(ok_bad && bad_v["out"]["ok"] == false, "expected bad braces rejected: {}", bad_v);

    // 3. Compile native `dado-lens` and test on real repo files + temp replace roundtrip
    let nat_bin = tmp.path().join(if cfg!(windows) {
        "dado_lens_test.exe"
    } else {
        "dado_lens_test"
    });
    let (bn_ok, bn_v) = run_dado(&["build", &lens_mod, "--native", "-o", &nat_bin.to_string_lossy()]);
    assert!(bn_ok && bn_v["ok"] == true, "lens native build failed: {}", bn_v);

    let rt_h_path = tmp.path().join("dado_rt_amalgamated.h");
    std::fs::write(&rt_h_path, read_amalgamated_dado_rt_h(&ws)).unwrap();
    let rt_h = rt_h_path.to_string_lossy().to_string();
    let (ok_sec, sec_v, _) = run_native_bin(&nat_bin, &["--op", "outline", "--file", &rt_h, "--kind", "section"]);
    assert!(ok_sec && sec_v["out"]["ok"] == true, "native outline amalgamated dado_rt.h failed: {}", sec_v);
    assert!(sec_v["out"]["count"].as_u64().unwrap() >= 10, "expected >=10 sections in amalgamated dado_rt.h: {}", sec_v);
    let rt_part0 = ws.join("crates/dado-cli/src/runtime_c/parts/00_prelude_alloc_value.h").to_string_lossy().to_string();
    let (ok_p0, p0_v, _) = run_native_bin(&nat_bin, &["--op", "outline", "--file", &rt_part0, "--kind", "section"]);
    assert!(ok_p0 && p0_v["out"]["ok"] == true && p0_v["out"]["count"].as_u64().unwrap() >= 1, "native outline runtime_c part failed: {}", p0_v);

    let vm_rs = ws.join("crates/dado-lang/src/vm.rs").to_string_lossy().to_string();
    let (ok_sl, sl_v, _) = run_native_bin(&nat_bin, &["--op", "slice", "--file", &vm_rs, "--symbol", "exec_call_unit"]);
    assert!(ok_sl && sl_v["out"]["ok"] == true, "native slice vm.rs failed: {}", sl_v);
    let sliced_code = sl_v["out"]["slice"].as_str().unwrap();
    assert!(sliced_code.contains("fn exec_call_unit(") && sliced_code.trim_end().ends_with('}'), "unexpected slice: {}", sliced_code);

    // Temp file replace dry-run + apply
    let edit_p = tmp.path().join("edit_me.dado");
    std::fs::write(&edit_p, "fn a() -> int {\r\n  1\r\n}\r\nfn b() -> int {\r\n  2\r\n}\r\n").unwrap();
    let edit_s = edit_p.to_string_lossy().to_string();
    let (ok_dry, dry_v, _) = run_native_bin(
        &nat_bin,
        &["--op", "replace", "--file", &edit_s, "--symbol", "a", "--replacement", "fn a() -> int {\n  99\n}"],
    );
    assert!(ok_dry && dry_v["out"]["ok"] == true && dry_v["out"]["applied"] == false, "dry-run failed: {}", dry_v);
    assert!(std::fs::read_to_string(&edit_p).unwrap().contains("  1\r\n"), "dry-run should not write disk");

    let (ok_app, app_v, _) = run_native_bin(
        &nat_bin,
        &["--op", "replace", "--file", &edit_s, "--symbol", "a", "--replacement", "fn a() -> int {\n  99\n}", "--apply", "true"],
    );
    assert!(ok_app && app_v["out"]["ok"] == true && app_v["out"]["applied"] == true, "apply failed: {}", app_v);
    let updated = std::fs::read_to_string(&edit_p).unwrap();
    assert!(updated.contains("  99\r\n") && updated.contains("fn b()"), "apply content/CRLF mismatch: {:?}", updated);
}
