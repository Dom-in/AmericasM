//! DUI natives for client scripts: `CreateDui`, `DestroyDui`, `SetDuiUrl`,
//! `SendDuiMessage`, `IsDuiAvailable`, `GetDuiHandle`, `CreateRuntimeTxd`,
//! `CreateRuntimeTextureFromDuiHandle` and `DrawSprite` for a DUI texture; plus the AmericasM
//! extension `SetDuiWorldQuad` / `ClearDuiWorldQuad` to show a DUI on a surface in the world.
//!
//! A DUI is a page in the NUI host drawn at its own size and placed where the script shows it
//! (see `americasm_nui::dui`). Pages come from resources (`nui://res/path` or the NUI host's own
//! `https://americasm-nui.local/res/path`); other sites are refused.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use americasm_scripting::DuiOp;
use mlua::{Lua, Table};

use crate::{LockRecover, LuaScriptRuntime, MAX_PENDING_OPS};

/// The NUI host's origin (`americasm_nui::VIRTUAL_HOST_ORIGIN`).
const NUI_ORIGIN: &str = "https://americasm-nui.local";
/// DUIs one resource may have at once.
pub(crate) const MAX_DUIS_PER_RESOURCE: usize = 16;
/// Largest DUI side, in CSS pixels.
const MAX_SIDE: u32 = 2048;
/// Longest DUI message, in bytes.
const MAX_MESSAGE: usize = 64 * 1024;

static NEXT_DUI: AtomicU32 = AtomicU32::new(1);

/// The NUI host URL of a DUI page, or `None` for a page that is not a resource's.
pub(crate) fn dui_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let path = raw
        .strip_prefix("nui://")
        .or_else(|| raw.strip_prefix(&format!("{NUI_ORIGIN}/")))?;
    let ok = !path.is_empty()
        && !path.contains("..")
        && !path.contains('\\')
        && path.len() <= 512
        && path
            .bytes()
            .all(|c| c.is_ascii_graphic() && !matches!(c, b'"' | b'<' | b'>' | b'`'));
    ok.then(|| format!("{NUI_ORIGIN}/{path}"))
}

/// The DUI id in a `GetDuiHandle` string (`dui:<id>`).
pub(crate) fn handle_id(handle: &str) -> Option<u32> {
    handle.strip_prefix("dui:")?.parse().ok()
}

/// What the DUI natives of one resource remember: their DUIs and the runtime textures bound to them.
#[derive(Default)]
pub(crate) struct DuiState {
    duis: Vec<u32>,
    /// `(txd, txn)` -> DUI id, from `CreateRuntimeTextureFromDuiHandle`.
    textures: HashMap<(String, String), u32>,
}

impl LuaScriptRuntime {
    /// Installs the DUI natives (client only) for `res`.
    pub(crate) fn install_dui(
        &self,
        globals: &Table,
        lua: &Lua,
        res: &Arc<str>,
    ) -> Result<(), mlua::Error> {
        let state = Arc::new(Mutex::new(DuiState::default()));
        let push = {
            let bridge = self.bridge.clone();
            let res = Arc::clone(res);
            move |op: DuiOp| {
                let mut br = bridge.lock_recover();
                if br.dui_ops.len() < MAX_PENDING_OPS * 4 {
                    br.dui_ops.push((Arc::clone(&res), op));
                }
            }
        };
        let owned = {
            let state = Arc::clone(&state);
            move |id: u32| state.lock_recover().duis.contains(&id)
        };
        {
            let state = Arc::clone(&state);
            let push = push.clone();
            globals.set(
                "CreateDui",
                lua.create_function(move |_, (url, w, h): (String, Option<f64>, Option<f64>)| {
                    let Some(url) = dui_url(&url) else {
                        return Err(mlua::Error::RuntimeError(
                            "CreateDui: only resource pages (nui://resource/page.html) can be shown"
                                .into(),
                        ));
                    };
                    let side = |v: Option<f64>, d: u32| {
                        v.filter(|v| v.is_finite() && *v >= 1.0)
                            .map_or(d, |v| (v as u32).min(MAX_SIDE))
                    };
                    let mut st = state.lock_recover();
                    if st.duis.len() >= MAX_DUIS_PER_RESOURCE {
                        return Err(mlua::Error::RuntimeError(format!(
                            "CreateDui: a resource has at most {MAX_DUIS_PER_RESOURCE} DUIs"
                        )));
                    }
                    let id = NEXT_DUI.fetch_add(1, Ordering::Relaxed);
                    st.duis.push(id);
                    drop(st);
                    push(DuiOp::Create {
                        id,
                        url,
                        w: side(w, 1280),
                        h: side(h, 720),
                    });
                    Ok(id)
                })?,
            )?;
        }
        {
            let state = Arc::clone(&state);
            let push = push.clone();
            globals.set(
                "DestroyDui",
                lua.create_function(move |_, id: u32| {
                    let mut st = state.lock_recover();
                    let had = st.duis.contains(&id);
                    st.duis.retain(|d| *d != id);
                    st.textures.retain(|_, d| *d != id);
                    drop(st);
                    if had {
                        push(DuiOp::Destroy { id });
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            let owned = owned.clone();
            let push = push.clone();
            globals.set(
                "SetDuiUrl",
                lua.create_function(move |_, (id, url): (u32, String)| {
                    if let Some(url) = dui_url(&url).filter(|_| owned(id)) {
                        push(DuiOp::SetUrl { id, url });
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            let owned = owned.clone();
            let push = push.clone();
            globals.set(
                "SendDuiMessage",
                lua.create_function(move |_, (id, json): (u32, String)| {
                    if owned(id) && json.len() <= MAX_MESSAGE {
                        push(DuiOp::Message { id, json });
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            let owned = owned.clone();
            globals.set(
                "IsDuiAvailable",
                lua.create_function(move |_, id: u32| Ok(owned(id)))?,
            )?;
        }
        {
            let owned = owned.clone();
            globals.set(
                "GetDuiHandle",
                lua.create_function(move |_, id: u32| Ok(owned(id).then(|| format!("dui:{id}"))))?,
            )?;
        }
        globals.set(
            "CreateRuntimeTxd",
            lua.create_function(|_, name: String| Ok(name))?,
        )?;
        {
            let state = Arc::clone(&state);
            globals.set(
                "CreateRuntimeTextureFromDuiHandle",
                lua.create_function(move |_, (txd, txn, handle): (String, String, String)| {
                    let mut st = state.lock_recover();
                    if let Some(id) = handle_id(&handle).filter(|id| st.duis.contains(id)) {
                        st.textures.insert((txd, txn.clone()), id);
                    }
                    Ok(txn)
                })?,
            )?;
        }
        {
            let state = Arc::clone(&state);
            let push = push.clone();
            // DrawSprite(txd, txn, x, y, width, height, heading, r, g, b, a). Only DUI
            // textures are drawn here (other sprites are not available yet).
            globals.set(
                "DrawSprite",
                lua.create_function(
                    move |_,
                          (txd, txn, x, y, w, h, heading): (
                        String,
                        String,
                        f32,
                        f32,
                        f32,
                        f32,
                        Option<f32>,
                    )| {
                        let id = state.lock_recover().textures.get(&(txd, txn)).copied();
                        if let Some(id) = id
                            && [x, y, w, h].iter().all(|v| v.is_finite())
                        {
                            push(DuiOp::Sprite {
                                id,
                                rect: [x, y, w, h],
                                heading: heading.filter(|v| v.is_finite()).unwrap_or(0.0),
                            });
                        }
                        Ok(())
                    },
                )?,
            )?;
        }
        {
            let owned = owned.clone();
            let push = push.clone();
            globals.set(
                "SetDuiWorldQuad",
                lua.create_function(move |_, (id, nums): (u32, mlua::Variadic<f32>)| {
                    if !owned(id) || nums.len() != 12 || nums.iter().any(|v| !v.is_finite()) {
                        return Ok(false);
                    }
                    let c = |i: usize| [nums[i * 3], nums[i * 3 + 1], nums[i * 3 + 2]];
                    push(DuiOp::World {
                        id,
                        corners: [c(0), c(1), c(2), c(3)],
                    });
                    Ok(true)
                })?,
            )?;
        }
        {
            let push = push.clone();
            globals.set(
                "ClearDuiWorldQuad",
                lua.create_function(move |_, id: u32| {
                    if owned(id) {
                        push(DuiOp::ClearWorld { id });
                    }
                    Ok(())
                })?,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_resource_pages_are_dui_urls() {
        assert_eq!(
            dui_url("nui://my-tv/html/index.html").as_deref(),
            Some("https://americasm-nui.local/my-tv/html/index.html")
        );
        assert_eq!(
            dui_url("https://americasm-nui.local/my-tv/a.html").as_deref(),
            Some("https://americasm-nui.local/my-tv/a.html")
        );
        assert_eq!(dui_url("https://example.com/"), None);
        assert_eq!(dui_url("nui://a/../b.html"), None);
        assert_eq!(dui_url("nui://a/\"x.html"), None);
        assert_eq!(dui_url("nui://"), None);
    }

    #[test]
    fn handles_carry_the_id() {
        assert_eq!(handle_id("dui:42"), Some(42));
        assert_eq!(handle_id("42"), None);
    }
}
