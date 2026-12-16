// AmericasM editor support: points the Lua language server at the bundled AmericasM stubs and
// sets up TypeScript (types and tsconfig.json) for a resource with .ts scripts.
"use strict";

const vscode = require("vscode");
const path = require("path");
const fs = require("fs");

const LUA_EXTENSION = "sumneko.lua";
const GLOBALS = ["exports", "lib", "source", "GlobalState", "Citizen", "vector3", "json"];

function sdkDir(context) {
  return path.join(context.extensionPath, "sdk");
}

/** Adds the bundled stubs to Lua.workspace.library, dropping copies from older versions. */
async function setupLua(context, quiet) {
  const folders = vscode.workspace.workspaceFolders;
  if (!folders || folders.length === 0) {
    if (!quiet) {
      vscode.window.showWarningMessage("AmericasM: open a resource folder first.");
    }
    return;
  }
  const config = vscode.workspace.getConfiguration("Lua");
  const ours = sdkDir(context);
  const library = (config.get("workspace.library") || []).filter(
    (p) => typeof p !== "string" || !/vscode-americasm[^\\/]*[\\/]sdk$/.test(p) || p === ours
  );
  const changed = !library.includes(ours);
  if (changed) {
    library.push(ours);
    await config.update("workspace.library", library, vscode.ConfigurationTarget.Workspace);
  }
  if (config.get("runtime.version") !== "Lua 5.4") {
    await config.update("runtime.version", "Lua 5.4", vscode.ConfigurationTarget.Workspace);
  }
  const globals = config.get("diagnostics.globals") || [];
  const missing = GLOBALS.filter((g) => !globals.includes(g));
  if (missing.length > 0) {
    await config.update(
      "diagnostics.globals",
      globals.concat(missing),
      vscode.ConfigurationTarget.Workspace
    );
  }
  if (!quiet) {
    vscode.window.showInformationMessage("AmericasM: Lua completion and types are set up for this workspace.");
  } else if (changed && !vscode.extensions.getExtension(LUA_EXTENSION)) {
    const pick = await vscode.window.showInformationMessage(
      "AmericasM: install the Lua extension (sumneko.lua) to get completion for natives and events.",
      "Install"
    );
    if (pick === "Install") {
      await vscode.commands.executeCommand("workbench.extensions.installExtension", LUA_EXTENSION);
    }
  }
}

const TYPES_DIR = path.join(".americasm", "types");
const MARK = "// Written by AmericasM for editors. Delete this line to keep your own changes.";

/** The script lists of a resource.toml, by side. */
function readScripts(manifest) {
  const scripts = { shared: [], server: [], client: [] };
  let section = "";
  let pending = null;
  for (const raw of fs.readFileSync(manifest, "utf8").split(/\r?\n/)) {
    const line = raw.replace(/#.*$/, "").trim();
    if (pending) {
      pending.text += " " + line;
      if (!line.includes("]")) continue;
    } else {
      const header = /^\[([^\]]+)\]$/.exec(line);
      if (header) {
        section = header[1].trim().toLowerCase();
        continue;
      }
      const kv = /^(shared|server|client)\s*=\s*(.*)$/.exec(line);
      if (section !== "scripts" || !kv) continue;
      pending = { side: kv[1], text: kv[2] };
      if (!kv[2].includes("]")) continue;
    }
    scripts[pending.side] = [...pending.text.matchAll(/"([^"]+)"|'([^']+)'/g)].map((m) => m[1] || m[2]);
    pending = null;
  }
  return scripts;
}

/**
 * Gives a resource with .ts scripts the game's types and a tsconfig.json per side. The server
 * writes the same files when it starts the resource; this is for before that.
 */
async function setupTypeScript(context, uri) {
  let folder = uri && uri.fsPath;
  if (!folder) {
    const ws = await vscode.window.showWorkspaceFolderPick({ placeHolder: "Resource folder" });
    if (!ws) {
      return;
    }
    folder = ws.uri.fsPath;
  }
  if (fs.existsSync(folder) && fs.statSync(folder).isFile()) {
    folder = path.dirname(folder);
  }
  while (!fs.existsSync(path.join(folder, "resource.toml"))) {
    const up = path.dirname(folder);
    if (up === folder) {
      vscode.window.showWarningMessage("AmericasM: no resource.toml in this folder or above it.");
      return;
    }
    folder = up;
  }
  const isTs = (rel) => /\.tsx?$/i.test(rel) && !/\.d\.tsx?$/i.test(rel);
  const scripts = readScripts(path.join(folder, "resource.toml"));
  const types = path.join(folder, TYPES_DIR);
  fs.mkdirSync(types, { recursive: true });
  const from = path.join(sdkDir(context), "typescript");
  for (const name of fs.readdirSync(from)) {
    fs.copyFileSync(path.join(from, name), path.join(types, name));
  }
  const top = (rel) => (rel.includes("/") ? rel.split("/")[0] : "");
  const written = [];
  const sides = ["shared", "server", "client"].filter((s) => scripts[s].some(isTs));
  const dirs = sides.map((s) => {
    const own = scripts[s].filter(isTs).map(top);
    return own.every((d) => d === own[0]) ? own[0] : "";
  });
  const together = dirs.some((d, i) => d === "" || dirs.indexOf(d) !== i);
  const plan = together
    ? [{ side: sides.includes("client") ? "client" : sides[0], dir: "" }]
    : sides.map((side, i) => ({ side, dir: dirs[i] }));
  const sharedDirs = together ? [] : plan.filter((p) => p.side === "shared").map((p) => p.dir);
  for (const { side, dir } of plan) {
    const config = path.join(folder, dir, "tsconfig.json");
    if (fs.existsSync(config) && !fs.readFileSync(config, "utf8").startsWith(MARK)) continue;
    const up = dir ? "../" : "";
    const files = ["lua.d.ts", "shared.d.ts"];
    if (side !== "shared") files.push(side + ".d.ts");
    files.push("lib.d.ts");
    if (side === "server") files.push("mysql.d.ts");
    const include = [dir ? "./**/*" : "**/*"];
    if (side !== "shared") include.push(...sharedDirs.map((d) => `${up}${d}/**/*`));
    const tsconfig = {
      compilerOptions: {
        target: "ESNext",
        lib: ["ESNext"],
        module: "ESNext",
        moduleResolution: "Bundler",
        allowImportingTsExtensions: true,
        resolveJsonModule: true,
        jsx: "react",
        jsxFactory: "h",
        strict: true,
        noEmit: true,
        skipLibCheck: true,
        types: [],
      },
      include,
      exclude: ["node_modules"],
      files: files.map((f) => `${up}.americasm/types/${f}`),
    };
    fs.writeFileSync(config, MARK + "\n" + JSON.stringify(tsconfig, null, 2) + "\n");
    written.push(path.relative(folder, config));
  }
  vscode.window.showInformationMessage(
    written.length
      ? `AmericasM: TypeScript types are set up (${written.join(", ")}).`
      : "AmericasM: the types are updated; your own tsconfig.json files were left as they are."
  );
}

function activate(context) {
  context.subscriptions.push(
    vscode.commands.registerCommand("americasm.setupLua", () => setupLua(context, false)),
    vscode.commands.registerCommand("americasm.setupTypeScript", (uri) => setupTypeScript(context, uri))
  );
  if (vscode.workspace.getConfiguration("americasm").get("autoSetupLua", true)) {
    setupLua(context, true).catch((err) => console.error("AmericasM Lua setup failed", err));
  }
}

function deactivate() {}

module.exports = { activate, deactivate };
