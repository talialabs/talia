//! The address of a page's tab: what is chosen on it, in the web app's words, so that it is there
//! again after a restart.

use serde_json::Value;
use url::form_urlencoded::{Serializer, parse};

use super::{Content, PageKind};

impl Content {
    /// A page with this chosen on it (`layoutPageHref`). Null and empty text are left out.
    #[must_use]
    pub fn page(kind: PageKind, chosen: &[(&str, Value)]) -> Self {
        let mut query = Serializer::new(String::new());
        for (name, value) in chosen {
            match value {
                Value::Null => {}
                // As the web app's router tells the text "12" from the number.
                Value::String(text) if text.parse::<Value>().is_err() => {
                    if !text.is_empty() {
                        query.append_pair(name, text);
                    }
                }
                value => {
                    query.append_pair(name, &value.to_string());
                }
            }
        }
        let query = query.finish();
        let href = (!query.is_empty()).then(|| format!("/{}?{query}", kind.name()));
        Self::Page {
            kind,
            href,
            thread: None,
        }
    }

    /// What is chosen on the page.
    #[must_use]
    pub fn chosen(&self) -> Vec<(String, String)> {
        let Self::Page {
            href: Some(href), ..
        } = self
        else {
            return Vec::new();
        };
        let query = { href.split_once('?') }.map_or("", |(_, query)| query);
        let query = query.split('#').next().unwrap_or_default();
        parse(query.as_bytes())
            .map(|(name, value)| {
                let value = match value.parse::<Value>() {
                    Ok(Value::String(text)) => text,
                    _ => value.into_owned(),
                };
                (name.into_owned(), value)
            })
            .collect()
    }
}
