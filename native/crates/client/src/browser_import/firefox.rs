//! `FirefoxCookies.ts`: Firefox and Zen. Nothing in there is enciphered.

use std::path::Path;

use super::database::{self, Failed};
use super::{Cookie, SameSite};

/// Without a value the site did not say; versions 10 to 14 wrote Lax for that, and what it said
/// beside it.
fn same_site(value: Option<f64>, raw: Option<f64>) -> SameSite {
    match (value, raw) {
        (Some(1.0), Some(0.0)) => SameSite::Unspecified,
        (Some(0.0), _) => SameSite::None,
        (Some(1.0), _) => SameSite::Lax,
        (Some(2.0), _) => SameSite::Strict,
        _ => SameSite::Unspecified,
    }
}

pub(super) fn read(file: &Path) -> Result<Vec<Cookie>, Failed> {
    let database = database::open(file)?;
    let version: i64 = database.query_row("pragma user_version", [], |row| row.get(0))?;
    let raw = if (10..=14).contains(&version) {
        "rawSameSite"
    } else {
        "null as rawSameSite"
    };
    // Those of containers and private windows are other sessions of the same sites.
    let query = format!(
        "select host, name, value, path, expiry, isSecure, isHttpOnly, sameSite, {raw} \
         from moz_cookies where originAttributes = ''"
    );
    database::rows(&database, &query, |row| {
        let (host, is_for_domain) = Cookie::at(&database::text(row, "host")?);
        let expiry = database::number(row, "expiry")?;
        Ok(Cookie {
            host,
            is_for_domain,
            name: database::text(row, "name")?,
            value: database::text(row, "value")?,
            path: database::text(row, "path")?,
            secure: database::number(row, "isSecure")? == 1.0,
            http_only: database::number(row, "isHttpOnly")? == 1.0,
            // In milliseconds since version 16.
            expires: (expiry > 0.0).then(|| {
                if version >= 16 {
                    (expiry / 1000.0).floor()
                } else {
                    expiry
                }
            }),
            same_site: same_site(
                database::number_or_null(row, "sameSite")?,
                database::number_or_null(row, "rawSameSite")?,
            ),
        })
    })
}
