# End-to-end tests

The scenarios run real containers through what Docker, Docker Compose and an image updater do to them, and check
what contmon makes of it through its RPC. They run in a throwaway VM under QEMU: no container runs on this machine.

```sh
mise run e2e              # or e2e/run.sh
KEEP_VM=1 mise run e2e    # leave the VM running afterwards
mise run screenshots      # the UI on a phone and a desktop, dark and light, from the kept VM, into out/screenshots
e2e/vm.sh down            # stop it
```

The host needs `qemu-system-x86_64`, `qemu-img`, `genisoimage` (or `mkisofs`), `ssh`, `curl` and read/write access to
`/dev/kvm`, and mise's tools (zig and cargo-zigbuild build the static binary). The first run downloads Debian's cloud
image into `~/.cache/contmon-e2e` and provisions it (cloud-init installs Docker and pulls the images the scenarios
use, a few minutes); later runs boot that image on a throwaway disk while the binary builds. The VM has 1.5 GiB of
memory and 2 CPUs (`CONTMON_VM_MEMORY`, `CONTMON_VM_CPUS`).

contmon runs as it is meant to: its image (`FROM scratch`, the binary built on the host), read-only, without
capabilities, as nobody, behind a socket proxy that allows only the calls it makes (`compose/monitoring.yaml`), with
short loop periods (`compose/contmon.toml`). The scenarios (`scenarios.sh`) check that:

- contmon follows Docker, and its UI is served;
- a one-shot that completes is fine, and a service waited for with `service_completed_successfully` is a one-shot;
- the configuration audit tells a hardened container from a careless one, and `contmon.ignore` is honoured;
- a crashing service restarts, loops (one event for the loop, not one per crash), and the loop ends once it is
  recreated with another environment (a configuration change) and stays up;
- a failing health check, and its recovery;
- an OOM kill;
- a newer image of a tag is noticed before the container runs it, and the recreation by Compose is an image update,
  without the image's own environment counted as a configuration change, the old container in the history;
- an update by an image updater (watchtower, from a local registry, removing the old image afterwards) is an image
  update with a pin of the old image's digest;
- a plain container replaced by one created under a random name and renamed is one container;
- `docker update` is a configuration change;
- what happened while contmon was stopped (a stop, a new container, a removal) is found when it starts, and the time
  it didn't watch is unknown on the timeline; a removal is reported a minute later;
- the socket proxy blocked nothing contmon asked for.
