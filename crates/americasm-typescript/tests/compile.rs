//! The built-in compiler: the Lua it writes runs, and errors name the TypeScript file and line.

use std::collections::BTreeMap;

use americasm_typescript::{Compiler, Input, Level, Output};

const TYPES: &str = "declare function print(...args: any[]): void;\n\
    declare function report(value: unknown): void;\n\
    declare function split(text: string): LuaMultiReturn<[string, string]>;\n";

/// A server script checked against the real shared and server types.
fn files_with_types(files: &[(&str, &str)]) -> Input {
    let mut i = input(files[0].0, files);
    i.types = BTreeMap::from([
        ("shared.d.ts".to_owned(), include_str!("../../../sdk/typescript/shared.d.ts").to_owned()),
        ("server.d.ts".to_owned(), include_str!("../../../sdk/typescript/server.d.ts").to_owned()),
    ]);
    i
}

fn input(entry: &str, files: &[(&str, &str)]) -> Input {
    Input {
        files: files
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        types: BTreeMap::from([("game.d.ts".to_owned(), TYPES.to_owned())]),
        entry: entry.to_owned(),
        strict: true,
        check: true,
        jsx_factory: "h".to_owned(),
        ..Input::default()
    }
}

/// Runs the Lua with only what a resource has (no `require`, `load`, `io`, `os` or `debug`) and
/// returns what it passed to `report`.
fn run(out: &Output) -> Result<Vec<String>, String> {
    let lua = mlua::Lua::new();
    let g = lua.globals();
    for gone in ["require", "load", "loadfile", "dofile", "io", "os", "debug", "package"] {
        g.set(gone, mlua::Nil).unwrap();
    }
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = seen.clone();
    let report = lua
        .create_function(move |_, v: mlua::Value| {
            sink.lock().unwrap().push(v.to_string()?);
            Ok(())
        })
        .unwrap();
    g.set("report", report).unwrap();
    let split = lua
        .create_function(|_, s: String| {
            let (a, b) = s.split_once(' ').unwrap_or((&s, ""));
            Ok((a.to_owned(), b.to_owned()))
        })
        .unwrap();
    g.set("split", split).unwrap();
    lua.load(&out.lua)
        .set_name("=script")
        .exec()
        .map_err(|e| e.to_string())?;
    let got = seen.lock().unwrap().clone();
    Ok(got)
}

#[test]
fn scripts_compile_run_and_report_errors() {
    // One compiler for all cases: loading it is the slow part.
    let compiler = Compiler::new();
    let compile = |i: &Input| compiler.compile(i).unwrap();

    // The language: classes, closures, async, templates, spread, optional chaining, enums.
    let out = compile(&input(
        "client/main.ts",
        &[(
            "client/main.ts",
            r#"enum Kind { Car = 3 }
class Counter<T> {
  private items = new Map<string, T>();
  constructor(public readonly name: string) {}
  add(key: string, item: T): this { this.items.set(key, item); return this; }
  get size(): number { return this.items.size; }
}
const c = new Counter<number>("cars").add("a", 1).add("b", 2);
report(`${c.name}:${c.size}`);
report([1, 2, 3].map((n) => n * 2).filter((n) => n > 2).join(","));
const { x, ...rest } = { x: 1, y: 2, z: 3 };
report(Object.keys(rest).length + x);
const maybe: { deep?: { n: number } } = {};
report(maybe.deep?.n ?? "none");
report(Kind.Car);
const [first, second] = split("hello world");
report(second + first);
async function later(): Promise<number> { return 5; }
later().then((n) => report(n));
try { throw new Error("boom"); } catch (e) { report((e as Error).message); }
"#,
        )],
    ));
    assert_eq!(out.diagnostics, [], "clean script");
    let got = run(&out).unwrap();
    assert_eq!(
        got,
        ["cars:2", "4,6", "3", "none", "3", "worldhello", "5", "boom"]
    );

    // A runtime error names the TypeScript line.
    let out = compile(&input(
        "client/main.ts",
        &[(
            "client/main.ts",
            "interface A {\n  n: number;\n}\n\nconst a = undefined as unknown as A;\n\nreport(a.n);\n",
        )],
    ));
    let e = run(&out).unwrap_err();
    assert!(e.contains("script:7:"), "{e}");

    // Imports become part of the script; the table says where each file starts.
    let files = [
        (
            "client/main.ts",
            "import { twice } from \"./util\";\nimport { NAME } from \"../shared/config\";\nreport(NAME + twice(4));\n",
        ),
        (
            "client/util.ts",
            "export const twice = (n: number): number => {\n  if (n < 0) throw \"neg\";\n  return n * 2;\n};\n",
        ),
        ("shared/config.ts", "export const NAME = \"shop\";\n"),
        ("server/secret.ts", "export const KEY = \"k\";\n"),
    ];
    let out = compile(&input("client/main.ts", &files));
    assert_eq!(out.diagnostics, []);
    assert_eq!(run(&out).unwrap(), ["shop8"]);
    assert_eq!(out.modules.len(), 2, "{:?}", out.modules);
    for m in &out.modules {
        let text = files.iter().find(|(f, _)| *f == m.file).unwrap().1;
        assert!(text.contains("export const"));
        let line = out.lua.lines().nth(m.first_line as usize - 1).unwrap();
        assert!(line.contains("____modules["), "{line}");
    }

    // A client script cannot take in a server file.
    let mut bad = input(
        "client/main.ts",
        &[
            ("client/main.ts", "import { KEY } from \"../server/secret\";\nreport(KEY);\n"),
            files[3],
        ],
    );
    bad.blocked = vec!["server/secret.ts".to_owned()];
    let out = compile(&bad);
    assert!(out.lua.is_empty());
    let e = out.errors().next().unwrap().to_string();
    assert!(e.contains("must not import the server file server/secret.ts"), "{e}");

    // A type error is a warning with its place; the Lua is still there.
    let wrong = input(
        "client/main.ts",
        &[("client/main.ts", "const n: number = 1;\nreprot(n);\n")],
    );
    let out = compile(&wrong);
    assert!(!out.lua.is_empty());
    assert_eq!(out.diagnostics.len(), 1, "{:?}", out.diagnostics);
    let d = &out.diagnostics[0];
    assert_eq!((d.level, d.line, d.column), (Level::Warning, 2, 1));
    assert_eq!(
        d.to_string(),
        "client/main.ts:2:1: Cannot find name 'reprot'. Did you mean 'report'? (TS2552)"
    );
    let unchecked = Input {
        check: false,
        ..wrong
    };
    assert_eq!(compile(&unchecked).diagnostics, []);

    // Scripts of one resource know each other's globals, share imported files, and can hand each
    // other a Map. A type from a server file is fine: types do not reach the Lua.
    let files = [
        ("shared/config.ts", "const Config = { max: 3 };\n"),
        ("shared/store.ts", "export const store = new Map<string, number>();\n"),
        ("server/db.ts", "export interface Row { n: number }\nexport const KEY = \"db-secret\";\n"),
        (
            "client/a.ts",
            "import { store } from \"../shared/store\";\nstore.set(\"a\", Config.max);\n",
        ),
        (
            "client/b.ts",
            "import { store } from \"../shared/store\";\nimport type { Row } from \"../server/db\";\n\
             const row: Row = { n: 0 };\nfor (const [k, v] of store) report(k + v + row.n);\n",
        ),
    ];
    let mut lua = String::new();
    for (entry, visible) in [
        ("shared/config.ts", vec![]),
        ("client/a.ts", vec!["shared/config.ts", "client/b.ts"]),
        ("client/b.ts", vec!["shared/config.ts", "client/a.ts"]),
    ] {
        let out = compile(&Input {
            visible: visible.into_iter().map(str::to_owned).collect(),
            blocked: vec!["server/db.ts".to_owned()],
            whole_library: true,
            scope: "shop".to_owned(),
            ..input(entry, &files)
        });
        assert_eq!(out.diagnostics, [], "{entry}");
        assert!(!out.lua.contains("db-secret"), "{entry}");
        lua += &format!("(function(...)\n{}end)();\n", out.lua);
    }
    let all = Output {
        lua,
        ..Output::default()
    };
    assert_eq!(run(&all).unwrap(), ["a30"]);

    // `print` and `console.log` are known and both print.
    let shared = files_with_types(&[("server/log.ts", "print(\"a\", 1);\nconsole.log(\"b\");\n")]);
    let out = compile(&shared);
    assert_eq!(out.diagnostics, []);
    assert_eq!(out.lua.matches("print(").count(), 2, "{}", out.lua);

    // A syntax error is an error, checked or not.
    let broken = Input {
        check: false,
        ..input("client/main.ts", &[("client/main.ts", "\nconst = 5;\n")])
    };
    let out = compile(&broken);
    assert!(out.lua.is_empty());
    let d = out.errors().next().unwrap();
    assert_eq!((d.file.as_str(), d.line), ("client/main.ts", 2));

    // TSX calls the configured function.
    let out = compile(&input(
        "client/ui.tsx",
        &[(
            "client/ui.tsx",
            "declare namespace JSX { interface IntrinsicElements { [name: string]: any } }\n\
             const h = (tag: string, props: any, ...kids: any[]) => `<${tag} ${props.id}>${kids.join(\"\")}`;\n\
             report(<box id=\"a\">hi</box>);\n",
        )],
    ));
    assert_eq!(out.diagnostics, []);
    assert_eq!(run(&out).unwrap(), ["<box a>hi"]);
}
