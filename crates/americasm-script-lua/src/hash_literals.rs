//! Compile-time hash literals: many existing mod scripts write `` `adder` `` for the joaat
//! hash of a name, the same value `GetHashKey("adder")` returns (signed 32-bit). Plain Lua has
//! no backtick token, so a script that uses one fails to load. [`rewrite_backtick_hashes`] turns
//! each literal outside strings and comments into its integer before the chunk is compiled.
//! Line numbers are kept.

use std::borrow::Cow;

/// joaat of `name` (lower-cased), as a signed 32-bit value like `GetHashKey`.
fn joaat_i32(name: &str) -> i32 {
    let mut hash: u32 = 0;
    for b in name.bytes() {
        hash = hash.wrapping_add(u32::from(b.to_ascii_lowercase()));
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash = hash.wrapping_add(hash << 15);
    hash as i32
}

/// The level of a long bracket (`[[`, `[==[`) starting at `i`, if one starts there.
fn long_bracket_level(b: &[u8], i: usize) -> Option<usize> {
    if b.get(i) != Some(&b'[') {
        return None;
    }
    let mut j = i + 1;
    while b.get(j) == Some(&b'=') {
        j += 1;
    }
    (b.get(j) == Some(&b'[')).then_some(j - i - 1)
}

/// Index just past the long bracket of `level` that opened before `from`, or the end.
fn skip_long_bracket(b: &[u8], from: usize, level: usize) -> usize {
    let mut i = from;
    while i < b.len() {
        if b[i] == b']' {
            let mut j = i + 1;
            while j < b.len() && b[j] == b'=' {
                j += 1;
            }
            if j - i - 1 == level && b.get(j) == Some(&b']') {
                return j + 1;
            }
        }
        i += 1;
    }
    b.len()
}

/// Rewrites every `` `name` `` outside strings and comments into its hash. A negative hash is
/// written in parentheses so `x-`name`` stays an expression. Unclosed backticks (or ones that
/// span a line) are left alone, so Lua still reports them.
pub fn rewrite_backtick_hashes(src: &str) -> Cow<'_, str> {
    if !src.contains('`') {
        return Cow::Borrowed(src);
    }
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut copied = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'-' if b.get(i + 1) == Some(&b'-') => {
                i = match long_bracket_level(b, i + 2) {
                    Some(level) => skip_long_bracket(b, i + 4 + level, level),
                    None => b[i..]
                        .iter()
                        .position(|&c| c == b'\n' || c == b'\r')
                        .map_or(b.len(), |n| i + n),
                };
            }
            b'[' => match long_bracket_level(b, i) {
                Some(level) => i = skip_long_bracket(b, i + 2 + level, level),
                None => i += 1,
            },
            b'"' | b'\'' => {
                i = crate::sandbox::skip_lua_short_string(b, i);
            }
            b'`' => {
                let close = b[i + 1..]
                    .iter()
                    .position(|&c| c == b'`' || c == b'\n' || c == b'\r')
                    .map(|n| i + 1 + n);
                match close {
                    Some(end) if b[end] == b'`' => {
                        let hash = joaat_i32(&src[i + 1..end]);
                        out.push_str(&src[copied..i]);
                        if hash < 0 {
                            out.push_str(&format!("({hash})"));
                        } else {
                            out.push_str(&hash.to_string());
                        }
                        i = end + 1;
                        copied = i;
                    }
                    _ => i += 1,
                }
            }
            _ => i += 1,
        }
    }
    if copied == 0 {
        return Cow::Borrowed(src);
    }
    out.push_str(&src[copied.min(src.len())..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::rewrite_backtick_hashes as rw;

    #[test]
    fn a_literal_becomes_the_get_hash_key_value() {
        // GetHashKey("adder") = 0xB779A091, signed.
        assert_eq!(rw("local h = `adder`"), "local h = (-1216765807)");
        assert_eq!(rw("local h = `ADDER`"), "local h = (-1216765807)");
        // A positive hash: mp_m_freemode_01 = 0x705E61F2.
        assert_eq!(rw("m = `mp_m_freemode_01`"), "m = 1885233650");
        assert_eq!(
            rw("if x == `adder` or y == `adder` then"),
            "if x == (-1216765807) or y == (-1216765807) then"
        );
    }

    #[test]
    fn strings_and_comments_are_left_alone() {
        for src in [
            "print('`adder`')",
            "print(\"a `b` c\")",
            "print(\"esc \\\" `adder`\")",
            "-- `adder`",
            "--[[ `adder`\n `adder` ]]",
            "--[==[ ]] `adder` ]==]",
            "s = [[ `adder` ]]",
            "s = [=[ ]] `adder` ]=]",
        ] {
            assert_eq!(rw(src), src, "{src}");
        }
        assert_eq!(
            rw("print('`a`') h = `adder` -- `b`"),
            "print('`a`') h = (-1216765807) -- `b`"
        );
    }

    #[test]
    fn line_numbers_are_kept_and_broken_literals_stay_for_lua_to_report() {
        let src = "a = 1\n--[[\n]]\nb = `adder`\nc = `unclosed\nd = 2";
        let out = rw(src);
        assert_eq!(out.lines().count(), src.lines().count());
        assert!(out.contains("b = (-1216765807)"));
        assert!(out.contains("c = `unclosed"));
        assert!(matches!(rw("no ticks here"), std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn z_and_crlf_multiline_short_strings_do_not_rewrite_backticks() {
        for src in [
            "local s = \"a\\z\n`adder`\"",
            "local s = \"a\\z\r\n  `adder`\"",
            "local s = \"a\\\r\n`adder`\"",
            "local s = 'a\\\n\r`adder`'",
            "local s = \"a\\\n`adder`\"",
        ] {
            assert_eq!(rw(src), src, "{src:?}");
        }
        // Code immediately after a `\z` / CRLF short string IS rewritten.
        assert_eq!(
            rw("local s = \"a\\z\n`adder`\"; local h = `adder`"),
            "local s = \"a\\z\n`adder`\"; local h = (-1216765807)"
        );
        assert_eq!(
            rw("local s = \"a\\\r\n`adder`\"; local h = `adder`"),
            "local s = \"a\\\r\n`adder`\"; local h = (-1216765807)"
        );
        // CR-only single-line comment ends at `\r`.
        assert_eq!(
            rw("-- `adder`\rlocal h = `adder`"),
            "-- `adder`\rlocal h = (-1216765807)"
        );
    }
}
