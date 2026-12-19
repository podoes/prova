# prova

Prove that a feature works. A project lists its features in one `prova.toml`, names the scenarios that prove each one, and says where those scenarios run. prova checks the map against the repo and runs the scenarios in a lab.

prova knows nothing about your project. A scenario is any executable: it exits 0 when the behavior holds.

## Concepts

- **Feature.** A user-visible capability with a doc file, the source paths that implement it, the scenarios that prove it, and any claim that is not proven yet (an `unproven` entry that names an issue).
- **Scenario.** A command that exits 0 on success. `[[scenario_set]]` imports a whole suite: a `discover` command prints one name per line and every name becomes a scenario.
- **Lab.** Where scenarios run: `local` (the host), `ssh` (existing machines), `cloud-image` (one QEMU VM from a cloud image), `nixos` (NixOS VMs from the NixOS test driver).
- **Project view.** The directory scenarios run in. It holds the `[files]` entries of `prova.toml` plus `prova.toml` itself.

## Quick start

```sh
cd examples/hello
prova check                 # feature map against the repo
prova list                  # every scenario and its lab
prova run --lab local
prova run --lab vm          # NixOS VM; needs /dev/kvm and nix
prova run --lab debian      # Debian cloud image; needs /dev/kvm, qemu-system-x86_64, qemu-img
```

`prova run` writes `target/prova/<lab>/report.json`, one directory per scenario with its `output.log`, and for VM labs the journal of every machine. `prova report <dir>` prints the report as a Markdown table.

Put this line first in `prova.toml` so editors that use Taplo or Even Better TOML check the file:

```toml
#:schema https://raw.githubusercontent.com/podoes/prova/v0.1.1/prova.schema.json
```

`prova schema` lists every key with its type, default and meaning. A config error is printed with its key path, file position and a "did you mean" hint; `--json` prints the same errors as JSON with a `fix` entry an agent can apply.

## Commands

| Command | What it does |
|---|---|
| `prova check [--changed <rev>] [--release] [--no-issues]` | Fails when a scenario or feature is dangling, a glob matches nothing, a doc is missing, or (with `--changed`) a changed source file belongs to no feature. `--release` also fails on `unproven` entries with `blocks_release = true` and on `failing` entries. With `project.issues` set it also fails for entries that cite a closed issue (see below). |
| `prova list [--lab l]` | Prints `<id> <lab> <needs>` per scenario. |
| `prova run --lab l [--only id]... [--require-secrets] [--out dir] [--interactive]` | Runs the scenarios of a lab that a feature names. Exit 1 when any fails. `--interactive` opens the NixOS test driver shell. |
| `prova report <dir>` | Markdown table of a report, for `$GITHUB_STEP_SUMMARY`. |

Only one `prova run` runs at a time on a machine: it holds `~/.cache/prova/run.lock`.

## Keeping `unproven` and `failing` honest

Set the repository that holds your issues:

```toml
[project]
name = "podkit"
issues = "podoes/podkit"
```

`prova check` then looks up the issue of every `unproven` and `failing` entry with `gh api repos/<owner>/<name>/issues/<n>` (`gh` is on GitHub-hosted runners and reads `GH_TOKEN`; give the step `env: { GH_TOKEN: ${{ github.token }} }`). An entry whose issue is closed or does not exist fails the check, with the feature, the item, the issue number and what to do:

```
feature remote_routing: unproven item "TLS on remote edge" cites #409, which is closed. Remove the item if it is proven, or cite an open issue.
```

A missing `gh`, a network error or a bad token also fails the check, because a check that cannot run proves nothing. Pass `--no-issues` to skip the lookup offline. Without `project.issues` nothing is looked up.

## The nodes contract

Every scenario, `setup` and `teardown` gets `$PROVA_NODES`, a JSON file:

```json
{ "ssh_opts": ["-i", "/abs/key", "-o", "BatchMode=yes"],
  "nodes": { "server": { "user": "root", "host": "127.0.0.1", "ssh_port": 2222,
                         "ip": "10.0.2.15", "ports": { "8080": 41234 } } } }
```

`ports` holds only remapped ports; any other port is reached on `host` unchanged. For a node named `web-1` the environment carries `PROVA_NODE_WEB_1_HOST`, `_USER`, `_SSH_PORT`, `_IP`, `PROVA_NODE_WEB_1_PORT_<guest>` for every forwarded port, and `PROVA_SSH_WEB_1` (a full `ssh ... user@host` prefix). Also set: `PROVA_SSH_OPTS`, `PROVA_LAB`, `PROVA_SCENARIO`, `PROVA_ARTIFACTS` (a directory kept with the report), `PROVA_RUN_ID`, `PROVA_REPO` (host labs), every `[lab.<name>.env]` entry, and every `KEY=VALUE` line `setup` appended to the file in `$PROVA_ENV_OUT`.

## Labs

```toml
[lab.local]
provider = "local"

[lab.vm.provider.nixos]               # NixOS VMs
nodes = "lab/vm.nix"                  # { pkgs, args }: { nodes = { web = <module>; }; driver = <module>; }
nixpkgs = { url = "...tar.gz", sha256 = "..." }
packages = ["curl"]                   # added to the runner VM

[lab.debian.provider.cloud-image.nodes.server]   # one QEMU VM
image_url = "https://.../image.qcow2"
sha512 = "..."
forward = [8080]

[lab.prod.provider.ssh]               # existing machines
key_env = "PROD_SSH_KEY"
[lab.prod.provider.ssh.nodes.server]
user = "root"
host = "203.0.113.7"
ip = "203.0.113.7"
host_key = "ssh-ed25519 AAAA..."
```

In a nixos lab the scenarios run inside a runner VM named `prova` (that name is reserved) so they reach the other machines by name. The nodes file may return `driver`, a NixOS module merged into the runner VM.

A lab may declare `setup` (once before the scenarios; it can add environment through `$PROVA_ENV_OUT`) and `teardown` (once after, even when scenarios fail).

## Secrets, skips and known failures

A scenario never skips because a precondition is missing. Declare `needs = ["NAME"]`: the scenario is reported `skipped` when the variable is unset, and `--require-secrets` turns that into a failure. A scenario that fails for a known reason is listed under its feature's `failing` with an issue number: it still runs and is reported `known_failing`, and it fails the run as soon as it passes ("remove its failing entry").

## In CI

```yaml
- uses: podoes/prova@v0.1.1
  with:
    version: v0.1.1
    kvm: true      # make /dev/kvm usable on GitHub-hosted runners
    qemu: true     # install qemu for cloud-image labs
- run: prova check
- run: prova run --lab vm
- if: always()
  run: prova report target/prova/vm >> "$GITHUB_STEP_SUMMARY"
```

The release binary is static (`x86_64-unknown-linux-musl`); nixos labs copy it into the runner VM.

## License

Apache-2.0 OR MIT.
