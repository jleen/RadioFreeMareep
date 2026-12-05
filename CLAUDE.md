# RadioFreeMareep

A small Rust + egui (eframe 0.38) GUI for building `.m3u` playlists. The playlist is on the left; a folder browser is on the right. It ships as a single executable for Windows (the primary target), Linux and macOS (Apple Silicon, unsigned, no `.app` bundle). See README.md for user-facing behaviour.

## Layout

- `src/m3u.rs`: path arithmetic (`normalize`, `relative_path`), m3u parsing and writing, and the `Playlist` model (insert, move, remove, import). No GUI code. Most unit tests live here.
- `src/browser.rs`: directory listing, natural sort, the search index, and the Windows drive list.
- `src/config.rs`: remembered state, stored as JSON in `dirs::config_dir()/RadioFreeMareep/config.json`.
- `src/app.rs`: all the GUI code. Rows are custom-painted (`list_row`).

## Design decisions (settled with the user, so don't revisit them)

- **Output format:** relative paths only, forward slashes, UTF-8 without a BOM, LF line endings, one path per line. No `#EXTM3U` header and no extended m3u features.
- **Tracks with no relative path:** refuse them with a warning; never fall back to an absolute path. On Windows this happens when the track is on a different drive or UNC share. Existing lines in a loaded file that can't be made relative (URLs, other drives) are kept verbatim.
- **Display:** tracks are shown as their relative path. Don't read audio metadata.
- **No whole-folder adds.** Don't add folders by drag or double-click; it makes a mess when done by accident. Multi-select (Shift/Ctrl-click) is the way to add many files.
- **m3u import:** adding an `.m3u` copies its entries into the current playlist, rewritten relative to the current playlist's folder. It's a copy, not a reference.
- **Search:** substring match on file and folder names under a remembered root, set with the 📌 button. The tree is indexed once on a background thread (`browser::Index`), so typing only filters in memory. Results are capped at 100 and replace the browser list, so they behave like a folder listing. "Back to results" is clicking the search box again, not a separate Back button: Up always means the parent folder, and is disabled while results are shown.
- **Saving:** explicit save (Ctrl+S), with a Save / Don't save / Cancel prompt before switching playlists or quitting.
- **New playlist:** "New…" picks the file location first, because the relative paths need it. The file isn't written until the user saves.
- **Startup:** reopen the last playlist.
- **Dialogs:** native file dialogs via `rfd`. On Linux they use the XDG portal, so no GTK is needed to build.
- **Style:** keep the UI minimal and uncluttered. The user is a programmer and prefers simple to fancy.

## egui gotchas found the hard way

- `DragAndDrop::take_payload::<T>()` **discards** a payload of a different type. Check with `payload::<T>()` first.
- Use `clicked_by(PointerButton::Primary)` rather than `clicked()` for rows. Otherwise Enter or Space on a focused row fakes a click that resets the selection.
- Use `contains_pointer()` for row hover, not `hovered()`. The trash icon overlaps the row, and with `hovered()` the icon flickers.
- `consume_key` ignores extra Shift and Alt, so check the Shift variants first.
- eframe 0.38 API notes:
  - Apps implement `App::ui(&mut self, ui, frame)`.
  - Use `egui::Panel::left/top/...` together with `CentralPanel`.
  - `Id::new` is deprecated; use `Id::unique`.

## Building and testing

- Tests, lint and formatting: `cargo test`, `cargo clippy --all-targets` and `cargo fmt`. All three are expected to be clean.
- Windows-only tests (drive letters, case-insensitivity, UNC paths) are in `m3u::windows_tests` and only run on Windows. CI covers them.
- To cross-compile the Windows build: `rustup target add x86_64-pc-windows-gnu`, then `apt install gcc-mingw-w64-x86-64`, then `cargo build --release --target x86_64-pc-windows-gnu`. Check with `x86_64-w64-mingw32-objdump -p` that it imports only system DLLs.
- CI (`.github/workflows/build.yml`) tests and builds on windows-latest, ubuntu-22.04 and macos-latest. The Linux job is pinned to the oldest supported Ubuntu on purpose: the binary needs a glibc at least as new as the build machine's, and ubuntu-latest broke Linux Mint (`GLIBC_2.43 not found`). When GitHub retires 22.04, move to the next-oldest LTS, or to `cargo zigbuild --target x86_64-unknown-linux-gnu.2.31` to pin the glibc version independently of the runner. Pushing a `v*` tag attaches the binaries to a GitHub release as one zip per platform, so the executable inside is always named `RadioFreeMareep` (set by `[[bin]]` in Cargo.toml; the package name stays lowercase).
- To run the GUI headless in a cloud container:
  - Install `libxkbcommon-x11-0`, `mesa-vulkan-drivers` and `xdotool` (plus `fonts-noto-cjk` to see CJK text).
  - Start `Xvfb :99`.
  - Drive the app with `xdotool` and take screenshots with `import -window root`.
  - There's no window manager, so run `xdotool windowfocus --sync <wid>` before sending keys, or the keys (and modifiers on clicks) are lost.
  - `xdotool windowclose` destroys the window outright. To test the close prompt, send a `WM_DELETE_WINDOW` client message instead.
- Wine crashed on startup in the cloud container (`free(): invalid pointer`, even running `cmd`). Use CI for Windows verification instead.
