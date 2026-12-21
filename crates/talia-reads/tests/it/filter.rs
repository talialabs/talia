//! A filter as upstream writes it, read into a [`RecordFilter`].

use anyhow::Result;
use serde_json::Value;
use talia_kernel::RecordFilter;

pub fn parse(filter: &Value) -> Result<RecordFilter> {
    anyhow::bail!("no filters yet: {filter}")
}
