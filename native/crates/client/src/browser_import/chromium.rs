//! `ChromiumCookies.ts`: Chrome and the browsers made of it.

use std::path::Path;

use aes::Aes128;
use cbc::Decryptor;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockDecryptMut as _, KeyIvInit as _};
use sha2::{Digest as _, Sha256};
use talia_prims::js;

use super::database::{self, Failed};
use super::keys::{Key, Keys};
use super::{Cookie, Jar, Platform, Reason, SameSite, bare};

/// OSCrypt has one for all: 16 spaces.
const IV: [u8; 16] = [b' '; 16];
/// Chromium counts from 1601.
const EPOCH: f64 = 11_644_473_600.0;

fn same_site(column: f64) -> SameSite {
    if column == 0.0 {
        SameSite::None
    } else if column == 1.0 {
        SameSite::Lax
    } else if column == 2.0 {
        SameSite::Strict
    } else {
        SameSite::Unspecified
    }
}

/// From version 24 a value begins with a digest of its site, so that it is good for no other one.
fn unbound(value: &[u8], host: &str, version: f64) -> Option<String> {
    let value = if version < 24.0 {
        value
    } else {
        value.strip_prefix(Sha256::digest(host).as_slice())?
    };
    Some(String::from_utf8_lossy(value).into_owned())
}

/// `decryptChromiumValue`; none when it cannot be read.
pub(super) fn deciphered(value: &[u8], keys: &Keys, host: &str, version: f64) -> Option<String> {
    if value.is_empty() {
        return Some(String::new());
    }
    let with = |key: &Key, value: &[u8]| {
        let cipher = Decryptor::<Aes128>::new(key.bytes().into(), &IV.into());
        let plain = cipher.decrypt_padded_vec_mut::<Pkcs7>(value).ok()?;
        unbound(&plain, host, version)
    };
    let (key, value) = if let Some(value) = value.strip_prefix(b"v10") {
        (Some(&keys.v10), value)
    } else if let Some(value) = value.strip_prefix(b"v11") {
        (keys.v11.as_ref().and_then(|key| key.as_ref().ok()), value)
    } else {
        return unbound(value, host, version);
    };
    // Some programs on Linux encipher with an empty password (crbug.com/1195256).
    with(key?, value).or_else(|| with(keys.empty.as_ref()?, value))
}

struct Found {
    host: String,
    name: String,
    plain: String,
    enciphered: Vec<u8>,
    path: String,
    expires: f64,
    secure: bool,
    http_only: bool,
    same_site: SameSite,
    /// The site it is for inside of alone; empty for a cookie that is not kept apart so.
    partition: String,
}

/// JavaScript's `Number` of a text, as far as a version can be written.
fn whole(text: &str) -> Option<f64> {
    let number: f64 = js::trim(text).parse().ok()?;
    (number >= 0.0 && number.is_finite() && number.fract() == 0.0).then_some(number)
}

fn found(file: &Path) -> Result<(Vec<Found>, f64), Failed> {
    let database = database::open(file)?;
    if !database::has_table(&database, "cookies")? {
        return Ok((Vec::new(), 0.0));
    }
    let versions = database::rows(
        &database,
        "select value from meta where key = 'version' limit 1",
        |row| {
            let number = database::number(row, "value").ok();
            let number = number.filter(|number| *number >= 0.0 && number.fract() == 0.0);
            let read = number.or_else(|| whole(&database::text(row, "value").ok()?));
            read.ok_or(Failed)
        },
    )?;
    let version = *versions.first().ok_or(Failed)?;
    let partition = if version >= 15.0 {
        "top_frame_site_key"
    } else {
        "'' as top_frame_site_key"
    };
    // The whole number is more than JavaScript can count, so SQLite makes seconds of it.
    let query = format!(
        "select host_key, name, value, encrypted_value, path, \
         expires_utc / 1000000 as expires_seconds, is_secure, is_httponly, samesite, {partition} \
         from cookies"
    );
    let found = database::rows(&database, &query, |row| {
        Ok(Found {
            host: database::text(row, "host_key")?,
            name: database::text(row, "name")?,
            plain: database::text(row, "value")?,
            enciphered: database::bytes(row, "encrypted_value")?,
            path: database::text(row, "path")?,
            expires: database::number(row, "expires_seconds")?,
            secure: database::number(row, "is_secure")? == 1.0,
            http_only: database::number(row, "is_httponly")? == 1.0,
            same_site: same_site(database::number(row, "samesite")?),
            partition: database::text(row, "top_frame_site_key")?,
        })
    })?;
    Ok((found, version))
}

/// `readChromiumCookieDatabase`.
pub(super) fn read(file: &Path, keys: &Keys) -> Result<Jar, Reason> {
    let (found, version) = found(file)?;
    let mut jar = Jar::default();
    let mut waits_for_keyring = false;
    for one in found {
        let host = bare(&one.host);
        let is_apart = !one.partition.is_empty();
        waits_for_keyring |= !is_apart && one.enciphered.starts_with(b"v11");
        let value = if is_apart {
            None
        } else if one.enciphered.is_empty() {
            Some(one.plain)
        } else {
            deciphered(&one.enciphered, keys, &one.host, version)
        };
        let Some(value) = value else {
            jar.unreadable += 1;
            if !jar.unreadable_hosts.iter().any(|known| known == host) {
                jar.unreadable_hosts.push(host.to_owned());
            }
            continue;
        };
        let (host, is_for_domain) = Cookie::at(&one.host);
        jar.cookies.push(Cookie {
            host,
            is_for_domain,
            name: one.name,
            value,
            path: one.path,
            secure: one.secure,
            http_only: one.http_only,
            expires: (one.expires > 0.0).then_some(one.expires - EPOCH),
            same_site: one.same_site,
        });
    }
    match &keys.v11 {
        // Nothing could be read, and here is why.
        Some(Err(reason)) if jar.cookies.is_empty() && waits_for_keyring => Err(*reason),
        _ => Ok(jar),
    }
}

/// Asks the system for the browser's password.
pub(super) fn keys(
    platform: Platform,
    secrets: &dyn super::Secrets,
    keychain: (&str, &str),
    keyring: Option<&str>,
) -> Result<Keys, Reason> {
    match platform {
        Platform::Mac => Ok(Keys::of_mac(&secrets.keychain(keychain.0, keychain.1)?)),
        Platform::Linux => Keys::of_linux(keyring.map(|application| secrets.keyring(application))),
    }
}
