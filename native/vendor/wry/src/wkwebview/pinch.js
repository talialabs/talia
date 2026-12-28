// talia: a pinch as Chromium tells a page of it. There it is a `wheel` with `ctrlKey`, and the page is magnified only
// when nobody prevents that. WebKit has gesture events instead, of which few pages know. Runs in every frame, in a world
// that the page's scripts do not reach, and tells the app nothing.
//
// WebKit asks once, with `gesturestart`: a pinch that is not prevented there is its own to the end, and the page hears
// no more of it. So the page has to say by a first wheel, before the fingers have moved, whether it zooms by itself.
(() => {
  // As good as nothing, but no zero: d3 leaves an event alone that changes nothing.
  const NUDGE = 1.0001;
  // How large the page has been told that it is, from 1 on; 0 while the pinch is not the page's.
  let told = 0;
  /** Whether the page took it. */
  const tells = (event, scale) => {
    const wheel = new WheelEvent("wheel", {
      bubbles: true,
      cancelable: true,
      composed: true,
      view: window,
      clientX: event.clientX,
      clientY: event.clientY,
      screenX: event.screenX,
      screenY: event.screenY,
      ctrlKey: true,
      shiftKey: event.shiftKey,
      altKey: event.altKey,
      metaKey: event.metaKey,
      // Chromium's touchpad_pinch_event_queue.cc.
      deltaY: -100 * Math.log(scale / told),
    });
    told = scale;
    return !(event.composedPath()[0] ?? event.target).dispatchEvent(wheel);
  };
  const hears = {
    gesturestart(event) {
      told = 0;
      // Prevented: a page that has gestures of its own.
      if (!event.isTrusted || event.defaultPrevented) return;
      told = 1;
      const first = event.scale > 0 && event.scale !== 1 ? event.scale : NUDGE;
      // And back: what is as large as it gets already takes only the other direction.
      if (tells(event, first) || tells(event, 1)) event.preventDefault();
      else told = 0;
    },
    gesturechange(event) {
      if (!event.isTrusted || !told || !(event.scale > 0)) return;
      if (event.defaultPrevented) {
        told = event.scale;
        return;
      }
      event.preventDefault();
      if (event.scale !== told) tells(event, event.scale);
    },
    gestureend(event) {
      if (!event.isTrusted || !told) return;
      told = 0;
      event.preventDefault();
    },
  };
  for (const [type, hear] of Object.entries(hears)) {
    // Always the last: what the page's own listeners prevent has to be known here.
    const last = () => {
      removeEventListener(type, hear);
      addEventListener(type, hear, { passive: false });
    };
    last();
    addEventListener(type, last, true);
  }
})();
