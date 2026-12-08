use dado_lang::ast::{FieldSpec, TypeDecl, TypeExpr};
use dado_lang::loader::Program;
use dado_lang::value::{MAX_TYPE_EXPAND_DEPTH, Value, instantiate_type_app, resolve_type_cow};
use serde_json::{Map, Value as JsonValue};
use std::collections::{BTreeMap, HashSet};
use std::io::Read;

pub struct EntrySignature {
    pub name: String,
    pub kind: String,
    pub inputs: Vec<FieldSpec>,
    pub outputs: Vec<FieldSpec>,
}

pub fn entry_signature(prog: &Program) -> Option<EntrySignature> {
    let m = prog.modules.get(&prog.entry_file)?;
    let qualify_fields = |fields: &[FieldSpec]| -> Vec<FieldSpec> {
        if let Some(sc) = prog.entry_scope() {
            fields
                .iter()
                .map(|f| {
                    let mut q = f.clone();
                    q.ty = Program::qualify_type_expr(&f.ty, sc);
                    q
                })
                .collect()
        } else {
            fields.to_vec()
        }
    };
    if let Some(w) = m.wires.first() {
        return Some(EntrySignature {
            name: w.name.clone(),
            kind: "wire".into(),
            inputs: qualify_fields(&w.inputs),
            outputs: qualify_fields(&w.outputs),
        });
    }
    if let Some(c) = m.cells.first() {
        return Some(EntrySignature {
            name: c.name.clone(),
            kind: "cell".into(),
            inputs: qualify_fields(&c.inputs),
            outputs: qualify_fields(&c.outputs),
        });
    }
    None
}

pub fn synthesize_schema(sig: &EntrySignature, types: &BTreeMap<String, TypeDecl>) -> JsonValue {
    let mut in_props = Map::new();
    let mut required = Vec::new();
    for f in &sig.inputs {
        let mut seen = HashSet::new();
        in_props.insert(f.name.clone(), type_to_json_schema(&f.ty, types, &mut seen));
        if f.default.is_none()
            && !matches!(resolve_type_cow(&f.ty, types).as_ref(), TypeExpr::Optional(_))
        {
            required.push(JsonValue::from(f.name.clone()));
        }
    }
    let mut out_props = Map::new();
    for f in &sig.outputs {
        let mut seen = HashSet::new();
        out_props.insert(f.name.clone(), type_to_json_schema(&f.ty, types, &mut seen));
    }
    serde_json::json!({
        "tool": sig.name,
        "kind": sig.kind,
        "input": { "type": "object", "properties": in_props, "required": required },
        "output": { "type": "object", "properties": out_props }
    })
}

fn type_to_json_schema(
    ty: &TypeExpr,
    types: &BTreeMap<String, TypeDecl>,
    seen: &mut HashSet<String>,
) -> JsonValue {
    type_to_json_schema_inner(ty, types, seen, 0)
}

fn type_to_json_schema_inner(
    ty: &TypeExpr,
    types: &BTreeMap<String, TypeDecl>,
    seen: &mut HashSet<String>,
    expand_depth: usize,
) -> JsonValue {
    match ty {
        TypeExpr::Int(Some((lo, hi))) => serde_json::json!({"type":"integer","minimum":lo,"maximum":hi}),
        TypeExpr::Int(None) => serde_json::json!({"type":"integer"}),
        TypeExpr::Float => serde_json::json!({"type":"number"}),
        TypeExpr::Bool => serde_json::json!({"type":"boolean"}),
        TypeExpr::Str(true) => serde_json::json!({"type":"string","minLength":1}),
        TypeExpr::Str(false) | TypeExpr::Path => serde_json::json!({"type":"string"}),
        TypeExpr::Bytes => serde_json::json!({"type":"string","contentEncoding":"base64"}),
        TypeExpr::Any => serde_json::json!({}),
        TypeExpr::Enum(vs) => serde_json::json!({"type":"string","enum":vs}),
        TypeExpr::TaggedEnum(vs) => {
            let one_of: Vec<JsonValue> = vs
                .iter()
                .map(|v| match &v.payload {
                    Some(p) => {
                        let mut props = Map::new();
                        props.insert(
                            v.name.clone(),
                            type_to_json_schema_inner(p, types, seen, expand_depth),
                        );
                        serde_json::json!({
                            "type": "object",
                            "properties": props,
                            "required": [v.name],
                            "additionalProperties": false
                        })
                    }
                    None => serde_json::json!({"type": "string", "const": v.name}),
                })
                .collect();
            serde_json::json!({"oneOf": one_of})
        }
        TypeExpr::List(t) => serde_json::json!({
            "type": "array",
            "items": type_to_json_schema_inner(t, types, seen, expand_depth)
        }),
        TypeExpr::Map(_, v) => serde_json::json!({
            "type": "object",
            "additionalProperties": type_to_json_schema_inner(v, types, seen, expand_depth)
        }),
        TypeExpr::Record(fs) => {
            let mut props = Map::new();
            for (k, v) in fs {
                props.insert(k.clone(), type_to_json_schema_inner(v, types, seen, expand_depth));
            }
            serde_json::json!({"type":"object","properties":props})
        }
        TypeExpr::Named(n) => {
            if expand_depth < MAX_TYPE_EXPAND_DEPTH && seen.insert(n.clone()) {
                if let Some(decl) = types.get(n) {
                    if decl.type_params.is_empty() {
                        let s =
                            type_to_json_schema_inner(&decl.ty, types, seen, expand_depth + 1);
                        seen.remove(n);
                        return s;
                    }
                }
                seen.remove(n);
            }
            serde_json::json!({"$ref": Program::short_sym_name(n)})
        }
        TypeExpr::App(name, args) => {
            let args_canon = args
                .iter()
                .map(|a| a.display_canon())
                .collect::<Vec<_>>()
                .join(",");
            let args_compact = args
                .iter()
                .map(|a| a.display_compact())
                .collect::<Vec<_>>()
                .join(",");
            let canon_key = format!("{}<{}>", name, args_canon);
            let short_ref = format!("{}<{}>", Program::short_sym_name(name), args_compact);
            if expand_depth < MAX_TYPE_EXPAND_DEPTH
                && ty.depth() <= 16
                && canon_key.len() <= 512
                && seen.insert(canon_key.clone())
            {
                if let Ok(inst) = instantiate_type_app(name, args, types) {
                    let s = type_to_json_schema_inner(&inst, types, seen, expand_depth + 1);
                    seen.remove(&canon_key);
                    return s;
                }
                seen.remove(&canon_key);
            }
            serde_json::json!({"$ref": short_ref})
        }
        TypeExpr::Optional(t) | TypeExpr::Fallible(t) => {
            type_to_json_schema_inner(t, types, seen, expand_depth)
        }
        TypeExpr::Handle(tag) => serde_json::json!({"type":"string","x-dado-handle":tag}),
    }
}

pub fn parse_tool_args(
    raw_args: &[String],
    specs: &[FieldSpec],
    types: &BTreeMap<String, TypeDecl>,
) -> Result<BTreeMap<String, Value>, String> {
    let mut map = BTreeMap::new();
    let spec_by_name: BTreeMap<&str, &FieldSpec> = specs.iter().map(|s| (s.name.as_str(), s)).collect();
    let mut i = 0usize;
    while i < raw_args.len() {
        let arg = &raw_args[i];
        if !arg.starts_with("--") {
            return Err(format!("unexpected positional argument '{}'; use --name value", arg));
        }
        let body = &arg[2..];
        let (key, val_str) = if let Some((k, v)) = body.split_once('=') {
            (k.to_string(), v.to_string())
        } else {
            let k = body.to_string();
            if let Some(sp) = spec_by_name.get(k.as_str()) {
                if matches!(resolve_type_cow(&sp.ty, types).as_ref(), TypeExpr::Bool)
                    && (i + 1 >= raw_args.len() || raw_args[i + 1].starts_with("--"))
                {
                    map.insert(k, Value::Bool(true));
                    i += 1;
                    continue;
                }
            }
            if i + 1 >= raw_args.len() {
                return Err(format!("missing value for '--{}'", k));
            }
            i += 1;
            (k, raw_args[i].clone())
        };

        let Some(sp) = spec_by_name.get(key.as_str()) else {
            let known: Vec<&str> = spec_by_name.keys().copied().collect();
            return Err(format!("unknown input flag '--{}'; expected one of {:?}", key, known));
        };

        let resolved_sp = resolve_type_cow(&sp.ty, types);
        let is_path_ty = matches!(resolved_sp.as_ref(), TypeExpr::Path)
            || matches!(
                resolved_sp.as_ref(),
                TypeExpr::Optional(inner) | TypeExpr::Fallible(inner)
                    if matches!(resolve_type_cow(inner, types).as_ref(), TypeExpr::Path)
            );
        let resolved_str = if is_path_ty {
            val_str
        } else if val_str == "@-" {
            let mut buf = String::new();
            std::io::stdin()
                .read_to_string(&mut buf)
                .map_err(|e| format!("failed to read stdin for '--{}': {}", key, e))?;
            buf
        } else if let Some(path) = val_str.strip_prefix('@') {
            std::fs::read_to_string(path)
                .map_err(|e| format!("failed to read '@{}' for '--{}': {}", path, key, e))?
        } else {
            val_str
        };

        let val = coerce_cli_str(&resolved_str, &sp.ty, types)?;
        map.insert(key, val);
        i += 1;
    }
    Ok(map)
}

fn coerce_cli_str(
    s: &str,
    ty: &TypeExpr,
    types: &BTreeMap<String, TypeDecl>,
) -> Result<Value, String> {
    let resolved = resolve_type_cow(ty, types);
    match resolved.as_ref() {
        TypeExpr::Optional(inner) | TypeExpr::Fallible(inner) => {
            if s == "none" || s == "null" { Ok(Value::None) } else { coerce_cli_str(s, inner, types) }
        }
        TypeExpr::Int(_) => s.parse::<i64>().map(Value::Int).map_err(|_| format!("expected integer, got '{}'", s)),
        TypeExpr::Float => s.parse::<f64>().map(Value::Float).map_err(|_| format!("expected float, got '{}'", s)),
        TypeExpr::Bool => match s {
            "true" | "1" => Ok(Value::Bool(true)),
            "false" | "0" => Ok(Value::Bool(false)),
            _ => Err(format!("expected bool, got '{}'", s)),
        },
        TypeExpr::Str(_) | TypeExpr::Enum(_) => Ok(Value::str(s)),
        TypeExpr::Bytes => match dado_lang::value::base64_decode(s) {
            Ok(v) => Ok(Value::bytes(v)),
            // Defer invalid Base64 to VM input validation so it reports standard `IN003`.
            Err(_) => Ok(Value::str(s)),
        },
        TypeExpr::Path => Ok(Value::path(s)),
        TypeExpr::TaggedEnum(vs) => match serde_json::from_str::<JsonValue>(s) {
            Ok(j) => Ok(Value::from_json(&j)),
            Err(_) if vs.iter().any(|v| v.name == s && v.payload.is_none()) => Ok(Value::str(s)),
            Err(e) => Err(format!("expected JSON or unit variant name for tagged enum: {}", e)),
        },
        TypeExpr::Handle(tag) => Err(format!(
            "ISO005: opaque handle<{}> cannot be serialized or cross isolation boundary",
            tag
        )),
        TypeExpr::List(_)
        | TypeExpr::Record(_)
        | TypeExpr::Map(_, _)
        | TypeExpr::Named(_)
        | TypeExpr::App(_, _)
        | TypeExpr::Any => {
            match serde_json::from_str::<JsonValue>(s) {
                Ok(j) => Ok(Value::from_json(&j)),
                Err(_) if matches!(resolved.as_ref(), TypeExpr::Any) => Ok(Value::str(s)),
                Err(e) => Err(format!("expected JSON for structured input: {}", e)),
            }
        }
    }
}
