#!/usr/bin/env python3
"""threads.py PID SECONDS [OUT]: CPU use of every thread of a process over a time, from /proc: percent of one core
running (and how much of that inside the kernel), and percent of the time it was ready to run but had no core (that is
what fewer cores cost)."""
import os, sys, time
pid, secs = sys.argv[1], float(sys.argv[2])
hz = os.sysconf("SC_CLK_TCK")
def snap():
    out = {}
    for t in os.listdir("/proc/%s/task" % pid):
        try:
            base = "/proc/%s/task/%s/" % (pid, t)
            run, wait, _ = open(base + "schedstat").read().split()
            stat = open(base + "stat").read().rsplit(")", 1)[1].split()
            out[t] = (open(base + "comm").read().strip(), int(run), int(wait), int(stat[12]) * 1e9 / hz)
        except OSError: pass
    return out
a, t0 = snap(), time.time(); time.sleep(secs); b, dt = snap(), (time.time() - t0) * 1e9
rows = sorted(((b[t][1] - a[t][1], b[t][3] - a[t][3], b[t][2] - a[t][2], b[t][0], t) for t in b if t in a), reverse=True)
lines = ["%-18s %8s %6s %6s %6s" % ("thread", "tid", "run%", "kern%", "wait%")]
line = lambda n, t, r, k, w: "%-18s %8s %6.1f %6.1f %6.1f" % (n, t, 100 * r / dt, 100 * k / dt, 100 * w / dt)
lines += [line(n, t, r, k, w) for r, k, w, n, t in rows if r / dt > .003 or w / dt > .01]
lines.append(line("all", len(rows), *(sum(r[i] for r in rows) for i in range(3))))
workers = [r for r in rows if r[3].startswith("Job.Worker")]
lines.append(line("job workers", len(workers), *(sum(r[i] for r in workers) for i in range(3))))
text = "\n".join(lines) + "\n"
open(sys.argv[3], "w").write(text) if len(sys.argv) > 3 else print(text, end="")
