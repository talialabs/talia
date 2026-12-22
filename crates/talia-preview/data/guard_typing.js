function(timeout) {
const guardTyping = (target                       , timeout        ) => {
  // fill selects the requested subtree, but the editing host receives focus.
  let field = target;
  if (field?.isContentEditable && field.tagName !== "INPUT" && field.tagName !== "TEXTAREA") {
    while (field.parentElement?.isContentEditable) field = field.parentElement;
  }
  const events = new AbortController();
  const signal = AbortSignal.any([events.signal, AbortSignal.timeout(timeout)]);
  const lost = Promise.withResolvers      ();
  const view = globalThis                          ;
  let blocked = false;
  let blurred = false;
  const editable = () => !blurred && field != null && !field.disabled && !field.readOnly;
  const preventRedirect = (event       ) => {
    if (!event.isTrusted || editable()) return;
    blocked = true;
    event.preventDefault();
    event.stopImmediatePropagation();
    lost.resolve();
  };
  const options = { capture: true, signal };
  // Only watch for edits once fill has focused the target. Other inputs may
  // still be in use while Playwright waits for the field to become actionable.
  const arm = () => {
    view.addEventListener("keydown", preventRedirect, options);
    // A keydown that removes the field drops its character without a beforeinput.
    view.addEventListener("keypress", preventRedirect, options);
    view.addEventListener("beforeinput", preventRedirect, options);
    field?.addEventListener(
      "blur",
      () => {
        blurred = true;
        lost.resolve();
      },
      { ...options, once: true },
    );
  };
  const focused = () => field != null && field.getRootNode().activeElement === field;
  if (focused()) arm();
  else field?.addEventListener("focus", arm, { ...options, once: true });
  signal.addEventListener("abort", () => lost.resolve(), { once: true });
  return {
    lost: lost.promise,
    ready: () => !blocked && !signal.aborted && editable() && focused(),
    stop: () => {
      events.abort();
      return blocked;
    },
  };
};
return guardTyping(this, timeout);
}
