//! The binary wire for Go and Java: values cross as compact bytes whose encoders and decoders
//! are generated per type on both sides, without JSON text or reflection.
//!
//! Layout, little endian: `I64` and `F64` as 8 bytes, `Bool` as 1 byte. `Str`, `List`, `Map`
//! and `Struct` start with a presence byte (0 for null/nil, 1 otherwise); strings then carry a
//! u32 length and UTF-8 bytes, lists and maps a u32 count and their items (maps as string key,
//! value). `Opt` is a presence byte and the value. `Tuple` (several results) is its items in order.

use std::fmt::Write as _;

/// A source-language type the wire carries. `native` is the type as the source spells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ty {
    I64(String),
    F64(String),
    Bool,
    Str,
    /// `array` marks a Java array (`int[]`) rather than a list.
    List {
        item: Box<Ty>,
        native: String,
        array: bool,
    },
    Map {
        value: Box<Ty>,
        native: String,
    },
    /// Fields: (source field name, JSON key, type).
    Struct {
        name: String,
        fields: Vec<(String, String, Ty)>,
    },
    Opt {
        inner: Box<Ty>,
        native: String,
    },
    Tuple(Vec<Ty>),
    // JS (TS) values: a JS number; a string as UTF-16 code units (lone surrogates survive);
    // `undefined`/`null`/value; an object whose fields travel by index in the writer's key
    // order (unknown keys by name); a string-keyed record; and any value, tagged by kind.
    Num,
    Str16,
    OptJs {
        inner: Box<Ty>,
        nullable: bool,
        undefinable: bool,
    },
    Obj(Vec<(String, Ty)>),
    Map16(Box<Ty>),
    Dyn,
}

/// The `wire::Schema` constant expression for a type, for `read_value`/`write_value`.
pub fn schema_expr(t: &Ty) -> String {
    match t {
        Ty::I64(_) => "wire::Schema::I64".into(),
        Ty::F64(_) => "wire::Schema::F64".into(),
        Ty::Bool => "wire::Schema::Bool".into(),
        Ty::Str => "wire::Schema::Str".into(),
        Ty::List { item, .. } => format!("wire::Schema::List(&{})", schema_expr(item)),
        Ty::Map { value, .. } => format!("wire::Schema::Map(&{})", schema_expr(value)),
        Ty::Opt { inner, .. } => format!("wire::Schema::Opt(&{})", schema_expr(inner)),
        Ty::Struct { fields, .. } => format!(
            "wire::Schema::Struct(&[{}])",
            fields
                .iter()
                .map(|(_, key, t)| format!("({key:?}, {})", schema_expr(t)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Ty::Tuple(items) => format!(
            "wire::Schema::Tuple(&[{}])",
            items.iter().map(schema_expr).collect::<Vec<_>>().join(", ")
        ),
        Ty::Num => "wire::Schema::Num".into(),
        Ty::Str16 => "wire::Schema::Str16".into(),
        Ty::OptJs { inner, .. } => format!("wire::Schema::OptJs(&{})", schema_expr(inner)),
        Ty::Obj(fields) => format!(
            "wire::Schema::Obj(&[{}])",
            fields
                .iter()
                .map(|(key, t)| format!("({key:?}, {})", schema_expr(t)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Ty::Map16(value) => format!("wire::Schema::Map16(&{})", schema_expr(value)),
        Ty::Dyn => "wire::Schema::Dyn".into(),
    }
}

fn generic_arg<'a>(rust: &'a str, head: &str) -> Option<&'a str> {
    let rust = rust.trim();
    let rest = rust
        .strip_prefix(head)
        .or_else(|| rust.strip_prefix(&format!("std::collections::{head}")))?;
    rest.strip_prefix('<')?.strip_suffix('>').map(str::trim)
}

fn map_value(rust: &str) -> Option<&str> {
    for head in ["HashMap", "BTreeMap", "IndexMap"] {
        if let Some(args) = generic_arg(rust, head) {
            let (key, value) = args.split_once(',')?;
            return (key.trim() == "String").then_some(value.trim());
        }
    }
    None
}

fn is_value(rust: &str) -> bool {
    matches!(rust.trim(), "serde_json::Value" | "Value")
}

fn contains_value_ident(rust: &str) -> bool {
    rust.split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| word == "Value")
}

/// The standard float and its two canonical paths — not any type whose last segment happens to
/// read `f64` (`my_mod::f64` is a different type).
fn dyn_float(rust: &str) -> Option<&'static str> {
    match rust.trim() {
        "f64" | "std::primitive::f64" | "core::primitive::f64" => Some("f64"),
        "f32" | "std::primitive::f32" | "core::primitive::f32" => Some("f32"),
        _ => None,
    }
}

/// A closure body: `r.f64()` stays as is, anything else is wrapped in `Ok(...)`.
fn body(read: &str) -> String {
    match read.strip_suffix('?') {
        Some(call) if !call.contains('?') => call.to_string(),
        _ => format!("Ok({read})"),
    }
}

/// A schema as an argument: `&S` for a static, `S.inner()` (already a reference) as is.
fn schema_ref(schema: &str) -> String {
    if schema.ends_with(')') {
        schema.to_string()
    } else {
        format!("&{schema}")
    }
}

/// Rust code reading a value of `t` into the port type `rust` from reader `r`; `None` when the
/// port type does not fit the wire type (the function then keeps the JSON bridge).
pub fn rust_read(t: &Ty, rust: &str, schema: &str) -> Option<String> {
    if is_value(rust) {
        return Some(format!("wire::read_value(r, {})?", schema_ref(schema)));
    }
    let rust = rust.trim();
    if *t == Ty::Dyn
        && matches!(
            rust.split_whitespace().collect::<String>().as_str(),
            "Option<Value>" | "Option<serde_json::Value>"
        )
    {
        return Some("wire::read_dyn_opt(r)?".into());
    }
    if *t == Ty::Dyn {
        // A JS number into a scalar float port reads the bits: `read_dyn` makes NaN, the
        // infinities and -0 into `{"$num": ...}`, which `from_value` refuses as an object, so
        // the port could not be called with a value the writer sends as a number.
        if let Some(scalar) = dyn_float(rust) {
            let read = if scalar == "f32" {
                "wire::read_dyn_f32(r)?"
            } else {
                "wire::read_dyn_f64(r)?"
            };
            return Some(read.into());
        }
        // Any other JS value into a typed port parameter: through a tagged value and serde.
        return Some(
            "serde_json::from_value(wire::read_dyn(r)?).map_err(|e| format!(\"TypeError: {e}\"))?"
                .into(),
        );
    }
    let structural = rust_read_structural(t, rust, schema);
    if structural.is_none() && contains_value_ident(rust) {
        return Some(format!(
            "serde_json::from_value(wire::read_value(r, {})?).map_err(|e| format!(\"TypeError: {{e}}\"))?",
            schema_ref(schema)
        ));
    }
    structural
}

fn rust_read_structural(t: &Ty, rust: &str, schema: &str) -> Option<String> {
    Some(match t {
        Ty::I64(_) if rust == "i64" => "r.i64()?".into(),
        Ty::F64(_) if rust == "f64" => "r.f64()?".into(),
        Ty::Bool if rust == "bool" => "r.bool()?".into(),
        Ty::Str if rust == "String" => "r.string()?".into(),
        Ty::Opt { inner, .. } => match generic_arg(rust, "Option") {
            Some(inner_rust) => format!(
                "r.opt(|r| {})?",
                body(&rust_read(inner, inner_rust, &format!("{schema}.inner()"))?)
            ),
            None => format!(
                "r.required(|r| {})?",
                body(&rust_read(inner, rust, &format!("{schema}.inner()"))?)
            ),
        },
        Ty::List { item, .. } => format!(
            "r.list(|r| {})?",
            body(&rust_read(
                item,
                generic_arg(rust, "Vec")?,
                &format!("{schema}.inner()")
            )?)
        ),
        Ty::Map { value, .. } => format!(
            "r.map(|r| {})?.into_iter().collect()",
            body(&rust_read(
                value,
                map_value(rust)?,
                &format!("{schema}.inner()")
            )?)
        ),
        Ty::Num if rust == "f64" => "r.f64()?".into(),
        Ty::Str16 if rust == "String" => "r.string16()?".into(),
        Ty::Str16 if rust == "Vec<u16>" => "r.units()?".into(),
        Ty::OptJs { inner, .. } => match generic_arg(rust, "Option") {
            Some(inner_rust) => format!(
                "r.opt_js(|r| {})?",
                body(&rust_read(inner, inner_rust, &format!("{schema}.inner()"))?)
            ),
            None => format!(
                "r.required_js(|r| {})?",
                body(&rust_read(inner, rust, &format!("{schema}.inner()"))?)
            ),
        },
        Ty::Map16(value) => format!(
            "r.map16(|r| {})?.into_iter().collect()",
            body(&rust_read(
                value,
                map_value(rust)?,
                &format!("{schema}.inner()")
            )?)
        ),
        _ => return None,
    })
}

/// Rust statements writing `expr` (a reference to the port type `rust`) as `t` into writer `w`.
pub fn rust_write(t: &Ty, rust: &str, expr: &str, schema: &str, depth: usize) -> Option<String> {
    if is_value(rust) {
        return Some(format!(
            "wire::write_value(w, {expr}, {})?;",
            schema_ref(schema)
        ));
    }
    if *t == Ty::Dyn {
        // `serde_json::to_value` turns NaN and the infinities into `Value::Null`, so a scalar
        // float whose declaration is only `unknown` goes over the wire as a number: JS then sees
        // NaN and ±Infinity, instead of `null` that `diff` blames on the port.
        if dyn_float(rust).is_some() {
            return Some(format!("w.tag(4); w.f64(f64::from(*{expr}));"));
        }
        return Some(format!(
            "wire::write_dyn(w, &serde_json::to_value({expr}).map_err(|e| e.to_string())?);"
        ));
    }
    if contains_value_ident(rust) {
        if let Some(code) = rust_write_structural(t, rust, expr, schema, depth) {
            return Some(code);
        }
        return Some(format!(
            "wire::write_value(w, &serde_json::to_value({expr}).map_err(|e| e.to_string())?, {})?;",
            schema_ref(schema)
        ));
    }
    rust_write_structural(t, rust, expr, schema, depth)
}

fn rust_write_structural(
    t: &Ty,
    rust: &str,
    expr: &str,
    schema: &str,
    depth: usize,
) -> Option<String> {
    let rust = rust.trim();
    let x = format!("x{depth}");
    // A method receiver: `out` as is, `&out` in parentheses.
    let r = if expr.starts_with('&') {
        format!("({expr})")
    } else {
        expr.to_string()
    };
    Some(match t {
        Ty::I64(_) if rust == "i64" => format!("w.i64(*{expr});"),
        Ty::F64(_) if rust == "f64" => format!("w.f64(*{expr});"),
        Ty::Bool if rust == "bool" => format!("w.bool(*{expr});"),
        Ty::Str if rust == "String" => format!("w.string({expr});"),
        Ty::Opt { inner, .. } => {
            let inner_schema = format!("{schema}.inner()");
            match generic_arg(rust, "Option") {
                Some(inner_rust) => format!(
                    "match {expr} {{ Some({x}) => {{ w.tag(1); {} }} None => w.tag(0) }}",
                    rust_write(inner, inner_rust, &x, &inner_schema, depth + 1)?
                ),
                None => format!(
                    "w.tag(1); {}",
                    rust_write(inner, rust, expr, &inner_schema, depth + 1)?
                ),
            }
        }
        Ty::List { item, .. } => format!(
            "w.tag(1); w.count({r}.len()); for {x} in {r}.iter() {{ {} }}",
            rust_write(
                item,
                generic_arg(rust, "Vec")?,
                &x,
                &format!("{schema}.inner()"),
                depth + 1
            )?
        ),
        Ty::Map { value, .. } => format!(
            "w.tag(1); w.count({r}.len()); for (k{depth}, {x}) in {r}.iter() {{ w.string(k{depth}); {} }}",
            rust_write(
                value,
                map_value(rust)?,
                &x,
                &format!("{schema}.inner()"),
                depth + 1
            )?
        ),
        Ty::Num if rust == "f64" => format!("w.f64(*{expr});"),
        Ty::Str16 if rust == "String" => format!("w.string16({expr});"),
        Ty::Str16 if rust == "Vec<u16>" => format!("w.units({expr});"),
        Ty::OptJs {
            inner, undefinable, ..
        } => {
            let inner_schema = format!("{schema}.inner()");
            // `None` is `undefined`, or `null` for a `T | null` that cannot be undefined.
            let none = if *undefinable { 0 } else { 2 };
            match generic_arg(rust, "Option") {
                Some(inner_rust) => format!(
                    "match {expr} {{ Some({x}) => {{ w.tag(1); {} }} None => w.tag({none}) }}",
                    rust_write(inner, inner_rust, &x, &inner_schema, depth + 1)?
                ),
                None => format!(
                    "w.tag(1); {}",
                    rust_write(inner, rust, expr, &inner_schema, depth + 1)?
                ),
            }
        }
        Ty::Map16(value) => format!(
            "w.tag(1); w.count({r}.len()); for (k{depth}, {x}) in {r}.iter() {{ w.string16(k{depth}); {} }}",
            rust_write(
                value,
                map_value(rust)?,
                &x,
                &format!("{schema}.inner()"),
                depth + 1
            )?
        ),
        _ => return None,
    })
}

/// `src/wire.rs` of a generated crate: the reader, the writer, and schema-driven conversion of
/// `serde_json::Value` (for ports that keep structured values as JSON values).
pub const WIRE_RS: &str = r#"//! The binary wire between the source language and the port. Generated by rust-anything.

#![forbid(unsafe_code)]
#![allow(dead_code)]

use serde_json::{Map, Value, json};

/// A wire type, for converting `serde_json::Value`s.
pub enum Schema {
    I64,
    F64,
    Bool,
    Str,
    List(&'static Schema),
    Map(&'static Schema),
    Opt(&'static Schema),
    Struct(&'static [(&'static str, Schema)]),
    Tuple(&'static [Schema]),
    Num,
    Str16,
    OptJs(&'static Schema),
    Obj(&'static [(&'static str, Schema)]),
    Map16(&'static Schema),
    Dyn,
}

impl Schema {
    /// The item type of a list, map or option.
    pub const fn inner(&self) -> &Schema {
        match self {
            Self::List(s) | Self::Map(s) | Self::Opt(s) | Self::OptJs(s) | Self::Map16(s) => s,
            _ => self,
        }
    }
}

pub struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

const SHORT: &str = "TypeError: wire data ended early";

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.bytes.len()).ok_or(SHORT)?;
        let out = &self.bytes[self.at..end];
        self.at = end;
        Ok(out)
    }

    pub fn tag(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    pub fn count(&mut self) -> Result<usize, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }

    pub fn i64(&mut self) -> Result<i64, String> {
        let b = self.take(8)?;
        Ok(i64::from_le_bytes(b.try_into().map_err(|_| SHORT)?))
    }

    pub fn f64(&mut self) -> Result<f64, String> {
        let b = self.take(8)?;
        Ok(f64::from_le_bytes(b.try_into().map_err(|_| SHORT)?))
    }

    pub fn bool(&mut self) -> Result<bool, String> {
        Ok(self.tag()? != 0)
    }

    /// A string; `None` for null.
    pub fn opt_string(&mut self) -> Result<Option<String>, String> {
        if self.tag()? == 0 {
            return Ok(None);
        }
        let n = self.count()?;
        Ok(Some(String::from_utf8_lossy(self.take(n)?).into_owned()))
    }

    pub fn string(&mut self) -> Result<String, String> {
        self.opt_string()?
            .ok_or_else(|| "NullPointerException: null string".to_string())
    }

    pub fn opt<T>(&mut self, item: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<Option<T>, String> {
        if self.tag()? == 0 { Ok(None) } else { item(self).map(Some) }
    }

    pub fn required<T>(&mut self, item: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        self.opt(item)?
            .ok_or_else(|| "NullPointerException: null value".to_string())
    }

    /// A JS string as UTF-16 code units.
    pub fn units(&mut self) -> Result<Vec<u16>, String> {
        if self.tag()? == 0 {
            return Err("TypeError: expected a string".into());
        }
        let n = self.count()?;
        let bytes = self.take(n.checked_mul(2).ok_or(SHORT)?)?;
        Ok(bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect())
    }

    /// A JS string; lone surrogates become U+FFFD, as napi's own conversion does.
    pub fn string16(&mut self) -> Result<String, String> {
        Ok(String::from_utf16_lossy(&self.units()?))
    }

    /// A JS optional value: 0 `undefined`, 1 a value, 2 `null`.
    pub fn opt_js<T>(&mut self, item: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<Option<T>, String> {
        if self.tag()? == 1 { item(self).map(Some) } else { Ok(None) }
    }

    pub fn required_js<T>(&mut self, item: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        self.opt_js(item)?
            .ok_or_else(|| "TypeError: expected a value, got undefined or null".to_string())
    }

    /// A string-keyed record (keys as JS strings).
    pub fn map16<T>(&mut self, mut item: impl FnMut(&mut Self) -> Result<T, String>) -> Result<Vec<(String, T)>, String> {
        if self.tag()? == 0 {
            return Ok(Vec::new());
        }
        let n = self.count()?;
        let mut out = Vec::with_capacity(n.min(1 << 16));
        for _ in 0..n {
            let key = self.string16()?;
            out.push((key, item(self)?));
        }
        Ok(out)
    }

    /// A list; nil reads as empty.
    pub fn list<T>(&mut self, mut item: impl FnMut(&mut Self) -> Result<T, String>) -> Result<Vec<T>, String> {
        if self.tag()? == 0 {
            return Ok(Vec::new());
        }
        let n = self.count()?;
        let mut out = Vec::with_capacity(n.min(1 << 16));
        for _ in 0..n {
            out.push(item(self)?);
        }
        Ok(out)
    }

    /// A map's entries; nil reads as empty.
    pub fn map<T>(&mut self, mut item: impl FnMut(&mut Self) -> Result<T, String>) -> Result<Vec<(String, T)>, String> {
        if self.tag()? == 0 {
            return Ok(Vec::new());
        }
        let n = self.count()?;
        let mut out = Vec::with_capacity(n.min(1 << 16));
        for _ in 0..n {
            let key = self.string()?;
            out.push((key, item(self)?));
        }
        Ok(out)
    }
}

#[derive(Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    pub fn tag(&mut self, t: u8) {
        self.0.push(t);
    }

    pub fn count(&mut self, n: usize) {
        self.0.extend_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes());
    }

    pub fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub fn f64(&mut self, v: f64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub fn bool(&mut self, v: bool) {
        self.0.push(u8::from(v));
    }

    pub fn string(&mut self, s: &str) {
        self.tag(1);
        self.count(s.len());
        self.0.extend_from_slice(s.as_bytes());
    }

    /// A JS string from a Rust one (well-formed: tag 1).
    pub fn string16(&mut self, s: &str) {
        self.tag(1);
        let at = self.0.len();
        self.count(0);
        let mut n = 0usize;
        for u in s.encode_utf16() {
            self.0.extend_from_slice(&u.to_le_bytes());
            n += 1;
        }
        self.0[at..at + 4].copy_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes());
    }

    /// A JS string from code units, lone surrogates included (tag 4).
    pub fn units(&mut self, units: &[u16]) {
        self.tag(4);
        self.count(units.len());
        for u in units {
            self.0.extend_from_slice(&u.to_le_bytes());
        }
    }
}

fn float_value(x: f64) -> Value {
    if x.is_nan() {
        json!({"$num": "NaN"})
    } else if x.is_infinite() {
        json!({"$num": if x > 0.0 { "Infinity" } else { "-Infinity" }})
    } else if x == 0.0 && x.is_sign_negative() {
        json!({"$num": "-0"})
    } else {
        json!(x)
    }
}

fn value_float(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::Object(o) => match o.get("$num")?.as_str()? {
            "NaN" => Some(f64::NAN),
            "Infinity" => Some(f64::INFINITY),
            "-Infinity" => Some(f64::NEG_INFINITY),
            "-0" => Some(-0.0),
            _ => None,
        },
        _ => None,
    }
}

/// Reads a value of `schema` as JSON: null for nil, `{"$num": ...}` for NaN and infinities.
pub fn read_value(r: &mut Reader, schema: &Schema) -> Result<Value, String> {
    Ok(match schema {
        Schema::I64 => json!(r.i64()?),
        Schema::F64 => float_value(r.f64()?),
        Schema::Bool => Value::Bool(r.bool()?),
        Schema::Str => r.opt_string()?.map_or(Value::Null, Value::String),
        Schema::Opt(inner) => r.opt(|r| read_value(r, inner))?.unwrap_or(Value::Null),
        Schema::List(item) => {
            if r.tag()? == 0 {
                Value::Null
            } else {
                let n = r.count()?;
                let mut out = Vec::with_capacity(n.min(1 << 16));
                for _ in 0..n {
                    out.push(read_value(r, item)?);
                }
                Value::Array(out)
            }
        }
        Schema::Map(item) => {
            if r.tag()? == 0 {
                Value::Null
            } else {
                let n = r.count()?;
                let mut out = Map::new();
                for _ in 0..n {
                    let key = r.string()?;
                    out.insert(key, read_value(r, item)?);
                }
                Value::Object(out)
            }
        }
        Schema::Struct(fields) => {
            if r.tag()? == 0 {
                Value::Null
            } else {
                let mut out = Map::new();
                for (key, field) in *fields {
                    out.insert((*key).to_string(), read_value(r, field)?);
                }
                Value::Object(out)
            }
        }
        Schema::Tuple(items) => Value::Array(items.iter().map(|s| read_value(r, s)).collect::<Result<_, _>>()?),
        Schema::Num => js_number(r.f64()?),
        Schema::Str16 => js_string(r.units()?),
        Schema::OptJs(inner) => match r.tag()? {
            1 => read_value(r, inner)?,
            2 => Value::Null,
            _ => json!({"$undefined": true}),
        },
        Schema::Obj(fields) => {
            let n = r.tag()?;
            let mut out = Map::new();
            for _ in 0..n {
                let index = usize::from(r.tag()?);
                if index < 255
                    && let Some((key, field)) = fields.get(index)
                {
                    out.insert((*key).to_string(), read_value(r, field)?);
                } else {
                    let key = r.string16()?;
                    out.insert(key, read_dyn(r)?);
                }
            }
            Value::Object(out)
        }
        Schema::Map16(item) => {
            if r.tag()? == 0 {
                Value::Null
            } else {
                let n = r.count()?;
                let mut out = Map::new();
                for _ in 0..n {
                    let key = r.string16()?;
                    out.insert(key, read_value(r, item)?);
                }
                Value::Object(out)
            }
        }
        Schema::Dyn => read_dyn(r)?,
    })
}

/// A JS number as JSON, as the JSON bridge reads it: integers as integers, markers for the rest.
fn js_number(x: f64) -> Value {
    if x.is_finite() && !(x == 0.0 && x.is_sign_negative()) && x.fract() == 0.0 && x.abs() < 9_007_199_254_740_992.0 {
        json!(x as i64)
    } else {
        float_value(x)
    }
}

/// A JS string as JSON: lone surrogates as `{"$utf16": [...]}`.
fn js_string(units: Vec<u16>) -> Value {
    match String::from_utf16(&units) {
        Ok(s) => Value::String(s),
        Err(_) => json!({"$utf16": units}),
    }
}

/// A JS number for a scalar float port: tag 4's bits as they are, so NaN, the infinities and
/// -0 reach the port. Any other value goes through a `Value`, for serde's own message.
pub fn read_dyn_f64(r: &mut Reader) -> Result<f64, String> {
    if matches!(r.bytes.get(r.at), Some(4)) {
        r.at += 1;
        return r.f64();
    }
    serde_json::from_value(read_dyn(r)?).map_err(|e| format!("TypeError: {e}"))
}

/// The same for an `f32` port: tag 4's bits are cast, so its message still names `f32`.
pub fn read_dyn_f32(r: &mut Reader) -> Result<f32, String> {
    if matches!(r.bytes.get(r.at), Some(4)) {
        r.at += 1;
        return Ok(r.f64()? as f32);
    }
    serde_json::from_value(read_dyn(r)?).map_err(|e| format!("TypeError: {e}"))
}

/// An optional JS value: `undefined` and `null` are `None`, as JSON gives for an `Option`.
pub fn read_dyn_opt(r: &mut Reader) -> Result<Option<Value>, String> {
    if matches!(r.bytes.get(r.at), Some(0 | 1)) {
        r.at += 1;
        return Ok(None);
    }
    read_dyn(r).map(Some)
}

/// Any JS value, tagged: 0 undefined, 1 null, 2 false, 3 true, 4 number, 5 string, 6 array,
/// 7 object, and from JS only 8 JSON text with markers and 9 a `Date`'s time value.
pub fn read_dyn(r: &mut Reader) -> Result<Value, String> {
    let units = |r: &mut Reader| -> Result<Vec<u16>, String> {
        let n = r.count()?;
        let bytes = r.take(n.checked_mul(2).ok_or(SHORT)?)?;
        Ok(bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect())
    };
    Ok(match r.tag()? {
        0 => json!({"$undefined": true}),
        1 => Value::Null,
        2 => Value::Bool(false),
        3 => Value::Bool(true),
        4 => js_number(r.f64()?),
        5 => js_string(units(r)?),
        6 => {
            let n = r.count()?;
            let mut out = Vec::with_capacity(n.min(1 << 16));
            for _ in 0..n {
                out.push(read_dyn(r)?);
            }
            Value::Array(out)
        }
        7 => {
            let n = r.count()?;
            let mut out = Map::new();
            for _ in 0..n {
                let key = String::from_utf16_lossy(&units(r)?);
                out.insert(key, read_dyn(r)?);
            }
            Value::Object(out)
        }
        // A bigint, Date, Map, Set or bytes: the JSON text, markers included, that the JSON path
        // would have sent for it (JS only; see `JSON_TEXT`).
        8 => json_text(&units(r)?)?,
        // A `Date` as its time value (JS only): the marker the JSON path gives the port for it.
        9 => date_value(r)?,
        t => return Err(format!("TypeError: unknown value tag {t}")),
    })
}

/// The markers `write_dyn` sends as JSON text (tag 8) for the JS codec's `revive`, where the
/// language's side of the wire reads that tag (`JSON_TEXT`).
const REVIVED: [&str; 8] = [
    "$bigint", "$date", "$regexp", "$bytes", "$buffer", "$map", "$set", "$object",
];

fn marker<'v>(v: &'v Value, key: &str) -> Option<&'v Value> {
    v.as_object().filter(|o| o.len() == 1).and_then(|o| o.get(key))
}

fn write_units16(w: &mut Writer, v: &Value) -> Option<()> {
    if let Value::String(s) = v {
        w.string16(s);
        return Some(());
    }
    let units: Vec<u16> = marker(v, "$utf16")?
        .as_array()?
        .iter()
        .map(|u| u.as_u64().and_then(|u| u16::try_from(u).ok()))
        .collect::<Option<_>>()?;
    w.units(&units);
    Some(())
}

/// Writes any JSON value as a tagged JS value; markers become what they stand for.
pub fn write_dyn(w: &mut Writer, v: &Value) {
    match v {
        Value::Null => w.tag(1),
        Value::Bool(b) => w.tag(if *b { 3 } else { 2 }),
        Value::Number(n) => {
            w.tag(4);
            w.f64(n.as_f64().unwrap_or(f64::NAN));
        }
        Value::String(s) => {
            w.tag(5);
            let units: Vec<u16> = s.encode_utf16().collect();
            w.count(units.len());
            for u in units {
                w.0.extend_from_slice(&u.to_le_bytes());
            }
        }
        Value::Array(items) => {
            w.tag(6);
            w.count(items.len());
            for x in items {
                write_dyn(w, x);
            }
        }
        Value::Object(o) => {
            if marker(v, "$undefined").is_some() {
                w.tag(0);
            } else if let Some(x) = value_float(v).filter(|_| marker(v, "$num").is_some()) {
                w.tag(4);
                w.f64(x);
            } else if let Some(units) = marker(v, "$utf16").and_then(Value::as_array) {
                w.tag(5);
                w.count(units.len());
                for u in units {
                    w.0.extend_from_slice(&u16::try_from(u.as_u64().unwrap_or(0xFFFD)).unwrap_or(0xFFFD).to_le_bytes());
                }
            } else if let Some(t) = date_time(v) {
                w.tag(9);
                w.f64(t);
            } else if JSON_TEXT && o.len() == 1 && o.keys().any(|k| REVIVED.contains(&k.as_str())) {
                // A bigint, a Date, a Map, a Set, bytes or an escaped plain object has no tag of
                // its own: it goes as JSON text, which JS revives as the JSON path does.
                w.tag(8);
                w.string16(&serde_json::to_string(v).unwrap_or_default());
            } else {
                w.tag(7);
                w.count(o.len());
                for (k, x) in o {
                    let units: Vec<u16> = k.encode_utf16().collect();
                    w.count(units.len());
                    for u in units {
                        w.0.extend_from_slice(&u.to_le_bytes());
                    }
                    write_dyn(w, x);
                }
            }
        }
    }
}

/// Writes a typed result's JSON value as a tagged JS value, as `to_plain_json` sends it on the JSON
/// path: a typed value holds no markers, so an object shaped like one (`{"$date": "x"}` from a
/// map) stays a plain object instead of becoming what the marker stands for.
pub fn write_dyn_plain(w: &mut Writer, v: &Value) {
    match v {
        Value::Array(items) => {
            w.tag(6);
            w.count(items.len());
            for x in items {
                write_dyn_plain(w, x);
            }
        }
        Value::Object(o) => {
            w.tag(7);
            w.count(o.len());
            for (k, x) in o {
                let units: Vec<u16> = k.encode_utf16().collect();
                w.count(units.len());
                for u in units {
                    w.0.extend_from_slice(&u.to_le_bytes());
                }
                write_dyn_plain(w, x);
            }
        }
        _ => write_dyn(w, v),
    }
}

/// The start of the error a result of the wrong shape raises; JS bridges answer it by running
/// the call through JSON instead.
pub const MISMATCH: &str = "TypeError: the port returned ";

fn mismatch(schema: &str, v: &Value) -> String {
    format!("{MISMATCH}{v} where the original returns {schema}")
}

/// Writes a JSON value as `schema`; the port's value must fit the original's type.
pub fn write_value(w: &mut Writer, v: &Value, schema: &Schema) -> Result<(), String> {
    match schema {
        Schema::I64 => w.i64(
            v.as_i64()
                .or_else(|| {
                    v.as_f64()
                        .filter(|&f| {
                            f.is_finite()
                                && f.fract() == 0.0
                                && f >= (i64::MIN as f64)
                                && f < 9_223_372_036_854_775_808.0
                        })
                        .map(|f| f as i64)
                })
                .ok_or_else(|| mismatch("an integer", v))?,
        ),
        Schema::F64 => w.f64(value_float(v).ok_or_else(|| mismatch("a float", v))?),
        Schema::Bool => w.bool(v.as_bool().ok_or_else(|| mismatch("a bool", v))?),
        Schema::Str => match v {
            Value::Null => w.tag(0),
            Value::String(s) => w.string(s),
            _ => return Err(mismatch("a string", v)),
        },
        Schema::Opt(inner) => {
            if v.is_null() {
                w.tag(0);
            } else {
                w.tag(1);
                write_value(w, v, inner)?;
            }
        }
        Schema::List(item) => match v {
            Value::Null => w.tag(0),
            Value::Array(items) => {
                w.tag(1);
                w.count(items.len());
                for x in items {
                    write_value(w, x, item)?;
                }
            }
            _ => return Err(mismatch("a list", v)),
        },
        Schema::Map(item) => match v {
            Value::Null => w.tag(0),
            Value::Object(o) => {
                w.tag(1);
                w.count(o.len());
                for (k, x) in o {
                    w.string(k);
                    write_value(w, x, item)?;
                }
            }
            _ => return Err(mismatch("a map", v)),
        },
        Schema::Struct(fields) => match v {
            Value::Null => w.tag(0),
            Value::Object(o) => {
                w.tag(1);
                for (key, field) in *fields {
                    write_value(w, o.get(*key).unwrap_or(&Value::Null), field)?;
                }
            }
            _ => return Err(mismatch("a struct", v)),
        },
        Schema::Tuple(items) => match v {
            Value::Array(values) if values.len() == items.len() => {
                for (x, s) in values.iter().zip(*items) {
                    write_value(w, x, s)?;
                }
            }
            _ => return Err(mismatch("several results", v)),
        },
        Schema::Num => w.f64(value_float(v).ok_or_else(|| mismatch("a number", v))?),
        Schema::Str16 => write_units16(w, v).ok_or_else(|| mismatch("a string", v))?,
        Schema::OptJs(inner) => {
            if marker(v, "$undefined").is_some() {
                w.tag(0);
            } else if v.is_null() {
                w.tag(2);
            } else {
                w.tag(1);
                write_value(w, v, inner)?;
            }
        }
        Schema::Obj(fields) => {
            let o = v.as_object().ok_or_else(|| mismatch("an object", v))?;
            w.tag(u8::try_from(o.len()).map_err(|_| mismatch("an object of at most 255 keys", v))?);
            for (k, x) in o {
                match fields.iter().position(|(key, _)| key == k) {
                    Some(i) if i < 255 => {
                        w.tag(i as u8);
                        write_value(w, x, &fields[i].1)?;
                    }
                    _ => {
                        w.tag(255);
                        w.string16(k);
                        write_dyn(w, x);
                    }
                }
            }
        }
        Schema::Map16(item) => match v {
            Value::Null => w.tag(0),
            Value::Object(o) => {
                w.tag(1);
                w.count(o.len());
                for (k, x) in o {
                    w.string16(k);
                    write_value(w, x, item)?;
                }
            }
            _ => return Err(mismatch("a record", v)),
        },
        Schema::Dyn => write_dyn(w, v),
    }
    Ok(())
}
"#;

/// The end of `wire.rs` for a JS crate: the JS side of the wire sends what it has no tag for (a
/// bigint, a `Map`, a `Set`, bytes, an escaped plain object) as the JSON text the JSON path would
/// send (tag 8), and reads it back, and a `Date` as its time value (tag 9). Its crate's
/// `serde_json` has `unbounded_depth`.
const WIRE_JSON_TEXT_RS: &str = r#"
/// What the wire has no tag for goes as JSON text with its markers (tag 8).
const JSON_TEXT: bool = true;

fn json_text(units: &[u16]) -> Result<Value, String> {
    let text = String::from_utf16(units)
        .map_err(|_| "TypeError: a value sent as JSON is not well-formed".to_string())?;
    let mut de = serde_json::Deserializer::from_str(&text);
    de.disable_recursion_limit();
    de.into_iter::<Value>()
        .next()
        .ok_or(SHORT)?
        .map_err(|e| format!("TypeError: {e}"))
}

/// A `Date` crosses as its time value (tag 9), not as JSON text: JS sends `getTime()` and makes
/// `new Date(t)` of what it reads. The port sees what the JSON path gives it, the marker
/// `{"$date": <toISOString>}`, or `{"$date": "Invalid"}` for an invalid date.
fn date_value(r: &mut Reader) -> Result<Value, String> {
    let text = iso_date(r.f64()?).unwrap_or_else(|| "Invalid".to_string());
    Ok(json!({ "$date": text }))
}

/// The time value of a `$date` marker that goes as tag 9: NaN for `"Invalid"`, or the time value
/// whose `toISOString` is exactly the marker's text. JS makes the same `Date` of that number as
/// `new Date(text)` does. Any other text (`"2020-01-01"`, a day that does not exist, a year written
/// with six digits that needs four) goes as JSON text, which JS parses as the JSON path does.
fn date_time(v: &Value) -> Option<f64> {
    let text = marker(v, "$date")?.as_str()?;
    if text == "Invalid" {
        return Some(f64::NAN);
    }
    let b = text.as_bytes();
    let (year, rest) = match b.first()? {
        b'+' => (digits(b.get(1..7)?)?, b.get(7..)?),
        b'-' => (-digits(b.get(1..7)?)?, b.get(7..)?),
        _ => (digits(b.get(..4)?)?, b.get(4..)?),
    };
    let field = |at: usize, n: usize| rest.get(at..at + n).and_then(digits);
    let days = days_from_civil(year, field(1, 2)?, field(4, 2)?);
    let ms = days * 86_400_000
        + field(7, 2)? * 3_600_000
        + field(10, 2)? * 60_000
        + field(13, 2)? * 1000
        + field(16, 3)?;
    // Whatever the text holds besides those digits (the separators, its length, a month 13, a
    // February 30, `-000000`) shows in the text `toISOString` writes for the time value.
    let t = ms as f64;
    (iso_date(t).as_deref() == Some(text)).then_some(t)
}

fn digits(b: &[u8]) -> Option<i64> {
    b.iter().try_fold(0i64, |n, &c| c.is_ascii_digit().then(|| n * 10 + i64::from(c - b'0')))
}

/// `Date.prototype.toISOString` of a time value; `None` where it throws (an invalid date). The
/// time value is clipped as `new Date(t)` clips it.
fn iso_date(t: f64) -> Option<String> {
    if t.is_nan() || t.abs() > 8.64e15 {
        return None;
    }
    let ms = t.trunc() as i64;
    let (days, in_day) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (year, month, day) = civil_from_days(days);
    let year = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else if year < 0 {
        format!("-{:06}", -year)
    } else {
        format!("+{year:06}")
    };
    Some(format!(
        "{year}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        in_day / 3_600_000,
        in_day / 60_000 % 60,
        in_day / 1000 % 60,
        in_day % 1000
    ))
}

/// Days since 1970-01-01 of a proleptic Gregorian date (month 1 to 12).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The proleptic Gregorian date of a day since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}
"#;

/// The end of `wire.rs` for the other languages: their side of the wire reads no tag 8, and their
/// crates' `serde_json` has no `unbounded_depth`.
const WIRE_NO_JSON_TEXT_RS: &str = r#"
/// This language's side of the wire has no JSON text tag: every value goes by its own tags.
const JSON_TEXT: bool = false;

fn json_text(_: &[u16]) -> Result<Value, String> {
    Err("TypeError: unknown value tag 8".to_string())
}

fn date_value(_: &mut Reader) -> Result<Value, String> {
    Err("TypeError: unknown value tag 9".to_string())
}

/// No `Date` tag either: a `$date` marker is an object like any other.
fn date_time(_: &Value) -> Option<f64> {
    None
}
"#;

/// `src/wire.rs` of a crate: with the JSON text tag only where the other side is JS.
pub fn wire_rs(js: bool) -> String {
    let tail = if js {
        WIRE_JSON_TEXT_RS
    } else {
        WIRE_NO_JSON_TEXT_RS
    };
    format!("{WIRE_RS}{tail}")
}

/// Rust statements that read every argument of a port function from `r`; `None` when one does
/// not fit.
pub fn rust_read_args(
    params: &[(String, Ty)],
    port_params: &[(String, String)],
    schema_prefix: &str,
    statics: &mut String,
) -> Option<String> {
    let mut out = String::new();
    for (i, ((_, ty), (name, rust))) in params.iter().zip(port_params).enumerate() {
        let schema = format!("{schema_prefix}_{i}");
        let read = rust_read(ty, rust, &schema)?;
        if read.contains(&schema) {
            let _ = writeln!(
                statics,
                "static {schema}: wire::Schema = {};",
                schema_expr(ty)
            );
        }
        let _ = writeln!(out, "        let {name}: {rust} = {read};");
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the JS side of the wire reads JSON text (tag 8), and only JS crates have
    /// `serde_json`'s `unbounded_depth`: a Go or Java crate given the JS ending did not build.
    #[test]
    fn only_js_crates_get_the_json_text_tag() {
        let js = wire_rs(true);
        let other = wire_rs(false);
        assert!(js.contains("const JSON_TEXT: bool = true;"));
        assert!(js.contains("disable_recursion_limit"));
        assert!(other.contains("const JSON_TEXT: bool = false;"));
        assert!(!other.contains("disable_recursion_limit"));
        assert!(!WIRE_RS.contains("disable_recursion_limit"));
        // A `Date` as its time value (tag 9) is JS's too: the other sides read no tag 9 and write
        // a `$date` marker as an object.
        assert!(js.contains("fn iso_date("));
        assert!(!other.contains("fn iso_date("));
        assert!(other.contains("Err(\"TypeError: unknown value tag 9\".to_string())"));
    }

    fn list(item: Ty) -> Ty {
        Ty::List {
            item: Box::new(item),
            native: String::new(),
            array: false,
        }
    }

    #[test]
    fn reads_fit_the_port_types() {
        let strings = list(Ty::Str);
        assert_eq!(
            rust_read(&strings, "Vec<String>", "S").unwrap(),
            "r.list(|r| r.string())?"
        );
        let boxed = Ty::Opt {
            inner: Box::new(Ty::I64("int".into())),
            native: "Integer".into(),
        };
        assert_eq!(
            rust_read(&boxed, "i64", "S").unwrap(),
            "r.required(|r| r.i64())?"
        );
        assert_eq!(
            rust_read(&boxed, "Option<i64>", "S").unwrap(),
            "r.opt(|r| r.i64())?"
        );
        assert_eq!(
            rust_read(&strings, "serde_json::Value", "S").unwrap(),
            "wire::read_value(r, &S)?"
        );
        // A port type that does not fit the wire type keeps the JSON bridge.
        assert!(rust_read(&strings, "Vec<i64>", "S").is_none());
    }

    #[test]
    fn a_scalar_float_under_an_untyped_declaration_keeps_nan_and_infinities() {
        // `serde_json::to_value(NaN)` is `Value::Null`, so a port typed `f64` whose declaration
        // says only `unknown` reached JS as `null`: `diff` then blamed the port for a binding bug.
        let code = rust_write(&Ty::Dyn, "f64", "out", "S", 0).unwrap();
        assert!(code.contains("w.f64("), "{code}");
        assert!(!code.contains("to_value"), "{code}");
        let single = rust_write(&Ty::Dyn, "f32", "out", "S", 0).unwrap();
        assert!(single.contains("w.f64("), "{single}");
        // A qualified spelling is the same type.
        for spelled in ["std::primitive::f64", "core::primitive::f32"] {
            let qualified = rust_write(&Ty::Dyn, spelled, "out", "S", 0).unwrap();
            assert!(qualified.contains("w.f64("), "{spelled}: {qualified}");
            assert!(!qualified.contains("to_value"), "{spelled}: {qualified}");
        }
    }

    #[test]
    fn a_scalar_float_under_an_untyped_declaration_reads_nan_and_minus_zero() {
        // `read_dyn` makes NaN, the infinities and -0 into `{"$num": ...}`, and `from_value`
        // refused that object: a port typed `f64` whose declaration says only `unknown` threw
        // `TypeError: invalid type: map, expected f64` for a number the writer sends as is.
        assert_eq!(
            rust_read(&Ty::Dyn, "f64", "S").unwrap(),
            "wire::read_dyn_f64(r)?"
        );
        assert_eq!(
            rust_read(&Ty::Dyn, "f32", "S").unwrap(),
            "wire::read_dyn_f32(r)?"
        );
        // A qualified spelling is the same type.
        for (spelled, read) in [
            ("std::primitive::f64", "wire::read_dyn_f64(r)?"),
            ("core::primitive::f32", "wire::read_dyn_f32(r)?"),
        ] {
            assert_eq!(
                rust_read(&Ty::Dyn, spelled, "S").unwrap(),
                read,
                "{spelled}"
            );
        }
        // Each helper reads tag 4's bits; any other value keeps serde's own message.
        for helper in [
            "pub fn read_dyn_f64(r: &mut Reader) -> Result<f64, String> {",
            "pub fn read_dyn_f32(r: &mut Reader) -> Result<f32, String> {",
        ] {
            assert!(WIRE_RS.contains(helper), "wire::WIRE_RS lost {helper}");
        }
        // A `Value` port still reads the tagged value, and a string port still cannot take one.
        assert_eq!(
            rust_read(&Ty::Dyn, "Value", "S").unwrap(),
            "wire::read_value(r, &S)?"
        );
        assert!(
            rust_read(&Ty::Dyn, "String", "S")
                .unwrap()
                .contains("from_value")
        );
    }

    #[test]
    fn writes_fit_the_port_types() {
        let floats = list(Ty::F64("double".into()));
        assert_eq!(
            rust_write(&floats, "Vec<f64>", "out", "S", 0).unwrap(),
            "w.tag(1); w.count(out.len()); for x0 in out.iter() { w.f64(*x0); }"
        );
        assert_eq!(
            schema_expr(&floats),
            "wire::Schema::List(&wire::Schema::F64)"
        );
    }

    #[test]
    fn custom_types_ending_in_value_or_qualified_f64_are_not_misread_or_written() {
        // Custom port types containing `Value` as a substring must not route through `wire::read_value` /
        // `wire::write_value`; when they do not fit structurally they fall back to JSON (`None`).
        let strings = list(Ty::Str);
        for custom in ["KeyValue", "Vec<MyValue>", "Option<ValueWrapper>"] {
            assert!(rust_read(&strings, custom, "S").is_none(), "{custom}");
            assert!(
                rust_write(&strings, custom, "out", "S", 0).is_none(),
                "{custom}"
            );
        }
        // Genuine `Value` inside an unmatched container still routes through `read_value` / `write_value`.
        assert!(
            rust_read(&strings, "HashMap<String, Value>", "S")
                .unwrap()
                .contains("wire::read_value"),
        );
        assert!(
            rust_write(
                &strings,
                "HashMap<String, serde_json::Value>",
                "out",
                "S",
                0
            )
            .unwrap()
            .contains("wire::write_value"),
        );

        // `my_mod::f64` / `my_mod::f32` under `Ty::Dyn` must be handled symmetrically by `rust_read`
        // and `rust_write` (not treated as Rust's primitive float).
        for custom_float in ["my_mod::f64", "my_mod::f32"] {
            assert!(
                rust_read(&Ty::Dyn, custom_float, "S")
                    .unwrap()
                    .contains("wire::read_dyn"),
                "{custom_float}"
            );
            let write = rust_write(&Ty::Dyn, custom_float, "out", "S", 0).unwrap();
            assert!(write.contains("wire::write_dyn"), "{custom_float}: {write}");
            assert!(!write.contains("w.f64("), "{custom_float}: {write}");
        }
    }
}
