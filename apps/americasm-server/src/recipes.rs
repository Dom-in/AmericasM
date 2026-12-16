//! Server recipes: one choice in the web panel that turns `server.cfg` or `server.toml` into a
//! ready roleplay, freeroam or race server on the next start.
//!
//! A recipe rewrites only the keys it owns (startup resources, world rules, tags) and keeps
//! every other line. The previous file is saved next to it as `<name>.before-recipe` first.

use std::fs;
use std::path::Path;

use crate::config::{
    ALL_BUNDLED_RESOURCES, ServerConfig, WorldPreset, parse_config_text, patch_config_text,
    write_config_atomically,
};

/// Roleplay template shipped in `templates/asx-rp-starter`.
const ASX_RP_TEMPLATE: &str = include_str!("../../../templates/asx-rp-starter/server.toml");

/// Race gamemode written into `resources/example-race` when the folder is missing.
const RACE_FILES: &[(&str, &str)] = &[
    (
        "resource.toml",
        include_str!("../../../examples/example-race/resource.toml"),
    ),
    (
        "README.md",
        include_str!("../../../examples/example-race/README.md"),
    ),
    (
        "shared/track.lua",
        include_str!("../../../examples/example-race/shared/track.lua"),
    ),
    (
        "server/main.lua",
        include_str!("../../../examples/example-race/server/main.lua"),
    ),
    (
        "client/main.lua",
        include_str!("../../../examples/example-race/client/main.lua"),
    ),
];

const RACE_RESOURCE: &str = "example-race";

/// Base resources for the race recipe, in startup order.
const RACE_BASE: &[&str] = &[
    "americasm-lib",
    "americasm-permissions",
    "americasm-core-ui",
    "americasm-loadingscreen",
    "americasm-spawnmanager",
    "americasm-chat",
    "americasm-admin",
    "americasm-admin-menu",
    "americasm-vehicles",
    "americasm-voice-ui",
    "americasm-resmon",
    "americasm-queue",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recipe {
    Roleplay,
    Freeroam,
    Race,
}

impl std::str::FromStr for Recipe {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        match s.trim().to_ascii_lowercase().as_str() {
            "rp" | "roleplay" => Ok(Self::Roleplay),
            "freeroam" => Ok(Self::Freeroam),
            "race" => Ok(Self::Race),
            _ => Err(()),
        }
    }
}

impl Recipe {
    pub fn id(self) -> &'static str {
        match self {
            Self::Roleplay => "rp",
            Self::Freeroam => "freeroam",
            Self::Race => "race",
        }
    }

    /// Startup resources in load order.
    pub fn resources(self) -> Vec<String> {
        match self {
            Self::Roleplay => ServerConfig::parse_toml(ASX_RP_TEMPLATE).enabled_resources,
            Self::Freeroam => WorldPreset::Freeroam
                .starter_resources()
                .into_iter()
                .map(str::to_owned)
                .collect(),
            Self::Race => RACE_BASE
                .iter()
                .copied()
                .chain([RACE_RESOURCE])
                .map(str::to_owned)
                .collect(),
        }
    }

    /// `(section, keys, value)` updates besides the resource list.
    fn settings(self) -> Vec<(&'static str, &'static [&'static str], String)> {
        let (economy, police, tags) = match self {
            Self::Roleplay => (false, false, r#"["rp", "roleplay", "asx"]"#),
            Self::Freeroam => (false, true, r#"["freeroam", "cross-play"]"#),
            Self::Race => (false, false, r#"["race", "cross-play"]"#),
        };
        vec![
            ("world", &["preset", "world_preset"], "\"freeroam\"".into()),
            ("world", &["enable_economy"], economy.to_string()),
            ("world", &["enable_police"], police.to_string()),
            ("world", &["enable_wanted_police"], police.to_string()),
            ("server", &["tags", "sv_tags"], tags.into()),
            ("resources", &["disabled_resources"], "[]".into()),
        ]
    }
}

fn json_err(status: u16, msg: &str) -> (u16, String) {
    (
        status,
        format!(
            r#"{{"ok":false,"error":"{}"}}"#,
            msg.replace('\\', "\\\\").replace('"', "\\\"")
        ),
    )
}

fn toml_list(items: &[String]) -> String {
    if items.is_empty() {
        return "[]".into();
    }
    let mut out = String::from("[\n");
    for item in items {
        out.push_str(&format!("    \"{item}\",\n"));
    }
    out.push(']');
    out
}

/// Writes the race gamemode into `resources_dir` unless a folder of that name exists.
fn write_race_resource(resources_dir: &Path) -> Result<bool, String> {
    let dir = resources_dir.join(RACE_RESOURCE);
    if fs::symlink_metadata(&dir).is_ok() {
        return Ok(false);
    }
    let staging = resources_dir.join(format!(".{RACE_RESOURCE}.recipe"));
    let _ = fs::remove_dir_all(&staging);
    for (rel, text) in RACE_FILES {
        let dest = staging.join(rel);
        let res = dest
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|_| fs::write(&dest, text));
        if let Err(e) = res {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!("could not write {RACE_RESOURCE}/{rel}: {e}"));
        }
    }
    fs::rename(&staging, &dir).map_err(|e| {
        let _ = fs::remove_dir_all(&staging);
        format!("could not add {RACE_RESOURCE}: {e}")
    })?;
    Ok(true)
}

/// Applies `recipe` to the `server.cfg` or `server.toml` at `path`. Running resources are
/// untouched; the new setup starts with the next server start.
pub fn apply_recipe(path: Option<&Path>, resources_dir: &Path, recipe: Recipe) -> (u16, String) {
    let is_cfg = path.is_some_and(crate::server_cfg::is_cfg_path);
    let Some(path) = path.filter(|p| {
        is_cfg
            || p.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
    }) else {
        return json_err(
            409,
            "Recipes need a server.cfg or server.toml. This server reads another config file.",
        );
    };
    let Ok(existing) = fs::read_to_string(path) else {
        return json_err(409, "Cannot read the existing config file");
    };
    if is_cfg && crate::server_cfg::cfg_resource_list_is_custom(&existing) {
        return json_err(
            409,
            "This server.cfg uses exec, stop or ensure [folder]. Edit it directly.",
        );
    }
    let resources = recipe.resources();
    if resources.is_empty() {
        return json_err(500, "This recipe has no resources");
    }
    if !resources_dir.is_dir() {
        return json_err(
            409,
            &format!(
                "The resources folder '{}' does not exist",
                resources_dir.display()
            ),
        );
    }
    let missing: Vec<&str> = resources
        .iter()
        .map(String::as_str)
        .filter(|name| *name != RACE_RESOURCE && !resources_dir.join(name).is_dir())
        .collect();
    if !missing.is_empty() {
        return json_err(
            409,
            &format!(
                "These resources are missing from the resources folder: {}",
                missing.join(", ")
            ),
        );
    }
    let before = parse_config_text(path, &existing);
    let mut updates = recipe.settings();
    updates.push((
        "resources",
        &["enabled_resources"],
        toml_list(&resources),
    ));
    if recipe == Recipe::Roleplay {
        // EMS on duty needs asx-jobs to grant /revive. Keep whatever was already allowed.
        let mut mutate = before.allow_ace_mutate_resources.clone();
        for name in ["americasm-permissions", "asx-jobs"] {
            if !mutate.iter().any(|m| m == name) {
                mutate.push(name.to_owned());
            }
        }
        updates.push((
            "capabilities",
            &["allow_ace_mutate_resources"],
            toml_list(&mutate),
        ));
    }
    let next = patch_config_text(path, &existing, &updates);
    let check = parse_config_text(path, &next);
    let listed = if is_cfg {
        &check.ensured_resources
    } else {
        &check.enabled_resources
    };
    if *listed != resources || !check.disabled_resources.is_empty() {
        return json_err(409, "Could not verify the new config file. Nothing was changed.");
    }
    let race_added = if recipe == Recipe::Race {
        match write_race_resource(resources_dir) {
            Ok(added) => added,
            Err(e) => return json_err(500, &e),
        }
    } else {
        false
    };
    let mut backup_name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    backup_name.push(".before-recipe");
    let backup = path.with_file_name(backup_name);
    if crate::config::write_private_file(&backup, existing.as_bytes()).is_err() {
        return json_err(500, "Could not save a backup of the config file. Nothing was changed.");
    }
    if write_config_atomically(path, &next).is_err() {
        return json_err(500, "Could not save the config file");
    }
    let unknown = resources
        .iter()
        .filter(|r| !ALL_BUNDLED_RESOURCES.contains(&r.as_str()))
        .count();
    (
        200,
        format!(
            r#"{{"ok":true,"restart_required":true,"recipe":"{}","resource_count":{},"extra_resources":{unknown},"race_added":{race_added},"backup":"{}"}}"#,
            recipe.id(),
            resources.len(),
            backup
                .file_name()
                .map(|n| n.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\""))
                .unwrap_or_default()
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("amsm-recipe-{tag}-{nanos}"));
        fs::create_dir_all(dir.join("resources")).unwrap();
        dir
    }

    fn add_resources(dir: &Path, recipe: Recipe) {
        for name in recipe.resources() {
            if name != RACE_RESOURCE {
                fs::create_dir_all(dir.join("resources").join(name)).unwrap();
            }
        }
    }

    const BASE: &str = "[server]\nname = \"My Server\"\nbind = \"0.0.0.0:30120\"\n\n[world]\npreset = \"freeroam\"\nenable_police = true\n\n[resources]\nresources_dir = \"resources\"\nenabled_resources = [\"americasm-lib\"]\n";

    #[test]
    fn every_recipe_writes_a_config_that_loads_back() {
        for recipe in [Recipe::Roleplay, Recipe::Freeroam, Recipe::Race] {
            let dir = temp_dir(recipe.id());
            add_resources(&dir, recipe);
            let cfg = dir.join("server.toml");
            fs::write(&cfg, BASE).unwrap();
            let (status, body) = apply_recipe(Some(&cfg), &dir.join("resources"), recipe);
            assert_eq!(status, 200, "{body}");
            let text = fs::read_to_string(&cfg).unwrap();
            let parsed = ServerConfig::parse_toml(&text);
            assert_eq!(parsed.enabled_resources, recipe.resources());
            assert_eq!(parsed.name, "My Server", "other settings are kept");
            assert_eq!(parsed.bind, "0.0.0.0:30120");
            assert_eq!(
                fs::read_to_string(dir.join("server.toml.before-recipe")).unwrap(),
                BASE
            );
            if recipe == Recipe::Race {
                assert!(!parsed.enable_police);
                let manifest =
                    fs::read_to_string(dir.join("resources/example-race/resource.toml")).unwrap();
                assert!(manifest.contains("example-race"));
            }
            if recipe == Recipe::Roleplay {
                assert!(parsed.enabled_resources.iter().any(|r| r == "asx-core"));
                assert!(
                    parsed
                        .allow_ace_mutate_resources
                        .iter()
                        .any(|r| r == "asx-jobs")
                );
            }
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn missing_resources_change_nothing() {
        let dir = temp_dir("missing");
        let cfg = dir.join("server.toml");
        fs::write(&cfg, BASE).unwrap();
        let (status, body) = apply_recipe(Some(&cfg), &dir.join("resources"), Recipe::Roleplay);
        assert_eq!(status, 409);
        assert!(body.contains("asx-core"), "{body}");
        assert_eq!(fs::read_to_string(&cfg).unwrap(), BASE);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_existing_race_folder_is_left_alone() {
        let dir = temp_dir("race-kept");
        add_resources(&dir, Recipe::Race);
        let race = dir.join("resources/example-race");
        fs::create_dir_all(&race).unwrap();
        fs::write(race.join("resource.toml"), "mine").unwrap();
        let cfg = dir.join("server.toml");
        fs::write(&cfg, BASE).unwrap();
        let (status, body) = apply_recipe(Some(&cfg), &dir.join("resources"), Recipe::Race);
        assert_eq!(status, 200, "{body}");
        assert!(body.contains(r#""race_added":false"#));
        assert_eq!(fs::read_to_string(race.join("resource.toml")).unwrap(), "mine");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_recipe_rewrites_server_cfg_in_place() {
        let base = "# my server\r\nsv_hostname \"My Server\" # name\r\nensure americasm-lib\r\nonesync on\r\nensure old-mode\r\n";
        for recipe in [Recipe::Roleplay, Recipe::Freeroam, Recipe::Race] {
            let dir = temp_dir(&format!("cfg-{}", recipe.id()));
            add_resources(&dir, recipe);
            let cfg = dir.join("server.cfg");
            fs::write(&cfg, base).unwrap();
            let (status, body) = apply_recipe(Some(&cfg), &dir.join("resources"), recipe);
            assert_eq!(status, 200, "{body}");
            let text = fs::read_to_string(&cfg).unwrap();
            assert!(text.starts_with("# my server\r\nsv_hostname \"My Server\" # name\r\nensure "), "{text}");
            assert!(text.contains("\r\nonesync on\r\n"), "other lines stay: {text}");
            let parsed = ServerConfig::parse_cfg(&text);
            assert_eq!(parsed.ensured_resources, recipe.resources());
            assert_eq!(parsed.name, "My Server");
            assert_eq!(fs::read_to_string(dir.join("server.cfg.before-recipe")).unwrap(), base);
            let _ = fs::remove_dir_all(&dir);
        }
        let dir = temp_dir("cfg-exec");
        add_resources(&dir, Recipe::Freeroam);
        let cfg = dir.join("server.cfg");
        fs::write(&cfg, "exec resources.cfg\n").unwrap();
        let (status, _) = apply_recipe(Some(&cfg), &dir.join("resources"), Recipe::Freeroam);
        assert_eq!(status, 409, "an exec'd resource list is not rewritten");
        assert_eq!(fs::read_to_string(&cfg).unwrap(), "exec resources.cfg\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_starter_rewrites_server_cfg_in_place() {
        let dir = temp_dir("starter-cfg");
        let path = dir.join("server.cfg");
        let text = crate::server_cfg::render_server_cfg(&crate::config::SetupWizardConfig {
            preset: WorldPreset::Freeroam,
            ..Default::default()
        });
        let text = format!("# owner\n{text}whitelist_enabled true\n");
        fs::write(&path, &text).unwrap();
        let (status, body) = crate::config::stage_starter(Some(&path), WorldPreset::RpStarter);
        assert_eq!(status, 200, "{body}");
        let next = fs::read_to_string(&path).unwrap();
        assert!(next.starts_with("# owner\n"));
        let cfg = ServerConfig::parse_cfg(&next);
        assert_eq!(cfg.preset, WorldPreset::RpStarter);
        assert_eq!(cfg.ensured_resources, WorldPreset::RpStarter.starter_resources());
        assert!(cfg.whitelist_only, "owner lines stay");
        fs::write(&path, format!("{text}ensure my-own-mode\n")).unwrap();
        assert_eq!(crate::config::stage_starter(Some(&path), WorldPreset::RpStarter).0, 409);
        let _ = fs::remove_dir_all(&dir);
    }
}
