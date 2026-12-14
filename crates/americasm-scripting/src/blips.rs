//! How a script blip looks, and FiveM's blip ids mapped to this game's.
//!
//! FiveM scripts style a blip with GTA V numbers: a sprite id (`SetBlipSprite(blip, 50)` is a
//! garage) and a colour id (`SetBlipColour(blip, 3)` is blue). This game has neither table. Its
//! blips take a *style*, named by the hash of a `BLIP_STYLE_*` name, and the style decides the
//! icon. Colour and size are fields of the blip that a script's choice is written into.
//!
//! This module holds the pure parts: [`BlipLook`] (what a script set), [`style_for_fivem_sprite`]
//! (FiveM sprite id to a style hash), [`rgb_for_fivem_colour`] (FiveM colour id to RGB) and
//! [`BlipNameBuilder`] (the `BeginTextCommandSetBlipName` text). The style names come from the
//! game's own text, which shows style icons inline as `~BLIP_STYLE_GARAGE~`; the colours are
//! approximations of the GTA V colours each id names. Nothing here is copied from FiveM.

/// Longest blip name, in bytes (cut on a character boundary).
pub const BLIP_NAME_MAX_BYTES: usize = 64;

/// Largest radius `AddBlipForRadius` accepts, in metres.
pub const MAX_BLIP_RADIUS: f32 = 10_000.0;

/// Smallest and largest blip scale scripts can set.
pub const MIN_BLIP_SCALE: f32 = 0.05;
pub const MAX_BLIP_SCALE: f32 = 10.0;

/// What a script set on a blip beyond its place, name and style.
///
/// `None` (or `false`) means "as the game draws it": only what a script set is written into the
/// game's blip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlipLook {
    /// The colour id or `0xRRGGBB` value the script passed to `SetBlipColour`.
    pub colour: Option<u32>,
    /// The colour drawn, from [`colour_rgb`].
    pub rgb: Option<[u8; 3]>,
    /// `SetBlipAlpha`, 0 (unseen) to 255.
    pub alpha: Option<u8>,
    /// `SetBlipScale`, clamped to [`MIN_BLIP_SCALE`]..=[`MAX_BLIP_SCALE`].
    pub scale: Option<f32>,
    /// `SetBlipAsShortRange`.
    pub short_range: bool,
    /// `SetBlipDisplay` mode as passed (see [`display_hides`]).
    pub display: Option<u8>,
    /// `SetBlipCategory`, kept only.
    pub category: Option<u8>,
    /// `SetBlipRoute`, kept only: no GPS route call is known in this build yet.
    pub route: bool,
    /// `SetBlipRouteColour`, kept only.
    pub route_colour: Option<u32>,
    /// `AddBlipForEntity`: the server id of the player whose ped the blip follows.
    pub entity: Option<u16>,
    /// `AddBlipForEntity` on a vehicle: the network id of the vehicle the blip follows.
    pub vehicle: Option<u32>,
    /// `AddBlipForRadius`: the area's radius in metres.
    pub radius: Option<f32>,
}

impl BlipLook {
    /// Whether anything here has to be written into the game's blip each frame.
    pub fn dresses(&self) -> bool {
        self.rgb.is_some()
            || self.alpha.is_some()
            || self.scale.is_some()
            || self.short_range
            || self.display.is_some_and(display_hides)
    }

    /// The alpha to draw with: 0 when the display mode hides the blip, else the script's alpha.
    pub fn drawn_alpha(&self) -> Option<u8> {
        if self.display.is_some_and(display_hides) {
            Some(0)
        } else {
            self.alpha
        }
    }
}

/// Whether a `SetBlipDisplay` mode hides the blip. FiveM's 0 and 1 show it nowhere; the other
/// modes choose between the pause map and the minimap, which this build cannot tell apart yet,
/// so they all show it.
pub fn display_hides(mode: u8) -> bool {
    mode <= 1
}

/// Jenkins one-at-a-time hash of a name, lowercased, as the game hashes its names.
pub const fn joaat(name: &str) -> u32 {
    let bytes = name.as_bytes();
    let mut h: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        h = h.wrapping_add(bytes[i].to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// Highest number treated as a FiveM sprite id. Larger numbers are style hashes.
pub const FIVEM_SPRITE_ID_MAX: u32 = 0xffff;

/// FiveM sprite ids with a style of this game's that looks alike: (id, style name).
/// Sprite 1 (the plain blip) is the default style and is not listed.
pub const FIVEM_SPRITE_STYLES: &[(u32, &str)] = &[
    (8, "BLIP_STYLE_WAYPOINT"),
    (40, "BLIP_STYLE_SAFEHOUSE"),
    (50, "BLIP_STYLE_GARAGE"),
    (52, "BLIP_STYLE_STORE_CONVENIENCE"),
    (72, "BLIP_STYLE_STORE_MOD_CAR"),
    (73, "BLIP_STYLE_STORE_CLOTHES"),
    (75, "BLIP_STYLE_STORE_TATTOO"),
    (93, "BLIP_STYLE_STORE_BAR"),
    (108, "BLIP_STYLE_STORE_FINANCE_BANK"),
    (109, "BLIP_STYLE_ACTIVITY_GOLF"),
    (110, "BLIP_STYLE_STORE_GUN"),
    (225, "BLIP_STYLE_PERSONAL_VEHICLE"),
    (280, "BLIP_STYLE_FRIENDLY"),
    (315, "BLIP_STYLE_ACTIVITY_RACING_STREET"),
    (357, "BLIP_STYLE_GARAGE"),
    (361, "BLIP_STYLE_STORE_GAS_STATION"),
    (446, "BLIP_STYLE_STORE_PAYNSPRAY"),
];

/// The style a FiveM `SetBlipSprite` value asks for.
///
/// - `0` and `1` (FiveM's plain blip) give `0`, the default style.
/// - A listed FiveM id gives its style's hash ([`FIVEM_SPRITE_STYLES`]).
/// - Any other value passes through as it is: an unlisted FiveM id or a style hash. The game
///   looks the hash up and keeps the blip's style when it has no such style, so an unlisted
///   FiveM id changes nothing.
pub fn style_for_fivem_sprite(sprite: u32) -> u32 {
    if sprite <= 1 {
        return 0;
    }
    FIVEM_SPRITE_STYLES
        .iter()
        .find(|(id, _)| *id == sprite)
        .map_or(sprite, |(_, name)| joaat(name))
}

/// The FiveM sprite id for a style hash, where one is listed (`GetBlipSprite`).
pub fn fivem_sprite_for_style(style: u32) -> Option<u32> {
    if style == 0 {
        return Some(1);
    }
    FIVEM_SPRITE_STYLES
        .iter()
        .find(|(_, name)| joaat(name) == style)
        .map(|(id, _)| *id)
}

/// RGB for FiveM's blip colour ids 0..=85, by the colour each id names in GTA V.
const FIVEM_COLOURS: [[u8; 3]; 86] = [
    [255, 255, 255], // 0 white
    [224, 50, 50],   // 1 red
    [114, 204, 114], // 2 green
    [93, 182, 229],  // 3 blue
    [240, 240, 240], // 4 white
    [238, 198, 78],  // 5 yellow
    [194, 80, 80],   // 6 light red
    [156, 110, 175], // 7 violet
    [254, 122, 195], // 8 pink
    [241, 164, 98],  // 9 light orange
    [176, 128, 93],  // 10 light brown
    [141, 206, 167], // 11 light green
    [113, 169, 175], // 12 light blue
    [211, 209, 231], // 13 light purple
    [144, 127, 153], // 14 dark purple
    [106, 196, 191], // 15 cyan
    [214, 196, 153], // 16 light yellow
    [234, 142, 80],  // 17 orange
    [152, 203, 234], // 18 light blue
    [178, 98, 135],  // 19 dark pink
    [144, 142, 122], // 20 dark yellow
    [166, 117, 94],  // 21 dark orange
    [175, 168, 168], // 22 light grey
    [232, 142, 155], // 23 light pink
    [187, 214, 91],  // 24 lemon green
    [12, 123, 86],   // 25 forest green
    [123, 196, 255], // 26 electric blue
    [171, 60, 230],  // 27 bright purple
    [206, 169, 13],  // 28 dark yellow
    [71, 99, 173],   // 29 dark blue
    [42, 166, 185],  // 30 dark cyan
    [186, 157, 125], // 31 light brown
    [201, 225, 255], // 32 light blue
    [240, 240, 150], // 33 light yellow
    [237, 140, 161], // 34 light pink
    [249, 138, 138], // 35 light red
    [252, 239, 166], // 36 beige
    [240, 240, 240], // 37 white
    [45, 110, 185],  // 38 blue
    [154, 154, 154], // 39 light grey
    [76, 76, 76],    // 40 dark grey
    [242, 157, 157], // 41 pink red
    [108, 183, 214], // 42 blue
    [175, 237, 174], // 43 light green
    [255, 167, 95],  // 44 light orange
    [241, 241, 241], // 45 white
    [236, 240, 41],  // 46 gold
    [255, 154, 24],  // 47 orange
    [246, 68, 165],  // 48 brilliant rose
    [224, 58, 58],   // 49 red
    [138, 109, 227], // 50 medium purple
    [255, 139, 92],  // 51 salmon
    [65, 108, 65],   // 52 dark green
    [179, 221, 243], // 53 blizzard blue
    [58, 100, 121],  // 54 oracle blue
    [160, 160, 160], // 55 silver
    [132, 114, 50],  // 56 brown
    [101, 185, 231], // 57 blue
    [75, 65, 117],   // 58 east bay
    [225, 59, 59],   // 59 red
    [240, 164, 12],  // 60 yellow orange
    [204, 59, 157],  // 61 mulberry pink
    [220, 220, 220], // 62 alto grey
    [59, 119, 155],  // 63 jelly bean blue
    [213, 96, 21],   // 64 dark orange
    [148, 132, 155], // 65 mamba
    [240, 200, 80],  // 66 yellow orange
    [93, 182, 229],  // 67 blue
    [93, 182, 229],  // 68 blue
    [114, 204, 114], // 69 green
    [240, 200, 80],  // 70 yellow orange
    [240, 200, 80],  // 71 yellow orange
    [0, 0, 0],       // 72 black
    [240, 200, 80],  // 73 yellow orange
    [93, 182, 229],  // 74 blue
    [224, 50, 50],   // 75 red
    [120, 35, 35],   // 76 deep red
    [93, 182, 229],  // 77 blue
    [58, 100, 121],  // 78 oracle blue
    [224, 50, 50],   // 79 red
    [93, 182, 229],  // 80 blue
    [240, 160, 40],  // 81 orange
    [160, 215, 160], // 82 light green
    [160, 90, 200],  // 83 purple
    [93, 182, 229],  // 84 blue
    [0, 0, 0],       // 85 black
];

/// RGB for a FiveM blip colour id (0..=85), `None` for other ids.
pub fn rgb_for_fivem_colour(id: u32) -> Option<[u8; 3]> {
    FIVEM_COLOURS.get(usize::try_from(id).ok()?).copied()
}

/// The RGB a `SetBlipColour` value draws: a FiveM colour id (0..=85), or `0xRRGGBB` for values
/// above 255. Ids 86..=255 are unknown: `None`.
pub fn colour_rgb(value: u32) -> Option<[u8; 3]> {
    if value > 0xff {
        let [_, r, g, b] = (value & 0x00ff_ffff).to_be_bytes();
        return Some([r, g, b]);
    }
    rgb_for_fivem_colour(value)
}

/// A scale as kept: finite, clamped to [`MIN_BLIP_SCALE`]..=[`MAX_BLIP_SCALE`].
pub fn clamp_scale(scale: f64) -> Option<f32> {
    scale
        .is_finite()
        .then(|| (scale as f32).clamp(MIN_BLIP_SCALE, MAX_BLIP_SCALE))
}

/// A radius as kept: finite and above zero, at most [`MAX_BLIP_RADIUS`].
pub fn clamp_radius(radius: f64) -> Option<f32> {
    (radius.is_finite() && radius > 0.0).then(|| (radius as f32).min(MAX_BLIP_RADIUS))
}

/// A blip name as kept: control characters dropped, trimmed, cut to [`BLIP_NAME_MAX_BYTES`].
pub fn clean_blip_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len().min(BLIP_NAME_MAX_BYTES));
    for c in name.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > BLIP_NAME_MAX_BYTES {
            break;
        }
        out.push(c);
    }
    out.trim().to_owned()
}

/// The text of a `BeginTextCommandSetBlipName` / `AddTextComponent*` /
/// `EndTextCommandSetBlipName` sequence.
///
/// FiveM begins with a text entry, `"STRING"` for "the components are the text"; any other entry
/// is a label of GTA V's that this game does not have, so its name is kept as the text and the
/// components follow it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlipNameBuilder {
    text: String,
}

impl BlipNameBuilder {
    /// Starts a name from the text entry (`"STRING"` for none).
    pub fn begin(entry: &str) -> Self {
        let mut b = Self::default();
        let entry = entry.trim();
        if !entry.is_empty() && !entry.eq_ignore_ascii_case("STRING") {
            b.push(entry);
        }
        b
    }

    /// Adds a component, up to [`BLIP_NAME_MAX_BYTES`] in all.
    pub fn push(&mut self, part: &str) {
        for c in part.chars().filter(|c| !c.is_control()) {
            if self.text.len() + c.len_utf8() > BLIP_NAME_MAX_BYTES {
                return;
            }
            self.text.push(c);
        }
    }

    /// The name, cleaned ([`clean_blip_name`]).
    pub fn finish(&self) -> String {
        clean_blip_name(&self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joaat_matches_the_games_hashes() {
        // Hashes the client already relies on.
        assert_eq!(joaat("weapon_pistol"), 0x1b06_d571);
        assert_eq!(joaat("WEAPON_PISTOL"), joaat("weapon_pistol"));
    }

    #[test]
    fn fivem_sprites_map_to_styles_and_back() {
        assert_eq!(style_for_fivem_sprite(0), 0);
        assert_eq!(style_for_fivem_sprite(1), 0);
        assert_eq!(style_for_fivem_sprite(50), joaat("BLIP_STYLE_GARAGE"));
        assert_eq!(style_for_fivem_sprite(357), joaat("BLIP_STYLE_GARAGE"));
        assert_eq!(style_for_fivem_sprite(110), joaat("BLIP_STYLE_STORE_GUN"));
        // Unlisted ids and style hashes pass through.
        assert_eq!(style_for_fivem_sprite(60), 60);
        assert_eq!(style_for_fivem_sprite(0xb10e_6543), 0xb10e_6543);
        assert_eq!(fivem_sprite_for_style(0), Some(1));
        assert_eq!(
            fivem_sprite_for_style(joaat("BLIP_STYLE_STORE_GUN")),
            Some(110)
        );
        assert_eq!(fivem_sprite_for_style(0x1234_5678), None);
        // Every listed id is a FiveM id, listed once.
        for (i, (id, _)) in FIVEM_SPRITE_STYLES.iter().enumerate() {
            assert!(*id > 1 && *id <= FIVEM_SPRITE_ID_MAX);
            assert!(
                FIVEM_SPRITE_STYLES[..i]
                    .iter()
                    .all(|(other, _)| other != id)
            );
        }
    }

    #[test]
    fn colours_cover_fivem_ids_and_take_rgb() {
        assert_eq!(rgb_for_fivem_colour(0), Some([255, 255, 255]));
        assert_eq!(rgb_for_fivem_colour(1), Some([224, 50, 50]));
        assert!(rgb_for_fivem_colour(85).is_some());
        assert_eq!(rgb_for_fivem_colour(86), None);
        assert_eq!(colour_rgb(3), Some([93, 182, 229]));
        assert_eq!(colour_rgb(200), None);
        assert_eq!(colour_rgb(0x00ff_8800), Some([0xff, 0x88, 0x00]));
        assert_eq!(colour_rgb(0x1234_5678), Some([0x34, 0x56, 0x78]));
    }

    #[test]
    fn scale_radius_and_display_are_checked() {
        assert_eq!(clamp_scale(1.5), Some(1.5));
        assert_eq!(clamp_scale(0.0), Some(MIN_BLIP_SCALE));
        assert_eq!(clamp_scale(99.0), Some(MAX_BLIP_SCALE));
        assert_eq!(clamp_scale(f64::NAN), None);
        assert_eq!(clamp_radius(50.0), Some(50.0));
        assert_eq!(clamp_radius(1e9), Some(MAX_BLIP_RADIUS));
        assert_eq!(clamp_radius(0.0), None);
        assert_eq!(clamp_radius(f64::INFINITY), None);
        assert!(display_hides(0) && display_hides(1));
        assert!(!display_hides(2) && !display_hides(4) && !display_hides(8));
        let mut look = BlipLook::default();
        assert!(!look.dresses());
        look.display = Some(0);
        assert!(look.dresses());
        assert_eq!(look.drawn_alpha(), Some(0));
        look.display = Some(2);
        look.alpha = Some(90);
        assert_eq!(look.drawn_alpha(), Some(90));
    }

    #[test]
    fn names_are_built_from_the_text_command() {
        let mut b = BlipNameBuilder::begin("STRING");
        b.push("Gas ");
        b.push("Station\n");
        assert_eq!(b.finish(), "Gas Station");
        // A GTA V label this game lacks is kept as text.
        let mut b = BlipNameBuilder::begin("BLIP_GARAGE");
        b.push(" 2");
        assert_eq!(b.finish(), "BLIP_GARAGE 2");
        assert_eq!(BlipNameBuilder::begin("string").finish(), "");
        let mut b = BlipNameBuilder::begin("STRING");
        b.push(&"é".repeat(40));
        assert_eq!(b.finish().len(), BLIP_NAME_MAX_BYTES);
        assert_eq!(clean_blip_name("  a\u{7}b  "), "ab");
    }
}
