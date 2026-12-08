mod common;
use common::*;

#[test]
fn test_v011_hex_bin_literals_and_bitwise_vm_vs_native() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Hex/Binary literals + all 6 bitwise ops + precedence + nested generics + pure unboxed fn parity
    let src = r#"
fn mix_unboxed(a: int, b: int, shift: int) -> int {
  let mask = 0xFF_00_FF
  let bits = 0b1100_1010
  let t1 = (a & mask) | (b ^ bits)
  let t2 = (t1 << shift) >> 1
  ~t2 ^ a
}

fn bad_shift_unboxed(x: int, s: int) -> int {
  x << s
}

cell bitwise_suite {
  in  { flags: int = 0x10, mode: str = "ok" }
  out {
    hex_max: int,
    bin_val: int,
    prec_cmp: bool,
    prec_shift_add: int,
    bitnot_zero: int,
    bitnot_0f: int,
    sar_min_1: int,
    sar_min_63: int,
    unboxed_res: int,
    nested_gen: list<list<int>>,
    nested_and_shr: int
  }
  run {
    if mode == "shl_neg_unboxed" {
      let v = bad_shift_unboxed(1, -1) !? 999
      ret { hex_max: v, bin_val: 0, prec_cmp: false, prec_shift_add: 0, bitnot_zero: 0, bitnot_0f: 0, sar_min_1: 0, sar_min_63: 0, unboxed_res: 0, nested_gen: [], nested_and_shr: 0 }
    }
    if mode == "shl_64_unboxed" {
      let v = bad_shift_unboxed(1, 64) !? 999
      ret { hex_max: v, bin_val: 0, prec_cmp: false, prec_shift_add: 0, bitnot_zero: 0, bitnot_0f: 0, sar_min_1: 0, sar_min_63: 0, unboxed_res: 0, nested_gen: [], nested_and_shr: 0 }
    }
    if mode == "shr_64_boxed" {
      let any_one: any = 1
      let v = (any_one >> 64) !? 999
      ret { hex_max: v, bin_val: 0, prec_cmp: false, prec_shift_add: 0, bitnot_zero: 0, bitnot_0f: 0, sar_min_1: 0, sar_min_63: 0, unboxed_res: 0, nested_gen: [], nested_and_shr: 0 }
    }
    if mode == "shl_neg_boxed" {
      let any_one: any = 1
      let v = (any_one << -1) !? 999
      ret { hex_max: v, bin_val: 0, prec_cmp: false, prec_shift_add: 0, bitnot_zero: 0, bitnot_0f: 0, sar_min_1: 0, sar_min_63: 0, unboxed_res: 0, nested_gen: [], nested_and_shr: 0 }
    }
    let hex_max = 0x7FFF_FFFF_FFFF_FFFF
    let bin_val = 0B1010_0101 + 0X10
    let prec_cmp = flags & 0x0F == 0
    let prec_shift_add = 1 << 1 + 1
    let bitnot_zero = ~0
    let bitnot_0f = ~0x0F
    let i64_min = 1 << 63
    let sar_min_1 = i64_min >> 1
    let sar_min_63 = i64_min >> 63
    let unboxed_res = mix_unboxed(0x1234_5678, 0x00AB_CDEF, 3)
    let nested_gen: list<list<int>> = data.from_json<list<list<int>>>("[[16,32],[64,128]]")?
    let nested_and_shr = (nested_gen[1][1] >> 2) + (nested_gen[0][1] >> 1)
    { hex_max:, bin_val:, prec_cmp:, prec_shift_add:, bitnot_zero:, bitnot_0f:, sar_min_1:, sar_min_63:, unboxed_res:, nested_gen:, nested_and_shr: }
  }
}
"#;
    let file_p = tmp.path().join("bitwise_v011.dado");
    std::fs::write(&file_p, src).unwrap();
    let file_s = file_p.to_string_lossy().to_string();

    // VM run
    let (vm_ok, vm_val) = run_dado(&["run", &file_s]);
    assert!(vm_ok && vm_val["ok"] == true, "VM bitwise run failed: {}", vm_val);
    assert_eq!(vm_val["out"]["hex_max"], i64::MAX);
    assert_eq!(vm_val["out"]["bin_val"], 0b1010_0101 + 0x10);
    assert_eq!(vm_val["out"]["prec_cmp"], true);
    assert_eq!(vm_val["out"]["prec_shift_add"], 4);
    assert_eq!(vm_val["out"]["bitnot_zero"], -1);
    assert_eq!(vm_val["out"]["bitnot_0f"], -16);
    assert_eq!(vm_val["out"]["sar_min_1"], i64::MIN >> 1);
    assert_eq!(vm_val["out"]["sar_min_63"], -1);
    assert_eq!(vm_val["out"]["nested_and_shr"], (128 >> 2) + (32 >> 1));

    // Native AOT build & run -> bit-exact parity
    let bin_p = tmp.path().join(if cfg!(windows) { "bitwise_v011.exe" } else { "bitwise_v011" });
    let (bld_ok, bld_v) = run_dado(&["build", &file_s, "--native", "-o", &bin_p.to_string_lossy()]);
    assert!(bld_ok, "native build failed: {}", bld_v);
    let (nat_ok, nat_val, nat_err) = run_native_bin(&bin_p, &[]);
    assert!(nat_ok, "native bitwise run failed: {} stderr={}", nat_val, nat_err);
    assert_eq!(nat_val["out"], vm_val["out"], "VM vs Native bitwise output mismatch!");

    // 2. Shift out of range -> hard OVF001 NOT swallowed by `!?` on BOTH unboxed fn & boxed paths, VM & Native!
    for mode in ["shl_neg_unboxed", "shl_64_unboxed", "shr_64_boxed", "shl_neg_boxed"] {
        let (vok, vv) = run_dado(&["run", &file_s, "--mode", mode]);
        assert!(!vok && vv["code"] == "OVF001", "VM mode={} expected OVF001, got {}", mode, vv);
        let (nok, nv, nerr) = run_native_bin(&bin_p, &["--mode", mode]);
        assert!(!nok && nv["code"] == "OVF001", "Native mode={} expected OVF001, got {} stderr={}", mode, nv, nerr);
    }

    // 3. Invalid hex/binary literals -> LEX002
    for bad_lit in ["0x", "0b", "0x_", "0b_", "0x1G", "0b102", "0x8000_0000_0000_0000"] {
        let p = tmp.path().join("bad_lit.dado");
        std::fs::write(&p, format!("cell c {{ out {{ x: int }} run {{ {{ x: {} }} }} }}\n", bad_lit)).unwrap();
        let (ok, v) = run_dado(&["check", &p.to_string_lossy()]);
        assert!(!ok, "expected LEX002 for '{}', got {}", bad_lit, v);
        assert_eq!(v["diagnostics"][0]["code"], "LEX002", "bad_lit='{}': {}", bad_lit, v);
    }

    // 4. Static checker rejects non-int bitwise ops with TYP002
    for bad_expr in ["~true", "\"a\" & 1", "1 | 2.0", "1 << \"x\"", "true >> 1"] {
        let p = tmp.path().join("bad_bit.dado");
        std::fs::write(&p, format!("cell c {{ out {{ x: int }} run {{ {{ x: {} }} }} }}\n", bad_expr)).unwrap();
        let (ok, v) = run_dado(&["check", &p.to_string_lossy()]);
        assert!(!ok, "expected TYP002 for '{}', got {}", bad_expr, v);
        assert_eq!(v["diagnostics"][0]["code"], "TYP002", "bad_expr='{}': {}", bad_expr, v);
    }
}

#[test]
fn test_v011_bytes_zero_copy_perceus_cow_and_16_ops_vm_vs_native() {
    let tmp = tempfile::tempdir().unwrap();
    let src = r#"
cell bytes_suite {
  in  { mode: str = "ok" }
  out {
    empty_len: int,
    alloc_hex: str,
    str_rt: str,
    list_rt: list<int>,
    hex_rt: str,
    b64_rt: str,
    disp_str: str,
    fstr_disp: str,
    slice_syntax: str,
    slice_builtin: str,
    slice_op: str,
    slice_clamped: str,
    snap_after_mut: str,
    mutated_hex: str,
    popped_vals: list<int?>,
    concat_res: str,
    self_concat: str,
    shared_slice_concat: str,
    nested_mut_hex: str,
    nested_pop: int?,
    closure_cow_snap: str,
    loop_sum: int,
    cmp_lt: bool,
    cmp_gt: bool,
    cmp_eq: bool,
    cmp_ne: bool,
    idx_found: int,
    idx_miss: int,
    idx_empty: int,
    hash_eq: bool,
    read_ints: list<int>,
    from_ints: list<str>,
    err_codes: list<str>
  }
  run {
    if mode == "bad_idx_neg" {
      let b = bytes.from_list([1, 2, 3])?
      let _ = b[-1]
      ret { empty_len: 0, alloc_hex: "", str_rt: "", list_rt: [], hex_rt: "", b64_rt: "", disp_str: "", fstr_disp: "", slice_syntax: "", slice_builtin: "", slice_op: "", slice_clamped: "", snap_after_mut: "", mutated_hex: "", popped_vals: [], concat_res: "", self_concat: "", shared_slice_concat: "", nested_mut_hex: "", nested_pop: none, closure_cow_snap: "", loop_sum: 0, cmp_lt: false, cmp_gt: false, cmp_eq: false, cmp_ne: false, idx_found: 0, idx_miss: 0, idx_empty: 0, hash_eq: false, read_ints: [], from_ints: [], err_codes: [] }
    }
    if mode == "bad_idx_oob" {
      let b = bytes.from_list([1, 2, 3])?
      let _ = b[3]
      ret { empty_len: 0, alloc_hex: "", str_rt: "", list_rt: [], hex_rt: "", b64_rt: "", disp_str: "", fstr_disp: "", slice_syntax: "", slice_builtin: "", slice_op: "", slice_clamped: "", snap_after_mut: "", mutated_hex: "", popped_vals: [], concat_res: "", self_concat: "", shared_slice_concat: "", nested_mut_hex: "", nested_pop: none, closure_cow_snap: "", loop_sum: 0, cmp_lt: false, cmp_gt: false, cmp_eq: false, cmp_ne: false, idx_found: 0, idx_miss: 0, idx_empty: 0, hash_eq: false, read_ints: [], from_ints: [], err_codes: [] }
    }
    if mode == "bad_push_val" {
      let mut b = bytes.empty()
      b.push(256)
      ret { empty_len: 0, alloc_hex: "", str_rt: "", list_rt: [], hex_rt: "", b64_rt: "", disp_str: "", fstr_disp: "", slice_syntax: "", slice_builtin: "", slice_op: "", slice_clamped: "", snap_after_mut: "", mutated_hex: "", popped_vals: [], concat_res: "", self_concat: "", shared_slice_concat: "", nested_mut_hex: "", nested_pop: none, closure_cow_snap: "", loop_sum: 0, cmp_lt: false, cmp_gt: false, cmp_eq: false, cmp_ne: false, idx_found: 0, idx_miss: 0, idx_empty: 0, hash_eq: false, read_ints: [], from_ints: [], err_codes: [] }
    }
    if mode == "bad_set_val" {
      let mut b = bytes.alloc(2)?
      b[0] = -1
      ret { empty_len: 0, alloc_hex: "", str_rt: "", list_rt: [], hex_rt: "", b64_rt: "", disp_str: "", fstr_disp: "", slice_syntax: "", slice_builtin: "", slice_op: "", slice_clamped: "", snap_after_mut: "", mutated_hex: "", popped_vals: [], concat_res: "", self_concat: "", shared_slice_concat: "", nested_mut_hex: "", nested_pop: none, closure_cow_snap: "", loop_sum: 0, cmp_lt: false, cmp_gt: false, cmp_eq: false, cmp_ne: false, idx_found: 0, idx_miss: 0, idx_empty: 0, hash_eq: false, read_ints: [], from_ints: [], err_codes: [] }
    }

    let empty = bytes.empty()
    let empty_len = empty.len
    let z = bytes.alloc(4)?
    let alloc_hex = bytes.to_hex(z)

    let hello = bytes.from_str("Hello, Dado!")
    let str_rt = bytes.to_str(hello)?
    let from_l = bytes.from_list([0x00, 0x7F, 0x80, 0xFF])?
    let list_rt = bytes.to_list(from_l)
    let from_h = bytes.from_hex("deADbeEF00ff")?
    let hex_rt = bytes.to_hex(from_h)
    let b64_s = bytes.to_base64(from_h)
    let b64_rt = bytes.to_hex(bytes.from_base64(b64_s)?)
    let disp_str = str(hello)
    let fstr_disp = f"b64={hello}"

    // Zero-copy slicing
    let slice_syntax = bytes.to_str(hello[7..11])?
    let slice_builtin = bytes.to_str(hello |> slice(start: 0, end: 5))?
    let slice_op = bytes.to_str(bytes.slice(data: hello, start: 7))?
    let slice_clamped = bytes.to_str(hello[-5..999])?

    // Perceus rc == 1 in-place mutation + COW isolation on shared snapshot & closure
    let mut buf = bytes.from_list([10, 20, 30])?
    buf[1] = 25
    buf.push(40)
    let snap = buf
    let cap_fn = [1] |> map(_ => bytes.to_hex(buf))
    buf[0] = 99
    buf.push(50)
    let snap_after_mut = bytes.to_hex(snap)
    let mutated_hex = bytes.to_hex(buf)
    let closure_cow_snap = cap_fn[0]

    let mut pbuf = bytes.from_list([7, 8])?
    let p1 = pbuf.pop()
    let p2 = pbuf.pop()
    let p3 = pbuf.pop()
    let popped_vals = [p1, p2, p3]

    // Concatenation (+, bytes.concat, self-concat b = b + b, shared-slice concat)
    let mut ca = bytes.from_hex("0102")?
    ca = ca + bytes.from_hex("0304")?
    let concat_res = bytes.to_hex(bytes.concat([ca, bytes.from_hex("05")?]))
    let mut sc = bytes.from_hex("aabb")?
    sc = sc + sc
    let self_concat = bytes.to_hex(sc)
    let mut sh = bytes.from_hex("11223344")?
    let sub_sh = sh[1..3]
    sh = sh + sub_sh
    let shared_slice_concat = bytes.to_hex(sh)

    // Nested mutable paths: r.buf[i] = v, r.buf.push(v), r.buf.pop()
    let mut rec = { buf: bytes.from_list([1, 2, 3])? }
    rec.buf[1] = 42
    rec.buf.push(99)
    let nested_pop = rec.buf.pop()
    let nested_mut_hex = bytes.to_hex(rec.buf)

    // for x in b
    let mut loop_sum = 0
    for byte_v in from_l {
      loop_sum = loop_sum + byte_v
    }

    // Unsigned bytewise lexicographical comparisons
    let cmp_lt = bytes.from_list([0x7F])? < bytes.from_list([0x80])?
    let cmp_gt = bytes.from_list([1, 2, 0])? > bytes.from_list([1, 2])?
    let cmp_eq = hello[0..5] == bytes.from_str("Hello")
    let cmp_ne = bytes.from_str("a") != bytes.from_str("b")

    // index_of & hash
    let idx_found = bytes.index_of(data: hello, sub: bytes.from_str("Dado"))
    let idx_miss = bytes.index_of(data: hello, sub: bytes.from_str("Nope"))
    let idx_empty = bytes.index_of(data: hello, sub: bytes.empty())
    let hash_eq = bytes.hash(hello) == data.hash("Hello, Dado!")

    // read_int & from_int (1/2/4/8, signed/unsigned, le/be)
    let raw_ints = bytes.from_hex("ff800100feff000000807fffffffffffffff")?
    let read_ints = [
      bytes.read_int(data: raw_ints, offset: 0, width: 1)?,
      bytes.read_int(data: raw_ints, offset: 0, width: 1, signed: true)?,
      bytes.read_int(data: raw_ints, offset: 1, width: 2, signed: false, endian: "le")?,
      bytes.read_int(data: raw_ints, offset: 1, width: 2, signed: false, endian: "be")?,
      bytes.read_int(data: raw_ints, offset: 4, width: 2, signed: true, endian: "le")?,
      bytes.read_int(data: raw_ints, offset: 6, width: 4, signed: true, endian: "le")?,
      bytes.read_int(data: raw_ints, offset: 10, width: 8, signed: true, endian: "be")?
    ]
    let from_ints = [
      bytes.to_hex(bytes.from_int(value: -1, width: 1)?),
      bytes.to_hex(bytes.from_int(value: 0x1234, width: 2, endian: "le")?),
      bytes.to_hex(bytes.from_int(value: 0x1234, width: 2, endian: "be")?),
      bytes.to_hex(bytes.from_int(value: -2, width: 4, endian: "le")?),
      bytes.to_hex(bytes.from_int(value: 0x0102030405060708, width: 8, endian: "be")?)
    ]

    // Soft error codes BYTES001..BYTES005
    let mut err_codes: list<str> = []
    match bytes.alloc(-1) { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.from_list([300]) { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.to_str(bytes.from_hex("fffe")?) { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.from_hex("abc") { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.from_base64("SGVsbG8") { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.from_base64("AB==") { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.read_int(data: raw_ints, offset: 15, width: 4) { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.from_int(value: 1, width: 3) { ok(_) => {}, err(e) => { err_codes.push(e.code) } }

    {
      empty_len:, alloc_hex:, str_rt:, list_rt:, hex_rt:, b64_rt:, disp_str:, fstr_disp:,
      slice_syntax:, slice_builtin:, slice_op:, slice_clamped:, snap_after_mut:, mutated_hex:,
      popped_vals:, concat_res:, self_concat:, shared_slice_concat:, nested_mut_hex:, nested_pop:,
      closure_cow_snap:, loop_sum:, cmp_lt:, cmp_gt:, cmp_eq:, cmp_ne:, idx_found:, idx_miss:,
      idx_empty:, hash_eq:, read_ints:, from_ints:, err_codes:
    }
  }
}
"#;
    let file_p = tmp.path().join("bytes_v011.dado");
    std::fs::write(&file_p, src).unwrap();
    let file_s = file_p.to_string_lossy().to_string();

    let (vm_ok, vm_val) = run_dado(&["run", &file_s]);
    assert!(vm_ok && vm_val["ok"] == true, "VM bytes suite failed: {}", vm_val);
    assert_eq!(vm_val["out"]["empty_len"], 0);
    assert_eq!(vm_val["out"]["alloc_hex"], "00000000");
    assert_eq!(vm_val["out"]["str_rt"], "Hello, Dado!");
    assert_eq!(vm_val["out"]["hex_rt"], "deadbeef00ff");
    assert_eq!(vm_val["out"]["b64_rt"], "deadbeef00ff");
    assert_eq!(vm_val["out"]["disp_str"], "SGVsbG8sIERhZG8h");
    assert_eq!(vm_val["out"]["fstr_disp"], "b64=SGVsbG8sIERhZG8h");
    assert_eq!(vm_val["out"]["slice_syntax"], "Dado");
    assert_eq!(vm_val["out"]["slice_builtin"], "Hello");
    assert_eq!(vm_val["out"]["slice_op"], "Dado!");
    assert_eq!(vm_val["out"]["slice_clamped"], "Hello, Dado!");
    assert_eq!(vm_val["out"]["snap_after_mut"], "0a191e28");
    assert_eq!(vm_val["out"]["mutated_hex"], "63191e2832");
    assert_eq!(vm_val["out"]["closure_cow_snap"], "0a191e28");
    assert_eq!(vm_val["out"]["concat_res"], "0102030405");
    assert_eq!(vm_val["out"]["self_concat"], "aabbaabb");
    assert_eq!(vm_val["out"]["shared_slice_concat"], "112233442233");
    assert_eq!(vm_val["out"]["nested_mut_hex"], "012a03");
    assert_eq!(vm_val["out"]["nested_pop"], 99);
    assert_eq!(vm_val["out"]["loop_sum"], 0 + 0x7F + 0x80 + 0xFF);
    assert_eq!(vm_val["out"]["cmp_lt"], true);
    assert_eq!(vm_val["out"]["cmp_gt"], true);
    assert_eq!(vm_val["out"]["cmp_eq"], true);
    assert_eq!(vm_val["out"]["cmp_ne"], true);
    assert_eq!(vm_val["out"]["idx_found"], 7);
    assert_eq!(vm_val["out"]["idx_miss"], -1);
    assert_eq!(vm_val["out"]["idx_empty"], 0);
    assert_eq!(vm_val["out"]["hash_eq"], true);
    assert_eq!(
        vm_val["out"]["err_codes"],
        serde_json::json!(["BYTES001", "BYTES001", "BYTES002", "BYTES003", "BYTES004", "BYTES004", "BYTES005", "BYTES005"])
    );

    // Native AOT build & run -> byte-exact parity with VM!
    let bin_p = tmp.path().join(if cfg!(windows) { "bytes_v011.exe" } else { "bytes_v011" });
    let (bld_ok, bld_v) = run_dado(&["build", &file_s, "--native", "-o", &bin_p.to_string_lossy()]);
    assert!(bld_ok, "native bytes build failed: {}", bld_v);
    let (nat_ok, nat_val, nat_err) = run_native_bin(&bin_p, &[]);
    assert!(nat_ok, "native bytes run failed: {} stderr={}", nat_val, nat_err);
    assert_eq!(nat_val["out"], vm_val["out"], "VM vs Native bytes suite output mismatch!");

    // Hard runtime faults VM003 (index OOB) & VM002 (byte value out of 0..=255) on BOTH VM & Native!
    for (mode, want_code) in [
        ("bad_idx_neg", "VM003"),
        ("bad_idx_oob", "VM003"),
        ("bad_push_val", "VM002"),
        ("bad_set_val", "VM002"),
    ] {
        let (vok, vv) = run_dado(&["run", &file_s, "--mode", mode]);
        assert!(!vok && vv["code"] == want_code, "VM mode={} expected {}, got {}", mode, want_code, vv);
        let (nok, nv, nerr) = run_native_bin(&bin_p, &["--mode", mode]);
        assert!(!nok && nv["code"] == want_code, "Native mode={} expected {}, got {} stderr={}", mode, want_code, nv, nerr);
    }
}

#[test]
fn test_v011_fs_binary_io_cli_schema_format_ide_and_debug_alloc() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. fs.read_bytes / fs.write_bytes binary round-trip (all 256 bytes 0x00..=0xFF including \0, \r, \n, 0x1A) + CLI schema & Base64 arg
    let bin_io_src = r#"
type Blob = bytes

fn checksum(b: Blob) -> int {
  let mut acc = 0
  for x in b {
    acc = ((acc << 5) ^ (acc >> 2) ^ x) & 0x7FFF_FFFF
  }
  acc
}

cell bin_tool {
  cap fs.read, fs.write
  in  { target: path, payload: Blob }
  out { wrote: int, read_len: int, exact: bool, csum: int, echoed: Blob }
  run {
    let mut full = bytes.empty()
    let mut i = 0
    while i < 256 {
      full.push(i)
      i = i + 1
    }
    let combined = full + payload
    let wr = fs.write_bytes(path: target, data: combined)?
    let rd = fs.read_bytes(path: target)?
    {
      wrote: wr.bytes,
      read_len: rd.len,
      exact: rd == combined,
      csum: checksum(rd),
      echoed: payload
    }
  }
}
"#;
    let io_p = tmp.path().join("bin_tool.dado");
    std::fs::write(&io_p, bin_io_src).unwrap();
    let io_s = io_p.to_string_lossy().to_string();

    // Build native binary
    let io_bin = tmp.path().join(if cfg!(windows) { "bin_tool.exe" } else { "bin_tool" });
    let (bld_ok, bld_v) = run_dado(&["build", &io_s, "--native", "-o", &io_bin.to_string_lossy()]);
    assert!(bld_ok, "native build bin_tool failed: {}", bld_v);

    // 1a. CLI --schema parity (contentEncoding: "base64")
    let (vm_sc_ok, vm_sc) = run_dado(&["run", &io_s, "--schema"]);
    let (nat_sc_ok, nat_sc, nat_sc_err) = run_native_bin(&io_bin, &["--schema"]);
    assert!(vm_sc_ok && nat_sc_ok, "schema failed: vm={} nat={} err={}", vm_sc, nat_sc, nat_sc_err);
    assert_eq!(vm_sc["input"]["properties"]["payload"]["contentEncoding"], "base64");
    assert_eq!(vm_sc["output"]["properties"]["echoed"]["contentEncoding"], "base64");
    assert_eq!(nat_sc, vm_sc, "VM vs Native --schema mismatch for bytes!");

    // 1b. Binary file round-trip + valid Base64 arg ("SGVsbG8=" = "Hello")
    let vm_out_file = tmp.path().join("vm_all256.bin");
    let nat_out_file = tmp.path().join("nat_all256.bin");
    let (vm_ok, vm_res) = run_dado(&["run", &io_s, "--target", &vm_out_file.to_string_lossy(), "--payload", "SGVsbG8="]);
    let (nat_ok, nat_res, nat_err) = run_native_bin(&io_bin, &["--target", &nat_out_file.to_string_lossy(), "--payload", "SGVsbG8="]);
    assert!(vm_ok && vm_res["ok"] == true, "VM bin_tool failed: {}", vm_res);
    assert!(nat_ok && nat_res["ok"] == true, "Native bin_tool failed: {} err={}", nat_res, nat_err);
    assert_eq!(vm_res["out"]["wrote"], 261);
    assert_eq!(vm_res["out"]["read_len"], 261);
    assert_eq!(vm_res["out"]["exact"], true);
    assert_eq!(vm_res["out"]["echoed"], "SGVsbG8=");
    assert_eq!(nat_res["out"], vm_res["out"], "VM vs Native bin_tool output mismatch!");
    assert_eq!(nat_res["ops"], vm_res["ops"], "VM vs Native committed ops mismatch!");
    let vm_disk = std::fs::read(&vm_out_file).unwrap();
    let nat_disk = std::fs::read(&nat_out_file).unwrap();
    assert_eq!(vm_disk.len(), 261);
    assert_eq!(vm_disk, nat_disk, "disk binary files diverged between VM and Native!");
    for b in 0..=255u8 {
        assert_eq!(vm_disk[b as usize], b);
    }

    // 1c. Invalid Base64 CLI input -> IN003 on BOTH VM and Native!
    let (v_bad_ok, v_bad) = run_dado(&["run", &io_s, "--target", &vm_out_file.to_string_lossy(), "--payload", "not!valid"]);
    let (n_bad_ok, n_bad, _) = run_native_bin(&io_bin, &["--target", &nat_out_file.to_string_lossy(), "--payload", "not!valid"]);
    assert!(!v_bad_ok && v_bad["code"] == "IN003", "VM expected IN003, got {}", v_bad);
    assert!(!n_bad_ok && n_bad["code"] == "IN003", "Native expected IN003, got {}", n_bad);

    // 2. `dado fix` round-trip idempotency + `dado check`, `dado map`, `dado def`, `dado refs`, `dado inspect bytes.read_int`
    let fix_p = tmp.path().join("fmt_v011.dado");
    std::fs::write(&fix_p, bin_io_src).unwrap();
    let fix_s = fix_p.to_string_lossy().to_string();
    let (f1_ok, f1_v) = run_dado(&["fix", &fix_s]);
    assert!(f1_ok, "dado fix pass 1 failed: {}", f1_v);
    let after1 = std::fs::read_to_string(&fix_p).unwrap();
    let (f2_ok, f2_v) = run_dado(&["fix", &fix_s]);
    assert!(f2_ok, "dado fix pass 2 failed: {}", f2_v);
    let after2 = std::fs::read_to_string(&fix_p).unwrap();
    assert_eq!(after1, after2, "dado fix is not idempotent on v0.11 bytes+bitwise code!");

    let (chk_ok, chk_v) = run_dado(&["check", &fix_s]);
    assert!(chk_ok, "dado check after fix failed: {}", chk_v);
    let (map_ok, map_v) = run_dado(&["map", &fix_s]);
    assert!(map_ok && map_v["entry"] == "bin_tool", "dado map failed: {}", map_v);
    let (def_ok, def_v) = run_dado(&["def", &fix_s, "Blob"]);
    assert!(def_ok && def_v["count"] == 1, "dado def Blob failed: {}", def_v);
    let (refs_ok, refs_v) = run_dado(&["refs", &fix_s, "Blob"]);
    assert!(refs_ok && refs_v["count"].as_i64().unwrap_or(0) >= 3, "dado refs Blob failed: {}", refs_v);
    let (insp_ok, insp_v) = run_dado(&["inspect", &fix_s, "bytes.read_int"]);
    assert!(insp_ok && insp_v["name"] == "bytes.read_int", "dado inspect bytes.read_int failed: {}", insp_v);

    // 3. C99 strict `-Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC` zero-warning & zero-leak stress test!
    let stress_src = r#"
fn bit_mix(x: int) -> int {
  let a = ((x << 7) ^ (x >> 3)) & 0xFFFF_FFFF
  ~a | (x & 0xFF)
}

cell bytes_stress {
  in  { n: int = 200 }
  out { total_len: int, mix: int, hash: str }
  run {
    let mut acc = bytes.empty()
    let mut i = 0
    while i < n {
      let mut chunk = bytes.alloc(8)?
      chunk[0] = i & 0xFF
      chunk[7] = (~i) & 0xFF
      chunk.push((i * 3) & 0xFF)
      let popped = chunk.pop() ?? 0
      let snap = chunk[1..6]
      chunk[2] = popped & 0xFF
      chunk = chunk + snap
      let mut dup = chunk[0..4]
      dup = dup + dup
      let mut box_r = { b: dup }
      box_r.b.push(i & 0xFF)
      let _ = box_r.b.pop()
      let from_i = bytes.from_int(value: bit_mix(i), width: 4, endian: "be")?
      let rd = bytes.read_int(data: from_i, offset: 0, width: 4, signed: true, endian: "be")?
      let _ = bytes.from_hex(bytes.to_hex(from_i))?
      let _ = bytes.from_base64(bytes.to_base64(snap))?
      let _ = bytes.to_list(from_i)
      let _ = bytes.index_of(data: chunk, sub: snap)
      let _ = bytes.to_str(bytes.from_str("ok"))?
      let _ = bytes.to_str(bytes.from_hex("ffff")?) !? "err"
      acc = acc + bytes.concat([chunk, box_r.b, bytes.from_int(value: rd, width: 4, endian: "le")?])
      i = i + 1
    }
    let mut mix = 0
    for bv in acc[0..64] {
      mix = (mix + bit_mix(bv)) & 0x7FFF_FFFF
    }
    { total_len: acc.len, mix:, hash: bytes.hash(acc) }
  }
}
"#;
    let stress_p = tmp.path().join("bytes_stress.dado");
    let stress_c = tmp.path().join("bytes_stress.c");
    std::fs::write(&stress_p, stress_src).unwrap();
    let (em_ok, em_v) = run_dado(&["build", &stress_p.to_string_lossy(), "--emit-c", &stress_c.to_string_lossy()]);
    assert!(em_ok, "emit-c stress failed: {}", em_v);

    let cc = find_test_c_compiler();
    let dbg_bin = tmp.path().join(if cfg!(windows) { "bytes_stress_dbg.exe" } else { "bytes_stress_dbg" });
    let mut cmd = Command::new(&cc);
    cmd.args([
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-Wno-unused-parameter",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    #[cfg(windows)]
    cmd.arg("-Wl,--stack,16777216");
    cmd.arg("-o").arg(&dbg_bin).arg(&stress_c);
    #[cfg(not(windows))]
    cmd.arg("-lm");

    let cc_out = cmd.output().expect("failed to invoke C compiler for bytes stress test");
    assert!(
        cc_out.status.success(),
        "bytes stress -Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let (st_ok, st_val, st_err) = run_native_bin(&dbg_bin, &[]);
    assert!(st_ok && st_val["ok"] == true, "bytes stress run failed: {} stderr={}", st_val, st_err);
    assert!(!st_err.contains("DADO_RT_LEAK"), "memory leak detected in bytes stress: {}", st_err);
    assert!(!st_err.contains("DADO_RT_DOUBLE_FREE"), "double free detected in bytes stress: {}", st_err);
    assert_eq!(st_val["out"]["total_len"], 200 * (8 + 5 + 8 + 4));

    // Also verify stress output matches VM identically!
    let (svm_ok, svm_val) = run_dado(&["run", &stress_p.to_string_lossy()]);
    assert!(svm_ok, "VM stress run failed: {}", svm_val);
    assert_eq!(st_val["out"], svm_val["out"], "VM vs Native bytes stress output mismatch!");
}

#[test]
fn test_v011_audit_regressions_vm_native_and_mock() {
    let tmp = tempfile::tempdir().unwrap();

    // Regressions 1..5 + signed 1-byte read_int (VM + Native + -Werror -DDADO_RT_DEBUG_ALLOC)
    let main_src = r#"
fn pair_bool(p: bool, q: bool) -> list<bool> {
  [p, q]
}

fn id_int(x: int) -> int {
  x
}

fn make_owned_slice() -> bytes {
  let orig = bytes.from_hex("aabbccddeeff") !? bytes.empty()
  orig[2..5]
}

fn make_deep_slice() -> bytes {
  let orig = bytes.from_hex("0102030405060708") !? bytes.empty()
  let s1 = orig[1..7]
  s1[2..5]
}

// Regression 5: Unboxed pure numeric fn bitwise evaluation order with side-effecting right block
fn side_effect_bitwise() -> list<int> {
  let mut x = 3
  let r_and = x & {
    x = 0
    1
  }
  let mut y = 2
  let r_or = y | {
    y = 0
    1
  }
  let mut z = 5
  let r_xor = z ^ {
    z = 0
    3
  }
  let mut s = 4
  let r_shl = s << {
    s = 0
    1
  }
  let mut t = 8
  let r_shr = t >> {
    t = 0
    1
  }
  [r_and, r_or, r_xor, r_shl, r_shr]
}

cell audit_v011 {
  in { mode: str = "ok" }
  out {
    unary_pipe: list<str>,
    neg_pipe_group: int,
    generic_vs_bar: list<bool>,
    enum_generic: str,
    list_bytes_snap: str,
    list_bytes_mut: str,
    list_bytes_pop: int,
    owned_slice_hex: str,
    owned_slice_pop: int,
    deep_slice_grow: str,
    utf8_errs: list<str>,
    nul_utf8_len: int,
    nul_utf8_rt_hex: str,
    b64_errs: list<str>,
    side_eff_bits: list<int>,
    read_i8: list<int>
  }
  run {
    if mode == "soft_bitnot" {
      let e: any = err("soft")
      let _ = (~e) !? 42
    }
    if mode == "soft_bitand" {
      let e: any = err("soft")
      let _ = (e & 1) !? 42
    }
    if mode == "soft_bitor" {
      let e: any = err("soft")
      let _ = (1 | e) !? 42
    }
    if mode == "soft_bitxor" {
      let e: any = err("soft")
      let _ = (e ^ 1) !? 42
    }
    if mode == "soft_shl" {
      let e: any = err("soft")
      let _ = (e << 1) !? 42
    }
    if mode == "soft_shr" {
      let e: any = err("soft")
      let _ = (1 >> e) !? 42
    }
    if mode == "soft_bytes_concat_elem" {
      let e: any = err("soft")
      let _ = bytes.concat([e]) !? bytes.empty()
    }
    if mode == "soft_bytes_to_hex" {
      let e: any = err("soft")
      let _ = bytes.to_hex(e) !? "fallback"
    }
    if mode == "bad_slice_builtin" {
      let bad: any = 123
      let _ = slice(bad, start: 0, end: 1) !? []
    }

    // Regression 1: unary tighter than |> + looks_like_generic_call Bar termination
    let u1 = -1 |> str()
    let u2 = ~0 |> str()
    let u3 = !false |> str()
    let neg_pipe_group = -(1 |> id_int())
    let a = 1
    let b = 0
    let c = 2
    let xv = 5
    let generic_vs_bar = pair_bool(p: a < b | c, q: xv > (1))
    let enum_generic = data.from_json<enum("a"|"b")>("\"a\"")?

    // Regression 2: list<bytes> nested write-back & COW isolation
    let mut xs = [bytes.from_hex("010203")?]
    let snap = xs
    xs[0][1] = 0xAA
    xs[0].push(0xFF)
    let list_bytes_pop = xs[0].pop() ?? -1
    let list_bytes_snap = bytes.to_hex(snap[0])
    let list_bytes_mut = bytes.to_hex(xs[0])

    // Regression 3: slice view (offset > 0) after original drops (view->rc == 1 && buf->rc == 1)
    let mut v = make_owned_slice()
    v[0] = 0x11
    v.push(0x99)
    let owned_slice_pop = v.pop() ?? -1
    v.push(0x77)
    let owned_slice_hex = bytes.to_hex(v)

    let mut dv = make_deep_slice()
    dv[1] = 0xEE
    let mut k = 0
    while k < 16 {
      dv.push(0xA0 + k)
      k = k + 1
    }
    let deep_slice_grow = bytes.to_hex(dv)

    // Regression 4: strict UTF-8 malicious vectors + embedded NUL + Base64 edge vectors
    let bad_utf8_hex = ["c0af", "e080af", "f08080af", "eda080", "edbfbf", "f4908080", "e282", "f09f98"]
    let mut utf8_errs: list<str> = []
    for hx in bad_utf8_hex {
      let raw = bytes.from_hex(hx)?
      match bytes.to_str(raw) {
        ok(_) => { utf8_errs.push("UNEXPECTED_OK") },
        err(e) => { utf8_errs.push(e.code) }
      }
    }
    let nul_bytes = bytes.from_hex("610062")?
    let nul_str = bytes.to_str(nul_bytes)?
    let nul_utf8_len = nul_str.len
    let nul_utf8_rt_hex = bytes.to_hex(bytes.from_str(nul_str))

    let bad_b64 = ["AA=A", "A=AA", "====", "AB==", "AAB=", "A", "AA", "AAA", "SGVsbG8"]
    let mut b64_errs: list<str> = []
    for bs in bad_b64 {
      match bytes.from_base64(bs) {
        ok(_) => { b64_errs.push("UNEXPECTED_OK") },
        err(e) => { b64_errs.push(e.code) }
      }
    }

    // Regression 5: unboxed numeric bitwise evaluation order
    let side_eff_bits = side_effect_bitwise()

    // P2-3: width == 1 signed read_int via memcpy
    let i8_buf = bytes.from_hex("80ff7f00")?
    let read_i8 = [
      bytes.read_int(data: i8_buf, offset: 0, width: 1, signed: true)?,
      bytes.read_int(data: i8_buf, offset: 1, width: 1, signed: true)?,
      bytes.read_int(data: i8_buf, offset: 2, width: 1, signed: true)?,
      bytes.read_int(data: i8_buf, offset: 3, width: 1, signed: true)?
    ]

    {
      unary_pipe: [u1, u2, u3],
      neg_pipe_group:,
      generic_vs_bar:,
      enum_generic:,
      list_bytes_snap:,
      list_bytes_mut:,
      list_bytes_pop:,
      owned_slice_hex:,
      owned_slice_pop:,
      deep_slice_grow:,
      utf8_errs:,
      nul_utf8_len:,
      nul_utf8_rt_hex:,
      b64_errs:,
      side_eff_bits:,
      read_i8:
    }
  }
}
"#;
    let src_p = tmp.path().join("audit_v011.dado");
    let c_p = tmp.path().join("audit_v011.c");
    std::fs::write(&src_p, main_src).unwrap();
    let src_s = src_p.to_string_lossy().to_string();

    // Formatter round-trip idempotency check (especially unary + pipe!)
    let (fix1_ok, fix1_v) = run_dado(&["fix", &src_s]);
    assert!(fix1_ok, "dado fix pass 1 failed on audit_v011: {}", fix1_v);
    let after1 = std::fs::read_to_string(&src_p).unwrap();
    let (fix2_ok, fix2_v) = run_dado(&["fix", &src_s]);
    assert!(fix2_ok, "dado fix pass 2 failed on audit_v011: {}", fix2_v);
    let after2 = std::fs::read_to_string(&src_p).unwrap();
    assert_eq!(after1, after2, "dado fix not idempotent on unary + pipe expressions!");

    // VM run
    let (vm_ok, vm_val) = run_dado(&["run", &src_s]);
    assert!(vm_ok && vm_val["ok"] == true, "VM audit_v011 failed: {}", vm_val);
    let out = &vm_val["out"];
    assert_eq!(out["unary_pipe"], serde_json::json!(["-1", "-1", "true"]));
    assert_eq!(out["neg_pipe_group"], -1);
    assert_eq!(out["generic_vs_bar"], serde_json::json!([true, true]));
    assert_eq!(out["enum_generic"], "a");
    assert_eq!(out["list_bytes_snap"], "010203");
    assert_eq!(out["list_bytes_mut"], "01aa03");
    assert_eq!(out["list_bytes_pop"], 255);
    assert_eq!(out["owned_slice_hex"], "11ddee77");
    assert_eq!(out["owned_slice_pop"], 0x99);
    assert_eq!(out["deep_slice_grow"], "04ee06a0a1a2a3a4a5a6a7a8a9aaabacadaeaf");
    assert_eq!(
        out["utf8_errs"],
        serde_json::json!(["BYTES002", "BYTES002", "BYTES002", "BYTES002", "BYTES002", "BYTES002", "BYTES002", "BYTES002"])
    );
    assert_eq!(out["nul_utf8_len"], 3);
    assert_eq!(out["nul_utf8_rt_hex"], "610062");
    assert_eq!(
        out["b64_errs"],
        serde_json::json!(["BYTES004", "BYTES004", "BYTES004", "BYTES004", "BYTES004", "BYTES004", "BYTES004", "BYTES004", "BYTES004"])
    );
    assert_eq!(out["side_eff_bits"], serde_json::json!([1, 3, 6, 8, 4]));
    assert_eq!(out["read_i8"], serde_json::json!([-128, -1, 127, 0]));

    // Emit C and compile with -std=c99 -O2 -Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC
    let (em_ok, em_v) = run_dado(&["build", &src_s, "--emit-c", &c_p.to_string_lossy()]);
    assert!(em_ok, "emit-c audit_v011 failed: {}", em_v);
    let cc = find_test_c_compiler();
    let dbg_bin = tmp.path().join(if cfg!(windows) { "audit_v011_dbg.exe" } else { "audit_v011_dbg" });
    let mut cmd = Command::new(&cc);
    cmd.args([
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-Wno-unused-parameter",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    #[cfg(windows)]
    cmd.arg("-Wl,--stack,16777216");
    cmd.arg("-o").arg(&dbg_bin).arg(&c_p);
    #[cfg(not(windows))]
    cmd.arg("-lm");
    let cc_out = cmd.output().expect("failed to invoke C compiler for audit_v011");
    assert!(
        cc_out.status.success(),
        "audit_v011 -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    // Native run parity + 0 leaks / 0 double-free
    let (nat_ok, nat_val, nat_err) = run_native_bin(&dbg_bin, &[]);
    assert!(nat_ok && nat_val["ok"] == true, "Native audit_v011 failed: {} stderr={}", nat_val, nat_err);
    assert!(!nat_err.contains("DADO_RT_LEAK"), "leak in audit_v011: {}", nat_err);
    assert!(!nat_err.contains("DADO_RT_DOUBLE_FREE"), "double-free in audit_v011: {}", nat_err);
    assert_eq!(nat_val["out"], vm_val["out"], "VM vs Native audit_v011 mismatch!");

    // Regression 6a: Soft error into bitwise / bytes.* / slice + !? MUST hard-fault (never swallowed by !?) on BOTH VM & Native!
    for (mode, want_code) in [
        ("soft_bitnot", "VM002"),
        ("soft_bitand", "VM002"),
        ("soft_bitor", "VM002"),
        ("soft_bitxor", "VM002"),
        ("soft_shl", "VM002"),
        ("soft_shr", "VM002"),
        ("soft_bytes_concat_elem", "VM002"),
        ("soft_bytes_to_hex", "ARG_ERR"),
        ("bad_slice_builtin", "TYP005"),
    ] {
        let (vok, vv) = run_dado(&["run", &src_s, "--mode", mode]);
        assert!(!vok && vv["code"] == want_code, "VM mode={} expected hard {}, got {}", mode, want_code, vv);
        let (nok, nv, nerr) = run_native_bin(&dbg_bin, &["--mode", mode]);
        assert!(!nok && nv["code"] == want_code, "Native mode={} expected hard {}, got {} stderr={}", mode, want_code, nv, nerr);
        assert!(!nerr.contains("DADO_RT_LEAK"), "leak in audit_v011 mode={}: {}", mode, nerr);
        assert!(!nerr.contains("DADO_RT_DOUBLE_FREE"), "double-free in audit_v011 mode={}: {}", mode, nerr);
    }

    // Regression 6b: `dado test --mock-cap` with `fs.read_bytes` Base64 mock auto-coercing to `bytes`
    let mock_dado = tmp.path().join("mock_read_bytes.dado");
    std::fs::write(
        &mock_dado,
        r#"
cell read_bin {
  cap fs.read
  in  { p: path }
  out { len: int, hex: str, text: str }
  run {
    let b = fs.read_bytes(p)?
    { len: b.len, hex: bytes.to_hex(b), text: bytes.to_str(b) !? "bad_utf8" }
  }
}
"#,
    )
    .unwrap();
    let mock_json = tmp.path().join("mock_cap.json");
    std::fs::write(&mock_json, r#"{"fs.read_bytes:a.bin": "SGVsbG8="}"#).unwrap();
    let (tok, tv) = run_dado(&[
        "test",
        &mock_dado.to_string_lossy(),
        "--cell",
        "read_bin",
        "--in",
        r#"{"p":"a.bin"}"#,
        "--mock-cap",
        &mock_json.to_string_lossy(),
    ]);
    assert!(tok && tv["ok"] == true, "dado test --mock-cap fs.read_bytes failed: {}", tv);
    assert_eq!(tv["out"]["len"], 5);
    assert_eq!(tv["out"]["hex"], "48656c6c6f");
    assert_eq!(tv["out"]["text"], "Hello");

    // Invalid Base64 in mock returns soft BYTES004
    let bad_mock_json = tmp.path().join("mock_cap_bad.json");
    std::fs::write(&bad_mock_json, r#"{"fs.read_bytes:a.bin": "not!b64"}"#).unwrap();
    let (btok, btv) = run_dado(&[
        "test",
        &mock_dado.to_string_lossy(),
        "--cell",
        "read_bin",
        "--in",
        r#"{"p":"a.bin"}"#,
        "--mock-cap",
        &bad_mock_json.to_string_lossy(),
    ]);
    assert!(!btok && btv["code"] == "BYTES004", "expected BYTES004 on invalid Base64 mock, got {}", btv);
}
