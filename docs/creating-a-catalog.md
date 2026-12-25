# Creating a catalog

A catalog is a folder with the code to copy and a `catalog.toml` that describes it. This one has a component and the colors it uses:

```text
my-catalog/
├── catalog.toml
├── components/card.rs
└── styles/colors.rs
```

```toml
["components/card"]
description = "Box with a border and a title."
files = ["components/card.rs"]
requires = ["styles/colors"]
crates.gpui = { version = "0.3.0" }

["styles/colors"]
description = "Colors shared by the components."
files = ["styles/colors.rs"]
init = "crate::styles::colors::init(cx);"
```

`gpui-registry add card` copies both files, to `src/components/card.rs` and `src/styles/colors.rs`.

## Items

Each entry of `catalog.toml` is an item, named `kind/name`. You choose the kinds.

| Field | Contents |
| --- | --- |
| `description` | The text that `list` shows. It is the only required field. |
| `files` | The files to copy. |
| `requires` | Other items to install first, by their full name. They can be from another catalog of the project. |
| `crates` | The dependencies to add to `Cargo.toml`, with `version` and, optionally, `features`, `default-features` and `target`. |
| `init` | A line for `registry::init`, for code that has to run when the application starts. |

`target` limits a dependency to a platform, as in Cargo: `target = "cfg(windows)"`.

If the project already has a dependency, its version is kept.

`card` is short for `components/card`. If several kinds have the same name, the one in `components` is used, or else the one that requires the others.

## Files and modules

A file keeps its path inside `src`, so it has to be in a folder. Folders and files are named with letters, numbers and `_`, and the first folder cannot be `bin`, `lib` or `main`.

`gpui-registry` declares each file as a module. The code refers to other files of the catalog from the root of the application:

```rust
use crate::styles::colors;
```

To group several files in a module of your own, include its `mod.rs` in `files`. That file declares the others in its folder.

## Trying it

Use its folder in the `gpui-registry.toml` of an application, and add the item with the name of the catalog:

```toml
[catalogs]
local = "../my-catalog"
```

```sh
gpui-registry add @local/card
```

## Publishing it

### In a repository

Put `catalog.toml` at the root. On GitHub, it is used with `gpui-registry add owner/repo/card`. A tag lets applications stay on a version: `github:owner/repo#v1`.

### On a website

Serve the files with the same paths, under one address:

```text
https://example.com/ui/catalog.toml
https://example.com/ui/components/card.rs
```

`https` is required, except on `localhost`.

To restrict access, check the token that arrives with each request as `Authorization: Bearer <token>`, and respond 401 or 403 if it is not valid. Each file is a separate request, so access can vary by item.
