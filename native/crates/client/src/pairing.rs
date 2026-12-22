//! The link a server prints when it starts: `http://127.0.0.1:4773/pair#token=ABCDEFGH2345`.

use url::Url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pairing {
    /// Scheme, host and port, without a slash at the end.
    pub origin: String,
    /// Works once, and for five minutes.
    pub code: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PairingError {
    #[error("This is not a link. Paste the whole line after “Pairing URL:”.")]
    NotALink,
    #[error("There is no code in this link. Paste the whole line after “Pairing URL:”.")]
    NoCode,
}

impl Pairing {
    /// # Errors
    /// When the text is not a pairing link this client can use.
    pub fn parse(text: &str) -> Result<Self, PairingError> {
        let url = Url::parse(text.trim()).map_err(|_| PairingError::NotALink)?;
        match url.scheme() {
            "http" | "https" => {}
            _ => return Err(PairingError::NotALink),
        }
        // The secret is in the fragment, which no browser sends to a server; an older form has it in
        // the query.
        let code = [url.fragment(), url.query()]
            .into_iter()
            .flatten()
            .flat_map(|pairs| url::form_urlencoded::parse(pairs.as_bytes()))
            .find(|(name, value)| name == "token" && !value.is_empty())
            .map(|(_, value)| value.into_owned())
            .ok_or(PairingError::NoCode)?;
        Ok(Self {
            origin: url.origin().ascii_serialization(),
            code,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_printed_link_is_read() {
        let pairing = Pairing::parse(" http://127.0.0.1:4773/pair#token=ABCD2345WXYZ\n").unwrap();
        assert_eq!(pairing.origin, "http://127.0.0.1:4773");
        assert_eq!(pairing.code, "ABCD2345WXYZ");
        // As `tailscale serve` shows a machine.
        let pairing = Pairing::parse("https://box.tail1234.ts.net:8443/pair#token=A").unwrap();
        assert_eq!(pairing.origin, "https://box.tail1234.ts.net:8443");
        let pairing = Pairing::parse("https://box.tail1234.ts.net/pair#token=A").unwrap();
        assert_eq!(pairing.origin, "https://box.tail1234.ts.net");
    }

    #[test]
    fn other_text_is_refused_with_what_to_do() {
        let refused = |text| Pairing::parse(text).unwrap_err();
        assert_eq!(refused("ABCD2345WXYZ"), PairingError::NotALink);
        assert_eq!(refused("http://127.0.0.1:4773/"), PairingError::NoCode);
        assert_eq!(
            refused("ftp://a.example/pair#token=A"),
            PairingError::NotALink
        );
    }
}
