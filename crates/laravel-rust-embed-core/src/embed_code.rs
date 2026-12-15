//! Embeddable HTML markup with dimensions and computed aspect ratio.
//!
//! PHP equivalent: `Embed\EmbedCode`.

use serde::{Deserialize, Serialize};

/// Embeddable HTML snippet (typically an `<iframe>`, `<video>`, `<audio>`, `<img>`, or `<script>`)
/// with optional pixel dimensions and aspect ratio percentage.
///
/// **Security note:** `html` comes from untrusted remote pages or oEmbed responses. Applications
/// rendering it into a web page must sanitize or sandbox it according to their security policy.
///
/// PHP equivalent: `Embed\EmbedCode`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct EmbedCode {
    /// Raw HTML embed snippet.
    pub html: String,
    /// Optional width in pixels.
    pub width: Option<i64>,
    /// Optional height in pixels.
    pub height: Option<i64>,
    /// Aspect ratio percentage `round((height / width) * 100, 3)` when both dimensions are non-zero.
    pub ratio: Option<f64>,
}

impl EmbedCode {
    /// Creates a new [`EmbedCode`] and computes [`Self::ratio`] when `width` and `height` are both
    /// present and non-zero.
    ///
    /// PHP equivalent: `new Embed\EmbedCode($html, $width, $height)`.
    #[must_use]
    pub fn new(html: impl Into<String>, width: Option<i64>, height: Option<i64>) -> Self {
        let ratio = match (width, height) {
            (Some(w), Some(h)) if w != 0 && h != 0 => {
                let raw = (h as f64 / w as f64) * 100.0;
                Some((raw * 1000.0).round() / 1000.0)
            }
            _ => None,
        };
        Self {
            html: html.into(),
            width,
            height,
            ratio,
        }
    }
}

impl std::fmt::Display for EmbedCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.html)
    }
}
