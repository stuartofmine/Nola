// SPDX-License-Identifier: AGPL-3.0-only
//! What kind of picture or video some bytes are.

/// PNG, JPEG, GIF or WebP: the pictures that every model and every client can read.
pub fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") { return Some("image/png"); }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) { return Some("image/jpeg"); }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") { return Some("image/gif"); }
    (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")).then_some("image/webp")
}

/// MP4, QuickTime or WebM. A sound file has the container of MP4 as well and is none of them.
pub fn video_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) { return Some("video/webm"); }
    if bytes.get(4..8) != Some(b"ftyp") { return None; }
    match bytes.get(8..12)? {
        b"M4A " | b"M4B " | b"M4P " => None,
        b"qt  " => Some("video/quicktime"),
        _ => Some("video/mp4"),
    }
}

/// The usual ending of a file of this type.
pub fn extension(mime: &str) -> Option<&'static str> {
    Some(match mime {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        _ => return None,
    })
}
