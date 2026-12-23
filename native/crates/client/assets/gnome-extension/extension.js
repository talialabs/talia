// Adapted from pingdotgg/t3code, apps/desktop/gnome-extension (MIT, see LICENSE).

import Clutter from "gi://Clutter";
import Gio from "gi://Gio";
import GLib from "gi://GLib";
import Meta from "gi://Meta";
import Shell from "gi://Shell";
import St from "gi://St";
import { Extension } from "resource:///org/gnome/shell/extensions/extension.js";
import * as Main from "resource:///org/gnome/shell/ui/main.js";
import { CaptureService, isWaylandSession } from "./captureService.js";

const NAME = "org.gnome.Shell.Extensions.TaliaSnapShot";
const PATH = "/org/gnome/Shell/Extensions/TaliaSnapShot";
const XML = `<node><interface name="${NAME}">
  <property name="Version" type="u" access="read"/>
  <method name="Capture">
    <arg name="flash" type="b" direction="in"/>
    <arg name="png" type="ay" direction="out"/>
    <arg name="metadata" type="s" direction="out"/>
  </method>
</interface></node>`;

function getNameOwner(name) {
  return new Promise((resolve, reject) => {
    Gio.DBus.session.call(
      "org.freedesktop.DBus",
      "/org/freedesktop/DBus",
      "org.freedesktop.DBus",
      "GetNameOwner",
      new GLib.Variant("(s)", [name]),
      new GLib.VariantType("(s)"),
      Gio.DBusCallFlags.NONE,
      5_000,
      null,
      (connection, result) => {
        try {
          resolve(connection.call_finish(result).deepUnpack()[0]);
        } catch (error) {
          if (error.matches(Gio.DBusError, Gio.DBusError.NAME_HAS_NO_OWNER)) resolve(null);
          else reject(error);
        }
      },
    );
  });
}

function takeSnapshot() {
  // No await between reading identity and Shell taking its snapshot of the focused actor.
  const window = global.display.focus_window;
  if (!window || window.minimized || !window.get_compositor_private()) {
    throw new Error("No active window is available for capture.");
  }
  const app = Shell.WindowTracker.get_default().get_window_app(window);
  const bounds = window.get_frame_rect();
  const metadata = JSON.stringify({
    title: window.get_title() ?? "",
    appName: app?.get_name() ?? "",
    appIdentifier: app?.get_id() ?? "",
  });
  const stream = Gio.MemoryOutputStream.new_resizable();
  const screenshot = new Shell.Screenshot();
  return new Promise((resolve, reject) => {
    screenshot.screenshot_window(true, false, stream, (source, result) => {
      try {
        const [success] = source.screenshot_window_finish(result);
        if (!success) throw new Error("GNOME could not capture the active window.");
        stream.close(null);
        if (stream.get_data_size() > 32 * 1024 * 1024)
          throw new Error("The screenshot is too large.");
        resolve({
          png: stream.steal_as_bytes().get_data(),
          metadata,
          bounds: { x: bounds.x, y: bounds.y, width: bounds.width, height: bounds.height },
        });
      } catch (error) {
        reject(error);
      } finally {
        if (!stream.is_closed()) stream.close(null);
      }
    });
  });
}

export default class TaliaSnapShotExtension extends Extension {
  enable() {
    this._service = new CaptureService({
      getNameOwner,
      isAvailable: () =>
        isWaylandSession(Meta) && !Main.sessionMode.isLocked && !Main.sessionMode.isGreeter,
      takeSnapshot,
      flash: (bounds) => this._light(bounds),
    });
    this._object = Gio.DBusExportedObject.wrapJSObject(XML, this);
    this._object.export(Gio.DBus.session, PATH);
    this._owner = Gio.bus_own_name_on_connection(
      Gio.DBus.session,
      NAME,
      Gio.BusNameOwnerFlags.NONE,
      null,
      null,
    );
  }

  _light(bounds) {
    this._sheet?.destroy();
    this._sheet = new St.Widget({
      ...bounds,
      reactive: false,
      style: "background-color: white;",
      opacity: 24,
    });
    Main.uiGroup.add_child(this._sheet);
    this._sheet.ease({
      opacity: 0,
      duration: 180,
      mode: Clutter.AnimationMode.EASE_OUT_QUAD,
      onComplete: () => {
        this._sheet?.destroy();
        this._sheet = null;
      },
    });
  }

  get Version() {
    return 1;
  }

  CaptureAsync([flash], invocation) {
    void this._service
      .capture(invocation.get_sender(), { flash })
      .then(({ png, metadata }) =>
        invocation.return_value(new GLib.Variant("(ays)", [png, metadata])),
      )
      .catch((error) => invocation.return_dbus_error(`${NAME}.Failed`, error.message));
  }

  disable() {
    this._service?.disable();
    this._sheet?.destroy();
    this._object?.unexport();
    if (this._owner) Gio.bus_unown_name(this._owner);
    this._sheet = null;
    this._service = null;
    this._object = null;
    this._owner = null;
  }
}
