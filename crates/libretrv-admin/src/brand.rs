//! The fonts of the website and the admin page.

/// The font at `path`, a WOFF2.
pub fn font(path: &str) -> Option<&'static [u8]> {
    Some(match path {
        "/font/chakra-petch-700.woff2" => include_bytes!("../assets/chakra-petch-700.woff2"),
        "/font/barlow-400.woff2" => include_bytes!("../assets/barlow-400.woff2"),
        "/font/barlow-600.woff2" => include_bytes!("../assets/barlow-600.woff2"),
        _ => return None,
    })
}
