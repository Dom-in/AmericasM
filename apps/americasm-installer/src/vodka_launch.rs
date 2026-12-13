//! VODKA's launch-page options, carried into multiplayer.
//!
//! VODKA's launcher turns the options of its Play page (`launch` in its `launcher-config.json`)
//! into `LARP_*` variables when it starts `vodka.exe` (`launcher/src-tauri/src/process.rs` in
//! VODKA's source). Some are always set, whatever the config says: hardware ray tracing and
//! eight subrender workers among them. A multiplayer start from AmericasM set none of them, so
//! the host fell back to its own defaults, and the same machine ran slower in multiplayer
//! (Vonsek/AmericasM#38).
//!
//! The performance and picture options are set here the way VODKA's launcher sets them, from
//! the saved config, with VODKA's defaults for anything missing. Options AmericasM handles
//! itself (console, data and cache folders, mods, controller and language options) are left to
//! it. A variable the launch already holds is kept.

use std::collections::BTreeMap;
use std::path::Path;

use crate::game_dir::{VODKA_APP_IDENTIFIER, VODKA_CONFIG_FILENAME, read_text};

/// Deepest nesting the reader steps through.
const MAX_DEPTH: usize = 32;

/// A JSON value, as far as the options need it.
#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn ws(&mut self) {
        while self.b.get(self.i).is_some_and(u8::is_ascii_whitespace) {
            self.i += 1;
        }
    }

    fn lit(&mut self, word: &str, v: Json) -> Option<Json> {
        self.b[self.i..].starts_with(word.as_bytes()).then(|| {
            self.i += word.len();
            v
        })
    }

    fn string(&mut self) -> Option<String> {
        if self.b.get(self.i) != Some(&b'"') {
            return None;
        }
        let start = self.i;
        self.i += 1;
        loop {
            match *self.b.get(self.i)? {
                b'"' => break,
                b'\\' => self.i += 2,
                _ => self.i += 1,
            }
        }
        self.i += 1;
        let raw = std::str::from_utf8(&self.b[start..self.i]).ok()?;
        crate::game_dir::decode_json_string(raw)
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.ws();
        match *self.b.get(self.i)? {
            b'"' => self.string().map(Json::Str),
            b't' => self.lit("true", Json::Bool(true)),
            b'f' => self.lit("false", Json::Bool(false)),
            b'n' => self.lit("null", Json::Null),
            b'{' => {
                self.i += 1;
                let mut out = Vec::new();
                loop {
                    self.ws();
                    if self.b.get(self.i) == Some(&b'}') {
                        self.i += 1;
                        return Some(Json::Obj(out));
                    }
                    let key = self.string()?;
                    self.ws();
                    if self.b.get(self.i) != Some(&b':') {
                        return None;
                    }
                    self.i += 1;
                    out.push((key, self.value(depth + 1)?));
                    self.ws();
                    match *self.b.get(self.i)? {
                        b',' => self.i += 1,
                        b'}' => {}
                        _ => return None,
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut out = Vec::new();
                loop {
                    self.ws();
                    if self.b.get(self.i) == Some(&b']') {
                        self.i += 1;
                        return Some(Json::Arr(out));
                    }
                    out.push(self.value(depth + 1)?);
                    self.ws();
                    match *self.b.get(self.i)? {
                        b',' => self.i += 1,
                        b']' => {}
                        _ => return None,
                    }
                }
            }
            _ => {
                let start = self.i;
                while self
                    .b
                    .get(self.i)
                    .is_some_and(|c| c.is_ascii_digit() || b"+-.eE".contains(c))
                {
                    self.i += 1;
                }
                std::str::from_utf8(&self.b[start..self.i])
                    .ok()?
                    .parse()
                    .ok()
                    .map(Json::Num)
            }
        }
    }
}

/// The options of VODKA's Play page that change how the host runs. Defaults are VODKA's own.
#[derive(Clone, Debug, PartialEq)]
pub struct LaunchOptions {
    pub resolution: String,
    pub dlss_preset: String,
    pub rt: String,
    pub subrender_workers: u32,
    pub lazy_pipelines: bool,
    pub perf_overlay: bool,
    pub hide_pipeline_banner: bool,
    pub ultrawide: bool,
    pub allow_tearing: bool,
    pub vsync: bool,
    pub async_compute: bool,
    pub weather_fix: bool,
    pub use_mfg_unlocker: bool,
    pub mip_bias: Option<f64>,
    pub kept_mips_mb: Option<u64>,
    pub dstorage_cache_gb: Option<u64>,
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            resolution: "default".into(),
            dlss_preset: "default".into(),
            rt: "hardware".into(),
            subrender_workers: 8,
            lazy_pipelines: false,
            perf_overlay: false,
            hide_pipeline_banner: false,
            ultrawide: false,
            allow_tearing: true,
            vsync: false,
            async_compute: true,
            weather_fix: false,
            use_mfg_unlocker: true,
            mip_bias: None,
            kept_mips_mb: None,
            dstorage_cache_gb: None,
        }
    }
}

/// Reads `launch` from the text of VODKA's `launcher-config.json`. A missing or broken file,
/// or a missing key, gives VODKA's default for it.
pub fn parse_launch(json: &str) -> LaunchOptions {
    let mut out = LaunchOptions::default();
    let mut reader = Reader {
        b: json.trim_start_matches('\u{FEFF}').as_bytes(),
        i: 0,
    };
    let Some(Json::Obj(top)) = reader.value(0) else {
        return out;
    };
    let Some((_, Json::Obj(launch))) = top.iter().find(|(k, _)| k == "launch") else {
        return out;
    };
    for (key, value) in launch {
        let text = || match value {
            Json::Str(s) if !s.is_empty() => Some(s.clone()),
            _ => None,
        };
        let flag = || match value {
            Json::Bool(b) => Some(*b),
            _ => None,
        };
        let num = || match value {
            Json::Num(n) if n.is_finite() => Some(*n),
            _ => None,
        };
        let whole = || {
            num()
                .filter(|n| *n >= 0.0 && n.fract() == 0.0)
                .map(|n| n as u64)
        };
        match key.as_str() {
            "resolution" => out.resolution = text().unwrap_or(out.resolution),
            "dlssPreset" => out.dlss_preset = text().unwrap_or(out.dlss_preset),
            "rt" => out.rt = text().unwrap_or(out.rt),
            "subrenderWorkers" => {
                if let Some(n) = whole().filter(|n| *n <= 64) {
                    out.subrender_workers = n as u32;
                }
            }
            "lazyPipelines" => out.lazy_pipelines = flag().unwrap_or(out.lazy_pipelines),
            "perfOverlay" => out.perf_overlay = flag().unwrap_or(out.perf_overlay),
            "hidePipelineBanner" => {
                out.hide_pipeline_banner = flag().unwrap_or(out.hide_pipeline_banner);
            }
            "ultrawide" => out.ultrawide = flag().unwrap_or(out.ultrawide),
            "allowTearing" => out.allow_tearing = flag().unwrap_or(out.allow_tearing),
            "vsync" => out.vsync = flag().unwrap_or(out.vsync),
            "asyncCompute" => out.async_compute = flag().unwrap_or(out.async_compute),
            "weatherFix" => out.weather_fix = flag().unwrap_or(out.weather_fix),
            "useMfgUnlocker" => out.use_mfg_unlocker = flag().unwrap_or(out.use_mfg_unlocker),
            "mipBias" => out.mip_bias = num(),
            "keptMipsMb" => out.kept_mips_mb = whole(),
            "dstorageCacheGb" => out.dstorage_cache_gb = whole(),
            _ => {}
        }
    }
    out
}

/// Whether a text option is a plain word, safe to hand on as a variable.
fn plain(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"x._- ".contains(&c))
}

/// The variables VODKA's launcher would set for `o`, in its own order and with its own rules.
pub fn launch_env(o: &LaunchOptions) -> Vec<(&'static str, String)> {
    let mut env = Vec::new();
    if o.resolution != "default" && plain(&o.resolution) {
        env.push(("LARP_RESOLUTION", o.resolution.clone()));
    }
    if o.dlss_preset != "default" && plain(&o.dlss_preset) {
        env.push(("LARP_DLSS_PRESET", o.dlss_preset.clone()));
    }
    let on = |b: bool| if b { "1" } else { "0" }.to_owned();
    if plain(&o.rt) {
        env.push(("LARP_RT", o.rt.clone()));
    }
    env.push(("LARP_SUBRENDER_WORKERS", o.subrender_workers.to_string()));
    env.push(("LARP_LAZY_PIPELINES", on(o.lazy_pipelines)));
    env.push(("LARP_PERF_OVERLAY", on(o.perf_overlay)));
    env.push(("LARP_ULTRAWIDE", on(o.ultrawide)));
    if o.hide_pipeline_banner {
        env.push(("LARP_HIDE_PIPELINE_BANNER", "1".into()));
    }
    if !o.allow_tearing {
        env.push(("LARP_NO_TEARING", "1".into()));
    }
    if o.vsync {
        env.push(("LARP_VSYNC", "1".into()));
    }
    if !o.async_compute {
        env.push(("LARP_ASYNC_COMPUTE", "0".into()));
    }
    if o.weather_fix {
        env.push(("LARP_WEATHER_FIX", "1".into()));
    }
    if let Some(bias) = o.mip_bias {
        env.push(("LARP_MIP_BIAS", bias.to_string()));
    }
    if let Some(mb) = o.kept_mips_mb {
        env.push(("LARP_KEPT_MIPS_MB", mb.to_string()));
    }
    if let Some(gb) = o.dstorage_cache_gb {
        env.push(("LARP_DSTORAGE_CACHE_GB", gb.to_string()));
    }
    env
}

/// For a VODKA launch: reads its saved launch options (portable config beside the install or
/// the program first, then `%APPDATA%\app.skuza.vodka\`) and adds their variables to `env`.
/// A variable already in `env` is kept; the MFG-Unlocker is taken out when the player turned it
/// off. Returns a line for the launch log.
pub fn apply(
    install_dir: &Path,
    host_dir: Option<&Path>,
    app_data: Option<&Path>,
    env: &mut BTreeMap<String, String>,
) -> String {
    let app_dir = app_data.map(|a| a.join(VODKA_APP_IDENTIFIER));
    let config = [Some(install_dir), host_dir, app_dir.as_deref()]
        .into_iter()
        .flatten()
        .map(|dir| dir.join(VODKA_CONFIG_FILENAME))
        .find(|path| path.is_file());
    let options = config
        .as_deref()
        .and_then(read_text)
        .map_or_else(LaunchOptions::default, |text| parse_launch(&text));
    let mut added = Vec::new();
    for (key, value) in launch_env(&options) {
        if !env.contains_key(key) {
            env.insert(key.to_owned(), value);
            added.push(key);
        }
    }
    if !options.use_mfg_unlocker {
        env.retain(|key, _| !key.ends_with("_MFG_UNLOCKER"));
    }
    format!(
        "vodka launch options from {}: {}",
        config.map_or_else(
            || "VODKA's defaults".to_owned(),
            |p| p.display().to_string()
        ),
        added.join(" ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_launch_page_is_read_and_missing_keys_keep_vodkas_defaults() {
        let json = r#"{"paths":{"gameDir":"D:\\XboxGame"},"launch":{"console":"series-s",
            "resolution":"1920x1080","dlssPreset":"K","subrenderWorkers":12,"lazyPipelines":true,
            "allowTearing":false,"asyncCompute":false,"useMfgUnlocker":false,"mipBias":-0.5,
            "dsInput":"auto","theme":{"x":[1,2,{"y":null}]}}}"#;
        let o = parse_launch(json);
        assert_eq!(o.resolution, "1920x1080");
        assert_eq!(o.dlss_preset, "K");
        assert_eq!(o.subrender_workers, 12);
        assert!(o.lazy_pipelines && !o.allow_tearing && !o.async_compute && !o.use_mfg_unlocker);
        assert_eq!(o.mip_bias, Some(-0.5));
        assert_eq!(o.rt, "hardware");
        assert!(!o.vsync);
        let env = launch_env(&o);
        let get = |k: &str| env.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("LARP_RESOLUTION"), Some("1920x1080"));
        assert_eq!(get("LARP_SUBRENDER_WORKERS"), Some("12"));
        assert_eq!(get("LARP_NO_TEARING"), Some("1"));
        assert_eq!(get("LARP_ASYNC_COMPUTE"), Some("0"));
        assert_eq!(get("LARP_RT"), Some("hardware"));
    }

    #[test]
    fn no_config_gives_the_variables_vodka_always_sets() {
        let env = launch_env(&parse_launch("not json"));
        let names: Vec<&str> = env.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names,
            [
                "LARP_RT",
                "LARP_SUBRENDER_WORKERS",
                "LARP_LAZY_PIPELINES",
                "LARP_PERF_OVERLAY",
                "LARP_ULTRAWIDE"
            ]
        );
    }

    #[test]
    fn odd_text_values_are_not_passed_on() {
        let o = parse_launch(r#"{"launch":{"resolution":"1920x1080\" & calc","rt":""}}"#);
        let env = launch_env(&o);
        assert!(env.iter().all(|(n, _)| *n != "LARP_RESOLUTION"));
        assert!(env.iter().any(|(n, v)| *n == "LARP_RT" && v == "hardware"));
    }

    #[test]
    fn a_turned_off_unlocker_is_taken_out_and_existing_variables_stay() {
        let root =
            std::env::temp_dir().join(format!("americasm_vodka_launch_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join(VODKA_CONFIG_FILENAME),
            r#"{"launch":{"useMfgUnlocker":false,"subrenderWorkers":4}}"#,
        )
        .unwrap();
        let mut env = BTreeMap::from([
            ("LARP_MFG_UNLOCKER".to_owned(), "x".to_owned()),
            ("LARP_SUBRENDER_WORKERS".to_owned(), "2".to_owned()),
        ]);
        let note = apply(&root, None, None, &mut env);
        assert!(!env.contains_key("LARP_MFG_UNLOCKER"));
        assert_eq!(env["LARP_SUBRENDER_WORKERS"], "2");
        assert_eq!(env["LARP_RT"], "hardware");
        assert!(note.contains("LARP_RT"), "{note}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
