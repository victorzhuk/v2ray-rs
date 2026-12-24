use base64::Engine;

const V2RAYTUN_IMPORT_PREFIX: &str = "v2raytun://import/";

/// Strips a `v2raytun://import/` deep-link prefix and recovers the
/// underlying subscription URL, which the app encodes URL-then-base64.
pub(crate) fn decode_import_link(input: &str) -> String {
    let trimmed = input.trim();
    let Some(rest) = strip_prefix_ignore_ascii_case(trimmed, V2RAYTUN_IMPORT_PREFIX) else {
        return trimmed.to_string();
    };
    let decoded = percent_encoding::percent_decode_str(rest)
        .decode_utf8()
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    base64::engine::general_purpose::STANDARD
        .decode(&decoded)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&decoded))
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or(decoded)
}

fn strip_prefix_ignore_ascii_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    if input.len() < prefix.len() {
        return None;
    }
    let head = input.as_bytes().get(..prefix.len())?;
    if !head.eq_ignore_ascii_case(prefix.as_bytes()) {
        return None;
    }
    input.get(prefix.len()..)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;

    #[test]
    fn gpui_accepts_the_gtk_encoded_link() {
        let encoded = STANDARD.encode("https://example.com/sub");
        assert_eq!(
            decode_import_link(&format!("v2raytun://import/{encoded}")),
            "https://example.com/sub"
        );
        assert_eq!(
            decode_import_link("V2RAYTUN://IMPORT/https://example.com/sub"),
            "https://example.com/sub"
        );
        assert_eq!(decode_import_link("v2raytun://import/"), "");
    }
}
