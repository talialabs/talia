// The wheel with Control, which a pinch is too, scrolls nothing in a browser, but the wheel of
// `Input.dispatchMouseEvent` does. Always the last to hear it, so that the page's own listeners
// find it as they would without this.
(() => {
  const keeps = (event) => {
    if (event.ctrlKey) event.preventDefault();
  };
  const last = () => {
    removeEventListener("wheel", keeps);
    addEventListener("wheel", keeps, { passive: false });
  };
  last();
  addEventListener("wheel", last, { capture: true, passive: true });
})();
