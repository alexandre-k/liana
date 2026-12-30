//! `open` for browsers, the part of it that Liana uses.

pub fn that_detached(url: impl AsRef<str>) -> std::io::Result<()> {
    liana_web_std::web::open_url(url.as_ref())
}
