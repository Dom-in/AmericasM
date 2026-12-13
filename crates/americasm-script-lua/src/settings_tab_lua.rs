//! Lua side of the settings tabs (`AddSettingsTab`, `RemoveSettingsTab`, `GetSettingsValue`,
//! `SetSettingsValue`): reads a tab from a script's table and a row's value from a script's
//! value. The tab model is [`americasm_scripting::settings_tabs`].

use americasm_scripting::settings_tabs::{
    DESCRIPTION_MAX, LABEL_MAX, OPTIONS_MAX, ROWS_MAX, RowKind, SECTIONS_MAX, SLIDER_MAX, Tab,
    TabRow, TabSection, check_id, one_line,
};
use mlua::{Table, Value};

fn err(m: String) -> mlua::Error {
    mlua::Error::RuntimeError(m)
}

fn whole(v: &Value, what: &str) -> mlua::Result<i64> {
    match v {
        Value::Integer(i) => Ok(*i),
        Value::Number(n) if n.fract() == 0.0 && n.is_finite() => Ok(*n as i64),
        _ => Err(err(format!("{what} must be a whole number"))),
    }
}

/// A row's value from what a script gave: a switch's boolean, a list's option (its number from
/// 1, or its text), a slider's number.
pub fn value_from_lua(kind: &RowKind, v: &Value) -> mlua::Result<u32> {
    let bad = |m: &str| Err(err(m.to_owned()));
    let value = match (kind, v) {
        (RowKind::Switch { .. }, Value::Boolean(b)) => u32::from(*b),
        (RowKind::Switch { .. }, _) => return bad("a switch's value is true or false"),
        (RowKind::List(options), Value::String(s)) => {
            let s = s.to_str()?;
            match options.iter().position(|o| *o == *s) {
                Some(i) => i as u32,
                None => return bad("not one of the list's options"),
            }
        }
        (RowKind::List(options), v) => {
            let n = whole(v, "a list's value")?;
            if n < 1 || n as usize > options.len() {
                return bad("a list's value is an option's number, from 1");
            }
            (n - 1) as u32
        }
        (RowKind::Slider { min, max }, v) => {
            let n = whole(v, "a slider's value")?;
            if n < i64::from(*min) || n > i64::from(*max) {
                return bad("the value is outside the slider");
            }
            n as u32
        }
        (RowKind::Button, _) => return bad("a button has no value"),
    };
    Ok(value)
}

/// A row's value as scripts read it (nil for a button).
pub fn value_to_lua(kind: &RowKind, v: u32) -> Value {
    match kind {
        RowKind::Switch { .. } => Value::Boolean(v != 0),
        RowKind::List(_) => Value::Integer(i64::from(v) + 1),
        RowKind::Slider { .. } => Value::Integer(i64::from(v)),
        RowKind::Button => Value::Nil,
    }
}

fn opt_text(t: &Table, key: &str, max: usize) -> mlua::Result<String> {
    Ok(t.get::<Option<String>>(key)?
        .map(|s| one_line(&s, max))
        .unwrap_or_default())
}

/// A tab from `AddSettingsTab`'s arguments:
///
/// ```lua
/// { { title = "HUD", rows = {
///     { id = "speed", type = "switch", label = "Speedometer", value = true },
///     { id = "units", type = "list", label = "Units", options = { "km/h", "mph" } },
///     { id = "size", type = "slider", label = "Size", min = 1, max = 10, value = 5 },
///     { id = "reset", type = "button", label = "Reset", description = "..." },
/// } } }
/// ```
pub fn tab_from_lua(id: &str, label: &str, sections: &Table) -> mlua::Result<Tab> {
    check_id(id).map_err(err)?;
    let label = one_line(label, LABEL_MAX);
    if label.is_empty() {
        return Err(err("a tab needs a label".into()));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (si, sec) in sections.sequence_values::<Table>().enumerate() {
        let sec = sec.map_err(|_| err(format!("section {}: not a table", si + 1)))?;
        if si >= SECTIONS_MAX {
            return Err(err(format!("at most {SECTIONS_MAX} sections")));
        }
        let title = opt_text(&sec, "title", LABEL_MAX)?;
        let rows_t: Table = sec
            .get::<Option<Table>>("rows")?
            .ok_or_else(|| err(format!("section {}: no rows", si + 1)))?;
        let mut rows = Vec::new();
        for (ri, row) in rows_t.sequence_values::<Table>().enumerate() {
            let at = format!("section {}, row {}", si + 1, ri + 1);
            let row = row.map_err(|_| err(format!("{at}: not a table")))?;
            if ri >= ROWS_MAX {
                return Err(err(format!("at most {ROWS_MAX} rows a section")));
            }
            let rid: String = row
                .get::<Option<String>>("id")?
                .ok_or_else(|| err(format!("{at}: no id")))?;
            check_id(&rid).map_err(|e| err(format!("{at}: {e}")))?;
            if !seen.insert(rid.clone()) {
                return Err(err(format!("{at}: id {rid:?} twice")));
            }
            let kind_name: String = row.get::<Option<String>>("type")?.unwrap_or_default();
            let kind = match kind_name.to_ascii_lowercase().as_str() {
                "switch" | "toggle" | "checkbox" => RowKind::Switch {
                    off: row
                        .get::<Option<String>>("off")?
                        .map(|s| one_line(&s, LABEL_MAX)),
                    on: row
                        .get::<Option<String>>("on")?
                        .map(|s| one_line(&s, LABEL_MAX)),
                },
                "list" => {
                    let o: Table = row
                        .get::<Option<Table>>("options")?
                        .ok_or_else(|| err(format!("{at}: a list needs options")))?;
                    let options: Vec<String> = o
                        .sequence_values::<String>()
                        .map(|s| s.map(|s| one_line(&s, LABEL_MAX)))
                        .collect::<mlua::Result<_>>()?;
                    if options.is_empty() || options.len() > OPTIONS_MAX {
                        return Err(err(format!("{at}: a list has 1-{OPTIONS_MAX} options")));
                    }
                    RowKind::List(options)
                }
                "slider" => {
                    let min = match row.get::<Value>("min")? {
                        Value::Nil => 0,
                        v => whole(&v, "min")?,
                    };
                    let max = whole(&row.get::<Value>("max")?, "a slider's max")?;
                    if min < 0 || max > i64::from(SLIDER_MAX) || min >= max {
                        return Err(err(format!(
                            "{at}: a slider runs from min to max, 0 to {SLIDER_MAX}"
                        )));
                    }
                    RowKind::Slider {
                        min: min as u32,
                        max: max as u32,
                    }
                }
                "button" => RowKind::Button,
                _ => {
                    return Err(err(format!("{at}: type is switch, list, slider or button")));
                }
            };
            let value = match (row.get::<Value>("value")?, &kind) {
                (_, RowKind::Button) | (Value::Nil, _) => kind.range().0,
                (v, k) => value_from_lua(k, &v).map_err(|e| err(format!("{at}: {e}")))?,
            };
            let label = opt_text(&row, "label", LABEL_MAX)?;
            rows.push(TabRow {
                label: if label.is_empty() { rid.clone() } else { label },
                id: rid,
                description: opt_text(&row, "description", DESCRIPTION_MAX)?,
                kind,
                value,
            });
        }
        out.push(TabSection { title, rows });
    }
    if out.iter().all(|s| s.rows.is_empty()) {
        return Err(err("a tab needs at least one row".into()));
    }
    Ok(Tab {
        id: id.to_owned(),
        label,
        sections: out,
    })
}
