//! Phase 2 Folder DLC Manifest Builder & Validator (`setup2.xml` + `content.xml`, `type = 1`).
//!
//! Generates strictly XML-escaped, SP-isolated folder DLC manifests under
//! `<data-mp>/dlc-packs/<dlc_name>/` supporting RAGE9 data-file types:
//! - `HANDLING_FILE`
//! - `PED_METADATA_FILE`
//! - `VEHICLE_LAYOUTS_FILE`
//! - `DLC_ITYP_REQUEST`
//! - `AUDIO_WAVEPACK`
//! - `.ttpf` resource pools (`RPF_FILE`)
//!
//! Security guarantees:
//! - `#![forbid(unsafe_code)]`.
//! - Every emitted XML attribute and text node passes through [`xml_escape`].
//! - Rejects `..` traversal, drive-letter/UNC paths, XML `<!DOCTYPE` / `<!ENTITY` (XXE)
//!   directives, `<script>` tags, forbidden shader/executable extensions, and symlinks/reparse
//!   points outside `<data-mp>/dlc-packs/`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::VfsError;
use crate::asset_validator::validate_asset_path;
use crate::cache::is_symlink_or_reparse_point;

/// Subdirectory under `<data-mp>` holding staged Phase 2 folder DLC packs.
pub const DLC_PACKS_SUBDIR: &str = "dlc-packs";

/// Maximum DLC pack identifier length.
pub const MAX_DLC_NAME_LEN: usize = 48;

static DLC_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Supported RAGE9 Phase 2 folder DLC data-file types (`content.xml`).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum DlcDataFileType {
    HandlingFile,
    PedMetadataFile,
    VehicleLayoutsFile,
    DlcItypRequest,
    AudioWavepack,
    TtpfPool,
}

impl DlcDataFileType {
    /// Canonical RAGE9 `<fileType>` tag value emitted into `content.xml`.
    pub const fn xml_file_type(self) -> &'static str {
        match self {
            Self::HandlingFile => "HANDLING_FILE",
            Self::PedMetadataFile => "PED_METADATA_FILE",
            Self::VehicleLayoutsFile => "VEHICLE_LAYOUTS_FILE",
            Self::DlcItypRequest => "DLC_ITYP_REQUEST",
            Self::AudioWavepack => "AUDIO_WAVEPACK",
            Self::TtpfPool => "RPF_FILE",
        }
    }

    /// Required file extension hint for validation (`None` for wavepack directory stems).
    pub const fn expected_extension(self) -> Option<&'static str> {
        match self {
            Self::HandlingFile | Self::PedMetadataFile | Self::VehicleLayoutsFile => Some("meta"),
            Self::DlcItypRequest => Some("ztyp"),
            Self::AudioWavepack => None,
            Self::TtpfPool => Some("ttpf"),
        }
    }
}

/// One data-file entry inside a Phase 2 folder DLC pack.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DlcDataFileEntry {
    pub file_type: DlcDataFileType,
    /// Relative path inside the DLC pack (e.g. `common/data/handling.meta` or `x64/vehicles.ttpf`).
    pub rel_path: String,
    pub overlay: bool,
    pub disabled: bool,
}

/// Complete specification of one Phase 2 folder DLC pack (`setup2.xml` + `content.xml`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DlcPackSpec {
    pub dlc_name: String,
    pub order: i32,
    pub entries: Vec<DlcDataFileEntry>,
}

/// Paths written by [`DlcPackSpec::stage_in_data_mp`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StagedDlcManifest {
    pub pack_dir: PathBuf,
    pub setup2_xml_path: PathBuf,
    pub content_xml_path: PathBuf,
    pub setup2_xml: String,
    pub content_xml: String,
}

/// Escapes all five XML 1.0 special characters (`&`, `<`, `>`, `"`, `'`).
pub fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Validates a DLC pack identifier (`[a-z0-9_]` 1..=48 chars).
pub fn validate_dlc_name(name: &str) -> Result<(), VfsError> {
    if name.is_empty()
        || name.len() > MAX_DLC_NAME_LEN
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(VfsError::UnsafePath(name.to_owned()));
    }
    Ok(())
}

/// Validates a relative path inside a Phase 2 folder DLC pack against traversal, drive letters,
/// control/XML meta-characters, and forbidden shader/executable extensions.
pub fn validate_dlc_rel_path(rel_path: &str, file_type: DlcDataFileType) -> Result<String, VfsError> {
    if rel_path.is_empty()
        || rel_path.len() > 200
        || !rel_path.is_ascii()
        || rel_path.starts_with('/')
        || rel_path.contains(['\\', ':', '\0', '<', '>', '"', '\'', '&'])
        || rel_path.contains("..")
        || rel_path.bytes().any(|b| b < 0x20)
    {
        return Err(VfsError::UnsafePath(rel_path.to_owned()));
    }
    // Check forbidden shader/executable extensions via `asset_validator`.
    validate_asset_path(rel_path).map_err(|_| VfsError::ForbiddenShaderAsset(rel_path.to_owned()))?;

    let norm = rel_path.to_ascii_lowercase();
    if let Some(req_ext) = file_type.expected_extension() {
        let actual_ext = norm.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
        if actual_ext != req_ext {
            return Err(VfsError::UnsupportedExtension(format!(
                "{rel_path} (expected .{req_ext} for {})",
                file_type.xml_file_type()
            )));
        }
    }
    Ok(norm)
}

impl DlcPackSpec {
    /// Returns the virtual RAGE9 device prefix (`dlc_<name>:/`).
    pub fn device_prefix(&self) -> String {
        format!("dlc_{}:/", self.dlc_name)
    }

    /// Validates all fields and entries in this DLC specification.
    pub fn validate(&self) -> Result<(), VfsError> {
        validate_dlc_name(&self.dlc_name)?;
        if self.entries.is_empty() {
            return Err(VfsError::UnsafePath("DLC manifest must contain >= 1 entry".into()));
        }
        for entry in &self.entries {
            let _ = validate_dlc_rel_path(&entry.rel_path, entry.file_type)?;
        }
        Ok(())
    }

    /// Renders a strictly XML-escaped RAGE9 `setup2.xml` (`SSetupData`, `type = 1`).
    pub fn render_setup2_xml(&self) -> Result<String, VfsError> {
        self.validate()?;
        let name_esc = xml_escape(&self.dlc_name);
        let dev_name = format!("dlc_{name_esc}");
        let order = self.order;
        Ok(format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<SSetupData>\n\
  <deviceName>{dev_name}</deviceName>\n\
  <datFile>content.xml</datFile>\n\
  <timeStamp>0</timeStamp>\n\
  <nameHash>{name_esc}</nameHash>\n\
  <contentChangeSets />\n\
  <contentChangeSetGroups>\n\
    <Item>\n\
      <NameHash>GROUP_STARTUP</NameHash>\n\
      <ContentChangeSets>\n\
        <Item>{name_esc}_AUTOGEN</Item>\n\
      </ContentChangeSets>\n\
    </Item>\n\
  </contentChangeSetGroups>\n\
  <startupScript />\n\
  <scriptCallstackSize value=\"0\" />\n\
  <type>1</type>\n\
  <order value=\"{order}\" />\n\
  <minorOrder value=\"0\" />\n\
  <isLevelPack value=\"false\" />\n\
  <dependencyPackHash />\n\
  <requiredVersion />\n\
  <subPackCount value=\"0\" />\n\
</SSetupData>\n"
        ))
    }

    /// Renders a strictly XML-escaped RAGE9 `content.xml` (`CDataFileMgr__ContentsOfDataFileXml`,
    /// `type = 1`) listing all validated data files and `.ttpf` pools.
    pub fn render_content_xml(&self) -> Result<String, VfsError> {
        self.validate()?;
        let name_esc = xml_escape(&self.dlc_name);
        let prefix = self.device_prefix();

        let mut data_items = String::new();
        let mut changeset_files = String::new();
        for entry in &self.entries {
            let norm = validate_dlc_rel_path(&entry.rel_path, entry.file_type)?;
            let full_vpath = xml_escape(&format!("{prefix}{norm}"));
            let ftype = entry.file_type.xml_file_type();
            let overlay = if entry.overlay { "true" } else { "false" };
            let disabled = if entry.disabled { "true" } else { "false" };
            data_items.push_str(&format!(
                "    <Item>\n\
      <filename>{full_vpath}</filename>\n\
      <fileType>{ftype}</fileType>\n\
      <overlay value=\"{overlay}\" />\n\
      <disabled value=\"{disabled}\" />\n\
      <persistent value=\"true\" />\n\
    </Item>\n"
            ));
            changeset_files.push_str(&format!("        <Item>{full_vpath}</Item>\n"));
        }

        Ok(format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<CDataFileMgr__ContentsOfDataFileXml>\n\
  <disabledFiles />\n\
  <includedXmlFiles />\n\
  <includedDataFiles />\n\
  <dataFiles>\n\
{data_items}\
  </dataFiles>\n\
  <contentChangeSets>\n\
    <Item>\n\
      <changeSetName>{name_esc}_AUTOGEN</changeSetName>\n\
      <mapChangeSetData />\n\
      <filesToInvalidate />\n\
      <filesToDisable />\n\
      <filesToEnable>\n\
{changeset_files}\
      </filesToEnable>\n\
      <txdToLoad />\n\
      <txdToUnload />\n\
      <residentResources />\n\
      <unregisterResources />\n\
      <requiresLoadingScreen value=\"false\" />\n\
    </Item>\n\
  </contentChangeSets>\n\
  <patchFiles />\n\
</CDataFileMgr__ContentsOfDataFileXml>\n"
        ))
    }

    /// Validates, renders, and atomically writes `setup2.xml` and `content.xml` strictly inside
    /// `<data_mp>/dlc-packs/<dlc_name>/`.
    pub fn stage_in_data_mp(&self, data_mp: &Path) -> Result<StagedDlcManifest, VfsError> {
        let setup2_xml = self.render_setup2_xml()?;
        let content_xml = self.render_content_xml()?;
        validate_manifest_xml(&setup2_xml, &content_xml)?;

        // Pre-create symlink/reparse point checks on `data_mp`, `dlc_root`, and `pack_dir`!
        if let Ok(meta) = fs::symlink_metadata(data_mp)
            && is_symlink_or_reparse_point(&meta)
        {
            return Err(VfsError::UnsafePath(data_mp.display().to_string()));
        }
        let dlc_root = data_mp.join(DLC_PACKS_SUBDIR);
        if let Ok(meta) = fs::symlink_metadata(&dlc_root)
            && is_symlink_or_reparse_point(&meta)
        {
            return Err(VfsError::UnsafePath(dlc_root.display().to_string()));
        }
        let raw_pack_dir = dlc_root.join(&self.dlc_name);
        if let Ok(meta) = fs::symlink_metadata(&raw_pack_dir)
            && is_symlink_or_reparse_point(&meta)
        {
            return Err(VfsError::UnsafePath(raw_pack_dir.display().to_string()));
        }

        fs::create_dir_all(&dlc_root)?;
        let canon_data_mp = fs::canonicalize(data_mp)?;
        let canon_dlc_root = fs::canonicalize(&dlc_root)?;
        if !canon_dlc_root.starts_with(&canon_data_mp) {
            return Err(VfsError::UnsafePath(dlc_root.display().to_string()));
        }
        if let Ok(meta) = fs::symlink_metadata(&dlc_root)
            && is_symlink_or_reparse_point(&meta)
        {
            return Err(VfsError::UnsafePath(dlc_root.display().to_string()));
        }

        let pack_dir = canon_dlc_root.join(&self.dlc_name);
        if let Ok(meta) = fs::symlink_metadata(&pack_dir)
            && is_symlink_or_reparse_point(&meta)
        {
            return Err(VfsError::UnsafePath(pack_dir.display().to_string()));
        }
        fs::create_dir_all(&pack_dir)?;
        let canon_pack = fs::canonicalize(&pack_dir)?;
        if !canon_pack.starts_with(&canon_dlc_root) {
            return Err(VfsError::UnsafePath(pack_dir.display().to_string()));
        }

        let setup2_path = write_xml_atomic(&canon_pack, "setup2.xml", &setup2_xml)?;
        let content_path = write_xml_atomic(&canon_pack, "content.xml", &content_xml)?;

        Ok(StagedDlcManifest {
            pack_dir: canon_pack,
            setup2_xml_path: setup2_path,
            content_xml_path: content_path,
            setup2_xml,
            content_xml,
        })
    }
}

fn write_xml_atomic(dir: &Path, filename: &str, xml: &str) -> Result<PathBuf, VfsError> {
    let dest = dir.join(filename);
    if let Ok(meta) = fs::symlink_metadata(&dest)
        && is_symlink_or_reparse_point(&meta)
    {
        return Err(VfsError::UnsafePath(dest.display().to_string()));
    }
    let seq = DLC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("{filename}.tmp.{}.{seq}", std::process::id()));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(xml.as_bytes())?;
            f.flush()
        })?;
    if let Err(err) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(VfsError::Io(err));
    }
    Ok(dest)
}

/// Scans forward from `start` inside an XML opening tag (past the tag name) to locate the
/// unquoted closing `>` byte index. Ignores `>` inside `"..."` or `'...'` attribute values so
/// `<filename a="x/>">../../evil.fxc</filename>` cannot be misparsed as self-closing.
fn find_xml_open_tag_end(
    bytes: &[u8],
    start: usize,
    tag_name_lower: &str,
) -> Result<usize, VfsError> {
    let mut i = start;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => return Ok(i),
                b'<' => {
                    return Err(VfsError::UnsafePath(format!(
                        "malformed nested '<' inside <{tag_name_lower}> opening tag"
                    )));
                }
                _ => {}
            },
        }
        i += 1;
    }
    Err(VfsError::UnsafePath(format!(
        "unclosed <{tag_name_lower}> opening tag"
    )))
}

/// Extracts all inner text bodies of XML elements matching `tag_name` (case-insensitive),
/// handling arbitrary whitespace or attributes inside the opening tag (e.g. `<FILENAME attr="1">`)
/// with quote-aware tag-end scanning. Returns `Err` if any matching opening tag is unclosed.
fn extract_xml_element_bodies_ci<'a>(
    xml: &'a str,
    tag_name_lower: &str,
) -> Result<Vec<&'a str>, VfsError> {
    let lower = xml.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let tag_bytes = tag_name_lower.as_bytes();
    let close_pat = format!("</{tag_name_lower}");
    let mut out = Vec::new();
    let mut pos = 0usize;

    while let Some(rel) = lower[pos..].find('<') {
        let start = pos + rel;
        let name_start = start + 1;
        if name_start + tag_bytes.len() <= bytes.len()
            && &bytes[name_start..name_start + tag_bytes.len()] == tag_bytes
        {
            let after_name = name_start + tag_bytes.len();
            let boundary_ok = after_name < bytes.len()
                && matches!(
                    bytes[after_name],
                    b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n'
                );
            if boundary_ok {
                let open_end = find_xml_open_tag_end(bytes, after_name, tag_name_lower)?;
                // Self-closing tag `<tag ... />` has empty body (guaranteed outside quotes).
                if lower[after_name..open_end].trim_end().ends_with('/') {
                    pos = open_end + 1;
                    continue;
                }
                let body_start = open_end + 1;
                // Locate matching `</tag_name ...>` case-insensitively.
                let mut search = body_start;
                let mut found_close = None;
                while let Some(c_rel) = lower[search..].find(&close_pat) {
                    let c_start = search + c_rel;
                    let c_after = c_start + close_pat.len();
                    if c_after < bytes.len()
                        && matches!(bytes[c_after], b'>' | b' ' | b'\t' | b'\r' | b'\n')
                    {
                        let Some(c_gt_rel) = lower[c_after..].find('>') else {
                            return Err(VfsError::UnsafePath(format!(
                                "unclosed </{tag_name_lower}> closing tag"
                            )));
                        };
                        found_close = Some((c_start, c_after + c_gt_rel + 1));
                        break;
                    }
                    search = c_after;
                }
                let Some((body_end, next_pos)) = found_close else {
                    return Err(VfsError::UnsafePath(format!(
                        "unclosed <{tag_name_lower}> element"
                    )));
                };
                out.push(&xml[body_start..body_end]);
                pos = next_pos;
                continue;
            }
        }
        pos = start + 1;
    }
    Ok(out)
}

fn validate_dlc_manifest_vpath(path_val: &str) -> Result<(), VfsError> {
    let trimmed = path_val.trim();
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || !trimmed.to_ascii_lowercase().starts_with("dlc_")
    {
        return Err(VfsError::UnsafePath(trimmed.to_owned()));
    }
    if let Some((_, rel)) = trimmed.split_once(":/") {
        validate_asset_path(rel)
            .map_err(|_| VfsError::ForbiddenShaderAsset(trimmed.to_owned()))?;
        Ok(())
    } else {
        Err(VfsError::UnsafePath(trimmed.to_owned()))
    }
}

/// Validates a pair of `setup2.xml` + `content.xml` manifests for structural integrity and
/// safety (rejecting ANY `<!` DTD/ENTITY/ELEMENT/ATTLIST/CDATA declaration, non-`<?xml `
/// processing instructions like `<?xml-stylesheet`, `<script`, traversal `..`, host drive letters,
/// and forbidden shader/executable paths across all file-bearing elements case-insensitively).
pub fn validate_manifest_xml(setup2_xml: &str, content_xml: &str) -> Result<(), VfsError> {
    for (label, xml) in [("setup2.xml", setup2_xml), ("content.xml", content_xml)] {
        let lower = xml.to_ascii_lowercase();
        // Reject EVERY `<!` declaration (DOCTYPE, ENTITY, ELEMENT, ATTLIST, NOTATION, CDATA).
        if lower.contains("<!") {
            return Err(VfsError::UnsafePath(format!(
                "{label} contains forbidden XML declaration"
            )));
        }
        // Reject any `<?` processing instruction other than a standard `<?xml ...?>` header.
        let mut pi_pos = 0usize;
        while let Some(rel) = lower[pi_pos..].find("<?") {
            let start = pi_pos + rel;
            let rest = &lower[start + 2..];
            let is_xml_decl = rest.starts_with("xml ")
                || rest.starts_with("xml\t")
                || rest.starts_with("xml\r")
                || rest.starts_with("xml\n")
                || rest.starts_with("xml?");
            if !is_xml_decl {
                return Err(VfsError::UnsafePath(format!(
                    "{label} contains forbidden XML processing instruction"
                )));
            }
            pi_pos = start + 2;
        }
        // Reject `<script` regardless of case, whitespace, or attributes.
        let mut sc_pos = 0usize;
        while let Some(rel) = lower[sc_pos..].find("<script") {
            let after = sc_pos + rel + "<script".len();
            if after >= lower.len()
                || matches!(
                    lower.as_bytes()[after],
                    b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n'
                )
            {
                return Err(VfsError::UnsafePath(format!(
                    "{label} contains forbidden <script> element"
                )));
            }
            sc_pos = after;
        }
    }

    if !setup2_xml.contains("<SSetupData>")
        || !setup2_xml.contains("</SSetupData>")
        || !setup2_xml.contains("<type>1</type>")
    {
        return Err(VfsError::UnsafePath(
            "setup2.xml missing required SSetupData type=1 structure".into(),
        ));
    }
    let dat_files = extract_xml_element_bodies_ci(setup2_xml, "datfile")?;
    if dat_files.is_empty() || dat_files.iter().any(|v| v.trim() != "content.xml") {
        return Err(VfsError::UnsafePath(
            "setup2.xml <datFile> must strictly reference content.xml".into(),
        ));
    }

    if !content_xml.contains("<CDataFileMgr__ContentsOfDataFileXml>")
        || !content_xml.contains("</CDataFileMgr__ContentsOfDataFileXml>")
    {
        return Err(VfsError::UnsafePath(
            "content.xml missing required CDataFileMgr__ContentsOfDataFileXml root".into(),
        ));
    }

    // Validate EVERY `<filename ...>...</filename>` case-insensitively.
    let filenames = extract_xml_element_bodies_ci(content_xml, "filename")?;
    if filenames.is_empty() {
        return Err(VfsError::UnsafePath(
            "content.xml contains zero <filename> entries".into(),
        ));
    }
    for path_val in filenames {
        validate_dlc_manifest_vpath(path_val)?;
    }

    // Validate EVERY file-bearing container section (`includedXmlFiles`, `includedDataFiles`, `patchFiles`).
    for section in ["includedxmlfiles", "includeddatafiles", "patchfiles"] {
        for body in extract_xml_element_bodies_ci(content_xml, section)? {
            let trimmed = body.trim();
            if trimmed.is_empty() {
                continue;
            }
            let items = extract_xml_element_bodies_ci(trimmed, "item")?;
            if items.is_empty() {
                validate_dlc_manifest_vpath(trimmed)?;
            } else {
                for item in items {
                    validate_dlc_manifest_vpath(item)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dlc_data_mp(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "am_folder_dlc_{label}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let data_mp = dir.join("data-mp");
        fs::create_dir_all(&data_mp).unwrap();
        data_mp
    }

    #[test]
    fn phase2_folder_dlc_renders_validates_and_stages_all_six_data_types() {
        let data_mp = temp_dlc_data_mp("all_types");
        let spec = DlcPackSpec {
            dlc_name: "am_custom_cars_01".to_owned(),
            order: 500,
            entries: vec![
                DlcDataFileEntry {
                    file_type: DlcDataFileType::HandlingFile,
                    rel_path: "common/data/handling.meta".to_owned(),
                    overlay: false,
                    disabled: false,
                },
                DlcDataFileEntry {
                    file_type: DlcDataFileType::PedMetadataFile,
                    rel_path: "common/data/peds.meta".to_owned(),
                    overlay: false,
                    disabled: false,
                },
                DlcDataFileEntry {
                    file_type: DlcDataFileType::VehicleLayoutsFile,
                    rel_path: "common/data/vehiclelayouts.meta".to_owned(),
                    overlay: false,
                    disabled: false,
                },
                DlcDataFileEntry {
                    file_type: DlcDataFileType::DlcItypRequest,
                    rel_path: "x64/props/custom_props.ztyp".to_owned(),
                    overlay: false,
                    disabled: false,
                },
                DlcDataFileEntry {
                    file_type: DlcDataFileType::AudioWavepack,
                    rel_path: "x64/audio/sfx/dlc_am_custom_cars_01".to_owned(),
                    overlay: false,
                    disabled: false,
                },
                DlcDataFileEntry {
                    file_type: DlcDataFileType::TtpfPool,
                    rel_path: "x64/vehicles.ttpf".to_owned(),
                    overlay: true,
                    disabled: false,
                },
            ],
        };

        let staged = spec.stage_in_data_mp(&data_mp).expect("stage folder DLC");
        assert!(staged.setup2_xml_path.exists());
        assert!(staged.content_xml_path.exists());
        assert!(staged.setup2_xml.contains("<type>1</type>"));
        assert!(staged.setup2_xml.contains("<deviceName>dlc_am_custom_cars_01</deviceName>"));
        for expected in [
            "<fileType>HANDLING_FILE</fileType>",
            "<fileType>PED_METADATA_FILE</fileType>",
            "<fileType>VEHICLE_LAYOUTS_FILE</fileType>",
            "<fileType>DLC_ITYP_REQUEST</fileType>",
            "<fileType>AUDIO_WAVEPACK</fileType>",
            "<fileType>RPF_FILE</fileType>",
            "dlc_am_custom_cars_01:/x64/vehicles.ttpf",
        ] {
            assert!(
                staged.content_xml.contains(expected),
                "content.xml missing {expected}"
            );
        }

        let _ = fs::remove_dir_all(data_mp.parent().unwrap());
    }

    #[test]
    fn folder_dlc_rejects_xml_injection_traversal_and_forbidden_assets() {
        assert_eq!(xml_escape("<a&\"'b>"), "&lt;a&amp;&quot;&apos;b&gt;");

        // Bad DLC name with XML / traversal chars.
        let bad_name = DlcPackSpec {
            dlc_name: "../evil<tag>".to_owned(),
            order: 1,
            entries: vec![DlcDataFileEntry {
                file_type: DlcDataFileType::HandlingFile,
                rel_path: "handling.meta".to_owned(),
                overlay: false,
                disabled: false,
            }],
        };
        assert!(matches!(
            bad_name.render_setup2_xml(),
            Err(VfsError::UnsafePath(_))
        ));

        // Path traversal & drive letter injection in entry.
        for bad_path in [
            "../sp_save.meta",
            "C:/Windows/handling.meta",
            "common/data/<evil>.meta",
            r"common\data\handling.meta",
        ] {
            assert!(matches!(
                validate_dlc_rel_path(bad_path, DlcDataFileType::HandlingFile),
                Err(VfsError::UnsafePath(_))
            ));
        }

        // Forbidden shader/executable extensions rejected.
        assert!(matches!(
            validate_dlc_rel_path("x64/evil.dll", DlcDataFileType::AudioWavepack),
            Err(VfsError::ForbiddenShaderAsset(_))
        ));
        assert!(matches!(
            validate_dlc_rel_path("x64/evil.hlsl", DlcDataFileType::AudioWavepack),
            Err(VfsError::ForbiddenShaderAsset(_))
        ));

        // XXE `<!ENTITY` directive rejected by manifest validator.
        let xxe = "<?xml version=\"1.0\"?><!DOCTYPE foo [<!ENTITY xxe SYSTEM \"file:///c:/windows/win.ini\">]><SSetupData><type>1</type><datFile>content.xml</datFile></SSetupData>";
        let ok_setup = "<SSetupData><type>1</type><datFile>content.xml</datFile></SSetupData>";
        let ok_content = "<CDataFileMgr__ContentsOfDataFileXml><filename>dlc_a:/a.meta</filename></CDataFileMgr__ContentsOfDataFileXml>";
        assert!(matches!(
            validate_manifest_xml(xxe, ok_content),
            Err(VfsError::UnsafePath(_))
        ));

        // Case/attribute/whitespace `<FILENAME>` bypasses MUST be rejected even with a valid `<filename>` present!
        for bypass_content in [
            "<CDataFileMgr__ContentsOfDataFileXml><filename>dlc_a:/ok.meta</filename><FILENAME>../evil.meta</FILENAME></CDataFileMgr__ContentsOfDataFileXml>",
            "<CDataFileMgr__ContentsOfDataFileXml><filename>dlc_a:/ok.meta</filename><filename attr=\"1\">dlc_a:/evil.dll</filename></CDataFileMgr__ContentsOfDataFileXml>",
            "<CDataFileMgr__ContentsOfDataFileXml><filename>dlc_a:/ok.meta</filename><filename >C:/evil.meta</filename></CDataFileMgr__ContentsOfDataFileXml>",
            "<CDataFileMgr__ContentsOfDataFileXml><filename>dlc_a:/ok.meta</filename><includedXmlFiles><Item>../escape.xml</Item></includedXmlFiles></CDataFileMgr__ContentsOfDataFileXml>",
            "<CDataFileMgr__ContentsOfDataFileXml><filename>dlc_a:/ok.meta</filename><includedDataFiles><Item>dlc_a:/evil.hlsl</Item></includedDataFiles></CDataFileMgr__ContentsOfDataFileXml>",
            "<CDataFileMgr__ContentsOfDataFileXml><filename>dlc_a:/ok.meta</filename><patchFiles><Item>C:/Windows/patch.meta</Item></patchFiles></CDataFileMgr__ContentsOfDataFileXml>",
            "<?xml-stylesheet type=\"text/xsl\" href=\"evil.xsl\"?><CDataFileMgr__ContentsOfDataFileXml><filename>dlc_a:/ok.meta</filename></CDataFileMgr__ContentsOfDataFileXml>",
            "<!ELEMENT foo ANY><CDataFileMgr__ContentsOfDataFileXml><filename>dlc_a:/ok.meta</filename></CDataFileMgr__ContentsOfDataFileXml>",
            "<!ATTLIST foo bar CDATA #IMPLIED><CDataFileMgr__ContentsOfDataFileXml><filename>dlc_a:/ok.meta</filename></CDataFileMgr__ContentsOfDataFileXml>",
            // R2-P1-3 regression: `>` / `/>` inside double- or single-quoted attributes must NOT
            // terminate the opening tag early or disguise the element as self-closing!
            "<CDataFileMgr__ContentsOfDataFileXml><filename>dlc_a:/ok.meta</filename><filename a=\"x/>\">../../evil.fxc</filename></CDataFileMgr__ContentsOfDataFileXml>",
            "<CDataFileMgr__ContentsOfDataFileXml><filename>dlc_a:/ok.meta</filename><filename a='x/>'>../../evil.fxc</filename></CDataFileMgr__ContentsOfDataFileXml>",
            "<CDataFileMgr__ContentsOfDataFileXml><filename>dlc_a:/ok.meta</filename><filename a=\"unclosed>../../evil.fxc</filename></CDataFileMgr__ContentsOfDataFileXml>",
        ] {
            assert!(
                validate_manifest_xml(ok_setup, bypass_content).is_err(),
                "must reject XML bypass: {bypass_content}"
            );
        }

        // Benign quoted `>` / `/>` inside attribute with a valid path still succeeds.
        let ok_quoted_attr = "<CDataFileMgr__ContentsOfDataFileXml><filename a=\"x/>\">dlc_a:/ok.meta</filename></CDataFileMgr__ContentsOfDataFileXml>";
        assert!(validate_manifest_xml(ok_setup, ok_quoted_attr).is_ok());
    }
}
