// Made by react_context.mjs from react-grab 0.1.44 (MIT, react_context.LICENSE). Do not edit.
async function () {
const context = (await window.__taliaReactGrab?.getElementContext(this)) ?? {};
const text = (value, most) =>
  typeof value === "string" ? value.slice(0, most).toWellFormed() : null;
const number = (value) => (Number.isSafeInteger(value) ? value : null);
// The first frame that names a file: the element's own often names none.
const frame = context.stack?.find((one) => one.fileName) ?? context.stack?.[0];
// A page that loaded before the hook came has its fibers walked for the name.
const named = () => {
  const key = Object.keys(this).find((name) => name.startsWith("__reactFiber$"));
  let fiber = key ? this[key] : null;
  for (let up = 0; fiber && up < 1000; up += 1, fiber = fiber.return) {
    const type = fiber.type?.render ?? fiber.type?.type ?? fiber.type;
    const name = typeof type === "function" ? type.displayName || type.name : null;
    if (typeof name === "string" && /^[A-Z]/.test(name)) return name;
  }
  return null;
};
return {
  // Of the same frame as the file and line, or none: the first with a file may be a parent's.
  componentName: text(
    frame?.fileName
      ? /^[A-Z]/.test(frame.functionName ?? "")
        ? frame.functionName
        : null
      : (context.componentName ?? named()),
    4096,
  ),
  source: frame
    ? {
        functionName: text(frame.functionName, 4096),
        fileName: text(frame.fileName, 16384),
        lineNumber: number(frame.lineNumber),
        columnNumber: number(frame.columnNumber),
      }
    : null,
};
}
