//! `API.g.cs`: typed C# wrappers (`AmericasM.ServerNatives`) for every server and shared script
//! function in the binding table, each calling `Natives.Invoke` with the function's Lua name.
//!
//! Simple Lua types map to C# types (`integer` → `long`, `number` → `double`, `string`,
//! `boolean` → `bool`, `T?` → nullable); anything else (tables, unions, `any`) is `object?`.
//! Functions that take a Lua callback are left out: C# resources use events for those.

use std::fmt::Write as _;

use americasm_scripting::{ApiDocEntry, ApiParamDoc};

/// The C# keywords a parameter name may not use bare.
const CS_KEYWORDS: &[&str] = &[
    "abstract",
    "as",
    "base",
    "bool",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "checked",
    "class",
    "const",
    "continue",
    "decimal",
    "default",
    "delegate",
    "do",
    "double",
    "else",
    "enum",
    "event",
    "explicit",
    "extern",
    "false",
    "finally",
    "fixed",
    "float",
    "for",
    "foreach",
    "goto",
    "if",
    "implicit",
    "in",
    "int",
    "interface",
    "internal",
    "is",
    "lock",
    "long",
    "namespace",
    "new",
    "null",
    "object",
    "operator",
    "out",
    "override",
    "params",
    "private",
    "protected",
    "public",
    "readonly",
    "ref",
    "return",
    "sbyte",
    "sealed",
    "short",
    "sizeof",
    "stackalloc",
    "static",
    "string",
    "struct",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "uint",
    "ulong",
    "unchecked",
    "unsafe",
    "ushort",
    "using",
    "virtual",
    "void",
    "volatile",
    "while",
];

/// The C# type of a simple Lua type, else `None` (→ `object?`).
fn simple_type(lua: &str) -> Option<&'static str> {
    match lua.trim() {
        "integer" => Some("long"),
        "number" => Some("double"),
        "string" => Some("string"),
        "boolean" => Some("bool"),
        _ => None,
    }
}

/// A parameter's C# type and whether it may be left out (`T?`).
fn param_type(lua: &str) -> (String, bool) {
    let t = lua.trim();
    if let Some(inner) = t.strip_suffix('?') {
        let cs = simple_type(inner).map_or("object".to_owned(), str::to_owned);
        return (format!("{cs}?"), true);
    }
    match simple_type(t) {
        Some(cs) => (cs.to_owned(), false),
        None => ("object?".to_owned(), false),
    }
}

/// The C# return type for a Lua return description: `None` for nothing, `List<object?>` for
/// several values, a simple type (nullable when it may be nil), else `object?`.
fn return_type(lua: &str) -> Option<String> {
    let t = lua.trim();
    if t.is_empty() || t == "nil" {
        return None;
    }
    if t.contains(',') {
        return Some("List<object?>".to_owned());
    }
    let nullable_simple = |inner: &str| simple_type(inner).map(|cs| format!("{cs}?"));
    if let Some(inner) = t.strip_suffix('?') {
        return Some(nullable_simple(inner).unwrap_or_else(|| "object?".to_owned()));
    }
    if let Some(inner) = t.strip_suffix("|nil") {
        return Some(nullable_simple(inner).unwrap_or_else(|| "object?".to_owned()));
    }
    Some(match simple_type(t) {
        Some("string") => "string?".to_owned(),
        Some(cs) => cs.to_owned(),
        None => "object?".to_owned(),
    })
}

/// A C# identifier for a Lua parameter name, or `None` when it is not one word.
fn param_name(raw: &str) -> Option<String> {
    let n = raw.trim();
    let mut chars = n.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return None;
    }
    Some(if CS_KEYWORDS.contains(&n) {
        format!("@{n}")
    } else {
        n.to_owned()
    })
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Whether `entry` gets a C# wrapper: server or shared, no callback parameters, plain names.
fn wrappable(entry: &ApiDocEntry) -> bool {
    matches!(entry.side, "server" | "shared")
        && entry
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        && entry.params.iter().all(|p: &ApiParamDoc| {
            !p.lua_type.contains("fun(") && (p.name.trim() == "..." || param_name(p.name).is_some())
        })
}

fn render_method(out: &mut String, entry: &ApiDocEntry) {
    let mut params = Vec::new();
    let mut args = Vec::new();
    let mut has_varargs = false;
    // Optional parameters must come last in C#; once one is optional, the rest are too.
    let mut optional = false;
    for p in entry.params {
        if p.name.trim() == "..." {
            params.push("params object?[] rest".to_owned());
            has_varargs = true;
            break;
        }
        let name = param_name(p.name).unwrap_or_else(|| "arg".to_owned());
        let (ty, opt) = param_type(p.lua_type);
        optional |= opt;
        if optional {
            let ty = if ty.ends_with('?') {
                ty
            } else {
                format!("{ty}?")
            };
            params.push(format!("{ty} {name} = null"));
        } else {
            params.push(format!("{ty} {name}"));
        }
        args.push(name);
    }
    let _ = writeln!(
        out,
        "    /// <summary>{}</summary>",
        xml_escape(entry.summary)
    );
    for p in entry.params {
        let doc_name = if p.name.trim() == "..." {
            Some("rest".to_owned())
        } else {
            param_name(p.name)
        };
        if let Some(name) = doc_name {
            let _ = writeln!(
                out,
                "    /// <param name=\"{}\">{}</param>",
                name.trim_start_matches('@'),
                xml_escape(p.description)
            );
        }
    }
    let call_args = if has_varargs {
        if args.is_empty() {
            ", rest".to_owned()
        } else {
            format!(", [{}, ..rest]", args.join(", "))
        }
    } else if args.is_empty() {
        String::new()
    } else {
        format!(", {}", args.join(", "))
    };
    let name = entry.name;
    match return_type(entry.returns) {
        None => {
            let _ = writeln!(
                out,
                "    public static void {name}({}) => Natives.Call(\"{name}\"{call_args});",
                params.join(", ")
            );
        }
        Some(ret) if ret == "List<object?>" => {
            let _ = writeln!(
                out,
                "    public static List<object?> {name}({}) => Natives.Invoke(\"{name}\"{call_args});",
                params.join(", ")
            );
        }
        Some(ret) => {
            let generic = ret.trim_end_matches('?');
            let generic = if generic == "object" {
                "object"
            } else {
                generic
            };
            let bang = if ret.ends_with('?') { "" } else { "!" };
            let _ = writeln!(
                out,
                "    public static {ret} {name}({}) => Natives.Call<{generic}{q}>(\"{name}\"{call_args}){bang};",
                params.join(", "),
                q = if ret.ends_with('?') && generic != "object" && generic != "string" {
                    "?"
                } else {
                    ""
                },
            );
        }
    }
    out.push('\n');
}

/// Renders `API.g.cs` for `entries`.
pub fn render_csharp(entries: &[ApiDocEntry]) -> String {
    let mut out = String::new();
    out.push_str(
        "// <auto-generated>\n\
         // Generated by americasm-api-docgen from the script binding table; do not edit.\n\
         // </auto-generated>\n\
         #nullable enable\n\
         using System.Collections.Generic;\n\
         \n\
         namespace AmericasM;\n\
         \n\
         /// <summary>Every server and shared script function with C# types (generated). Functions\n\
         /// taking a Lua callback are not here: use events.</summary>\n\
         public static class ServerNatives\n\
         {\n",
    );
    let mut sorted: Vec<&ApiDocEntry> = entries.iter().filter(|e| wrappable(e)).collect();
    sorted.sort_by_key(|e| e.name);
    sorted.dedup_by_key(|e| e.name);
    for entry in sorted {
        render_method(&mut out, entry);
    }
    // No blank line before the closing brace.
    while out.ends_with("\n\n") {
        out.pop();
    }
    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        name: &'static str,
        side: &'static str,
        params: &'static [ApiParamDoc],
        returns: &'static str,
    ) -> ApiDocEntry {
        ApiDocEntry {
            name,
            category: "C",
            side,
            summary: "Does <it> & more.",
            params,
            returns,
            example: "",
        }
    }

    #[test]
    fn types_defaults_keywords_and_skips() {
        static PARAMS_A: [ApiParamDoc; 3] = [
            ApiParamDoc {
                name: "player",
                lua_type: "integer",
                description: "d",
            },
            ApiParamDoc {
                name: "event",
                lua_type: "string",
                description: "d",
            },
            ApiParamDoc {
                name: "reason",
                lua_type: "string?",
                description: "d",
            },
        ];
        static PARAMS_CB: [ApiParamDoc; 1] = [ApiParamDoc {
            name: "cb",
            lua_type: "fun()",
            description: "d",
        }];
        static PARAMS_VAR: [ApiParamDoc; 2] = [
            ApiParamDoc {
                name: "name",
                lua_type: "string",
                description: "d",
            },
            ApiParamDoc {
                name: "...",
                lua_type: "any",
                description: "d",
            },
        ];
        static PARAMS_VAR_ONLY: [ApiParamDoc; 1] = [ApiParamDoc {
            name: "...",
            lua_type: "any",
            description: "d",
        }];
        let entries = [
            entry("Kick", "server", &PARAMS_A, "boolean"),
            entry("OnThing", "server", &PARAMS_CB, "nil"),
            entry("ClientOnly", "client", &[], "nil"),
            entry("Emit", "shared", &PARAMS_VAR, "nil"),
            entry("EmitOnlyVar", "shared", &PARAMS_VAR_ONLY, "nil"),
            entry("Coords", "server", &[], "number?, number?, number?"),
            entry("Name", "server", &[], "string"),
            entry("Maybe", "server", &[], "integer|nil"),
        ];
        let cs = render_csharp(&entries);
        assert!(cs.contains(
            "public static bool Kick(long player, string @event, string? reason = null) => Natives.Call<bool>(\"Kick\", player, @event, reason)!;"
        ), "{cs}");
        assert!(cs.contains("public static void Emit(string name, params object?[] rest) => Natives.Call(\"Emit\", [name, ..rest]);"), "{cs}");
        assert!(cs.contains("public static void EmitOnlyVar(params object?[] rest) => Natives.Call(\"EmitOnlyVar\", rest);"), "{cs}");
        assert!(cs.contains("public static List<object?> Coords() => Natives.Invoke(\"Coords\");"));
        assert!(cs.contains("public static string? Name() => Natives.Call<string>(\"Name\");"));
        assert!(cs.contains("public static long? Maybe() => Natives.Call<long?>(\"Maybe\");"));
        assert!(cs.contains("Does &lt;it&gt; &amp; more."));
        assert!(!cs.contains("OnThing") && !cs.contains("ClientOnly"));
        assert!(cs.ends_with("}\n") && !cs.contains("\n\n}"));
    }

    #[test]
    fn the_runtime_copy_is_up_to_date() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../dotnet/AmericasM.Runtime/API.g.cs");
        let committed = std::fs::read_to_string(&path)
            .expect("read API.g.cs")
            .replace("\r\n", "\n");
        assert!(
            committed == render_csharp(americasm_scripting::BUILTIN_API_DOCS),
            "dotnet/AmericasM.Runtime/API.g.cs is stale: run americasm-api-docgen and copy API.g.cs there"
        );
    }

    #[test]
    fn the_real_table_renders_without_duplicates() {
        let cs = render_csharp(americasm_scripting::BUILTIN_API_DOCS);
        let mut names: Vec<&str> = cs
            .lines()
            .filter_map(|l| l.trim().strip_prefix("public static "))
            .filter(|l| !l.starts_with("class"))
            .filter_map(|l| l.split('(').next()?.split_whitespace().last())
            .collect();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total);
        assert!(total > 50, "{total} wrappers");
    }
}
