# getagain

**Which downloads can you delete, because you can get them again?**

Cleaners sort a downloads folder by age and size. That does not tell you whether a file is replaceable. `getagain` looks up where each file came from and sorts them:

- **Still online, the same file** (with `--check`): the original address still gives the same size, and the start, middle and end are the same bytes.
- **Already unpacked**: a zip or tar whose every file is there next to it, unchanged.
- **Exact copy**: `book (1).pdf` when `book.pdf` is there too. One of each set always stays.
- **Has a source, not checked** or not confirmed.
- **Private or one-time source**: mail, chat, private drives, pages that made the file themselves, links that expire. Keep these.
- **Unknown**: no record, or the file was changed after the download.

Only the first three are called safe. It never deletes anything.

## Install

```
cargo install --path .
```

Needs Linux and Rust.

## Use

```
getagain                      # ~/Downloads, without the network
getagain --check              # also ask the original addresses
getagain --all                # every file, with its address
getagain --check --print0 | xargs -0 -r gio trash    # move the safe ones to the trash
```

## Where it looks

The download records of Chromium browsers (Chrome, Brave, Edge, Helium and others) and of Firefox, and the `user.xdg.origin.url` note that `curl --xattr`, `wget --xattr` and some browsers leave on a file. The records are copied to a temporary folder first, so an open browser is no problem.

## Privacy

Without `--check` nothing is sent. With it, each public address is asked for at most three pieces of 64 KB, with no cookies and no login. Redirects are followed. The site sees your internet address, as it did when you downloaded the file. Private and one-time addresses are never asked.

## Limits

- "Still online" is true today. A site can remove the file tomorrow.
- Large files are compared in three places, not whole.
- Some sites refuse programs or do not send pieces. Their files are listed as not confirmed.
- Only files directly in the folder are judged, not folders.
- Files you moved or renamed after downloading are usually unknown.
- Inside archives, only zip, tar and tar.gz are read.
