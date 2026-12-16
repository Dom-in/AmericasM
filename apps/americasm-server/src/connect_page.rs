//! The page a browser gets at `http://<server>:<game port>/`: a card with the server's name,
//! description and player count, and a button that opens AmericasM through
//! `americasm://connect/<host>:<port>`. The page also opens that link by itself once, so the
//! browser asks right away.
//!
//! Everything on the card comes from the server's config and is HTML-escaped; the link's host
//! comes from the request's `Host` header and is accepted only as an IP address or hostname.

use std::net::{Ipv4Addr, Ipv6Addr};

use americasm_proto::ServerMetadata;

/// Path of the script that opens the link on load (a file, so the page needs no inline script).
pub const SCRIPT_PATH: &str = "/connect.js";

/// Opens the Connect link once the card has been drawn.
pub const SCRIPT: &str = r#"window.addEventListener("load", function () {
  var link = document.getElementById("connect");
  if (!link) return;
  setTimeout(function () { window.location.href = link.href; }, 400);
});
"#;

/// No inline or foreign scripts, no framing by other sites (a framed page could trigger the
/// connect prompt from there), and images only from the `https` URLs of the server's config.
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; img-src https: data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// `assets/americasm-icon.svg` as a data URL.
const ICON: &str = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 256 256'%3E%3Crect x='8' y='8' width='240' height='240' rx='48' fill='%23171A21' stroke='%232E3A4B' stroke-width='8'/%3E%3Cg transform='translate(20 20) scale(.845)'%3E%3Cpath d='M148 44 126 96 138 122Z' fill='%23436C12'/%3E%3Cpath d='M148 44 182 122H138L126 96Z' fill='%235B8E1C'/%3E%3Cpath d='M82 212 104 158 144 136 156 168Z' fill='%23DCE2E8'/%3E%3Cpath d='M82 212 104 158 112 174Z' fill='%23B5C0CC'/%3E%3Cpath d='M144 136 196 154 218 212H174L156 168ZM38 212 108 44H148L82 212Z' fill='%23FFF'/%3E%3C/g%3E%3C/svg%3E";

const STYLE: &str = "\
*{box-sizing:border-box;margin:0}\
body{min-height:100vh;display:flex;align-items:center;justify-content:center;padding:1.5rem;\
background:#171A21;color:#F2F5F8;font:400 1rem/1.5 Inter,'Segoe UI Variable Text','Segoe UI',system-ui,sans-serif}\
main{width:100%;max-width:30rem;background:#12161C;border:1px solid rgba(220,226,232,.09);\
border-radius:.875rem;overflow:hidden}\
.banner{display:block;width:100%;height:9rem;object-fit:cover}\
.body{padding:1.75rem}\
.head{display:flex;align-items:center;gap:1rem}\
.icon{width:3.5rem;height:3.5rem;border-radius:.7rem;object-fit:cover;flex:none}\
.head>div{min-width:0}\
h1{font-size:1.4rem;font-weight:600;line-height:1.25;letter-spacing:-.01em;overflow-wrap:anywhere}\
.players{margin-top:.2rem;color:#9AA5B1;font-variant-numeric:tabular-nums}\
.about{margin-top:1.25rem;color:#B5C0CC;overflow-wrap:anywhere}\
.connect{display:block;margin-top:1.5rem;padding:.8rem 1rem;border-radius:.55rem;background:#5B8E1C;\
color:#fff;font-weight:600;text-align:center;text-decoration:none}\
.connect:hover{background:#4E7B17}\
a:focus-visible{outline:2px solid #DCE2E8;outline-offset:2px}";

/// What the card shows.
#[derive(Clone, Debug, Default)]
pub struct ServerCard {
    pub name: String,
    pub players: usize,
    pub max_players: u16,
    /// UDP port the link connects to.
    pub game_port: u16,
    /// Sanitized showcase metadata (`https` URLs and plain text only).
    pub meta: ServerMetadata,
}

/// Renders the page, or `None` if `host_header` isn't a usable server address.
pub fn render(card: &ServerCard, host_header: &str) -> Option<String> {
    let address = format!("{}:{}", link_host(host_header)?, card.game_port);
    let name = escape_html(&card.name);
    let players = format!("{} / {} players", card.players, card.max_players);
    let about = card.meta.description.as_deref().map(escape_html);

    let mut out = String::with_capacity(6 * 1024);
    out.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    out.push_str(&format!(
        "<title>{name}</title>\n<meta property=\"og:title\" content=\"{name}\">\n\
         <meta property=\"og:description\" content=\"{players}\">\n\
         <link rel=\"icon\" href=\"{ICON}\">\n<style>{STYLE}</style>\n\
         <script src=\"{SCRIPT_PATH}\" defer></script>\n</head>\n<body>\n<main>\n"
    ));
    if let Some(banner) = card.meta.banner_url.as_deref() {
        out.push_str(&format!(
            "<img class=\"banner\" src=\"{}\" alt=\"\">\n",
            escape_html(banner)
        ));
    }
    let icon = card
        .meta
        .icon_url
        .as_deref()
        .map_or_else(|| ICON.to_owned(), escape_html);
    out.push_str(&format!(
        "<div class=\"body\">\n<div class=\"head\"><img class=\"icon\" src=\"{icon}\" alt=\"\">\
         <div><h1>{name}</h1><p class=\"players\">{players}</p></div></div>\n"
    ));
    if let Some(about) = about {
        out.push_str(&format!("<p class=\"about\">{about}</p>\n"));
    }
    out.push_str(&format!(
        "<a class=\"connect\" id=\"connect\" href=\"americasm://connect/{address}\">Connect</a>\n"
    ));
    out.push_str("</div>\n</main>\n</body>\n</html>\n");
    Some(out)
}

/// The host part of a `Host` header, as the launcher's link parser accepts it: an IPv4 address,
/// a bracketed IPv6 address or a hostname.
fn link_host(host_header: &str) -> Option<String> {
    let header = host_header.trim();
    if let Some(rest) = header.strip_prefix('[') {
        let (addr, after) = rest.split_once(']')?;
        if !(after.is_empty() || after.strip_prefix(':').is_some_and(is_port)) {
            return None;
        }
        return Some(format!("[{}]", addr.parse::<Ipv6Addr>().ok()?));
    }
    let host = match header.split_once(':') {
        Some((host, port)) if is_port(port) => host,
        Some(_) => return None,
        None => header,
    };
    if let Ok(addr) = host.parse::<Ipv4Addr>() {
        return Some(addr.to_string());
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    let valid = host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    valid.then(|| host.to_ascii_lowercase())
}

fn is_port(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u16>().is_ok()
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> ServerCard {
        ServerCard {
            name: "Harbor City".to_owned(),
            players: 3,
            max_players: 64,
            game_port: 30140,
            meta: ServerMetadata::default(),
        }
    }

    #[test]
    fn the_link_uses_the_address_the_visitor_typed_and_the_game_port() {
        for (header, expected) in [
            ("203.0.113.10:30140", "203.0.113.10:30140"),
            ("203.0.113.10:30142", "203.0.113.10:30140"),
            ("Play.Example.com", "play.example.com:30140"),
            ("play.example.com.:30140", "play.example.com:30140"),
            ("[2001:db8::1]:30140", "[2001:db8::1]:30140"),
            ("localhost:30140", "localhost:30140"),
        ] {
            let page = render(&card(), header).expect(header);
            assert!(
                page.contains(&format!("href=\"americasm://connect/{expected}\"")),
                "{header}"
            );
            assert!(page.contains("3 / 64 players"));
        }
    }

    #[test]
    fn a_host_that_is_not_an_address_gets_no_page() {
        for header in [
            "",
            "\"><script>alert(1)</script>",
            "evil.com/path",
            "user@evil.com",
            "evil.com:30140:1",
            "evil.com:99999",
            "evil.com:+80",
            "a..b",
            "-a.com",
            "[::1",
            "[not-v6]",
            "[::1]x",
            "a b",
        ] {
            assert!(render(&card(), header).is_none(), "{header:?}");
        }
    }

    #[test]
    fn config_text_is_escaped() {
        let mut card = card();
        card.name = "<script>alert('x')</script> & \"co\"".to_owned();
        card.meta.description = Some("<img src=x onerror=alert(1)>".to_owned());
        let page = render(&card, "127.0.0.1:30140").expect("page");
        assert!(!page.contains("<script>alert"));
        assert!(!page.contains("<img src=x"));
        assert!(
            page.contains("&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt; &amp; &quot;co&quot;")
        );
    }

    #[test]
    fn showcase_fields_appear_only_when_set() {
        let plain = render(&card(), "127.0.0.1").expect("page");
        assert!(!plain.contains("class=\"banner\""));
        let mut full = card();
        full.meta.banner_url = Some("https://example.com/banner.jpg".to_owned());
        let page = render(&full, "127.0.0.1").expect("page");
        assert!(page.contains("src=\"https://example.com/banner.jpg\""));
    }
}
