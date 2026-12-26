/* The names and addresses of the machine that asks, as the engine writes them, for its "content rules":
 * tabs.c takes them from here, and crates/client/src/browser/rules.rs for a Mac. */
"localhost\\.*",
"[^/:@]*\\.localhost\\.*",
"localhost\\.localdomain\\.*",
"ip6-localhost\\.*",
"ip6-loopback\\.*",
"127\\.[0-9.]+",
"0\\.0\\.0\\.0\\.*",
"\\[::1?\\]",
"\\[::ffff:7f[0-9a-f:]+\\]",
"\\[::ffff:0:0\\]",
