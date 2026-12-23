//! `talia environment` (`cli/environment.ts`). `name` is here: the name this
//! environment has on every device. It is a setting, so it works with or without
//! a server, and a server picks it up as it is saved. The links are in `links`.

use serde_json::Value;
use talia_prims::js;
use talia_web::HostFacts;

use crate::failure::Failure;
use crate::spec::Line;
use crate::theme::{folders, read_settings, update_settings};
use crate::{Around, links};

/// `ENVIRONMENT_NAME_MAX_LENGTH`, in UTF-16 units.
const NAME_MAX: usize = 64;
const KEY: &str = "environmentName";

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    match line.path.get(1).copied() {
        Some("link") => links::link(line, around).await,
        Some("list") => links::list(line, around).await,
        Some("unlink") => links::unlink(line, around).await,
        _ => name(line, around).await,
    }
}

async fn name(line: &Line, around: &Around) -> Result<(), Failure> {
    let settings_file = folders(around, line)?.settings;
    let name = line.arguments.first().map(|name| js::trim(name));
    if line.switch("reset") {
        if name.is_some() {
            return Err(Failure::new("Pass a name or --reset, not both."));
        }
        update_settings(&settings_file, |settings| {
            settings.shift_remove(KEY);
        })?;
        crate::print("This environment uses its machine name again.\n");
        return Ok(());
    }
    let Some(name) = name else {
        let (_, settings) = read_settings(&settings_file)?;
        let saved = settings.get(KEY).and_then(Value::as_str).map(js::trim);
        match saved.filter(|saved| !saved.is_empty()) {
            Some(saved) => crate::print(&format!("{saved}\n")),
            None => {
                let machine = HostFacts::probe().await.label("");
                crate::print(&format!("{machine} (the machine name)\n"));
            }
        }
        return Ok(());
    };
    if name.is_empty() || name.encode_utf16().count() > NAME_MAX {
        return Err(Failure::new(format!(
            "Use a name of 1 to {NAME_MAX} characters, or --reset for the machine name."
        )));
    }
    update_settings(&settings_file, |settings| {
        settings.insert(KEY.to_owned(), name.into());
    })?;
    crate::print(&format!("Renamed this environment to {name}.\n"));
    Ok(())
}
