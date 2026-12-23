// Adapted from pingdotgg/t3code, apps/desktop/gnome-extension (MIT, see LICENSE).

export const CLIENT_NAMES = ["dev.talialabs.talia.native.SnapShot"];

export function isWaylandSession(meta) {
  // GNOME 50 removed the X11 compositor and this API. GNOME 45–49 still need the check.
  return typeof meta.is_wayland_compositor !== "function" || meta.is_wayland_compositor();
}

export class CaptureService {
  constructor({ getNameOwner, isAvailable, takeSnapshot, flash }) {
    this._getNameOwner = getNameOwner;
    this._isAvailable = isAvailable;
    this._takeSnapshot = takeSnapshot;
    this._flash = flash;
    this._enabled = true;
    this._busy = false;
  }

  disable() {
    this._enabled = false;
  }

  _checkSession() {
    if (!this._enabled || !this._isAvailable()) {
      throw new Error("SnapShots are unavailable in this session.");
    }
  }

  async capture(sender, { flash = false } = {}) {
    this._checkSession();
    if (this._busy) throw new Error("A snapshot is already in progress.");
    this._busy = true;
    try {
      let allowed = false;
      for (const name of CLIENT_NAMES) {
        if ((await this._getNameOwner(name)) === sender) {
          allowed = true;
          break;
        }
      }
      if (!allowed) throw new Error("Only talia may request a snapshot.");
      this._checkSession();
      const snapshot = await this._takeSnapshot();
      // Never deliver pixels after locking the session or disabling the extension.
      this._checkSession();
      if (flash) this._flash(snapshot.bounds);
      return snapshot;
    } finally {
      this._busy = false;
    }
  }
}
