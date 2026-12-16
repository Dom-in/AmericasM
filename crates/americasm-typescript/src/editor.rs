//! Editor setup for a resource with TypeScript scripts: the game's types and a `tsconfig.json`
//! per side, so completion, hover help and error marks work with no package installed.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use americasm_resources::{FileKind, ResourceBundle, is_typescript};

use crate::types;

/// Folder inside the resource that holds the type files.
const TYPES_DIR: &str = ".americasm/types";
/// First line of every `tsconfig.json` written here; others are never touched.
const MARK: &str = "// Written by AmericasM for editors. Delete this line to keep your own changes.";

/// The scripts of one side, and the folder their `tsconfig.json` goes in.
struct Side {
    kind: FileKind,
    dir: String,
    scripts: Vec<String>,
}

fn top_folder(rel: &str) -> &str {
    rel.split_once('/').map_or("", |(dir, _)| dir)
}

/// Writes the editor files of a resource that lists `.ts` or `.tsx` scripts and returns their
/// paths. A resource that is signed, or has no TypeScript, is left alone.
pub fn write_editor_files(
    bundle: &ResourceBundle,
    others: &BTreeMap<String, ResourceBundle>,
) -> io::Result<Vec<PathBuf>> {
    let root = &bundle.root_dir;
    let ts = bundle.typescript_scripts();
    if ts.is_empty() || root.join("resource.toml.sig.json").exists() {
        return Ok(Vec::new());
    }
    let s = &bundle.manifest.scripts;
    let mut sides: Vec<Side> = [
        (FileKind::SharedScript, &s.shared),
        (FileKind::ServerScript, &s.server),
        (FileKind::ClientScript, &s.client),
    ]
    .into_iter()
    .filter(|(_, list)| list.iter().any(|r| is_typescript(r)))
    .map(|(kind, list)| {
        let scripts: Vec<String> = list.iter().filter(|r| is_typescript(r)).cloned().collect();
        let dir = top_folder(&scripts[0]).to_owned();
        let dir = if scripts.iter().all(|r| top_folder(r) == dir) {
            dir
        } else {
            String::new()
        };
        Side { kind, dir, scripts }
    })
    .collect();
    // Sides that share a folder share one tsconfig.json, with the client's (wider) globals.
    let clash = sides
        .iter()
        .any(|a| sides.iter().any(|b| a.kind != b.kind && (a.dir == b.dir || a.dir.is_empty())));
    if clash {
        let kind = sides
            .iter()
            .map(|side| side.kind)
            .find(|k| *k == FileKind::ClientScript)
            .unwrap_or(sides[0].kind);
        let scripts = sides.iter().flat_map(|side| side.scripts.clone()).collect();
        sides = vec![Side {
            kind,
            dir: String::new(),
            scripts,
        }];
    }

    let mut written = Vec::new();
    let types_dir = root.join(TYPES_DIR);
    let mut write = |path: PathBuf, text: &str| -> io::Result<()> {
        crate::resource::write_whole(&path, text.as_bytes())?;
        written.push(path);
        Ok(())
    };
    for (name, text) in types::ALL {
        write(types_dir.join(name), text)?;
    }
    for (name, kind) in [
        (types::SERVER_EXPORTS, FileKind::ServerScript),
        (types::CLIENT_EXPORTS, FileKind::ClientScript),
    ] {
        write(types_dir.join(name), &types::exports(others.values(), kind))?;
    }

    let shared_dirs: Vec<&str> = sides
        .iter()
        .filter(|side| side.kind == FileKind::SharedScript && !side.dir.is_empty())
        .map(|side| side.dir.as_str())
        .collect();
    for side in &sides {
        let config = root.join(&side.dir).join("tsconfig.json");
        if std::fs::read_to_string(&config).is_ok_and(|old| !old.starts_with(MARK)) {
            continue;
        }
        let up = if side.dir.is_empty() { "" } else { "../" };
        let mut include = vec![if side.dir.is_empty() {
            "**/*".to_owned()
        } else {
            "./**/*".to_owned()
        }];
        if side.kind != FileKind::SharedScript {
            include.extend(shared_dirs.iter().map(|d| format!("{up}{d}/**/*")));
        }
        let mut files: Vec<String> = std::iter::once(types::LANGUAGE.0)
            .chain(types::files_for(&bundle.manifest, side.kind).iter().map(|(n, _)| *n))
            .map(|n| format!("{up}{TYPES_DIR}/{n}"))
            .collect();
        match side.kind {
            FileKind::ServerScript => files.push(format!("{up}{TYPES_DIR}/{}", types::SERVER_EXPORTS)),
            FileKind::ClientScript => files.push(format!("{up}{TYPES_DIR}/{}", types::CLIENT_EXPORTS)),
            _ => {}
        }
        let list = |items: &[String]| {
            items
                .iter()
                .map(|i| format!("    \"{i}\""))
                .collect::<Vec<_>>()
                .join(",\n")
        };
        let options = &bundle.manifest.typescript;
        let text = format!(
            "{MARK}\n{{\n  \"compilerOptions\": {{\n    \"target\": \"ESNext\",\n    \"lib\": [\"ESNext\"],\n    \
             \"module\": \"ESNext\",\n    \"moduleResolution\": \"Bundler\",\n    \"allowImportingTsExtensions\": true,\n    \
             \"resolveJsonModule\": true,\n    \"jsx\": \"react\",\n    \"jsxFactory\": \"{}\",\n    \
             \"strict\": {},\n    \"noEmit\": true,\n    \"skipLibCheck\": true,\n    \"types\": []\n  }},\n  \
             \"include\": [\n{}\n  ],\n  \"exclude\": [\"node_modules\"],\n  \"files\": [\n{}\n  ]\n}}\n",
            options.jsx_factory,
            options.strict,
            list(&include),
            list(&files),
        );
        write(config, &text)?;
    }
    Ok(written)
}

/// Where a resource's editor files go, for tests and tools.
pub fn types_dir(root: &Path) -> PathBuf {
    root.join(TYPES_DIR)
}
