//! The link a server prints when it starts: `http://127.0.0.1:4773/pair#token=ABCDEFGH2345`, or
//! the one that opens the hosted web app and names the server in `host`
//! (`https://app.example/pair?host=https%3A%2F%2Fbox.example#token=CODE`). Read as upstream's
//! `resolveRemotePairingTarget` (`packages/shared/src/remote.ts`) reads them.

use url::Url;

#[derive(Clone, PartialEq, Eq)]
pub struct Pairing {
    /// Scheme, host and port, without a slash at the end.
    pub origin: String,
    /// Works once, and for five minutes.
    pub code: String,
}

/// Never shows the code.
impl std::fmt::Debug for Pairing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pairing")
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PairingError {
    #[error("This is not a link. Paste the whole line after “Pairing URL:”.")]
    NotALink,
    #[error("There is no code in this link. Paste the whole line after “Pairing URL:”.")]
    NoCode,
    #[error("The server this link names is not an address.")]
    BadHost,
}

impl Pairing {
    /// # Errors
    /// When the text is not a pairing link this client can use.
    pub fn parse(text: &str) -> Result<Self, PairingError> {
        let url = Url::parse(text.trim()).map_err(|_| PairingError::NotALink)?;
        if !is_server(&url) {
            return Err(PairingError::NotALink);
        }
        // The secret is in the fragment, which no browser sends to a server; an older form has it in
        // the query.
        let code = parameter(url.fragment(), "token")
            .or_else(|| parameter(url.query(), "token"))
            .ok_or(PairingError::NoCode)?;
        // The hosted web app's link goes to that app; the server is the one it names.
        let server = match parameter(url.query(), "host") {
            Some(host) => named(&host)?,
            None => url,
        };
        let origin = server.origin().ascii_serialization();
        // The socket's schemes stand for the same server.
        let origin = match origin.split_once("://") {
            Some(("ws", rest)) => format!("http://{rest}"),
            Some(("wss", rest)) => format!("https://{rest}"),
            _ => origin,
        };
        Ok(Self { origin, code })
    }
}

fn is_server(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https" | "ws" | "wss") && url.host_str().is_some()
}

/// The first value of that name which is not blank.
fn parameter(pairs: Option<&str>, name: &str) -> Option<String> {
    url::form_urlencoded::parse(pairs.unwrap_or_default().as_bytes())
        .filter(|(found, _)| found == name)
        .map(|(_, value)| value.trim().to_owned())
        .find(|value| !value.is_empty())
}

/// The `host` of a hosted link. Without a scheme it is meant as `https`.
fn named(host: &str) -> Result<Url, PairingError> {
    let host = host.trim_start_matches('/');
    let text = if host.contains("://") {
        host.to_owned()
    } else {
        format!("https://{host}")
    };
    let url = Url::parse(&text).map_err(|_| PairingError::BadHost)?;
    is_server(&url).then_some(url).ok_or(PairingError::BadHost)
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
    fn a_hosted_link_goes_to_the_server_it_names() {
        let origin = |link: &str| Pairing::parse(link).unwrap().origin;
        let hosted = |host: &str| format!("https://app.t3.codes/pair?host={host}#token=CODE");
        assert_eq!(
            origin(&hosted("https%3A%2F%2Fbox.tail1234.ts.net%3A8443")),
            "https://box.tail1234.ts.net:8443"
        );
        assert_eq!(origin(&hosted("box.example")), "https://box.example");
        assert_eq!(
            origin(&hosted("box.example%3A4773")),
            "https://box.example:4773"
        );
        assert_eq!(
            origin(&hosted("ws%3A%2F%2F127.0.0.1%3A4773%2F")),
            "http://127.0.0.1:4773"
        );
        assert_eq!(
            origin(&hosted("wss%3A%2F%2Fbox.example")),
            "https://box.example"
        );
        // The label beside it changes nothing.
        let link = "https://app.t3.codes/pair?host=box.example&label=Box#token=CODE";
        assert_eq!(origin(link), "https://box.example");
        assert_eq!(Pairing::parse(link).unwrap().code, "CODE");
        assert_eq!(
            Pairing::parse(&hosted("ftp%3A%2F%2Fbox.example")),
            Err(PairingError::BadHost)
        );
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
