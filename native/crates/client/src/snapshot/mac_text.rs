//! Reading the text of a window on a Mac: the accessibility interface, asked from `osascript`,
//! and its words turned into those of [`app_text`] (upstream reads it with `xa11y`).
//!
//! What it reads is somebody's window. The request goes on the script's input, not in its
//! arguments, which other programs can list; nothing that comes back is printed, not even what a
//! failed program said.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use super::app_text::{self, Captured, Context, Element, Rect};
use super::run;

/// How long the script reads (upstream gives the whole reading 3 s).
const READ_MS: u64 = 2_500;
/// How long it has to end by itself before it is stopped.
const LIMIT: Duration = Duration::from_secs(5);

/// Reads the windows of one app that lie where the captured one does and are called as it is,
/// element by element, until its time is up. It is run with `ASK` set.
const SCRIPT: &str = r#"ObjC.import("Cocoa");
ObjC.import("ApplicationServices");
ObjC.bindFunction("AXUIElementCreateApplication", ["id", ["int"]]);
ObjC.bindFunction("AXUIElementCreateSystemWide", ["id", []]);
ObjC.bindFunction("AXUIElementSetMessagingTimeout", ["int", ["id", "float"]]);
ObjC.bindFunction("AXUIElementCopyAttributeValue", ["int", ["id", "id", "id *"]]);
ObjC.bindFunction("AXUIElementCopyActionNames", ["int", ["id", "id *"]]);
ObjC.bindFunction("CFCopyDescription", ["id", ["id"]]);
function run() {
  const end = Date.now() + ASK.ms;
  let cut = false, nodes = 0, chars = 0;
  const get = (element, name) => {
    const out = Ref();
    return $.AXUIElementCopyAttributeValue(element, $(name), out) === 0 ? out[0] : undefined;
  };
  const is = (value, kind) => value !== undefined && value.isKindOfClass(kind);
  const mend = (value) => String(value).replace(/\p{Surrogate}/gu, "\uFFFD");
  const text = (element, name, most) => {
    const value = get(element, name);
    if (!is(value, $.NSString) && !is(value, $.NSNumber)) return undefined;
    const said = mend(String(ObjC.unwrap(value)).slice(0, most));
    chars += said.length;
    return said;
  };
  const flag = (element, name) => {
    const value = get(element, name);
    return is(value, $.NSNumber) ? Boolean(ObjC.unwrap(value)) : undefined;
  };
  const list = (element, name) => {
    const value = get(element, name);
    if (!is(value, $.NSArray)) return [];
    return Array.from({ length: value.count }, (_, i) => value.objectAtIndex(i));
  };
  // A point or a size is only got out of its own description.
  const pair = (element, name, pattern) => {
    const value = get(element, name);
    if (value === undefined) return null;
    const found = pattern.exec(ObjC.unwrap($.CFCopyDescription(value)));
    return found && [Number(found[1]), Number(found[2])];
  };
  const bounds = (element) => {
    const at = pair(element, "AXPosition", /x:(-?[\d.]+) y:(-?[\d.]+)/);
    const size = pair(element, "AXSize", /w:(-?[\d.]+) h:(-?[\d.]+)/);
    return at && size ? { x: at[0], y: at[1], width: size[0], height: size[1] } : null;
  };
  const actions = (element) => {
    const out = Ref();
    if ($.AXUIElementCopyActionNames(element, out) !== 0 || !is(out[0], $.NSArray)) return [];
    return ObjC.deepUnwrap(out[0]).slice(0, 33).map((one) => mend(one));
  };
  // A password field says so in its subrole. Where that cannot be asked, no value is read: -25205
  // and -25212 are the two answers of an element that has no subrole.
  const secret = (element) => {
    const out = Ref();
    const code = $.AXUIElementCopyAttributeValue(element, $("AXSubrole"), out);
    if (code === -25205 || code === -25212) return false;
    return code !== 0 || !is(out[0], $.NSString) || ObjC.unwrap(out[0]) === "AXSecureTextField";
  };
  const walk = (element, depth, into) => {
    if (Date.now() > end || nodes >= 10000 || chars > 1500000) {
      cut = true;
      return;
    }
    nodes++;
    const role = text(element, "AXRole", 101) || "";
    const secure = secret(element);
    into.push({
      depth,
      role,
      title: text(element, "AXTitle", 32000),
      description: text(element, "AXDescription", 2001),
      value: secure ? undefined : text(element, "AXValue", 32000),
      bounds: bounds(element),
      enabled: flag(element, "AXEnabled"),
      focused: flag(element, "AXFocused"),
      selected: flag(element, "AXSelected"),
      expanded: flag(element, "AXExpanded"),
      busy: flag(element, "AXElementBusy"),
      actions: actions(element),
    });
    if (depth >= 512) return;
    for (const child of list(element, "AXChildren")) {
      walk(child, depth + 1, into);
      if (cut) return;
    }
  };
  $.AXUIElementSetMessagingTimeout($.AXUIElementCreateSystemWide(), 0.5);
  const near = (a, b) => Math.abs(a - b) <= 2;
  const windows = [];
  for (const window of list($.AXUIElementCreateApplication(ASK.pid), "AXWindows")) {
    const name = text(window, "AXTitle", 1001) || "";
    const at = bounds(window);
    if (!at || !near(at.x, ASK.x) || !near(at.y, ASK.y)) continue;
    if (!near(at.width, ASK.width) || !near(at.height, ASK.height)) continue;
    const said = name.trim();
    if (said && !ASK.titles.some((t) => said === t || said.startsWith(t + " - "))) continue;
    const found = [];
    walk(window, 0, found);
    windows.push({ name, active: flag(window, "AXMain") === true, nodes: found });
    if (cut) break;
  }
  return JSON.stringify({ cut, windows });
}
"#;

/// The window a picture was taken of, as the lookup saw it.
#[derive(Debug)]
pub(super) struct Target<'a> {
    pub pid: u64,
    pub captured: Captured<'a>,
}

/// One element as the script saw it, in the order of the walk.
#[derive(Deserialize)]
struct Seen {
    depth: usize,
    #[serde(default)]
    role: String,
    title: Option<String>,
    description: Option<String>,
    value: Option<String>,
    bounds: Option<Rect>,
    enabled: Option<bool>,
    focused: Option<bool>,
    selected: Option<bool>,
    expanded: Option<bool>,
    busy: Option<bool>,
    #[serde(default)]
    actions: Vec<String>,
}

#[derive(Deserialize)]
struct SeenWindow {
    #[serde(default)]
    active: bool,
    nodes: Vec<Seen>,
}

#[derive(Deserialize)]
struct Printed {
    cut: bool,
    windows: Vec<SeenWindow>,
}

/// The words `xa11y` has for the Mac's roles. Which it has for each could not be confirmed here:
/// what matters to the rules is `group`.
fn role(ax: &str) -> &'static str {
    match ax {
        "AXApplication" => "application",
        "AXWindow" => "window",
        "AXSheet" => "dialog",
        "AXButton" => "button",
        "AXCheckBox" => "check_box",
        "AXRadioButton" => "radio_button",
        "AXTextField" => "text_field",
        "AXTextArea" => "text_area",
        "AXStaticText" => "static_text",
        "AXComboBox" | "AXPopUpButton" => "combo_box",
        "AXList" => "list",
        "AXGroup" | "AXScrollArea" => "group",
        "AXSplitGroup" => "split_group",
        "AXMenu" => "menu",
        "AXMenuBar" => "menu_bar",
        "AXMenuItem" | "AXMenuBarItem" => "menu_item",
        "AXTabGroup" => "tab_group",
        "AXTable" => "table",
        "AXOutline" => "tree",
        "AXRow" => "table_row",
        "AXCell" => "table_cell",
        "AXToolbar" => "toolbar",
        "AXScrollBar" => "scroll_bar",
        "AXSlider" => "slider",
        "AXImage" => "image",
        "AXLink" => "link",
        "AXProgressIndicator" => "progress_bar",
        "AXWebArea" => "web_area",
        "AXHeading" => "heading",
        _ => "unknown",
    }
}

fn element(seen: Seen) -> Element {
    let role = role(&seen.role);
    let ticked = matches!(role, "check_box" | "radio_button");
    let checked = seen.value.as_deref().filter(|_| ticked).and_then(|value| {
        Some(match value {
            "0" | "false" => "off",
            "1" | "true" => "on",
            "2" => "mixed",
            _ => return None,
        })
    });
    let named = |action: &str| match action {
        "AXPress" => Some("press"),
        "AXShowMenu" => Some("show-menu"),
        "AXIncrement" => Some("increment"),
        "AXDecrement" => Some("decrement"),
        _ => None,
    };
    Element {
        role: role.to_owned(),
        name: seen
            .title
            .filter(|title| !title.is_empty())
            .or_else(|| seen.description.clone()),
        value: seen.value.filter(|_| checked.is_none()),
        description: seen.description,
        bounds: seen.bounds,
        busy: seen.busy == Some(true),
        checked: checked.map(str::to_owned),
        enabled: seen.enabled,
        expanded: seen.expanded,
        focused: seen.focused == Some(true),
        selected: seen.selected == Some(true),
        actions: seen
            .actions
            .iter()
            .filter_map(|action| named(action))
            .map(str::to_owned)
            .collect(),
        ..Element::default()
    }
}

/// The tree of a walk: each element follows the one it is in.
fn tree(seen: Vec<Seen>) -> Option<Element> {
    let mut open: Vec<Element> = Vec::new();
    let close = |open: &mut Vec<Element>, depth: usize| {
        while open.len() > depth.max(1) {
            if let Some(done) = open.pop()
                && let Some(parent) = open.last_mut()
            {
                parent.children.push(done);
            }
        }
    };
    for one in seen {
        let depth = one.depth;
        close(&mut open, depth);
        open.push(element(one));
    }
    close(&mut open, 1);
    open.pop()
}

/// What the script printed, as what a message says of the window. None when the window is not
/// among what was read, or nothing in it has words.
fn read_of(printed: &str, captured: &Captured, image: (u32, u32)) -> Option<Context> {
    let printed: Printed = serde_json::from_str(printed.trim()).ok()?;
    let mut active = Vec::new();
    let mut windows = Vec::new();
    for window in printed.windows {
        active.push(window.active);
        windows.push(tree(window.nodes)?);
    }
    for (window, active) in windows.iter_mut().zip(active) {
        window.active = active;
    }
    let at = app_text::find_window(&windows, captured)?;
    let context = app_text::context(&windows[at], captured, image, printed.cut);
    (context != Context::default()).then_some(context)
}

/// Reads the text of `target`, whose picture is `image` pixels. None when it cannot be read:
/// the picture goes without it, as upstream sends it.
pub(super) fn read(osascript: &Path, target: &Target, image: (u32, u32)) -> Option<Context> {
    let bounds = target.captured.bounds;
    let titles: Vec<&str> = [target.captured.title, target.captured.source_title]
        .into_iter()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .collect();
    let ask: Value = json!({
        "pid": target.pid, "ms": READ_MS, "titles": titles,
        "x": bounds.x, "y": bounds.y, "width": bounds.width, "height": bounds.height,
    });
    let script = format!("const ASK = {ask};\n{SCRIPT}");
    let printed = run(osascript, &["-l", "JavaScript", "-"], &script, LIMIT).ok()?;
    read_of(&printed, &target.captured, image)
}
