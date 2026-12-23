//! A pairing address as something a phone can take in: the QR code of
//! `renderTerminalQrCode` and the app link of `buildPairingAppLink`.

use qrcodegen::{QrCode, QrCodeEcc};

/// Light modules around the code, so that a camera finds it.
const MARGIN: i32 = 2;

/// `text` as a QR code of half blocks, two rows of modules to a line. `None`
/// for a text too long for one.
pub fn terminal(text: &str) -> Option<String> {
    let code = QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
    let across = -MARGIN..code.size() + MARGIN;
    let lines: Vec<String> = across
        .clone()
        .step_by(2)
        .map(|y| {
            across
                .clone()
                .map(
                    |x| match (code.get_module(x, y), code.get_module(x, y + 1)) {
                        (true, true) => '█',
                        (true, false) => '▀',
                        (false, true) => '▄',
                        (false, false) => ' ',
                    },
                )
                .collect()
        })
        .collect();
    Some(lines.join("\n"))
}

/// The link that opens the app on `pairing_url`.
pub fn app_link(pairing_url: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("pairingUrl", pairing_url)
        .finish();
    format!("t3code://pair?{query}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_codes_are_upstream_s() {
        let expected: serde_json::Value =
            serde_json::from_str(include_str!("../tests/upstream/expected.json")).unwrap();
        for case in expected["links"].as_array().unwrap() {
            let url = case["url"].as_str().unwrap();
            assert_eq!(Some(app_link(url).as_str()), case["link"].as_str());
        }
        for case in expected["codes"].as_array().unwrap() {
            let text = case["text"].as_str().unwrap();
            assert_eq!(terminal(text).as_deref(), case["code"].as_str(), "{text}");
        }
    }
}
