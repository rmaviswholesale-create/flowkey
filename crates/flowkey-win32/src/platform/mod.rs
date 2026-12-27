pub mod audio;
pub mod inject;
pub mod job;
pub mod kb_hook;
pub mod secrets;
pub mod uia;
pub mod window_info;

pub(crate) fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
