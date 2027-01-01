# Example add-ons

Small add-on folders. The crate's tests pack and install them, so they stay valid.

| Folder | Kind | What it shows |
|---|---|---|
| `data-only` | `data` | Two sample files for an export slot. See [Add-ons that are only files](../docs/ADDONS.md#add-ons-that-are-only-files). |
| `workflows-addon` | `data` | A folder of data for a named slot of an application. Complete as it is. |
| `scripts-addon` | `scripts` | A folder of scripts. Complete as it is. |
| `format-addon` | `format` | A library per platform. The libraries are not in the repository: build yours and put them in `bin/`. |
| `helper-addon` | `helper` | A program run in its own process. Its program is `crates/example-helper`: build it and copy it in `bin/`. |
| `tone-curve` | `program` | A node and its panel. A crate: build it and copy it in `bin/`. |
| `frame-average` | `program` | A job, on a clip. A crate: build it and copy it in `bin/`. See [JOBS.md](../docs/JOBS.md). |

Pack one with `gear-addon pack examples/workflows-addon -o .` and look at it with
`gear-addon verify example.workflows-1.0.0.gearaddon`.
