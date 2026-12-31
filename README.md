# Better Image View

A deliberately small, keyboard-first image viewer for Linux and an experimental
Surface component.

The first milestone is optimized for launching a file from Midnight Commander and
moving through large images on a NAS without waiting for every key press:

- native GTK4 window;
- one NAS read per cached image, with the compressed source retained in RAM;
- full decoding up to an 8192-pixel edge and shrink-on-load beyond that;
- background loading away from GTK's main thread;
- bounded decoded-image cache;
- predictive preloading in the current navigation direction.

Future image actions such as similarity search, OCR, and description should remain
separate services. The viewer will invoke them for the current image through a narrow
command interface, which can later become a Nexus client.

## Build

Ubuntu packages:

```bash
sudo apt install rustc cargo build-essential pkg-config libgtk-4-dev libvips-dev
```

Build and run:

```bash
cargo build --release
target/release/biv /path/to/image.jpg
target/release/biv --list /path/to/photos
```

If [`just`](https://just.systems/) is installed, the project also provides short,
repeatable commands for the usual options:

```bash
just build       # viewer only
just gallery     # viewer and local collection indexing
just vault       # viewer, collection indexing and Vault
just run /path/to/image.jpg
just debug-print /path/to/image.jpg
just check
just test
```

Run `just` without arguments to list all available recipes. With a GTK display,
run `just test-browser` for the browser, collections and Vault round-trip tests.
All three builds work from this checkout with Cargo dependencies and the system
packages above. Install the selected executables together from `target/release/`.

Use `--version` on `biv`, `biv-index` or `biv-vault` to check the installed
version. Bump all three together for each release, using the minor version
for new features and the patch version for fixes. The standalone
`revision-index` library has its own version.

## Folder browser

Run `biv` for the current directory or `biv /path/to/photos` for a folder.
Opening an image still goes straight to the viewer. Use `biv --list photo.jpg`
to start in its folder with that file selected.

- **Enter** switches from the viewer to the browser. Use the arrow keys to
  select a folder or image and **Enter** to open it. Double-click also works.
- **Backspace** or **Alt+Up** opens the parent and selects the folder you left.
  **Alt+Left** and **Alt+Right** go back and forward through visited folders.
  **F5** refreshes the listing and the sidebar.
- **F6** moves focus between the file list and the Places sidebar. Use the
  arrows and Enter to open a place. **F9** hides or shows the sidebar.
- **L** focuses search from either view. In the browser, **Ctrl+F** or **/**
  works too. Type part of a name, then press Enter to open the selection or
  Down to move to the results. Search keeps the full image order for paging.
- Use **List**, **Preview**, or **Tiles** in the toolbar. Opening a folder
  starts in List. Entering the browser from a local image starts in Preview.
- **P** shows a large preview to the left of the list. Drag the divider to resize it.
  Double-click the preview to open the selected photo in the viewer.
  **T** shows thumbnail tiles. Press the same key again to return to List.
- **Enter** from an opened image returns to the original browser selection,
  including its search and view mode, even after paging through other images.
  In standalone BIV, **Escape** also returns from a browser-opened image.
  In the browser, **Escape** clears search or a map selection. After viewing
  a photo, pressing Escape again keeps you in the browser. Use **Enter** to
  open the selection or **Return to image** to resume the last photo.
  If no image has been opened, Escape still closes the browser.
  **Q** quits when outside the search field.

The header provides navigation, clickable parent folders, search and view
switches. Narrow windows keep the current name and the parent button.
Hover over the name to see the full path. When embedded, the folder
browser uses an available GTK header bar and restores it when leaving.
In fullscreen or with a custom title the controls stay in the page.

The left sidebar provides Home, configured desktop folders, File System,
mounted devices and Network. Network lists mounted shares with local paths,
including SMB and NFS mounts. Connect new shares in the desktop file manager.
BIV follows desktop mount changes and checks the Linux mount table on refresh.
Opening a place uses the same Back and Forward history as opening a folder.

Listings show folders first, then supported images in filename order.
Empty folders are navigable. Directory scans run in the background and
read names and file types only. Preview waits briefly for the selection to
settle and reuses images in the viewer cache. Tiles load only visible images.
Both share one background preview worker. Normal viewer preloading starts
on image open.

The internal `Source` interface separates listing, stable IDs, optional
thumbnails and viewer keys. Filesystem folders and read-only collections
share the browser. Sources can supply sidebar sections and destinations
through `Source::places`. Flat read-only collections omit the sidebar.
A host can supply its own places and actions with `BrowserPanel` for a
native folder (`browse_path`) or a read-only tree (`browse_tree`).

### Optional photo collections

Build with `just gallery`. Without just, build the viewer and then run
`cargo build --release --manifest-path index/Cargo.toml --target-dir target`.
Keep `biv-index` beside `biv`, or set `BIV_INDEX_HELPER` to its full path.
The standalone browser checks an existing index for saved collection names
in the background. Opening files and browsing normal folders never requests
indexing or creates a database.

1. Choose **All Photos → Set up indexing…** or **Collections → Add folder…**.
   Pick a photo folder or use the folder shown in the dialog. Choose whether
   to include subfolders and enter a collection name. Reuse a name to combine
   folders. Before your first scan, **Change…** lets you choose a parent
   directory for the private `biv/collections.sqlite` index.
   **Add and scan** reads photos, including on mounted network shares.
   Local scans skip hidden entries, symbolic links and other filesystems.
   After finding the files, BIV shows progress for photos that need processing.
   **Stop** keeps completed entries. In **Manage collections…**, choose
   **Resume** beside a stopped folder, even after restarting BIV. It checks
   the folder for changes and skips photos already indexed and unchanged.
   Once the scan finishes, the button changes to **Rescan**.
2. Select a named collection below **All Photos** in the sidebar, or press
   **G** to browse all collections together. Names appear as soon as a folder
   is registered, even if you stop the scan. **F5** refreshes the sidebar
   and the saved listing. Tiles are sorted newest
   first by EXIF date, with the local modification date in UTC as a fallback.
   **L** filters by filename, relative path, collection, date, camera, GPS
   coordinates or Vault tags. Open a photo to page through the filtered
   selection. **Alt+Left** in the browser restores the previous location.
   The bottom bar shows the selected photo’s full path and a copy button.
   Hover over a tile or press **P** in the image viewer to see the source
   path. Each indexed path has its own entry, even for identical photos.
3. Use **Manage collections…** to open a named collection, rescan a folder
   or forget it. Expand **Local index location** to see the database path.
   Rescans reuse each folder's subfolder setting and process changes and pending
   work. **F5** reloads the saved listing. There is no background watcher.

Listings and cached 320 px previews work offline. Opening an original requires
the source and the indexed revision. Collections are read-only. Forgetting a
folder removes its index entries and previews, leaving originals in place.

**Manage collections…** reports GPS coverage and the number of cached
previews for each folder. **Map** shows GPS coverage for the current search.
A photo with a saved preview and no extracted coordinates counts as
**without GPS**. If neither is available, the count is **GPS unchecked**.
Rescan after Vault originals become available locally. If a source is
unreachable when the rescan starts, the report includes its saved coverage.

**Privacy** — Adding a folder saves names, metadata including GPS, search
terms and previews **unencrypted** on this device, even for sealed Vault
photos. The default private database is `$XDG_DATA_HOME/biv/collections.sqlite`
(usually `~/.local/share/biv/collections.sqlite`). A custom first-run location
is remembered in `$XDG_DATA_HOME/biv/index-dir`. Existing indexes stay
at their original location. Setting `BIV_INDEX_DIR` to an absolute private
directory (0700) overrides the saved choice and fixes the path in setup. The index is
never published to Fabric. Forgetting does not guarantee secure erasure.

The browser uses substring filtering on the current listing. For full-text
queries from the terminal, run `target/release/biv-index search 'trip AND sea*'`.
The [revision-index library](index/revision-index/README.md) supports other
data such as document bodies without depending on BIV or IOA.

### Photo map

Build with `just gallery` or `just vault`. In the browser press **G** for
All Photos, then **M** for the map. The location button also works in a
named collection. The map and photo tiles each start with half the available
width. Drag the divider to fit more thumbnails on the right. Map and Preview
remember their own divider positions for the session.
Existing photo indexes already contain the GPS field.

- Click a pin to narrow the thumbnails and viewer sequence to those photos.
  A numbered pin groups nearby photos. **Escape**, **Show all** or clicking
  empty map space clears the pin selection. **M** returns to tiles.
- Drag to pan, scroll to zoom around the pointer, or use **+** and **−**.
  Press **0** to fit all mapped photos in the current search.
- **L** searches the collection and refits the map. Photos without GPS
  remain in the gallery and have no pin. The highlighted pin follows the
  selected thumbnail.

The map uses saved coordinates and cached thumbnails. It works offline
without contacting a tile service, geocoding photos or opening originals.
The bundled [Natural Earth](https://www.naturalearthdata.com/about/terms-of-use/)
data provides a regional overview with coastlines, lakes, national borders
and city labels. Street detail is unavailable. The viewer requests the map
from `biv-index` only when this view opens. The data is checked in.
Maintainers can regenerate it from the pinned release with
`python3 index/map/pack.py` using an internet connection.

### Optional Vault buckets

Standalone BIV can show **Vault** below Network. Choose a bucket, open a
folder and press **L** to search filenames and tags in that folder. Entering
Vault from a native folder starts in List. Listing and searching in List
read metadata only. Preview, visible tiles and opening a photo can fetch
originals. BIV disables prefetch, editing, deletion and Open With for these
images. **Alt+Left** returns through the same history to your local folder.

Build with `just vault` or add the following command after the gallery build.

```bash
cargo build --release --manifest-path vault/Cargo.toml --target-dir target
```

Keep `biv-vault` next to both executables, or set `BIV_VAULT_HELPER` to
its full path. The helper uses the [vendored clients](vault/vendor/README.md)
to read JPEG, PNG and WebP, including sealed photos with a matching local
key. Each request identifies the bucket, object and listed revision.

Use **Add folder…** inside a bucket to include it in a collection.
Scanning uses only locally held originals and never requests downloads.
Photos without locally readable bytes remain searchable by name and tags.
Rescan once the bytes and keys are available to fill in missing previews.
Opening an indexed Vault original can fetch it. Browsing the saved gallery
does not require Fabric to be installed or running.

Direct image launches do no Vault discovery. On opening the browser and
on **F5**, a worker checks for the local Vault socket under
`~/.local/share/fabric-rs`. Set `BIV_FABRIC_STATE` to use another workspace.
If the helper or daemon is unavailable, the sidebar omits Vault. BIV never
starts Fabric or opens its offline store. Start the daemon and press **F5**
to discover buckets without restarting BIV.

## Desktop integration

IOA Gallery embeds this same GTK viewer. The Rust library exports
`open_path` for native files and `open_collection` for a read-only
ordered selection. Supply display names, a starting position and a
loader callback that returns validated original bytes by position.
Duplicate basenames are independent. Collections use a text-only browser so
searching never requests originals. They load on demand and
disable prefetch, file deletion, external launch and file editing.
The caller retains responsibility for content validation and access.
Escape or the back arrow restores the previous window child.

The `ImageTree` interface lists one relative folder at a time on a worker.
The host gives each revision a stable numeric index, a display name and
optional search keywords. List mode filters names and keywords locally.
Preview, visible tiles and opening an image call the host's byte reader.
The viewer has no knowledge of bucket paths, keys or transport. The
embedding app decides how to handle folder changes and user consent.

The panel's `on_folder` callback receives the path, an empty toolbar box
and a `FolderView`. Use `images()` for the current matching file paths or
provider indices, `show_only` to narrow both the grid and viewer sequence
and `clear_filter` to restore the folder. Reloading or navigating expires
the old handle. A host can add a map or another content filter without
teaching the standalone viewer about its data source.

## Keys and controls

- Page Down, Space, or mouse wheel down at default zoom: next image
- Page Up, Backspace, or mouse wheel up at default zoom: previous image
- Mouse wheel while zoomed in: scroll the image without changing images at its edges
- Left / Right at default zoom: previous / next image
- Arrow keys, Space+drag, or middle-mouse drag while zoomed in: pan the image
- Home / End: first / last image
- `+` / `-`: zoom in / out (down to 6.25% for a thumbnail preview)
- `0`: fit image to window
- `F`: toggle fullscreen (the viewer starts fullscreen)
- `I`: toggle a minimal filename, resolution, file-type, and current zoom overlay
- `R`: toggle full-resolution loading; reduced images are re-decoded from the compressed
  bytes already cached in RAM rather than read from the NAS again
- `E`: toggle quick editing with rotate, downsize, and Save Copy
- `P`: toggle the right-side metadata and EXIF panel
- `H`: show keyboard shortcuts
- Ctrl+P: open the print dialog for the current source image
- Delete: check whether Trash is available, then show one confirmation for either
  recoverable “Move to Trash” or “Delete Permanently”; the delete action is the default
  button, and an optional checkbox can remember confirmation for the current session
- Right-click: Open With…, Copy Bitmap, or Copy Filename
- Enter: browse folders and images
- L: search by name
- Escape: return to the browser after opening an image there, or quit a direct file launch
- Q: quit

Enlargement uses nearest-neighbor filtering so individual pixels remain crisp.
Fit-to-window and reduction use smooth filtering.
By default, small images remain at their natural size while oversized images shrink
to fit the viewport.
Zoom percentages are relative to the original image dimensions: 100% means one source
pixel per screen pixel. Zooming uses a ladder of clean percentages and includes the
exact fit-to-window percentage between its neighboring steps.
Zooming out continues below fit size down to 6.25%; an image that fits at an even
smaller percentage keeps that fit size as its lower limit. Press `0` to return to fit.

Quick Edit is non-destructive. Rotation previews use the already decoded display image;
Save Copy applies the selected rotation and maximum-edge downsize to the full-resolution
source on a background worker. The source file is never changed.

Animated GIF, WebP, and JPEG XL play automatically using the installed libvips
decoders, with frame timing, transparency, and finite or infinite looping. Zoom and
pan stay in place during playback; revisiting an image restarts it. No additional
dependencies or video backend are required. APNG playback is not supported yet.

Animations decode at their original size on the background loader and bypass the
8K preview/full-resolution toggle. Decoded playback data is limited to 256 MiB per
animation and included in the image cache budget; oversized or unsupported animations
show their first frame with an explanation. Quick Edit is unavailable for animations.
Copy Bitmap copies the displayed frame, while printing uses the first frame.

Printing drives the in-process GTK print dialog (`GtkPrintUnixDialog`) directly and
submits the rendered page as a print job. On current GTK, `GtkPrintOperation` routes
through the desktop print portal, and the portal dialog cannot embed custom tabs — the
in-process dialog is the only way to get a GIMP-style “Image Settings” tab. That tab
contains the live paper preview, fit-to-page and image-DPI controls, and placement
controls: horizontal/vertical alignment (corners, edges, center), millimetre X/Y
offsets, and dragging the image directly on the preview; the standard tabs
in the same dialog own printer, paper, and orientation settings, and changes there update
the preview in place. Embedded DPI is used when it looks trustworthy; otherwise the
fallback is 300 DPI. The source is decoded at the printer’s reported resolution
(fallback 300 DPI) only when the job is rendered.

For debugging, `BIV_DEBUG_PRINT=1` opens the print dialog on startup and jumps to the
Image Settings tab.

Images larger than an 8192-pixel edge show a persistent reduced-preview indicator.
Press `R` to stop resizing and decode the full bitmap. This can consume several
gigabytes for exceptionally large images; while full-resolution mode is enabled,
predictive preloading is disabled. The compressed source remains cached, so changing
quality does not cause a second NAS transfer.

The cache defaults to 4096 MiB and accounts for both compressed sources and decoded
pixels. Override it with `BETTER_IMAGE_VIEW_CACHE_MB`.

The viewer defaults GTK to its OpenGL renderer to avoid repeated Vulkan
`VK_SUBOPTIMAL_KHR` warnings when changing images on affected Linux graphics stacks.
Set `GSK_RENDERER` explicitly to override that choice.

## Status

Early Rust + GTK4 + libvips prototype. The only source-file mutation is the explicit,
confirmed Delete action. It checks the location first and presents one appropriately
worded confirmation for either recoverable trashing or permanent deletion.
