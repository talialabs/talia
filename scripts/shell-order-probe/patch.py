# Only in the runner's own copy of upstream: says when the project's event reaches the shell stream and when a lookup is back.
import sys
p = sys.argv[1] + "/apps/server/src/ws.ts"
s = open(p).read()
def sub(a, b):
    global s
    assert s.count(a) == 1, (a, s.count(a))
    s = s.replace(a, b)
probe = 'Effect.sync(() => process.getBuiltinModule("fs").appendFileSync("/tmp/shell-order-probe.log", `${process.pid} ${performance.timeOrigin + performance.now()} %s\\n`))'
sub("        Stream.groupedWithin(SHELL_EVENT_BATCH_SIZE, Duration.millis(50)),\n",
    '        Stream.tap((e) => "aggregateKind" in e ? ' + probe % "event ${e.type}" + " : Effect.void),\n        Stream.groupedWithin(SHELL_EVENT_BATCH_SIZE, Duration.millis(50)),\n")
sub("      Stream.filter((change) => change.repositoryIdentityResolved),\n      Stream.groupedWithin(64",
    "      Stream.filter((change) => change.repositoryIdentityResolved),\n      Stream.tap(() => " + probe % "lookup" + "),\n      Stream.groupedWithin(64")
open(p, "w").write(s)
