# Community profiles

Profiles made by NewGame+ users. A profile says which apps to add, which
folders to back up, which settings to turn on and which Debloat & Optimize
preset to use. See [`../default.toml`](../default.toml) for every option.

## Use one

1. Download the `.toml` file.
2. In NewGame+, open **Settings and about** → **Import…** and pick it, then
   click **Use**. Or on the command line:

   ```powershell
   ngplus profile import streaming.toml
   ngplus profile use Streaming
   ```

Everything still shows a preview first. Nothing runs until you start it.

| Profile | For |
|---|---|
| [streaming.toml](streaming.toml) | Playing and streaming: OBS Studio, Discord, Steam, game saves and Videos |
| [minimal.toml](minimal.toml) | Changing as little as possible: your apps, saves and Documents, privacy settings only |

## Share yours

1. In NewGame+, **Settings and about** → **Export…** (or
   `ngplus profile export myprofile.toml`).
2. Check it:

   ```powershell
   ngplus profile check myprofile.toml
   ```

   It must say "looks good". The check finds unknown settings, apps and
   presets, and folder paths that only fit your PC.
3. Open a pull request that adds the file here and a row to the table above.

Rules for profiles in this folder:

- Folder paths start with `%USERPROFILE%` (or another variable), never your
  own user name or drive letters.
- Apps in `extra` are winget IDs that `winget show --id <id> -e` finds, from
  the app's real publisher.
- Only settings and optimizations NewGame+ already has. New tweaks go into
  `data/tweaks.toml` with their own review (see PLAN.md 5.5); a profile can't
  add one.
- Nothing personal: no names, emails or license keys.

The tests run `Profile::check` on every file here, so a broken profile
fails CI.
