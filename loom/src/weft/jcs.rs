//! RFC 8785 JSON Canonicalization Scheme: the one byte form every Weft hash and signature is made over
//! (`week1-contracts.md` §2.1). Object members sorted by their names' UTF-16 code units, no whitespace, numbers as
//! ECMAScript writes an IEEE double, strings with only the escapes JSON requires.

use serde_json::Value;

/// Why a value has no canonical form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JcsError {
    /// NaN and the infinities are not JSON numbers.
    NotFinite,
}

/// The canonical UTF-8 bytes of `v`.
pub fn canonical(v: &Value) -> Result<Vec<u8>, JcsError> {
    let mut out = String::new();
    write(v, &mut out)?;
    Ok(out.into_bytes())
}

/// The canonical form of `v` as text.
pub fn canonical_string(v: &Value) -> Result<String, JcsError> {
    let mut out = String::new();
    write(v, &mut out)?;
    Ok(out)
}

fn write(v: &Value, out: &mut String) -> Result<(), JcsError> {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&number(n)?),
        Value::String(s) => string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(item, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut members: Vec<(&String, &Value)> = map.iter().collect();
            members.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            out.push('{');
            for (i, (k, val)) in members.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                string(k, out);
                out.push(':');
                write(val, out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

/// A JSON number as ECMAScript's `Number.prototype.toString` writes the IEEE double it denotes (RFC 8785 §3.2.2.3).
/// Integers past 2^53 lose precision exactly as they would in JavaScript.
fn number(n: &serde_json::Number) -> Result<String, JcsError> {
    let f = if let Some(i) = n.as_i64() {
        i as f64
    } else if let Some(u) = n.as_u64() {
        u as f64
    } else {
        n.as_f64().ok_or(JcsError::NotFinite)?
    };
    double(f)
}

/// ECMAScript's form of an IEEE double; `-0` is written `0`.
pub fn double(f: f64) -> Result<String, JcsError> {
    if !f.is_finite() {
        return Err(JcsError::NotFinite);
    }
    if f == 0.0 {
        return Ok("0".to_string());
    }
    let mut buf = ryu_js::Buffer::new();
    Ok(buf.format_finite(f).to_string())
}

/// A string with JSON's required escapes only: `"` and `\`, the short forms `\b \f \n \r \t`, and `\u00xx` (lowercase
/// hex) for the other control characters. Everything else, `/` and non-ASCII included, is written as itself.
fn string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn jcs(text: &str) -> String {
        canonical_string(&serde_json::from_str(text).unwrap()).unwrap()
    }

    /// RFC 8785 §3.2.2's example: literals, numbers and a string with escapes.
    #[test]
    fn the_rfc_example_is_byte_exact() {
        let input = r#"{
            "numbers": [333333333.33333329, 1E30, 4.50, 2e-3, 0.000000000000000000000000001],
            "string": "\u20ac$\u000F\u000aA'\u0042\u0022\u005c\\\"\/",
            "literals": [null, true, false]
        }"#;
        assert_eq!(
            jcs(input),
            r#"{"literals":[null,true,false],"numbers":[333333333.3333333,1e+30,4.5,0.002,1e-27],"string":"€$\u000f\nA'B\"\\\\\"/"}"#
        );
    }

    /// RFC 8785 §3.2.3: members sort by UTF-16 code units, so an astral character (a surrogate pair from D83D) sorts
    /// before U+FB33.
    #[test]
    fn members_sort_by_utf16_code_units() {
        let input = r#"{"\u20ac":"Euro Sign","\r":"Carriage Return","\ufb33":"Hebrew Letter Dalet With Dagesh",
            "1":"One","\ud83d\ude00":"Emoji: Grinning Face","\u0080":"Control","\u00f6":"Latin Small Letter O With Diaeresis"}"#;
        let order = ["\\r", "1", "\u{80}", "ö", "€", "😀", "\u{fb33}"];
        let out = jcs(input);
        let mut at = 0;
        for k in order {
            let found = out[at..].find(&format!("\"{k}\":")).unwrap_or_else(|| panic!("{k} out of order in {out}"));
            at += found + 1;
        }
    }

    /// RFC 8785 Appendix B: IEEE doubles and their ECMAScript forms.
    #[test]
    fn numbers_take_their_ecmascript_form() {
        let cases: &[(u64, &str)] = &[
            (0x0000000000000000, "0"),
            (0x8000000000000000, "0"),
            (0x0000000000000001, "5e-324"),
            (0x8000000000000001, "-5e-324"),
            (0x7fefffffffffffff, "1.7976931348623157e+308"),
            (0xffefffffffffffff, "-1.7976931348623157e+308"),
            (0x4340000000000000, "9007199254740992"),
            (0xc340000000000000, "-9007199254740992"),
            (0x4430000000000000, "295147905179352830000"),
            (0x44b52d02c7e14af5, "9.999999999999997e+22"),
            (0x44b52d02c7e14af6, "1e+23"),
            (0x44b52d02c7e14af7, "1.0000000000000001e+23"),
            (0x444b1ae4d6e2ef4e, "999999999999999700000"),
            (0x444b1ae4d6e2ef4f, "999999999999999900000"),
            (0x444b1ae4d6e2ef50, "1e+21"),
            (0x3eb0c6f7a0b5ed8c, "9.999999999999997e-7"),
            (0x3eb0c6f7a0b5ed8d, "0.000001"),
            (0x41b3de4355555553, "333333333.3333332"),
            (0x41b3de4355555554, "333333333.33333325"),
            (0x41b3de4355555555, "333333333.3333333"),
            (0x41b3de4355555556, "333333333.3333334"),
            (0x41b3de4355555557, "333333333.33333343"),
            (0xbecbf647612f3696, "-0.0000033333333333333333"),
            (0x43143ff3c1cb0959, "1424953923781206.2"),
        ];
        for (bits, want) in cases {
            assert_eq!(double(f64::from_bits(*bits)).unwrap(), *want, "{bits:#018x}");
        }
        assert_eq!(double(f64::NAN), Err(JcsError::NotFinite));
        assert_eq!(double(f64::INFINITY), Err(JcsError::NotFinite));
        assert_eq!(jcs("[48211, -1, 1.0, 100, 1e2, 9007199254740993]"), "[48211,-1,1,100,100,9007199254740992]");
    }

    #[test]
    fn strings_keep_non_ascii_and_escape_only_what_json_requires() {
        assert_eq!(canonical_string(&json!("a/b é 😀 \u{1f} \u{7f}")).unwrap(), "\"a/b é 😀 \\u001f \u{7f}\"");
        assert_eq!(canonical_string(&json!("\u{8}\u{c}\n\r\t\"\\")).unwrap(), r#""\b\f\n\r\t\"\\""#);
        assert_eq!(canonical_string(&json!({"b": [], "a": {}, "": null})).unwrap(), r#"{"":null,"a":{},"b":[]}"#);
    }

    /// More of A0-F0's inputs: nesting, empty containers, escaped input forms, exponents, top-level scalars. Unicode
    /// is never normalised: `é` precomposed and decomposed stay different bytes.
    #[test]
    fn more_inputs_take_one_form() {
        let cases: &[(&str, &str)] = &[
            (r#"{"b":{"d":1,"c":[{"z":0,"a":-0.0}]},"a":[]}"#, r#"{"a":[],"b":{"c":[{"a":0,"z":0}],"d":1}}"#),
            (r#"[{}, [], "", 0]"#, r#"[{},[],"",0]"#),
            (r#""\u00e9\ud83d\ude00\u002f""#, "\"é😀/\""),
            (r#""e\u0301""#, "\"e\u{301}\""),
            ("[1e-7, 123e-2, 1E+2, -1.5e300, 0.1]", "[1e-7,1.23,100,-1.5e+300,0.1]"),
            ("true", "true"),
            ("null", "null"),
            (r#"{"aa":1,"a":2,"B":3,"_":4}"#, r#"{"B":3,"_":4,"a":2,"aa":1}"#),
        ];
        for (input, want) in cases {
            assert_eq!(jcs(input), *want, "{input}");
        }
        assert_ne!(jcs("\"\u{e9}\""), jcs("\"e\u{301}\""), "no normalisation");
    }
}
