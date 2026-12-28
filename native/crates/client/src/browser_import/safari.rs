//! `SafariCookies.ts`: Safari's own file format. A bound that cannot be fails the whole file, so that
//! no cookie is made up of the bytes of others.

use std::path::Path;

use super::{Cookie, Reason, SameSite};

/// Safari counts from 2001.
const EPOCH: f64 = 978_307_200.0;
const PAGE_HEADER: usize = 12;
const RECORD_HEADER: usize = 56;
const SECURE: usize = 0x1;
const HTTP_ONLY: usize = 0x4;

/// macOS answers so where Full Disk Access is missing; a file that is another user's gives `EACCES`,
/// for which there is nothing to allow.
fn is_kept_back(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(rustix::io::Errno::PERM.raw_os_error())
}

/// `safariAccessDenied`: the file is seen without Full Disk Access, but not opened.
pub(super) fn is_denied(file: &Path) -> bool {
    std::fs::File::open(file).is_err_and(|error| is_kept_back(&error))
}

pub(super) fn read(file: &Path) -> Result<Vec<Cookie>, Reason> {
    let bytes = std::fs::read(file).map_err(|error| {
        if is_kept_back(&error) {
            Reason::NeedsFullDiskAccess
        } else {
            Reason::ReadFailed
        }
    })?;
    parse(&bytes).ok_or(Reason::ReadFailed)
}

fn part<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn big(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32::from_be_bytes(part(bytes, at)?)).ok()
}

fn little(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32::from_le_bytes(part(bytes, at)?)).ok()
}

/// Up to the next zero, or to the end of the record.
fn string(record: &[u8], at: usize) -> Option<String> {
    let rest = record.get(at..).filter(|_| at >= RECORD_HEADER)?;
    let text = rest.split(|byte| *byte == 0).next()?;
    // An offset at the very end is no string, not even an empty one.
    (!rest.is_empty()).then(|| String::from_utf8_lossy(text).into_owned())
}

/// `parseBinaryCookies`.
pub(super) fn parse(file: &[u8]) -> Option<Vec<Cookie>> {
    if !file.starts_with(b"cook") {
        return None;
    }
    let pages = big(file, 4)?;
    let mut start = pages.checked_mul(4)?.checked_add(8)?;
    if start > file.len() {
        return None;
    }
    let mut cookies = Vec::new();
    for index in 0..pages {
        let size = big(file, 8 + index * 4)?;
        let end = start.checked_add(size)?;
        if size < PAGE_HEADER {
            return None;
        }
        page(file.get(start..end)?, &mut cookies)?;
        start = end;
    }
    // A checksum, then the length of a property list and the list.
    let rest = file.len() - start;
    let good = rest == 0
        || rest == 8
        || (rest >= 12 && Some(rest) == big(file, start + 8).and_then(|list| list.checked_add(12)));
    good.then_some(cookies)
}

fn page(page: &[u8], cookies: &mut Vec<Cookie>) -> Option<()> {
    let count = little(page, 4)?;
    let table_end = count.checked_mul(4)?.checked_add(PAGE_HEADER)?;
    if table_end > page.len() {
        return None;
    }
    let mut records = Vec::with_capacity(count);
    for index in 0..count {
        let start = little(page, 8 + index * 4)?;
        if start < table_end || start.checked_add(RECORD_HEADER)? > page.len() {
            return None;
        }
        let size = little(page, start)?;
        let end = start.checked_add(size)?;
        if size < RECORD_HEADER || end > page.len() {
            return None;
        }
        records.push((start, end));
    }
    let mut in_order = records.clone();
    in_order.sort_unstable();
    if in_order.windows(2).any(|two| two[1].0 < two[0].1) {
        return None;
    }
    for (start, end) in records {
        cookies.extend(record(page.get(start..end)?)?);
    }
    Some(())
}

/// The outer none is a broken record, the inner one a cookie without a site or a name.
#[expect(clippy::option_option, reason = "two different things")]
fn record(record: &[u8]) -> Option<Option<Cookie>> {
    let flags = little(record, 8)?;
    let text = |at: usize| string(record, little(record, at)?);
    let (domain, name, path, value) = (text(16)?, text(20)?, text(24)?, text(28)?);
    let expiry = f64::from_le_bytes(part(record, 40)?);
    if domain.is_empty() || name.is_empty() {
        return Some(None);
    }
    let (host, is_for_domain) = Cookie::at(&domain);
    Some(Some(Cookie {
        host,
        is_for_domain,
        name,
        value,
        path: if path.is_empty() {
            "/".to_owned()
        } else {
            path
        },
        secure: flags & SECURE != 0,
        http_only: flags & HTTP_ONLY != 0,
        expires: (expiry > 0.0).then(|| expiry.floor() + EPOCH),
        // How Safari writes it is not known, and None would send it to more sites.
        same_site: SameSite::Lax,
    }))
}
