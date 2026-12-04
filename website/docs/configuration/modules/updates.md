---
sidebar_position: 11
---

# Updates

This module provides information about available updates for the system.

To configure this module, you need to specify a command that
will check for new system updates and a command that will launch the system updates.

:::info

Without this configuration, the module will not appear in the status bar.

:::

The module automatically checks for updates on a configurable interval (defaults to once per hour). You can also manually check for updates using the "Check now" button in the menu; a check still running is stopped and started again.
After the update command exits, the module checks again.

### Configuration

| Field        | Description                                                      |
| ------------ | ---------------------------------------------------------------- |
| `check_cmd`  | Command that outputs pending updates (one per line).             |
| `update_cmd` | Command that launches your system updates workflow.              |
| `interval`   | Optional polling interval in seconds (default 3600). The effective minimum at runtime is 60, so smaller values poll every 60 seconds.  |
| `format`     | Optional format of the check command's output: `"lines"` (default) or `"json"`. |

Both commands run with `bash -c`.

## Output formats

### Lines

With `format = "lines"`, the default, the check command prints one package
per line in the following format:

`package_name version_from -> version_to`

The words can be separated by any whitespace, and anything after the new
version is ignored. A line whose third word is not `->` is skipped, so
status messages printed on stdout don't count as updates. If your package
manager prints its updates in another way, turn its output into this format
or into JSON.

```text
firefox 120.0-1 -> 121.0-1
curl 8.5.0-1 -> 8.6.0-1
mesa 24.0.1-1 -> 24.0.2-1
```

### JSON

With `format = "json"`, the check command prints a JSON array with an
object for each update:

| Key       | Required | Description                                                           |
| --------- | -------- | --------------------------------------------------------------------- |
| `package` | yes      | The name of the package.                                              |
| `from`    | no       | The installed version.                                                |
| `to`      | no       | The new version.                                                      |
| `source`  | no       | Where the update comes from, e.g. the package manager or `flatpak`.   |

Other keys are ignored. An element that is not such an object is skipped,
and ashell logs a warning for it. An output with nothing but whitespace
means there is nothing to update.

```json
[
  {"package": "firefox", "from": "120.0-1", "to": "121.0-1", "source": "apt"},
  {"package": "curl", "from": "8.5.0-1", "to": "8.6.0-1", "source": "apt"},
  {"package": "org.gimp.GIMP", "source": "flatpak"}
]
```

This script, for Debian or Ubuntu, prints the updates of `apt` and of
Flatpak: `awk` turns each update into an object, and `jq -s` gathers the
objects into an array.

```bash
#!/usr/bin/env bash
# ~/.local/bin/updates-json

{
  apt list --upgradable 2>/dev/null |
    awk -F'[ /]' '/upgradable from/ { sub(/]$/, "", $7); printf "{\"package\": \"%s\", \"from\": \"%s\", \"to\": \"%s\", \"source\": \"apt\"}\n", $1, $7, $3 }'
  flatpak remote-ls --updates --columns=application |
    awk '{ printf "{\"package\": \"%s\", \"source\": \"flatpak\"}\n", $1 }'
} | jq -s .
```

```toml
[updates]
check_cmd = "~/.local/bin/updates-json"
update_cmd = 'alacritty -e bash -c "sudo apt upgrade; flatpak update; echo Done - Press enter to exit; read" &'
format = "json"
```

## When the check fails

The icon in the bar turns to an alert, and the menu shows that the check
failed, with the last line the check command wrote to stderr if there is
one, when:

- the command can't be run;
- it exits with a code other than 0, prints no update and writes something
  to stderr;
- it is killed by a signal before printing any update;
- with `format = "json"`, its output is not a JSON array. If the command
  wrote nothing to stderr, the menu shows why the output could not be read.

Some check commands exit with a code other than 0 just to say that there
is nothing to update, so a command that exits so without writing anything
to stderr is up to date. Updates printed count whatever the exit code is,
so a check command that runs two commands in a row shows the updates of
the first even when the second finds none or fails.

After a failed check, the next one runs a minute later rather than after
`interval`, so a check that fails because the network is not up yet at
login is soon retried.

## Example

In this example, I am using an Arch Linux distribution, with `paru` as my
AUR package manager and `alacritty` as a terminal emulator.

```toml
[updates]
check_cmd = "checkupdates; paru -Qua"
update_cmd = 'alacritty -e bash -c "paru; echo Done - Press enter to exit; read" &'
interval = 3600
```
