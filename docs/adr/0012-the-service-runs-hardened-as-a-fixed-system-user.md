# The service runs as a fixed system user in a hardened systemd unit

The Debian package installs a system user and `deploy/tinyobserve.service`. The unit reads `/etc/tinyobserve` as that user, with as little access as it needs, and no root step runs at start or reload. tinyobserve has no TLS, so the example config listens on loopback only.

1. **Identity and state.** `postinst` runs `getent passwd tinyobserve || useradd --system --user-group --home-dir /var/lib/tinyobserve --no-create-home --shell /usr/sbin/nologin --comment tinyobserve tinyobserve`. The unit sets `User=tinyobserve` and `Group=tinyobserve`. `StateDirectory=tinyobserve` with `StateDirectoryMode=0700` is its data directory, `/var/lib/tinyobserve`, owned by the user, and `UMask=0077` keeps every file it creates private.
2. **The config files.** On every configure, `postinst` sets `/etc/tinyobserve` to `root:tinyobserve` 0750 and `config.toml`, which holds the tokens, to `root:tinyobserve` 0640. It also creates `/etc/tinyobserve/dashboards` as `root:tinyobserve` 0750 with `install -d`. It never recurses into that directory. Operators keep their dashboard files at `root:tinyobserve` 0640. Root owns everything under `/etc/tinyobserve`, so the service can read it and cannot change it. `postinst` generates the two tokens on a fresh install.
3. **Reading in place.** `ExecStart` is `/usr/bin/tinyobserve --config /etc/tinyobserve/config.toml`. The unit has no `RuntimeDirectory` and no `ExecStartPre`. Errors name the real path under `/etc/tinyobserve`. The dashboard files are read as ADR 0018 says.
4. **Reload.** The unit has two `ExecReload` lines, in this order: `/usr/bin/tinyobserve --check --config /etc/tinyobserve/config.toml`, then `/bin/kill -HUP $MAINPID`, so only the main process gets SIGHUP. systemd stops at the first command that fails, so `systemctl reload` fails on an invalid config, no SIGHUP is sent and the service keeps its old config. `--check` calls the `Config::load` that a reload calls, so both accept and reject the same files. It prints `config ok (monitors: N, connectors: M, dashboards: K)` and exits 0, or prints `error: ` followed by the reason and exits 1. A wrong command line prints the usage and exits 2. The check runs as the service user in the same sandbox, so it reads what the service reads. It starts no runtime, opens no storage and binds no socket. The package depends on `procps` for `kill`, and on `passwd` for `useradd`.
5. **Restart.** `Restart=on-failure` with `RestartSec=5s`, see ADR 0010. The unit comment says it must not become `on-abnormal`.
6. **Memory.** `MemoryMax=256M` is the default. In the one-hour test of docs/memory-budget.md with the SQLite engine, anon stayed at or below 7.5 MiB in the 10 second samples and `memory.peak` was 150.1 MiB.
7. **Sandbox.** The unit sets `PrivateTmp`, `RemoveIPC`, `ProtectSystem=strict`, `NoNewPrivileges`, an empty `CapabilityBoundingSet`, `PrivateDevices`, `PrivateUsers`, `ProtectHome`, `ProtectClock`, `ProtectHostname`, `ProtectKernelTunables`, `ProtectKernelModules`, `ProtectKernelLogs`, `ProtectControlGroups`, `ProtectProc=invisible`, `ProcSubset=pid`, `RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX`, `RestrictNamespaces`, `RestrictRealtime`, `RestrictSUIDSGID`, `LockPersonality`, `MemoryDenyWriteExecute`, `SystemCallArchitectures=native` and a `SystemCallFilter` of `@system-service` without `@privileged`, which fails with `EPERM`.
8. **No upgrade path from the dynamic user.** Versions 0.6.0 and earlier ran with `DynamicUser` and cannot be upgraded in place. The project is pre-v1, so this is a decision of the product owner. NSS still resolves the dynamic user of a running 0.6 install, so `useradd` is skipped and the service cannot start. The operator backs up the config and the dashboard files, runs `apt purge tinyobserve`, installs the new package and restores the files with the new owner and modes. Stored data is not carried over, because purge deletes it. `docs/install.md` has the steps.

Consequences:

- A compromised service cannot plant a symlink in a directory that root writes to, because root writes nothing at start or reload.
- The tokens are readable by the service user and by root only.
- `postinst` trusts the layout under `/etc/tinyobserve`, because only root writes `/etc`.
- Purge removes `/etc/tinyobserve` and `/var/lib/tinyobserve` and keeps the system user, as Debian packages do.
- A change to an environment variable needs a restart, because a reload only rereads the files.
- When a reload fails, `systemctl` only says that the job failed. The reason goes to `systemctl status` and the journal.
- The check reads the environment of the unit at reload time, and the running service keeps the environment it started with.
- A file can change between the check and the signal. The reload in the process still rejects it and keeps the old config, but `systemctl reload` has already exited 0.
- An operator can run the same check by hand as the service user before a reload.
- A manual install creates the user and sets the same owners and modes.

## Considered Options

- **`DynamicUser` with a root copy of the config into `/run`**: rejected. Root writes into a runtime directory that the service user owns, so a compromised service can plant symlinks there. Renaming into place fails with `EXDEV`, because `+` hooks run in the mount namespace of the unit, where `/run/tinyobserve` is a bind mount. A workaround needed `nsenter` into the namespace of PID 1, plus `perl` and `setpriv`.
- **`DynamicUser=yes` with `User=` naming a sysusers account**: it works on systemd 247 and 255, which use the static account and keep the implied sandbox. Rejected in favour of the usual fixed-user layout of other packages, such as Vector, with the protections set explicitly.
- **`LoadCredential`**: rejected. A reload must reread the real file, and a credential copy goes stale.
- **`BindReadOnlyPaths`**: rejected. The file modes still need a group that the service is in.
- **`Restart=on-abnormal`**: rejected. A dead storage writer exits with status 1, which it does not restart.
- **Only the in-process reload, with no check before the signal**: rejected. `systemctl reload` exited 0 on an invalid file, and the error was visible only in the journal.
- **Signal first, then wait for the result**: rejected. The reload has no reply channel, and a wait would need a timeout and a log parser.
