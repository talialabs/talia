// Preloaded into upstream's server (and the processes it starts) by record.mjs:
// every `fetch` that would leave this machine goes to the recorder's fake
// provider instead, as `http://127.0.0.1:<port>/<host><path>?<query>`.
const port = process.env.TALIA_FAKE_PROVIDER_PORT;
if (port) {
  const real = globalThis.fetch;
  globalThis.fetch = (input, init) => {
    const url = new URL(typeof input === "string" || input instanceof URL ? input : input.url);
    if (url.hostname === "127.0.0.1" || url.hostname === "localhost") return real(input, init);
    const fake = `http://127.0.0.1:${port}/${url.host}${url.pathname}${url.search}`;
    return real(typeof input === "string" || input instanceof URL ? fake : new Request(fake, input), init);
  };
}
