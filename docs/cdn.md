# Serving the game's files

`trv-cdn` makes a folder that the [LibreTRV launcher](https://github.com/AallynReed/NewDawn-Launcher) downloads the
game from, so that every player has the build your server speaks. Any web server can hand the folder out.

| Path | What it is |
|---|---|
| `builds/<build>.json` | The build's files: path, size, SHA-256 and whether the game changes the file itself |
| `objects/<first 2 digits>/<SHA-256>` | A file, kept once for all the builds that have it |
| `objects/<first 2 digits>/<SHA-256>.packed` | The same file compressed with gzip, when `pack` made one; the build's list then has its size as `packed` |
| `glyph/<build>.txt` | Glyph's own list of the build. trv-cdn reads it to know which files it already has |

## Filling it

From a game folder. Only what Glyph's `manifest.txt` there lists goes in, so mods and settings stay out:

```sh
trv-cdn --store /srv/trv-cdn add '/games/Trove/Live'
```

It names the files whose size is not the listed one, since the game has changed them. Put untouched copies in a folder
of their own, with the same paths, and add `--originals <folder>`.

From Glyph's download server, which has the newest build alone. Files that a build here has already are not fetched:

```sh
trv-cdn --store /srv/trv-cdn glyph
```

This never changes what players get. The launcher asks for the build that trvd runs (`build_profile`), so add the new
build first and move trvd once it has a profile for it.

`trv-cdn list` shows the builds, `check` reads every file again, and `remove <build>` deletes a build with the files no
other build has.

Once the new build is there, name it with `trvctl server next-build <build>`, or in the panel under Website. The
launcher then downloads what is new in it while its game is not running, and puts it in the game when the server moves to
that build. trvd stops naming it once it runs that build itself. Launchers that do not know of this go on as before.

## One more file

`trv-cdn put <build> <path> <file>` puts a file into a build, in place of the one at that path. A server that serves
another client puts it there and names it as `launcher.client` in `trvd.yaml`; the launcher then starts that program.

## Smaller downloads

```sh
trv-cdn --store /srv/trv-cdn pack
```

It puts a compressed copy beside each file that gets at least a tenth smaller, and names it in the build's list. Launchers
that know of the copies fetch those and check what they unpack against the same SHA-256; older ones go on fetching the
files themselves, which stay. The copies need room on the disk beside the files. Run it again after each `add` or `glyph`,
since only files that an earlier build has too are compressed already. When you copy the folder to another machine, copy
the `.packed` files as well, or run `pack` there.

## Removing old builds

```sh
trv-cdn --store /srv/trv-cdn clean --keep '<build>'
```

It says which builds and files would go, and deletes nothing. With `--delete` it deletes them: every build that no
`--keep` names, and every file that no build left has. Give `--keep` once for each build that a server still runs or is
about to run. A list that trv-cdn did not make, as `builds/launcher.json`, always stays with its files.

## Handing it out

Set `launcher.files` in `trvd.yaml` to the folder's `https://` address. An nginx server for it:

```nginx
server {
    listen 443 ssl;
    server_name files.example.org;
    root /srv/trv-cdn;

    location /objects/ {
        default_type application/octet-stream;
        add_header Cache-Control "public, max-age=31536000, immutable";
    }
    location /builds/ {
        add_header Cache-Control "no-cache";
        gzip on;
        gzip_types application/json;
    }
    location / {
        return 404;
    }
}
```

A stopped download goes on where it was, which needs a web server that answers `Range` requests, as nginx does.

When trvd runs behind a tunnel, keep the folder on the machine with the public address: copy it there once, with
`rsync -a --bwlimit=15M` for example, and downloads never cross the tunnel.
