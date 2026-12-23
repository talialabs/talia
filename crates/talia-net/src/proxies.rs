//! Which proxy serves which address, as upstream's server decides it: Node's
//! `NODE_USE_ENV_PROXY` with undici's `EnvHttpProxyAgent`.
//! `tests/upstream/record.mjs` records Node's answers.
//!
//! One difference: an address of this machine never goes to a proxy. Node
//! sends it there unless `NO_PROXY` names it.

use std::net::IpAddr;
use std::sync::{Arc, Once};

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use hyper::header::{HeaderValue, PROXY_AUTHORIZATION};
use hyper::http::uri::Scheme;
use hyper::{Request, Uri};
use talia_prims::{Clock, SystemClock};
use url::{Host, Url};

/// How a proxy is spoken to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `http://` or `https://`: the address says which.
    Http,
    Socks,
}

/// A proxy. No `Debug`: it holds a password.
#[derive(Clone)]
pub(crate) struct Proxy {
    pub kind: Kind,
    /// Where it is, without its user name and password.
    pub address: Uri,
    /// The `Proxy-Authorization` of an HTTP proxy.
    pub authorization: Option<HeaderValue>,
    /// The user name and password of a SOCKS proxy.
    pub login: Option<(String, String)>,
}

/// The proxy a variable names; `Err` where upstream cannot use it, and does
/// not start.
type Named = Result<Proxy, ()>;

/// An entry of `NO_PROXY`.
#[derive(Clone)]
struct Except {
    host: String,
    /// 0 is every port.
    port: u64,
    /// It began with `*`: the hosts under this one, not the host itself.
    under_only: bool,
}

/// How to reach an address.
pub(crate) enum Way<'a> {
    Direct,
    Through(&'a Proxy),
    /// Its proxy cannot be used. The request fails: it does not go around.
    Barred,
}

/// The proxies of the environment. The default is none.
#[derive(Clone)]
pub struct Proxies {
    http: Option<Named>,
    https: Option<Named>,
    except: Vec<Except>,
    /// Times the connections through a proxy.
    clock: Arc<dyn Clock>,
}

impl Default for Proxies {
    fn default() -> Self {
        Self {
            http: None,
            https: None,
            except: Vec::new(),
            clock: Arc::new(SystemClock::new()),
        }
    }
}

/// Whether these `NODE_OPTIONS` switch the environment's proxy on.
#[must_use]
pub fn asked_by_option(options: &str) -> bool {
    options
        .split_whitespace()
        .any(|one| one == "--use-env-proxy")
}

impl Proxies {
    /// From the variables of the process, when Node would use them.
    #[must_use]
    pub fn from_variables(
        variable: impl Fn(&str) -> Option<String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let asked = variable("NODE_USE_ENV_PROXY").as_deref() == Some("1")
            || variable("NODE_OPTIONS").is_some_and(|options| asked_by_option(&options));
        if !asked {
            return Self {
                clock,
                ..Self::default()
            };
        }
        // As undici reads them: the lower-case name first, even when empty.
        let either = |name: &str| variable(name).or_else(|| variable(&name.to_ascii_uppercase()));
        let named = |name: &str| {
            let value = either(name).filter(|value| !value.is_empty())?;
            Some(read(&value))
        };
        let http = named("http_proxy");
        let https = named("https_proxy").or_else(|| http.clone());
        let except = exceptions(&either("no_proxy").unwrap_or_default());
        Self {
            http,
            https,
            except,
            clock,
        }
    }

    pub(crate) fn clock(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.clock)
    }

    /// The way to `destination`, an `http`, `https`, `ws` or `wss` address.
    pub(crate) fn way(&self, destination: &Uri) -> Way<'_> {
        let secure = matches!(destination.scheme_str(), Some("https" | "wss"));
        let proxy = if secure { &self.https } else { &self.http };
        let Some(proxy) = proxy else {
            return Way::Direct;
        };
        // The host as Node's `URL` writes it.
        let written = Url::parse(&destination.to_string()).ok();
        let Some((url, host)) = written.as_ref().and_then(|url| Some((url, url.host()?))) else {
            return Way::Barred;
        };
        if this_machine(&host) {
            return Way::Direct;
        }
        let host = match host {
            Host::Domain(name) => name.to_owned(),
            Host::Ipv4(address) => address.to_string(),
            Host::Ipv6(address) => address.to_string(),
        };
        let host = without_final_dot(&host);
        let port = url.port().unwrap_or(if secure { 443 } else { 80 });
        if self.excepted(host, u64::from(port)) {
            return Way::Direct;
        }
        match proxy {
            Ok(proxy) => Way::Through(proxy),
            Err(()) => {
                // Said at a request: the log is not there yet when the
                // variables are read. Without the value, which can hold a
                // password.
                static SAID: Once = Once::new();
                SAID.call_once(|| {
                    tracing::warn!(
                        "a proxy that HTTP_PROXY or HTTPS_PROXY names cannot be used: \
                         the requests it would serve fail"
                    );
                });
                Way::Barred
            }
        }
    }

    fn excepted(&self, host: &str, port: u64) -> bool {
        self.except.iter().any(|except| {
            if except.port != 0 && except.port != port {
                return false;
            }
            except.host == "*"
                || (!except.under_only && host == except.host)
                || host
                    .strip_suffix(except.host.as_str())
                    .is_some_and(|under| under.ends_with('.'))
        })
    }

    /// Whether a proxy itself answers this request: one without TLS, which an
    /// HTTP proxy forwards. Such a one is given the proxy's login here; a
    /// tunnel says it in its `CONNECT`.
    pub(crate) fn forward<B>(&self, request: &mut Request<B>) -> bool {
        if request.uri().scheme() != Some(&Scheme::HTTP) {
            return false;
        }
        let Way::Through(proxy) = self.way(request.uri()) else {
            return false;
        };
        if proxy.kind != Kind::Http {
            return false;
        }
        if let Some(authorization) = &proxy.authorization {
            let headers = request.headers_mut();
            headers.insert(PROXY_AUTHORIZATION, authorization.clone());
        }
        true
    }
}

fn this_machine(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(name) => {
            let name = without_final_dot(name);
            name == "localhost" || name.ends_with(".localhost")
        }
        Host::Ipv4(address) => loopback(IpAddr::V4(*address)),
        Host::Ipv6(address) => loopback(IpAddr::V6(*address)),
    }
}

fn loopback(address: IpAddr) -> bool {
    let address = address.to_canonical();
    address.is_loopback() || address.is_unspecified()
}

fn without_final_dot(name: &str) -> &str {
    match name.strip_suffix('.') {
        Some(rest) if !rest.is_empty() => rest,
        _ => name,
    }
}

/// A proxy as `new URL(value)` and undici take it.
fn read(value: &str) -> Named {
    let url = Url::parse(value).map_err(drop)?;
    let (scheme, port, kind) = match url.scheme() {
        "http" => ("http", url.port().unwrap_or(80), Kind::Http),
        "https" => ("https", url.port().unwrap_or(443), Kind::Http),
        "socks" | "socks5" => ("http", url.port().unwrap_or(1080), Kind::Socks),
        _ => return Err(()),
    };
    let bare = matches!(url.path(), "" | "/") && url.query().is_none() && url.fragment().is_none();
    if kind == Kind::Http && !bare {
        return Err(());
    }
    let host = url.host_str().filter(|host| !host.is_empty()).ok_or(())?;
    let address = format!("{scheme}://{host}:{port}/").parse().map_err(drop)?;
    let decoded = |text: &str| {
        let decoded = percent_encoding::percent_decode_str(text).decode_utf8();
        decoded.map(std::borrow::Cow::into_owned).map_err(drop)
    };
    let user = decoded(url.username())?;
    let password = decoded(url.password().unwrap_or_default())?;
    let mut proxy = Proxy {
        kind,
        address,
        authorization: None,
        login: None,
    };
    // An HTTP proxy is told of a user without a password, a SOCKS one is not;
    // neither of a password without a user.
    if !user.is_empty() {
        match kind {
            Kind::Http => {
                let both = BASE64_STANDARD.encode(format!("{user}:{password}"));
                let mut header = HeaderValue::from_str(&format!("Basic {both}")).map_err(drop)?;
                header.set_sensitive(true);
                proxy.authorization = Some(header);
            }
            Kind::Socks if !password.is_empty() => proxy.login = Some((user, password)),
            Kind::Socks => {}
        }
    }
    Ok(proxy)
}

/// `NO_PROXY`, as `EnvHttpProxyAgent` splits it.
fn exceptions(list: &str) -> Vec<Except> {
    let entries = list.split(|c: char| c == ',' || c.is_whitespace());
    entries
        .filter(|entry| !entry.is_empty())
        .map(except)
        .collect()
}

fn except(entry: &str) -> Except {
    let number = |text: &str| {
        let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        // Too large a port matches none.
        digits.then(|| text.parse::<u64>().unwrap_or(u64::MAX))
    };
    let unbracketed = |text: &str| {
        let inner = text.strip_prefix('[').and_then(|it| it.strip_suffix(']'));
        inner.filter(|it| !it.is_empty()).map(str::to_owned)
    };
    // `[::1]:443`, then `[::1]`, `name:443`, a name, or a bare IPv6 address.
    let bracketed_with_port = entry
        .rsplit_once(':')
        .and_then(|(host, port)| Some((unbracketed(host)?, number(port)?)));
    let (host, port) = bracketed_with_port.unwrap_or_else(|| {
        let plain = unbracketed(entry).unwrap_or_else(|| entry.to_owned());
        let split = (plain.matches(':').count() == 1)
            .then(|| plain.split_once(':'))
            .flatten()
            .filter(|(host, _)| !host.is_empty())
            .and_then(|(host, port)| Some((host.to_owned(), number(port)?)));
        split.unwrap_or((plain, 0))
    });
    let under_only = entry.starts_with('*');
    let host = host
        .strip_prefix("*.")
        .or_else(|| host.strip_prefix('.'))
        .unwrap_or(&host);
    Except {
        host: without_final_dot(host).to_lowercase(),
        port,
        under_only,
    }
}

#[cfg(test)]
mod tests;
