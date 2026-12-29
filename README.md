<p align="center">
  <img src="assets/icon.png" width="128" alt="getagain logo: an orange boomerang on a teal tile">
</p>

<h1 align="center">getagain</h1>

<p align="center"><b>Which downloads can you delete, because you can get them again?</b></p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/pictures/results-dark.png">
    <img src="docs/pictures/results-light.png" width="720" alt="The getagain window. It says 11.4 MB can go. A bar shows how much of the folder is unpacked archives, copies, not checked, private or unknown. Below are four exact copies, some with Arabic names, and two of them are selected.">
  </picture>
</p>

Cleaners sort a downloads folder by age and size. That does not tell you whether a file is replaceable. `getagain` looks up where each file came from and sorts them:

- **Still online, the same file** (with `--check`): the original address still gives the same size, and the start, middle and end are the same bytes.
- **Already unpacked**: a zip or tar whose every file is there next to it, unchanged.
- **Exact copy**: `book (1).pdf` when `book.pdf` is there too. One of each set always stays.
- **Has a source, not checked** or not confirmed.
- **Private or one-time source**: mail, chat, private drives, pages that made the file themselves, links that expire. Keep these.
- **Unknown**: no record, or the file was changed after the download.

Only the first three are called safe. Nothing is deleted until you tell it to, and then only files that are safe.

There is a window, `getagain-ui`, and a command line program, `getagain`. Both are made for Windows, macOS and Linux. The automatic tests pass on all three. The window was only tried on Windows so far.

## Install

Download it from [Releases](https://github.com/Kiojeen/getagain/releases) and unpack it. The programs are not signed: on Windows choose **More info**, **Run anyway**. On macOS run `xattr -dr com.apple.quarantine getagain` in the folder where you unpacked it.

Or build it. That needs [Rust](https://rustup.rs) 1.95 or newer and a C compiler. On Windows, rustup offers to install one.

```
cargo install --path .                          # both programs
cargo install --path . --no-default-features    # only the command line
```

## The window

Start `getagain-ui`. It looks at your downloads folder, or at another one you choose with Change. Press Scan.

- The large line says how much can go. The bar below it shows what the folder is made of. Click a part of it, or its name, to see those files with their size, the reason and the address they came from.
- Select what should go and press Move to Recycle Bin (Trash on macOS and Linux). It asks first, and says how many files and how much. Files of the kinds that are not safe can be looked at, but not selected.
- The network is used only when "Ask the original addresses" is on.
- A file that could not be moved stays in the list with the reason.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/pictures/question-dark.png">
    <img src="docs/pictures/question-light.png" width="720" alt="The question before anything is deleted: Move 4 files to the Recycle Bin? 10.2 MB in the downloads folder. The buttons are Cancel and Move to Recycle Bin.">
  </picture>
</p>

With the keyboard: Tab goes from one control to the next. In the list, up and down move, left and right change the kind, Space selects, Ctrl+A selects all of a kind, and Delete moves the selected files.

## The command line

```
getagain                      # your downloads folder, without the network
getagain D:\Old               # another folder
getagain --check              # also ask the original addresses
getagain --all                # every file, with its address
getagain --delete             # list the safe ones, ask, then move them to the Recycle Bin or Trash
getagain --delete --yes       # the same without asking
getagain --delete --permanent # delete for good, after asking
getagain --print0             # only the safe ones, for another program
```

`--delete` works together with `--check`. Without `--yes` it refuses when nobody is there to answer. It ends with an error when a listed file could not be deleted or was skipped.

## What it does before deleting

- Files that rely on each other never go together. When `book (1).pdf` goes because it is the same as `book.pdf`, then `book.pdf` stays, even when it is also still online. When a zip goes because its files lie loose in the folder, those files stay.
- Right before a file goes, it is looked at again: same size, same time, still an ordinary file. The copy that stays is compared byte by byte, and unpacked files must be unchanged. If anything is different, the file is skipped and you are told why.
- When the Recycle Bin or Trash cannot take a file, the file stays. It is never deleted for good unless you say `--permanent`.

## Where it looks

The download records of Chromium browsers (Chrome, Brave, Edge, Vivaldi, Opera, Helium and others) and of Firefox and its relatives. The records are copied to a temporary folder first, so an open browser is no problem.

Then the note about its origin that a file itself can carry: `Zone.Identifier` on Windows, `kMDItemWhereFroms` on macOS, and `user.xdg.origin.url` from `curl --xattr`, `wget --xattr` and some browsers on Linux.

## Privacy

Without `--check` nothing is sent. With it, each public address is asked for at most three pieces of 64 KB, with no cookies and no login. Redirects are followed. The site sees your internet address, as it did when you downloaded the file. Private and one-time addresses are never asked.

## Limits

- "Still online" is true today. A site can remove the file tomorrow.
- Large files are compared in three places, not whole.
- Some sites refuse programs or do not send pieces. Their files are listed as not confirmed.
- Only files directly in the folder are judged, not folders.
- Files you moved or renamed after downloading are usually unknown.
- Inside archives, only zip, tar and tar.gz are read.
- Files that are only in the cloud (OneDrive, iCloud and others) are not read, as that would download them. They are listed as unknown.
- On macOS, the system may ask whether the program may see your downloads folder.

## Made with

The window uses [Slint](https://slint.dev).

## Licence

[MIT](LICENSE). The window uses [Slint](https://slint.dev), which has its own licence.
