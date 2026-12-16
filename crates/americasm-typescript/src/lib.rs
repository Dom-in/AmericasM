//! Compiles TypeScript (`.ts`, `.tsx`) resource scripts to Lua.
//!
//! The TypeScript compiler and TypeScriptToLua are packed into `compiler.js.gz` (see `bundle/`)
//! and run in an embedded JavaScript engine, so neither the server owner nor the script author
//! installs Node.js or any package. The engine sees only the text handed to it: no files, no
//! network.

mod editor;
mod resource;
mod types;

pub use editor::{types_dir, write_editor_files};
pub use resource::{Report, ResourceCompiler};

use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const COMPILER: &[u8] = include_bytes!("../compiler.js.gz");

/// The type checker recurses deeply on ordinary code.
const THREAD_STACK: usize = 64 << 20;
const ENGINE_STACK: usize = 48 << 20;
/// QuickJS heap, separate from the native thread stack.
const ENGINE_HEAP: usize = 512 << 20;
/// Includes time spent waiting for the worker and loading the compiler.
const COMPILE_TIMEOUT: Duration = Duration::from_secs(5);
const TIMEOUT: &str = "TypeScript compilation timed out";
/// The loaded compiler holds about 110 MB, so it is dropped when nothing needed it for this long.
const IDLE: Duration = Duration::from_secs(60);

/// One script to compile. Paths are relative to the resource folder, with `/`.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Input {
    /// Text of every file an import may reach, and of the resource's own `.d.ts` files.
    pub files: BTreeMap<String, String>,
    /// The game's type files, by name.
    pub types: BTreeMap<String, String>,
    /// The script to compile: a key of `files`.
    pub entry: String,
    /// TypeScript's `strict` option.
    pub strict: bool,
    /// Report type errors (as warnings). Syntax errors are always reported.
    pub check: bool,
    /// The function JSX elements call.
    #[serde(rename = "jsxFactory")]
    pub jsx_factory: String,
    /// Files this script must not import, such as server files from a client script.
    pub blocked: Vec<String>,
    /// The resource's other scripts on the same side: keys of `files`. Their globals are known
    /// here; their code is not part of the Lua.
    pub visible: Vec<String>,
    /// Scripts with the same scope load an imported file once and share it: the resource's name.
    pub scope: String,
    /// The resource has several TypeScript scripts, so any of them may be the one that loads the
    /// language library for all: give each the whole library instead of the parts it uses.
    #[serde(rename = "wholeLibrary")]
    pub whole_library: bool,
}

/// How bad a [`Diagnostic`] is.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// There is no Lua.
    Error,
    /// The Lua was written anyway.
    Warning,
}

/// One problem the compiler found.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub level: Level,
    /// Relative to the resource folder; empty when no file is to blame.
    pub file: String,
    /// From 1; 0 when unknown.
    pub line: u32,
    /// From 1; 0 when unknown.
    pub column: u32,
    /// TypeScript's number for this error (`TS2304`), or 0.
    pub code: u32,
    pub text: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.file.is_empty() {
            f.write_str(&self.file)?;
            if self.line > 0 {
                write!(f, ":{}:{}", self.line, self.column)?;
            }
            f.write_str(": ")?;
        }
        f.write_str(&self.text)?;
        if self.code > 0 {
            write!(f, " (TS{})", self.code)?;
        }
        Ok(())
    }
}

/// An imported file inside the generated Lua.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Module {
    pub file: String,
    /// The Lua line that holds the file's line 1.
    #[serde(rename = "firstLine")]
    pub first_line: u32,
}

/// What [`Compiler::compile`] returns.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Output {
    /// Empty when there is an error. A line here is the same line of the script.
    pub lua: String,
    pub modules: Vec<Module>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Output {
    pub fn errors(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter().filter(|d| d.level == Level::Error)
    }
}

struct Job {
    json: String,
    deadline: Instant,
    reply: mpsc::Sender<Result<String, String>>,
}

/// The compiler, on its own thread. Loading it takes about half a second, so keep one while
/// several scripts compile; it unloads itself when idle and loads again when needed.
#[derive(Default)]
pub struct Compiler {
    jobs: std::sync::Mutex<Option<mpsc::Sender<Job>>>,
}

impl Compiler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Compiles one script. `Err` means the compiler itself failed, not the script.
    pub fn compile(&self, input: &Input) -> Result<Output, String> {
        let deadline = Instant::now() + COMPILE_TIMEOUT;
        let json = serde_json::to_string(input).map_err(|e| e.to_string())?;
        self.compile_json(json, deadline)
    }

    fn compile_json(&self, json: String, deadline: Instant) -> Result<Output, String> {
        if Instant::now() >= deadline {
            return Err(TIMEOUT.to_owned());
        }
        let answer = self.send(json, deadline)?;
        let reply = answer
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|err| match err {
                mpsc::RecvTimeoutError::Timeout => TIMEOUT.to_owned(),
                mpsc::RecvTimeoutError::Disconnected => {
                    "the TypeScript compiler stopped".to_owned()
                }
            })??;
        serde_json::from_str(&reply).map_err(|e| format!("TypeScript compiler answer: {e}"))
    }

    fn send(
        &self,
        json: String,
        deadline: Instant,
    ) -> Result<mpsc::Receiver<Result<String, String>>, String> {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let (reply, answer) = mpsc::channel();
        let mut job = Job {
            json,
            deadline,
            reply,
        };
        if let Some(tx) = jobs.as_ref() {
            match tx.send(job) {
                Ok(()) => return Ok(answer),
                // The thread went idle and left.
                Err(mpsc::SendError(back)) => job = back,
            }
        }
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("typescript".to_owned())
            .stack_size(THREAD_STACK)
            .spawn(move || serve(&rx))
            .map_err(|e| format!("TypeScript compiler thread: {e}"))?;
        tx.send(job)
            .map_err(|_| "the TypeScript compiler did not start".to_owned())?;
        *jobs = Some(tx);
        Ok(answer)
    }
}

fn serve(jobs: &mpsc::Receiver<Job>) {
    let mut engine = None;
    while let Ok(job) = jobs.recv_timeout(IDLE) {
        if Instant::now() >= job.deadline {
            let _ = job.reply.send(Err(TIMEOUT.to_owned()));
            continue;
        }
        let current = engine.take().map_or_else(|| Engine::load(job.deadline), Ok);
        let result = current.and_then(|worker| {
            let result = worker.compile(job.json, job.deadline);
            // After an engine error, reload only when another live job arrives.
            if result.is_ok() {
                engine = Some(worker);
            }
            result
        });
        let _ = job.reply.send(result);
    }
}

struct Engine {
    context: rquickjs::Context,
    _runtime: rquickjs::Runtime,
    deadline: std::rc::Rc<std::cell::Cell<Instant>>,
}

impl Engine {
    fn load(until: Instant) -> Result<Self, String> {
        let fail = |e: &dyn fmt::Display| format!("TypeScript compiler: {e}");
        let mut source = String::new();
        flate2::read::GzDecoder::new(COMPILER)
            .read_to_string(&mut source)
            .map_err(|e| fail(&e))?;
        let runtime = rquickjs::Runtime::new().map_err(|e| fail(&e))?;
        runtime.set_memory_limit(ENGINE_HEAP);
        runtime.set_max_stack_size(ENGINE_STACK);
        let deadline = std::rc::Rc::new(std::cell::Cell::new(until));
        let limit = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= limit.get())));
        let context = rquickjs::Context::full(&runtime).map_err(|e| fail(&e))?;
        context.with(|c| c.eval::<(), _>(source).map_err(|e| js_error(&c, &e)))?;
        Ok(Self {
            context,
            _runtime: runtime,
            deadline,
        })
    }

    fn compile(&self, json: String, until: Instant) -> Result<String, String> {
        self.deadline.set(until);
        let result = self.context.with(|c| {
            let compile: rquickjs::Function = c
                .globals()
                .get("compile")
                .map_err(|e| js_error(&c, &e))?;
            compile
                .call::<_, String>((json,))
                .map_err(|e| js_error(&c, &e))
        });
        if Instant::now() >= until {
            return Err(TIMEOUT.to_owned());
        }
        result
    }
}

fn js_error(c: &rquickjs::Ctx<'_>, e: &rquickjs::Error) -> String {
    let thrown = c.catch();
    let message = thrown
        .as_exception()
        .and_then(|x| x.message())
        .unwrap_or_else(|| e.to_string());
    format!("TypeScript compiler: {message}")
}

/// Changes whenever a different compiler is built in, so cached Lua is not reused across it.
pub fn compiler_fingerprint() -> String {
    blake3::hash(COMPILER).to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quickjs_heap_is_bounded() {
        std::thread::Builder::new()
            .stack_size(THREAD_STACK)
            .spawn(|| {
                let engine = Engine::load(Instant::now() + COMPILE_TIMEOUT).unwrap();
                let limit = engine._runtime.memory_usage().malloc_limit;
                assert_eq!(limit, 512 << 20, "QuickJS heap limit: {limit}");
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn quickjs_interrupts_running_code() {
        std::thread::Builder::new()
            .stack_size(THREAD_STACK)
            .spawn(|| {
                let engine = Engine::load(Instant::now() + COMPILE_TIMEOUT).unwrap();
                engine.context.with(|c| {
                    c.eval::<(), _>(
                        "globalThis.compile = () => { const end = Date.now() + 2000; \
                         while (Date.now() < end) {} return '{}'; };",
                    )
                    .unwrap();
                });
                let start = Instant::now();
                let result = engine.compile(String::new(), start + Duration::from_millis(50));
                assert_eq!(result.unwrap_err(), TIMEOUT);
                assert!(start.elapsed() < Duration::from_secs(1));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn queued_compile_cannot_wait_indefinitely() {
        // Hold the worker end open without picking up the request.
        let (tx, _worker) = mpsc::channel();
        let compiler = Compiler {
            jobs: std::sync::Mutex::new(Some(tx)),
        };
        let (done, result) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = done.send(compiler.compile(&Input::default()));
        });
        let error = result
            .recv_timeout(Duration::from_secs(12))
            .expect("still blocked in the compiler queue")
            .unwrap_err();
        assert!(error.contains("timed out"), "{error}");
    }
}
