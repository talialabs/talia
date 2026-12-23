// Values that differ by nature. A string (or number) becomes a template, in
// which times are described and ids, secrets and hashes are holes, and the
// values of the holes. `compare.mjs` requires equal templates and a one-to-one
// mapping between the two sides' values, so a server that mixes two ids up
// still differs. Nothing is dropped here; what is not compared at all is in
// `ignored.tsv`.

const UUID = "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
const ISO = "\\d{4}-\\d{2}-\\d{2}T\\d{2}:\\d{2}:\\d{2}(?:\\.\\d+)?(?:Z|[+-]\\d{2}:?\\d{2})";
// How SQLite writes `CURRENT_TIMESTAMP`, in UTC.
const SQL_TIME = "\\d{4}-\\d{2}-\\d{2} \\d{2}:\\d{2}:\\d{2}(?![\\d.])";
// Cookie expiry and the date headers.
const HTTP_DATE = "(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun), \\d{2} [A-Z][a-z]{2} \\d{4} \\d{2}:\\d{2}:\\d{2} GMT";
const HEX = "(?<![0-9a-zA-Z])[0-9a-f]{32,}(?![0-9a-zA-Z])";
// A JWT, or the two long base64url parts of a signed session token.
const SIGNED = "(?<![\\w.-])(?:eyJ[\\w-]+\\.[\\w-]+\\.[\\w-]+|[A-Za-z0-9_-]{40,}\\.[A-Za-z0-9_-]{32,})(?![\\w-])";
const SECRET_KEYS = /^(token|credential|accessToken|access_token|ticket|refreshToken|secret|wsTicket)$/;

const MINUTE = 60_000;
const DAY = 86_400_000;

const escape = (text) => text.replaceAll(/[.*+?^${}()|[\]\\]/g, "\\$&");

export function createNormalizer({ dir, port, startMs, endMs, literals = new Set() }) {
  const secrets = new Set();
  const slug = dir.replaceAll(/[^a-zA-Z0-9]/g, "-");
  // An id made of a path carries it percent-encoded, once for each id it went through.
  const encodedDir = dir.split("/").map(escape).join("%(?:25)*2F");
  let pattern;
  const combined = () => {
    if (pattern) return pattern;
    const known = [...secrets].sort((a, b) => b.length - a.length).map(escape);
    const parts = [
      ...(known.length > 0 ? [`(?<secret>${known.join("|")})`] : []),
      `(?<dir>${escape(dir)})`,
      `(?<encodeddir>${encodedDir})`,
      `(?<slug>${escape(slug)})`,
      `(?<origin>(?:127\\.0\\.0\\.1|localhost)(?::|%3A)${port}(?!\\d))`,
      `(?<signed>${SIGNED})`,
      `(?<time>${ISO})`,
      `(?<sqltime>${SQL_TIME})`,
      `(?<httptime>${HTTP_DATE})`,
      // Upstream names the session cookie after the port and a hash of the state directory.
      `(?<cookie>t3_session_${port}_[0-9a-f]{12})`,
      // An id that ends in the time it was made (`server:force-stop:<run>:<ms>`,
      // `workflow:interrupt:<thread>:<turn>:<ms>`).
      `(?<=(?:server:force-stop|workflow:interrupt):\\S{1,300}:)(?<ms>\\d{13})(?!\\d)`,
      `(?<uuid>${UUID})`,
      // The chance part of a worktree's folder, after the name of its branch.
      `(?<folder>(?<=/worktrees/[^/\\s"]{1,100}/[^/\\s"]{1,200}-)[0-9a-f]{16}(?![0-9a-zA-Z]))`,
      // The id a server gives a prompt for OpenCode: the time, then chance.
      "(?<opencode>msg_[0-9a-f]{12}[0-9A-Za-z]{14,})",
      // The random end of the folder a short text is asked in.
      "(?<temp>(?<=/t3-[a-z]{1,20}-text-)[A-Za-z0-9]{6}(?![A-Za-z0-9]))",
      `(?<hex>${HEX})`,
    ];
    return (pattern = new RegExp(parts.join("|"), "g"));
  };

  /** How far from the run a time is, or `undefined` if it is none of this run's. */
  const relative = (ms) => {
    if (!(ms >= startMs - DAY && ms <= endMs + 400 * DAY)) return undefined;
    if (ms <= endMs + MINUTE) return ms >= startMs - MINUTE ? "now" : "earlier";
    const ahead = ms - startMs;
    if (ahead >= 2 * DAY) return `now+${Math.round(ahead / DAY)}d`;
    // Rounded down: counted from the run's start, a time made later in the run is that much further
    // ahead, and rounding to the nearest minute told a slow run from a fast one after half a minute.
    return `now+${Math.floor(ahead / MINUTE)}m`;
  };

  const string = (input, depth = 0) => {
    const ids = [];
    const hole = (kind, value) => {
      ids.push([kind, value]);
      return `<${kind}>`;
    };
    let template = input.replaceAll(combined(), (match, ...rest) => {
      const groups = rest.at(-1);
      if (groups.secret !== undefined) return hole("secret", match);
      if (groups.dir !== undefined) return "<sandbox>";
      if (groups.encodeddir !== undefined) return `<sandbox ${/%(?:25)*2F/.exec(match)[0]}>`;
      if (groups.slug !== undefined) return "<sandbox-slug>";
      if (groups.origin !== undefined) return match.slice(0, -String(port).length) + "<port>";
      if (groups.signed !== undefined) return hole("signed", match);
      if (groups.ms !== undefined) return "<epoch-ms>";
      if (groups.temp !== undefined) return "<temp>";
      if (groups.uuid !== undefined) return hole("uuid", match.toLowerCase());
      if (groups.folder !== undefined) return hole("folder", match);
      if (groups.opencode !== undefined) return hole("opencode", match);
      if (groups.hex !== undefined) return literals.has(match) ? match : hole(`hex${match.length}`, match);
      if (groups.cookie !== undefined) return `t3_session_<port>_${hole("hex12", match.slice(-12))}`;
      if (groups.httptime !== undefined) {
        const when = relative(Date.parse(match));
        return when ? `<time ${when} http>` : match;
      }
      if (groups.sqltime !== undefined) {
        const when = relative(Date.parse(`${match.replace(" ", "T")}Z`));
        return when ? `<time ${when} sql>` : match;
      }
      const at = relative(Date.parse(match));
      if (!at) return match;
      const fraction = /\.(\d+)/.exec(match)?.[1].length ?? 0;
      return `<time ${at} .${fraction}${match.endsWith("Z") ? "Z" : "+zone"}>`;
    });
    if (/^\d{4}-\d{2}-\d{2}$/.test(template)) {
      const today = relative(Date.parse(`${template}T12:00:00Z`));
      if (today) template = `<date ${today}>`;
    }
    // Cursors and links that carry ids or paths inside base64.
    if (depth < 2 && template === input && /^[A-Za-z0-9_-]{24,}={0,2}$/.test(input)) {
      const decoded = Buffer.from(input, "base64url").toString("utf8");
      if (/^[\x20-\x7e]+$/.test(decoded)) {
        const inner = string(decoded, depth + 1);
        if (inner.template !== decoded) return { template: `<base64 ${inner.template}>`, ids: inner.ids };
      }
    }
    return { template, ids };
  };

  const number = (value) => {
    if (value === port) return "<port>";
    if (value > 1e12) {
      const at = relative(value);
      if (at) return `<epoch-ms ${at}>`;
    } else if (value > 1e9 && Number.isInteger(value)) {
      const at = relative(value * 1000);
      if (at) return `<epoch-s ${at}>`;
    }
    return value;
  };

  /** Finds the secrets in a value, to be replaced wherever else they appear. */
  const learn = (value) => {
    if (Array.isArray(value)) value.forEach(learn);
    else if (value && typeof value === "object") {
      for (const [key, inner] of Object.entries(value)) {
        if (SECRET_KEYS.test(key) && typeof inner === "string" && inner.length >= 8) {
          secrets.add(inner);
          pattern = undefined;
        } else learn(inner);
      }
    }
  };

  return { string, number, learn };
}
