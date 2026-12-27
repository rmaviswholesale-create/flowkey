use std::sync::atomic::{AtomicU64, Ordering};

static BOUNDARY_COUNTER: AtomicU64 = AtomicU64::new(1);

/// RFC 7578-compliant `multipart/form-data` request body builder with CRLF framing.
#[derive(Debug, Clone)]
pub struct MultipartBuilder {
    boundary: String,
    body: Vec<u8>,
}

impl Default for MultipartBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl MultipartBuilder {
    /// Creates a new `MultipartBuilder` with a unique generated boundary.
    pub fn new() -> Self {
        let seq = BOUNDARY_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        Self::with_boundary(format!("----FlowKeyBoundary{pid:08x}{seq:08x}"))
    }

    /// Creates a `MultipartBuilder` with an explicit boundary string.
    pub fn with_boundary(boundary: impl Into<String>) -> Self {
        Self {
            boundary: boundary.into(),
            body: Vec::new(),
        }
    }

    /// Appends a UTF-8 text form field.
    pub fn add_text(&mut self, name: &str, value: &str) {
        let safe_name = sanitize_header_param(name);
        self.body.extend_from_slice(b"--");
        self.body.extend_from_slice(self.boundary.as_bytes());
        self.body.extend_from_slice(b"\r\n");
        self.body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{safe_name}\"\r\n\r\n").as_bytes(),
        );
        self.body.extend_from_slice(value.as_bytes());
        self.body.extend_from_slice(b"\r\n");
    }

    /// Appends a binary file form field.
    pub fn add_file(&mut self, name: &str, filename: &str, content_type: &str, bytes: &[u8]) {
        let safe_name = sanitize_header_param(name);
        let safe_filename = sanitize_header_param(filename);
        let safe_ct = content_type.replace(['\r', '\n'], "");

        self.body.extend_from_slice(b"--");
        self.body.extend_from_slice(self.boundary.as_bytes());
        self.body.extend_from_slice(b"\r\n");
        self.body.extend_from_slice(
            format!(
                "Content-Disposition: form-data; name=\"{safe_name}\"; filename=\"{safe_filename}\"\r\n"
            )
            .as_bytes(),
        );
        self.body
            .extend_from_slice(format!("Content-Type: {safe_ct}\r\n\r\n").as_bytes());
        self.body.extend_from_slice(bytes);
        self.body.extend_from_slice(b"\r\n");
    }

    /// Finalizes the multipart payload and returns `(content_type_header, body_bytes)`.
    pub fn finish(mut self) -> (String, Vec<u8>) {
        self.body.extend_from_slice(b"--");
        self.body.extend_from_slice(self.boundary.as_bytes());
        self.body.extend_from_slice(b"--\r\n");
        let content_type = format!("multipart/form-data; boundary={}", self.boundary);
        (content_type, self.body)
    }
}

fn sanitize_header_param(value: &str) -> String {
    value.replace(['"', '\r', '\n'], "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipart_builder_produces_rfc7578_crlf_framing() {
        let mut builder = MultipartBuilder::with_boundary("test-boundary-123");
        builder.add_text("model", "whisper-large-v3-turbo");
        builder.add_file("file", "audio.wav", "audio/wav", &[0x52, 0x49, 0x46, 0x46]);

        let (content_type, body) = builder.finish();
        assert_eq!(content_type, "multipart/form-data; boundary=test-boundary-123");

        let expected_prefix = concat!(
            "--test-boundary-123\r\n",
            "Content-Disposition: form-data; name=\"model\"\r\n\r\n",
            "whisper-large-v3-turbo\r\n",
            "--test-boundary-123\r\n",
            "Content-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\n",
            "Content-Type: audio/wav\r\n\r\n",
            "RIFF\r\n",
            "--test-boundary-123--\r\n"
        );
        assert_eq!(body, expected_prefix.as_bytes());
    }

    #[test]
    fn multipart_builder_generates_unique_boundaries_and_sanitizes_headers() {
        let mut a = MultipartBuilder::new();
        let mut b = MultipartBuilder::new();
        a.add_text("bad\"\r\nname", "val");
        b.add_file("file", "my\"\nwav.wav", "audio/wav", b"123");

        let (ct_a, body_a) = a.finish();
        let (ct_b, body_b) = b.finish();
        assert_ne!(ct_a, ct_b);

        let a_str = String::from_utf8_lossy(&body_a);
        assert!(a_str.contains("name=\"bad___name\""));
        let b_str = String::from_utf8_lossy(&body_b);
        assert!(b_str.contains("filename=\"my__wav.wav\""));
    }
}
