import os

start_all()
for m in machines:
    m.wait_for_unit("multi-user.target")

prova.copy_from_host(os.environ["PROVA_LAB_DIR"] + "/plan.json", "/run/prova/plan.json")
status, _ = prova.execute(
    "set -o pipefail; cd /etc/prova/view && prova run --inside --plan /run/prova/plan.json"
    " --nodes /etc/prova/nodes.json --out /tmp/prova-out 2>&1 | tee /dev/console",
    timeout=None,
)

for m in machines:
    m.execute("journalctl -b --no-pager > /tmp/journal.txt")
    m.copy_from_machine("/tmp/journal.txt", f"journals/{m.name}")
prova.copy_from_machine("/tmp/prova-out", "")

if status != 0:
    raise Exception("prova run failed")
