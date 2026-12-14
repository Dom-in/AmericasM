//! Web Panel routes for managing `americasm-map-markers` via server exports
//! (`getMarkers`, `addMarker`, `updateMarker`, `removeMarker`).
//!
//! Security & validation guarantees:
//! - Strict Admin RBAC (`AdminRole::Admin` or higher for all routes).
//! - Authoritative `actor` and `actor_role` injected from verified [`AdminIdentity`].
//! - Field validation mirrors `resources/americasm-map-markers/shared/validate.lua`.
//! - Upstream resource refusal messages are surfaced verbatim without emitting false success audits.
//! - Every successful mutation writes a structured audit entry to [`AuditBuffer`].

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use crate::audit::AuditBuffer;
use crate::auth::{AdminIdentity, AdminRole};
use crate::http::{
    build_json_response, escape_json_str, parse_json_str, upstream_http_request_with_headers,
};
use crate::{DEFAULT_API_PORT, WebPanelConfig};

/// Embedded strict-CSP Map Markers UI controller (`GET /map_markers.js`).
/// Zero `innerHTML`, zero inline scripts/styles, zero CSS gradients, zero box-shadows.
pub const MAP_MARKERS_JS: &str = include_str!("../web/map_markers.js");

/// Authoritative target resource name for map marker exports.
pub const MAP_MARKERS_RESOURCE: &str = "americasm-map-markers";

// Validation constants mirroring `resources/americasm-map-markers/shared/validate.lua`.
const COORD_MAX_ABS: f64 = 20_000.0;
const SPRITE_MIN: i64 = 0;
const SPRITE_MAX: i64 = 1_000;
const COLOUR_MIN: i64 = 0;
const COLOUR_MAX: i64 = 85;
const SCALE_MIN: f64 = 0.05;
const SCALE_MAX: f64 = 10.0;
const DEFAULT_SCALE: f64 = 0.9;
const RADIUS_MAX: f64 = 10_000.0;
const LABEL_MAX_LEN: usize = 64;
const ID_MAX_LEN: usize = 64;
const JOB_MAX_LEN: usize = 64;
const MARKER_TYPE_MIN: i64 = 0;
const MARKER_TYPE_MAX: i64 = 43;
const DEFAULT_MARKER_TYPE: i64 = 1;
const MARKER_SIZE_MAX: f64 = 50.0;
const DRAW_DIST_MIN: f64 = 1.0;
const DRAW_DIST_MAX: f64 = 500.0;
const DEFAULT_DRAW_DISTANCE: f64 = 25.0;
const MAX_JSON_DEPTH: usize = 12;

/// Returns the minimum [`AdminRole`] required for `/api/ops/map-markers*` routes,
/// or `None` if `path` is not handled by this module.
pub fn required_role_for_map_markers_route(method: &str, path: &str) -> Option<AdminRole> {
    match (method, path) {
        ("GET", "/api/ops/map-markers")
        | (
            "POST",
            "/api/ops/map-markers/add"
            | "/api/ops/map-markers/update"
            | "/api/ops/map-markers/remove",
        ) => Some(AdminRole::Admin),
        _ => None,
    }
}

/// Dispatches an authenticated `/api/ops/map-markers*` request.
/// Returns `None` if `(method, path)` does not belong to this route group.
pub fn handle_map_markers_api(
    config: &WebPanelConfig,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    method: &str,
    path: &str,
    body: &str,
) -> Option<Vec<u8>> {
    handle_map_markers_api_with_headers(config, audit, identity, method, path, body, &[])
}

/// Same as [`handle_map_markers_api`] while forwarding delegated `X-AmericasM-*` headers upstream.
#[allow(clippy::too_many_arguments)]
pub fn handle_map_markers_api_with_headers(
    config: &WebPanelConfig,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    method: &str,
    path: &str,
    body: &str,
    extra_headers: &[(&str, &str)],
) -> Option<Vec<u8>> {
    match (method, path) {
        ("GET", "/api/ops/map-markers") => Some(handle_get_markers(config, extra_headers)),
        ("POST", "/api/ops/map-markers/add") => {
            Some(handle_add_marker(config, audit, identity, body, extra_headers))
        }
        ("POST", "/api/ops/map-markers/update") => Some(handle_update_marker(
            config,
            audit,
            identity,
            body,
            extra_headers,
        )),
        ("POST", "/api/ops/map-markers/remove") => Some(handle_remove_marker(
            config,
            audit,
            identity,
            body,
            extra_headers,
        )),
        _ => None,
    }
}

fn handle_get_markers(config: &WebPanelConfig, extra_headers: &[(&str, &str)]) -> Vec<u8> {
    let mut hdrs = Vec::with_capacity(extra_headers.len() + 2);
    hdrs.extend_from_slice(extra_headers);
    hdrs.push(("X-AmericasM-Resource", MAP_MARKERS_RESOURCE));
    hdrs.push(("X-AmericasM-Export", "getMarkers"));
    let (status, resp_body) =
        proxy_upstream(config, "GET", "/v1/ops/map-markers", None, &hdrs);
    if (200..=299).contains(&status) && resp_body.trim_start().starts_with('[') {
        return build_json_response(status, &format!(r#"{{"markers":{}}}"#, resp_body.trim()));
    }
    build_json_response(status, &resp_body)
}

fn handle_add_marker(
    config: &WebPanelConfig,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    body: &str,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    let parsed = match parse_json_object(body) {
        Ok(obj) => obj,
        Err(err) => return err_json(400, &err),
    };
    let validated = match validate_add_marker(&parsed) {
        Ok(def) => def,
        Err(err) => return err_json(400, &err),
    };

    let marker_json = validated.to_json();
    let payload = format!(
        r#"{{"resource":"{}","export":"addMarker","actor":"{}","actor_role":"{}","marker":{}}}"#,
        MAP_MARKERS_RESOURCE,
        escape_json_str(&identity.username),
        identity.role.as_str(),
        marker_json,
    );

    let mut hdrs = Vec::with_capacity(extra_headers.len() + 2);
    hdrs.extend_from_slice(extra_headers);
    hdrs.push(("X-AmericasM-Resource", MAP_MARKERS_RESOURCE));
    hdrs.push(("X-AmericasM-Export", "addMarker"));

    let (status, resp_body) = proxy_upstream(
        config,
        "POST",
        "/v1/ops/map-markers/add",
        Some(&payload),
        &hdrs,
    );
    if (200..=299).contains(&status) {
        let target_id = parse_json_str(&resp_body, "id")
            .filter(|s| !s.trim().is_empty())
            .or_else(|| validated.id.clone())
            .unwrap_or_else(|| "runtime_marker".to_owned());
        let detail = format!(
            "label='{}' coords=({:.1},{:.1},{:.1}) sprite={} colour={}",
            validated.label,
            validated.coords.0,
            validated.coords.1,
            validated.coords.2,
            validated.sprite,
            validated.colour,
        );
        audit.record_as(
            &identity.username,
            identity.role.as_str(),
            "map_marker_add",
            &target_id,
            &detail,
        );
    }
    build_json_response(status, &resp_body)
}

fn handle_update_marker(
    config: &WebPanelConfig,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    body: &str,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    let parsed = match parse_json_object(body) {
        Ok(obj) => obj,
        Err(err) => return err_json(400, &err),
    };
    let id = match parsed.get("id") {
        Some(v) => match validate_id_val(v) {
            Ok(clean) => clean,
            Err(err) => return err_json(400, &err),
        },
        None => return err_json(400, "id must be a string"),
    };
    let partial_map = match parsed.get("partial") {
        Some(JsonVal::Object(obj)) => obj,
        _ => return err_json(400, "partial update must be a table"),
    };
    let (partial_json, changed_fields) = match validate_partial_update(&id, partial_map) {
        Ok(res) => res,
        Err(err) => return err_json(400, &err),
    };

    let payload = format!(
        r#"{{"resource":"{}","export":"updateMarker","actor":"{}","actor_role":"{}","id":"{}","partial":{}}}"#,
        MAP_MARKERS_RESOURCE,
        escape_json_str(&identity.username),
        identity.role.as_str(),
        escape_json_str(&id),
        partial_json,
    );

    let mut hdrs = Vec::with_capacity(extra_headers.len() + 2);
    hdrs.extend_from_slice(extra_headers);
    hdrs.push(("X-AmericasM-Resource", MAP_MARKERS_RESOURCE));
    hdrs.push(("X-AmericasM-Export", "updateMarker"));

    let (status, resp_body) = proxy_upstream(
        config,
        "POST",
        "/v1/ops/map-markers/update",
        Some(&payload),
        &hdrs,
    );
    if (200..=299).contains(&status) {
        audit.record_as(
            &identity.username,
            identity.role.as_str(),
            "map_marker_update",
            &id,
            &format!("updated {}", changed_fields.join(", ")),
        );
    }
    build_json_response(status, &resp_body)
}

fn handle_remove_marker(
    config: &WebPanelConfig,
    audit: &mut AuditBuffer,
    identity: &AdminIdentity,
    body: &str,
    extra_headers: &[(&str, &str)],
) -> Vec<u8> {
    let parsed = match parse_json_object(body) {
        Ok(obj) => obj,
        Err(err) => return err_json(400, &err),
    };
    let id = match parsed.get("id") {
        Some(v) => match validate_id_val(v) {
            Ok(clean) => clean,
            Err(err) => return err_json(400, &err),
        },
        None => return err_json(400, "id must be a string"),
    };

    let payload = format!(
        r#"{{"resource":"{}","export":"removeMarker","actor":"{}","actor_role":"{}","id":"{}"}}"#,
        MAP_MARKERS_RESOURCE,
        escape_json_str(&identity.username),
        identity.role.as_str(),
        escape_json_str(&id),
    );

    let mut hdrs = Vec::with_capacity(extra_headers.len() + 2);
    hdrs.extend_from_slice(extra_headers);
    hdrs.push(("X-AmericasM-Resource", MAP_MARKERS_RESOURCE));
    hdrs.push(("X-AmericasM-Export", "removeMarker"));

    let (status, resp_body) = proxy_upstream(
        config,
        "POST",
        "/v1/ops/map-markers/remove",
        Some(&payload),
        &hdrs,
    );
    if (200..=299).contains(&status) {
        audit.record_as(
            &identity.username,
            identity.role.as_str(),
            "map_marker_remove",
            &id,
            "removed runtime map marker",
        );
    }
    build_json_response(status, &resp_body)
}

fn proxy_upstream(
    config: &WebPanelConfig,
    method: &str,
    upstream_path: &str,
    body: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> (u16, String) {
    match upstream_http_request_with_headers(
        &config.api_url,
        DEFAULT_API_PORT,
        method,
        upstream_path,
        Some(&config.api_token),
        extra_headers,
        body,
    ) {
        Ok((status, resp_body)) => {
            let safe = if resp_body.trim().is_empty() {
                "{}".to_owned()
            } else {
                resp_body
            };
            (status, safe)
        }
        Err(err) => (
            502,
            format!(
                r#"{{"error":"upstream admin API unreachable","detail":"{}"}}"#,
                escape_json_str(&err.to_string())
            ),
        ),
    }
}

fn err_json(status: u16, msg: &str) -> Vec<u8> {
    build_json_response(status, &format!(r#"{{"error":"{}"}}"#, escape_json_str(msg)))
}

// ============================================================================
// Validation (mirrors `resources/americasm-map-markers/shared/validate.lua`)
// ============================================================================

struct ValidatedMarker3D {
    marker_type: i64,
    size: (f64, f64, f64),
    colour: (i64, i64, i64, i64),
    draw_distance: f64,
}

impl ValidatedMarker3D {
    fn to_json(&self) -> String {
        format!(
            r#"{{"type":{},"size":{{"x":{},"y":{},"z":{}}},"colour":{{"r":{},"g":{},"b":{},"a":{}}},"draw_distance":{}}}"#,
            self.marker_type,
            fmt_f64(self.size.0),
            fmt_f64(self.size.1),
            fmt_f64(self.size.2),
            self.colour.0,
            self.colour.1,
            self.colour.2,
            self.colour.3,
            fmt_f64(self.draw_distance),
        )
    }
}

struct ValidatedMarker {
    id: Option<String>,
    label: String,
    coords: (f64, f64, f64),
    sprite: i64,
    colour: i64,
    scale: f64,
    short_range: bool,
    radius: Option<f64>,
    job: Option<String>,
    marker: Option<ValidatedMarker3D>,
}

impl ValidatedMarker {
    fn to_json(&self) -> String {
        let mut fields = Vec::with_capacity(10);
        if let Some(ref id) = self.id {
            fields.push(format!(r#""id":"{}""#, escape_json_str(id)));
        }
        fields.push(format!(r#""label":"{}""#, escape_json_str(&self.label)));
        fields.push(format!(
            r#""coords":{{"x":{},"y":{},"z":{}}}"#,
            fmt_f64(self.coords.0),
            fmt_f64(self.coords.1),
            fmt_f64(self.coords.2),
        ));
        fields.push(format!(r#""sprite":{}"#, self.sprite));
        fields.push(format!(r#""colour":{}"#, self.colour));
        fields.push(format!(r#""scale":{}"#, fmt_f64(self.scale)));
        fields.push(format!(r#""short_range":{}"#, self.short_range));
        if let Some(r) = self.radius {
            fields.push(format!(r#""radius":{}"#, fmt_f64(r)));
        }
        if let Some(ref job) = self.job {
            fields.push(format!(r#""job":"{}""#, escape_json_str(job)));
        }
        if let Some(ref m3d) = self.marker {
            fields.push(format!(r#""marker":{}"#, m3d.to_json()));
        }
        format!("{{{}}}", fields.join(","))
    }
}

fn fmt_f64(v: f64) -> String {
    if v == 0.0 {
        "0".to_owned()
    } else {
        format!("{v}")
    }
}

fn strip_control_and_trim(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_owned()
}

fn validate_id_val(v: &JsonVal) -> Result<String, String> {
    let JsonVal::Str(raw) = v else {
        return Err("id must be a string".to_owned());
    };
    let cleaned = strip_control_and_trim(raw);
    if cleaned.is_empty() {
        return Err("id must not be empty".to_owned());
    }
    if cleaned.len() > ID_MAX_LEN {
        return Err(format!("id exceeds maximum length of {ID_MAX_LEN}"));
    }
    if !cleaned
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
    {
        return Err(
            "id contains invalid characters (allowed: letters, digits, _, -, ., :)".to_owned(),
        );
    }
    Ok(cleaned)
}

fn validate_label_val(v: Option<&JsonVal>) -> Result<String, String> {
    let Some(JsonVal::Str(raw)) = v else {
        return Err("label must be a string".to_owned());
    };
    let cleaned = strip_control_and_trim(raw);
    if cleaned.is_empty() {
        return Err("label must not be empty".to_owned());
    }
    if cleaned.len() > LABEL_MAX_LEN {
        return Err(format!("label exceeds maximum length of {LABEL_MAX_LEN}"));
    }
    Ok(cleaned)
}

fn as_finite_number(v: &JsonVal) -> Option<f64> {
    match v {
        JsonVal::Number(n) if n.is_finite() => Some(*n),
        _ => None,
    }
}

fn as_finite_integer(v: &JsonVal) -> Option<i64> {
    let n = as_finite_number(v)?;
    if n.fract() == 0.0 && n >= (i64::MIN as f64) && n <= (i64::MAX as f64) {
        Some(n as i64)
    } else {
        None
    }
}

fn validate_coords_val(v: Option<&JsonVal>) -> Result<(f64, f64, f64), String> {
    let Some(JsonVal::Object(obj)) = v else {
        return Err("coords must be a table { x, y, z }".to_owned());
    };
    let x = obj.get("x").and_then(as_finite_number);
    let y = obj.get("y").and_then(as_finite_number);
    let z = obj.get("z").and_then(as_finite_number);
    let (Some(x), Some(y), Some(z)) = (x, y, z) else {
        return Err("coords x, y, z must be finite numbers".to_owned());
    };
    if x.abs() > COORD_MAX_ABS || y.abs() > COORD_MAX_ABS || z.abs() > COORD_MAX_ABS {
        return Err(format!("coords must be within +/-{COORD_MAX_ABS:.1}"));
    }
    Ok((x, y, z))
}

fn validate_sprite_val(v: Option<&JsonVal>) -> Result<i64, String> {
    let Some(val) = v else {
        return Ok(1);
    };
    if matches!(val, JsonVal::Null) {
        return Ok(1);
    }
    let Some(n) = as_finite_integer(val) else {
        return Err("sprite must be a finite integer".to_owned());
    };
    if !(SPRITE_MIN..=SPRITE_MAX).contains(&n) {
        return Err(format!("sprite must be between {SPRITE_MIN} and {SPRITE_MAX}"));
    }
    Ok(n)
}

fn validate_colour_val(v: Option<&JsonVal>) -> Result<i64, String> {
    let Some(val) = v else {
        return Ok(0);
    };
    if matches!(val, JsonVal::Null) {
        return Ok(0);
    }
    let Some(n) = as_finite_integer(val) else {
        return Err("colour must be a finite integer".to_owned());
    };
    if !(COLOUR_MIN..=COLOUR_MAX).contains(&n) {
        return Err(format!("colour must be between {COLOUR_MIN} and {COLOUR_MAX}"));
    }
    Ok(n)
}

fn validate_scale_val(v: Option<&JsonVal>) -> Result<f64, String> {
    let Some(val) = v else {
        return Ok(DEFAULT_SCALE);
    };
    if matches!(val, JsonVal::Null) {
        return Ok(DEFAULT_SCALE);
    }
    let Some(n) = as_finite_number(val) else {
        return Err("scale must be a finite number".to_owned());
    };
    if !(SCALE_MIN..=SCALE_MAX).contains(&n) {
        return Err(format!(
            "scale must be between {SCALE_MIN:.2} and {SCALE_MAX:.1}"
        ));
    }
    Ok(n)
}

fn validate_short_range_val(v: Option<&JsonVal>) -> Result<bool, String> {
    let Some(val) = v else {
        return Ok(true);
    };
    if matches!(val, JsonVal::Null) {
        return Ok(true);
    }
    match val {
        JsonVal::Bool(b) => Ok(*b),
        _ => Err("short_range must be a boolean".to_owned()),
    }
}

fn validate_radius_val(v: Option<&JsonVal>) -> Result<Option<f64>, String> {
    let Some(val) = v else {
        return Ok(None);
    };
    if matches!(val, JsonVal::Null) {
        return Ok(None);
    }
    let Some(n) = as_finite_number(val) else {
        return Err(format!(
            "radius must be a finite number in (0, {RADIUS_MAX:.1}]"
        ));
    };
    if n <= 0.0 || n > RADIUS_MAX {
        return Err(format!(
            "radius must be a finite number in (0, {RADIUS_MAX:.1}]"
        ));
    }
    Ok(Some(n))
}

fn validate_job_val(v: Option<&JsonVal>) -> Result<Option<String>, String> {
    let Some(val) = v else {
        return Ok(None);
    };
    if matches!(val, JsonVal::Null) {
        return Ok(None);
    }
    let JsonVal::Str(raw) = val else {
        return Err("job must be a string".to_owned());
    };
    let cleaned = strip_control_and_trim(raw);
    if cleaned.is_empty() {
        return Err("job must not be empty".to_owned());
    }
    if cleaned.len() > JOB_MAX_LEN {
        return Err(format!("job exceeds maximum length of {JOB_MAX_LEN}"));
    }
    if !cleaned
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("job contains invalid characters".to_owned());
    }
    Ok(Some(cleaned.to_ascii_lowercase()))
}

fn validate_color_channel(v: Option<&JsonVal>, name: &str, default_val: i64) -> Result<i64, String> {
    let Some(val) = v else {
        return Ok(default_val);
    };
    if matches!(val, JsonVal::Null) {
        return Ok(default_val);
    }
    let Some(n) = as_finite_integer(val) else {
        return Err(format!("marker.colour.{name} must be an integer in 0..255"));
    };
    if !(0..=255).contains(&n) {
        return Err(format!("marker.colour.{name} must be an integer in 0..255"));
    }
    Ok(n)
}

fn validate_marker_3d_val(v: Option<&JsonVal>) -> Result<Option<ValidatedMarker3D>, String> {
    let Some(val) = v else {
        return Ok(None);
    };
    if matches!(val, JsonVal::Null) {
        return Ok(None);
    }
    let JsonVal::Object(obj) = val else {
        return Err("marker must be a table".to_owned());
    };

    let marker_type = match obj.get("type") {
        None | Some(JsonVal::Null) => DEFAULT_MARKER_TYPE,
        Some(tv) => {
            let Some(n) = as_finite_integer(tv) else {
                return Err(format!(
                    "marker.type must be an integer in {MARKER_TYPE_MIN}..{MARKER_TYPE_MAX}"
                ));
            };
            if !(MARKER_TYPE_MIN..=MARKER_TYPE_MAX).contains(&n) {
                return Err(format!(
                    "marker.type must be an integer in {MARKER_TYPE_MIN}..{MARKER_TYPE_MAX}"
                ));
            }
            n
        }
    };

    let size = match obj.get("size") {
        None | Some(JsonVal::Null) => (1.5, 1.5, 1.0),
        Some(JsonVal::Number(n)) if n.is_finite() => {
            if *n <= 0.0 || *n > MARKER_SIZE_MAX {
                return Err("marker.size must be in (0, 50]".to_owned());
            }
            (*n, *n, *n)
        }
        Some(JsonVal::Object(sz)) => {
            let sx = sz.get("x").and_then(as_finite_number);
            let sy = sz.get("y").and_then(as_finite_number);
            let szz = sz.get("z").and_then(as_finite_number);
            let (Some(sx), Some(sy), Some(szz)) = (sx, sy, szz) else {
                return Err("marker.size x, y, z must be finite numbers".to_owned());
            };
            if sx <= 0.0
                || sy <= 0.0
                || szz <= 0.0
                || sx > MARKER_SIZE_MAX
                || sy > MARKER_SIZE_MAX
                || szz > MARKER_SIZE_MAX
            {
                return Err("marker.size x, y, z must be in (0, 50]".to_owned());
            }
            (sx, sy, szz)
        }
        _ => return Err("marker.size must be a number or table { x, y, z }".to_owned()),
    };

    let raw_col = obj.get("colour").or_else(|| obj.get("color"));
    let colour = match raw_col {
        None | Some(JsonVal::Null) => (255, 200, 0, 180),
        Some(JsonVal::Object(col)) => {
            let r = validate_color_channel(col.get("r"), "r", 255)?;
            let g = validate_color_channel(col.get("g"), "g", 200)?;
            let b = validate_color_channel(col.get("b"), "b", 0)?;
            let a = validate_color_channel(col.get("a"), "a", 180)?;
            (r, g, b, a)
        }
        _ => return Err("marker.colour must be a table { r, g, b, a }".to_owned()),
    };

    let draw_distance = match obj.get("draw_distance") {
        None | Some(JsonVal::Null) => DEFAULT_DRAW_DISTANCE,
        Some(dv) => {
            let Some(n) = as_finite_number(dv) else {
                return Err(format!(
                    "marker.draw_distance must be a finite number in [{DRAW_DIST_MIN:.1}, {DRAW_DIST_MAX:.1}]"
                ));
            };
            if !(DRAW_DIST_MIN..=DRAW_DIST_MAX).contains(&n) {
                return Err(format!(
                    "marker.draw_distance must be a finite number in [{DRAW_DIST_MIN:.1}, {DRAW_DIST_MAX:.1}]"
                ));
            }
            n
        }
    };

    Ok(Some(ValidatedMarker3D {
        marker_type,
        size,
        colour,
        draw_distance,
    }))
}

fn validate_add_marker(obj: &BTreeMap<String, JsonVal>) -> Result<ValidatedMarker, String> {
    let id = match obj.get("id") {
        None | Some(JsonVal::Null) => None,
        Some(JsonVal::Str(s)) if strip_control_and_trim(s).is_empty() => None,
        Some(v) => Some(validate_id_val(v)?),
    };
    let label = validate_label_val(obj.get("label"))?;
    let coords = validate_coords_val(obj.get("coords"))?;
    let sprite = validate_sprite_val(obj.get("sprite"))?;
    let colour = validate_colour_val(obj.get("colour").or_else(|| obj.get("color")))?;
    let scale = validate_scale_val(obj.get("scale"))?;
    let short_range = validate_short_range_val(obj.get("short_range"))?;
    let radius = validate_radius_val(obj.get("radius"))?;
    let job = validate_job_val(obj.get("job"))?;
    let marker = validate_marker_3d_val(obj.get("marker"))?;

    Ok(ValidatedMarker {
        id,
        label,
        coords,
        sprite,
        colour,
        scale,
        short_range,
        radius,
        job,
        marker,
    })
}

fn validate_partial_update(
    target_id: &str,
    partial: &BTreeMap<String, JsonVal>,
) -> Result<(String, Vec<&'static str>), String> {
    if let Some(pid_val) = partial.get("id")
        && !matches!(pid_val, JsonVal::Null)
    {
        let pid = validate_id_val(pid_val)?;
        if pid != target_id {
            return Err("cannot change marker id".to_owned());
        }
    }

    let mut fields = Vec::new();
    let mut changed = Vec::new();

    if let Some(v) = partial.get("label") {
        let label = validate_label_val(Some(v))?;
        fields.push(format!(r#""label":"{}""#, escape_json_str(&label)));
        changed.push("label");
    }
    if let Some(v) = partial.get("coords") {
        let (x, y, z) = validate_coords_val(Some(v))?;
        fields.push(format!(
            r#""coords":{{"x":{},"y":{},"z":{}}}"#,
            fmt_f64(x),
            fmt_f64(y),
            fmt_f64(z),
        ));
        changed.push("coords");
    }
    if let Some(v) = partial.get("sprite") {
        let sprite = validate_sprite_val(Some(v))?;
        fields.push(format!(r#""sprite":{sprite}"#));
        changed.push("sprite");
    }
    if let Some(v) = partial.get("colour").or_else(|| partial.get("color")) {
        let colour = validate_colour_val(Some(v))?;
        fields.push(format!(r#""colour":{colour}"#));
        changed.push("colour");
    }
    if let Some(v) = partial.get("scale") {
        let scale = validate_scale_val(Some(v))?;
        fields.push(format!(r#""scale":{}"#, fmt_f64(scale)));
        changed.push("scale");
    }
    if let Some(v) = partial.get("short_range") {
        let sr = validate_short_range_val(Some(v))?;
        fields.push(format!(r#""short_range":{sr}"#));
        changed.push("short_range");
    }
    if let Some(v) = partial.get("radius") {
        if matches!(v, JsonVal::Null | JsonVal::Bool(false)) {
            fields.push(r#""radius":false"#.to_owned());
        } else if let Some(r) = validate_radius_val(Some(v))? {
            fields.push(format!(r#""radius":{}"#, fmt_f64(r)));
        }
        changed.push("radius");
    }
    if let Some(v) = partial.get("job") {
        if matches!(v, JsonVal::Null | JsonVal::Bool(false)) {
            fields.push(r#""job":false"#.to_owned());
        } else if let Some(j) = validate_job_val(Some(v))? {
            fields.push(format!(r#""job":"{}""#, escape_json_str(&j)));
        }
        changed.push("job");
    }
    if let Some(v) = partial.get("marker") {
        if matches!(v, JsonVal::Null | JsonVal::Bool(false)) {
            fields.push(r#""marker":false"#.to_owned());
        } else if let Some(m3d) = validate_marker_3d_val(Some(v))? {
            fields.push(format!(r#""marker":{}"#, m3d.to_json()));
        }
        changed.push("marker");
    }

    if fields.is_empty() {
        return Err("at least one updatable marker field is required".to_owned());
    }

    Ok((format!("{{{}}}", fields.join(",")), changed))
}

// ============================================================================
// Pure-Rust Bounded JSON Parser (zero external dependencies)
// ============================================================================

#[derive(Debug, Clone)]
enum JsonVal {
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
    Array,
    Object(BTreeMap<String, JsonVal>),
}

fn parse_json_object(src: &str) -> Result<BTreeMap<String, JsonVal>, String> {
    let mut parser = JsonParser { src, pos: 0 };
    parser.skip_ws();
    let val = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.peek().is_some() {
        return Err("unexpected trailing characters in JSON body".to_owned());
    }
    match val {
        JsonVal::Object(map) => Ok(map),
        _ => Err("JSON request body must be an object".to_owned()),
    }
}

struct JsonParser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_ascii_whitespace() {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn next_char(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonVal, String> {
        if depth > MAX_JSON_DEPTH {
            return Err("JSON nesting depth exceeded".to_owned());
        }
        self.skip_ws();
        match self.peek() {
            Some('{') => self.parse_object(depth + 1).map(JsonVal::Object),
            Some('[') => self.parse_array(depth + 1).map(|()| JsonVal::Array),
            Some('"') => self.parse_string().map(JsonVal::Str),
            Some('t') if self.src[self.pos..].starts_with("true") => {
                self.pos += 4;
                Ok(JsonVal::Bool(true))
            }
            Some('f') if self.src[self.pos..].starts_with("false") => {
                self.pos += 5;
                Ok(JsonVal::Bool(false))
            }
            Some('n') if self.src[self.pos..].starts_with("null") => {
                self.pos += 4;
                Ok(JsonVal::Null)
            }
            Some(c) if c == '-' || c.is_ascii_digit() => self.parse_number().map(JsonVal::Number),
            _ => Err("invalid JSON value".to_owned()),
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<BTreeMap<String, JsonVal>, String> {
        self.next_char(); // '{'
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some('}') {
            self.next_char();
            return Ok(map);
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.next_char() != Some(':') {
                return Err("expected ':' in JSON object".to_owned());
            }
            let val = self.parse_value(depth)?;
            map.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.next_char();
                }
                Some('}') => {
                    self.next_char();
                    return Ok(map);
                }
                _ => return Err("expected ',' or '}' in JSON object".to_owned()),
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<(), String> {
        self.next_char(); // '['
        self.skip_ws();
        if self.peek() == Some(']') {
            self.next_char();
            return Ok(());
        }
        loop {
            let _ = self.parse_value(depth)?;
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.next_char();
                }
                Some(']') => {
                    self.next_char();
                    return Ok(());
                }
                _ => return Err("expected ',' or ']' in JSON array".to_owned()),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.next_char() != Some('"') {
            return Err("expected JSON string".to_owned());
        }
        let mut out = String::new();
        while let Some(c) = self.next_char() {
            match c {
                '"' => return Ok(out),
                '\\' => match self.next_char() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    Some('b') => out.push('\u{0008}'),
                    Some('f') => out.push('\u{000C}'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('u') => {
                        let hex = self
                            .src
                            .get(self.pos..self.pos + 4)
                            .ok_or_else(|| "truncated unicode escape".to_owned())?;
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| "invalid unicode escape".to_owned())?;
                        self.pos += 4;
                        let ch = char::from_u32(code)
                            .ok_or_else(|| "invalid unicode scalar".to_owned())?;
                        out.push(ch);
                    }
                    _ => return Err("invalid JSON escape sequence".to_owned()),
                },
                c if (c as u32) < 0x20 => {
                    return Err("unescaped control character in JSON string".to_owned());
                }
                other => out.push(other),
            }
        }
        Err("unterminated JSON string".to_owned())
    }

    fn parse_number(&mut self) -> Result<f64, String> {
        let start = self.pos;
        if self.peek() == Some('-') {
            self.next_char();
        }
        let mut has_digits = false;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                has_digits = true;
                self.next_char();
            } else {
                break;
            }
        }
        if !has_digits {
            return Err("invalid JSON number".to_owned());
        }
        if self.peek() == Some('.') {
            self.next_char();
            let mut frac_digits = false;
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() {
                    frac_digits = true;
                    self.next_char();
                } else {
                    break;
                }
            }
            if !frac_digits {
                return Err("invalid JSON fractional number".to_owned());
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            self.next_char();
            if matches!(self.peek(), Some('+' | '-')) {
                self.next_char();
            }
            let mut exp_digits = false;
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() {
                    exp_digits = true;
                    self.next_char();
                } else {
                    break;
                }
            }
            if !exp_digits {
                return Err("invalid JSON exponent".to_owned());
            }
        }
        let raw = &self.src[start..self.pos];
        let val = raw
            .parse::<f64>()
            .map_err(|_| "invalid JSON number".to_owned())?;
        if !val.is_finite() {
            return Err("non-finite JSON number".to_owned());
        }
        Ok(val)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rbac_requires_admin_for_all_map_marker_routes() {
        assert_eq!(
            required_role_for_map_markers_route("GET", "/api/ops/map-markers"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_map_markers_route("POST", "/api/ops/map-markers/add"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_map_markers_route("POST", "/api/ops/map-markers/update"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_map_markers_route("POST", "/api/ops/map-markers/remove"),
            Some(AdminRole::Admin)
        );
        assert_eq!(
            required_role_for_map_markers_route("GET", "/api/status"),
            None
        );
    }

    #[test]
    fn validates_marker_fields_matching_resource_constraints() {
        let ok_obj = parse_json_object(
            r#"{"label":"  Harbor\tDepot ","coords":{"x":-5284.2,"y":3466.2,"z":65.9},"sprite":50,"colour":3,"scale":0.9,"short_range":true,"radius":20.5,"job":"Police","marker":{"type":1,"size":{"x":1.5,"y":1.5,"z":1.0},"colour":{"r":104,"g":168,"b":41,"a":180},"draw_distance":25.0}}"#,
        )
        .expect("parse");
        let norm = validate_add_marker(&ok_obj).expect("valid marker");
        assert_eq!(norm.label, "HarborDepot");
        assert_eq!(norm.job.as_deref(), Some("police"));

        let bad_coords = parse_json_object(
            r#"{"label":"OOB","coords":{"x":20001,"y":0,"z":0}}"#,
        )
        .unwrap();
        assert_eq!(
            validate_add_marker(&bad_coords).err().as_deref(),
            Some("coords must be within +/-20000.0")
        );

        let bad_3d = parse_json_object(
            r#"{"label":"Bad3D","coords":{"x":0,"y":0,"z":0},"marker":{"type":44}}"#,
        )
        .unwrap();
        assert_eq!(
            validate_add_marker(&bad_3d).err().as_deref(),
            Some("marker.type must be an integer in 0..43")
        );
    }
}
