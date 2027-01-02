# wjson

Windows 11 style JSON viewer and editor for Linux (KDE Plasma 6 on Wayland first), built on
[`w11ui`](https://github.com/xhkzeroone/w11ui) + egui. Like the other w11ui apps, every open
document is a tab in the title bar. The binary is `wjson`; the app calls itself *JSON*.

![A tree with types and counts, value hints, the path of the selected node](docs/screenshots/02-tree.png)

| Tree and text side by side, kept in step | Details pane: a JWT decoded |
| --- | --- |
| ![Split](docs/screenshots/03-split.png) | ![JWT](docs/screenshots/05-inspector-jwt.png) |
| **Search keys and values (regex), branches open by themselves** | **JSONPath query** |
| ![Find](docs/screenshots/08-find-regex.png) | ![JSONPath](docs/screenshots/09-jsonpath.png) |
| **jq-style filter** | **An array of objects as a table** |
| ![jq](docs/screenshots/10-jq.png) | ![Table](docs/screenshots/11-table.png) |
| **Structural compare (key order is not a difference)** | **A syntax error: line, column, reason** |
| ![Compare](docs/screenshots/12-compare.png) | ![Error](docs/screenshots/14-broken.png) |
| **package.json checked against its schema** | **84 MB parsed in the background** |
| ![Schema](docs/screenshots/16-schema.png) | ![Big file](docs/screenshots/19-big-loading.png) |
| **JSONC with comments and trailing commas** | **Editing in the tree** |
| ![JSONC](docs/screenshots/17-jsonc.png) | ![Edit](docs/screenshots/22-edited.png) |
| **Light theme follows the desktop** | **Compare, light theme** |
| ![Light](docs/screenshots/26-light-tree.png) | ![Light compare](docs/screenshots/28-light-compare.png) |

```sh
git clone --recursive https://github.com/xhkzeroone/wjson.git   # w11ui is a submodule
cd wjson
cargo run --release -- some.json
./install.sh                     # install for this user (~/.local/bin/wjson, menu entry, icon)
```

In an existing clone, `git submodule update --init` fetches `w11ui/`.

Command line: `wjson [FILE]…` opens each file in a tab; `wjson --compare A B` (or `-d`) opens a
comparison. When a window is already open, files go to it as new tabs (single instance, through
`w11ui::instance`). That window is brought to the front; when it cannot be (on Wayland, started without an activation token, e.g. from a terminal), a new window opens instead. `wjson --new-window` always opens a new window. `install.sh` offers wjson for
`application/json`, JSON Lines and JSON5 in *Open with*, but does not make it the default app.

## Features

- **Tree** (Ctrl+1): every object and array shows its type and size (`{12}`, `[128]`) and a
  one-line preview when closed. Expand all (Ctrl+Shift++), collapse all (Ctrl+Shift+-), expand to
  level 1–5. The tree is virtualised: only the rows on screen are laid out, so a document with
  millions of nodes scrolls like a small one.
- **Text** (Ctrl+2): line numbers, colours, folding of every block (the arrows in the gutter).
  **Split** (Ctrl+3): both at once; selecting a node scrolls the text to its line, moving the
  cursor in the text selects the node. The mode, indent, zoom and panes belong to each tab.
- **Status bar**: the path of the selected node (`$.users[3].address.city`; click to copy),
  size, node count, flavour (JSON, JSONC, JSON5, JSON Lines), indent, cursor position.
  *Copy path* (Ctrl+Shift+C), *Copy value* (Ctrl+Alt+C), *Copy block*.
- **Errors**: a file that does not parse still opens, as text, with the line, column and reason
  in a bar and under the text; F8 jumps there. While you fix it, the tree keeps showing the last
  valid version (read-only).
- **Format** (Ctrl+Shift+F) and **Minify** (Ctrl+Shift+M), indent 2, 4 or tab, *Format with
  sorted keys*. Comments in JSONC are kept. On save the file keeps its own indentation unless you
  reformatted it.
- **Big files** (hundreds of MB): read and parsed on background threads with progress and
  *Cancel*; searching, queries, schema checks and formatting of big documents run in the
  background too. The window never freezes.
- **Typing stays instant in any size**: the text is kept in a rope (`ropey`), so a key changes
  one chunk of a few KB instead of moving the rest of the file; the editor reads the lines on
  screen straight from it, and the tree is parsed again once typing pauses. A key typed at the
  top of a 100 MB JSON takes about 1 ms (it was about 20 ms).
- **Find** (Ctrl+F) in keys and/or values, plain or regular expression, case-sensitive or not.
  Branches holding results open by themselves; F3 / Shift+F3 step through them.
- **Queries** (Ctrl+J) in their own pane: JSONPath (`$..book[?(@.price < 10)].title`, filters,
  slices, `length()`, `match()`, `=~ /re/i`) or a jq-style filter (`.users | map(select(.active))
  | group_by(.city)`, with the common builtins). Click a result to select it in the tree, or open
  all results in a new tab.
- **Table** (Ctrl+4): an array of objects as a table, columns from the union of keys, sortable by
  any column (click the header: ascending, descending, off), resizable columns, *Export CSV*.
  JSON Lines files are shown as one table.
- **Compare** (Ctrl+D): two files, or two pasted snippets, compared by structure: key order is
  not a difference, and array items are lined up (an item inserted in the middle is one
  difference, not a shift of everything after it). Added, removed and changed values are marked
  in two columns that scroll together, with a list of the differences (F7 / Shift+F7 to step) and
  *Only show differences*. *Compare with file…* (Ctrl+Shift+D) compares the current tab.
- **Value hints**: colour swatches for `#rrggbb` / `rgb()`, local time for Unix timestamps and
  ISO dates, Ctrl+click on URLs, and in the details pane (Alt+P) base64 decoded (as JSON, text or
  bytes) and JWT header, payload and times (the signature is not checked).
- **Editing**: right in the tree, edit a value (F2), rename a key (Shift+F2), add after (Insert)
  or inside (Ctrl+Insert), delete (Delete), drag and drop to move; or in the text. Undo / Redo
  (Ctrl+Z / Ctrl+Y) cover both. Only the changed bytes are rewritten, so comments and the rest of
  the formatting stay as they were.
- **JSON Lines / NDJSON** and **JSONC / JSON5** (comments, trailing commas, single quotes,
  unquoted keys, hex numbers, `Infinity` / `NaN`).
- **JSON Schema**: `$schema` is followed when present (fetched once and kept in
  `~/.cache/wjson/schemas`), and `package.json` and `tsconfig.json` use a built-in schema.
  Problems are underlined in the tree and the text, listed on hover, and Shift+F8 steps through
  them. *Validate with schema file…* picks another one.
- **Tabs**: `+` and Ctrl+T open the Start page (open, new, paste, compare, recent files),
  Ctrl+N an empty document. *Paste as new tab* (Ctrl+Shift+V) turns the clipboard into a tab. A
  saved tab can be dragged out to its own window.
- Font and colours (*View › Font and colours…*): any monospace font and size, and the background
  and text colours through `w11ui::colortheme`, as in Notepad.
- English and Vietnamese, following the system language or picked in *View › Language*. The
  menu bar can go to Plasma's Global Menu; light and dark themes follow the system.

## Code

- `src/doc.rs`: the document. Its text is the one source of truth: every edit (in the tree or the
  text) is a splice of the text plus an undo step, then a parse (on the spot for small documents,
  on a thread with a short delay for big ones). The tree state is carried over by JSON Pointer.
- `src/editor.rs`: the virtualised text editor; `src/tab.rs`: one document tab (find, query,
  schema, table state); `src/docview.rs`, `src/app.rs`: the window.
- `src/jsonpath.rs`, `src/jq.rs`, `src/search.rs`, `src/schema.rs`, `src/table.rs`,
  `src/hints.rs`, `src/edit.rs`: the features, each with its tests (`cargo test`).
- `w11ui::json` (in the submodule): the positioned JSON document (JSON, JSONC, JSON5, JSON
  Lines), paths, the writer (pretty, minify, sorted keys), colours, the structural diff and the
  tree widget. [wapi](https://github.com/xhkzeroone/wapi) uses the same colours.

## License

GPL-3.0-or-later.
