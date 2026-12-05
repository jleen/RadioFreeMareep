# RadioFreeMareep

A small GUI for building `.m3u` playlists. The playlist is on the left and a folder browser is on the right.

## Using it

- **New…** picks where a new playlist will be saved. **Open…** loads an existing one. The last playlist is reopened on the next run.
- **Adding tracks:** double-click a file in the browser, or drag it onto the playlist. Drag lands it exactly where the insertion line shows. Files dropped from Explorer or a file manager are added too.
- **Importing a playlist:** adding an `.m3u` file this way copies its entries into the current playlist. Paths are rewritten relative to the current playlist.
- **Reordering:** drag tracks within the playlist.
- **Removing:** select tracks and press **Del** or **Backspace**, or click the faint 🗑 at the end of the row under the mouse.
- **Selecting:** **Click**, **Ctrl-click** and **Shift-click** select several items, in either pane. Up/Down (with Shift) and Ctrl+A also work.
- **Browser keys:** **Enter** opens a folder or adds the selected files. **Backspace** goes up a folder. **F5** refreshes. You can also type a path into the box at the top.
- **Searching:** go to your music folder and click 📌 to make it the search root (it's remembered). Then type in the search box: it matches file and folder names anywhere under the root, ignoring case, and shows up to 100 results. Results work like any other list. Opening a folder from the results leaves them; click the search box to get them back, or clear it to return to the folder you were in. **Enter** in the search box jumps to the first result. The folder tree is indexed once, the first time you search; **F5** while viewing results re-indexes it.
- **Saving:** **Ctrl+S** saves, **Ctrl+O** opens and **Ctrl+N** creates a new playlist. If there are unsaved changes, you're asked before switching playlists or quitting.

Folders are never added wholesale. Tracks whose files don't exist are shown in red.

## File format

The output is the simplest possible m3u:

- UTF-8, no byte-order mark, LF line endings.
- One path per line, relative to the playlist's folder, always with forward slashes.

When reading, `#` lines (such as `#EXTM3U` and `#EXTINF`) and blank lines are skipped. Backslashes are accepted. Files that aren't valid UTF-8 are read as Latin-1.

A track that can't be expressed as a relative path is refused with a warning. That happens on Windows when the track is on a different drive from the playlist.

Supported audio extensions are in `AUDIO_EXTENSIONS` in `src/m3u.rs`.

## Remembered settings

The last browser folder, search root, playlist folder, playlist and window size are stored in:

- Windows: `%APPDATA%\RadioFreeMareep\config.json`
- Linux: `~/.config/RadioFreeMareep/config.json`
- macOS: `~/Library/Application Support/RadioFreeMareep/config.json`

## Building

The app uses Rust and [egui](https://github.com/emilk/egui) and produces a single executable with nothing to install.

```bash
cargo build --release
```

To cross-compile the Windows EXE from Linux:

```bash
rustup target add x86_64-pc-windows-gnu
sudo apt install gcc-mingw-w64-x86-64
cargo build --release --target x86_64-pc-windows-gnu
```

GitHub Actions builds Windows, Linux and macOS (Apple Silicon) on every push; the binaries are listed under the run's **Artifacts**. Pushing a `v*` tag attaches them to a GitHub release, one zip per platform. Every platform's executable is named `RadioFreeMareep` (`RadioFreeMareep.exe` on Windows).

On Linux the native file dialogs go through the XDG desktop portal, which a normal GNOME or KDE desktop provides.

The macOS build is a plain unsigned executable named `RadioFreeMareep`, not an `.app` bundle. After unzipping it, make it executable and clear the quarantine flag, then run it from Terminal:

```bash
chmod +x RadioFreeMareep && xattr -d com.apple.quarantine RadioFreeMareep
```

(On Linux, the `chmod +x` is needed for files from the run's Artifacts, which don't keep the executable bit.)
