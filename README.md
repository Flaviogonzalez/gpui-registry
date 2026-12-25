# gpui-registry

A command-line tool that copies components into applications built with [GPUI](https://github.com/zed-industries/gpui), the Rust UI framework of the Zed editor. It brings the way [shadcn/ui](https://ui.shadcn.com) works to Rust: the code is copied into your project, and you can change any part of it.

```sh
gpui-registry add button dialog
```

- **Your code.** Components are regular files in `src`.
- **Updates that keep your changes.** `add` updates the files you have not edited, and `diff` shows what changed in the others.
- **Any source.** Components come from catalogs, which can be a GitHub repository, a folder or a website, public or private.

## Install

It requires the latest stable Rust, and `git`.

```sh
cargo install gpui-registry
```

## Quick start

```sh
cargo new my-app
cd my-app
gpui-registry init
cargo run
```

This opens a window with a button. `init` sets up [gpui-catalog](https://github.com/Flaviogonzalez/gpui-catalog), the default catalog, copies the button and what it needs, adds the dependencies to `Cargo.toml`, and writes a `src/main.rs` that uses them.

From there, see what else is available and add it:

```sh
gpui-registry list
gpui-registry add input
```

Each component is a module of your application:

```rust
use crate::components::button::Button;

Button::new("save").child("Save")
```

### In an existing application

Run `gpui-registry init` in its folder. Your `src/main.rs` is kept, and only gets the `mod` lines of the new modules. If there is a `src/lib.rs`, the lines go there.

Then add this line by hand, before the application opens its windows:

```rust
registry::init(cx);
```

The default catalog needs one more change, described in [its README](https://github.com/Flaviogonzalez/gpui-catalog#readme).

## Commands

| Command | What it does |
| --- | --- |
| `init` | Sets up the project with the default catalog. |
| `init <catalog>` | Sets up the project with another catalog, without copying anything. |
| `list` | Shows what the catalogs of the project have. |
| `add <name>...` | Copies components and everything they need. Those already installed are updated. |
| `add` | Updates everything installed. |
| `diff [name]...` | Compares the project with the catalogs. |

Options of `add`:

- `--overwrite` also replaces the files you have edited, including those of the components it needs.
- `--no-check` skips `cargo check`, which runs at the end to confirm that the project compiles. `init` accepts it too.

`diff` groups the changes by who made them: the project, the catalog, or both. Lines with `-` are from the project, and lines with `+` from the catalog.

## Files

| File | Contents | Edited by hand |
| --- | --- | --- |
| Folders in `src` | The copied code. They can also have files of your own. | Optional |
| `src/registry.rs` | `registry::init`, which prepares the components when the application starts. | Optional |
| `gpui-registry.toml` | The catalogs of the project. | To use [other catalogs](#catalogs) |
| `gpui-registry.lock` | What is installed, and the original version of each file, to know which ones you have edited. | No |

`add` keeps the modules and `registry::init` up to date. Commit all of these files to version control.

## Catalogs

A catalog is a collection of code to copy: components, themes, business logic or any other Rust module. Each one chooses the folders of `src` it uses. If one of your files has the same name, yours is kept.

To add something from a catalog on GitHub, write its owner, repository and name:

```sh
gpui-registry add owner/repo/button
```

This also saves the catalog in `gpui-registry.toml`. That file can be edited to give catalogs a short name, or to use other sources:

```toml
[catalogs]
base = "github:Flaviogonzalez/gpui-catalog"
acme = "github:acme/ui#v1"
team = "git@git.example.com:team/ui.git"
local = "../my-catalog"
web = { url = "https://example.com/ui", token = "EXAMPLE_TOKEN" }
```

- **Git repositories** can end with `#` and a branch or tag. Private ones use the access that `git` has on your computer.
- **Folders** are relative to the project.
- **Websites** can require a token. `token` is the name of the environment variable that contains it.

With a short name, use `@`:

```sh
gpui-registry add @acme/button
```

Without a catalog, `add button` updates it from the catalog it came from. If it is not installed, the first catalog in the file that has it is used.

To make your own, see [Creating a catalog](docs/creating-a-catalog.md).

## Security

The code of a catalog runs as part of your application, like any dependency. `add` and `init` also run `cargo check`, which executes the build scripts and macros of the dependencies on your computer. Use `--no-check` to review the code first, and keep in mind that editors with Rust support may run `cargo check` on their own.

A catalog can only add `.rs` files inside folders of `src`, `mod` lines, lines in `registry::init`, and dependencies from crates.io. It cannot replace `src/main.rs`, `src/lib.rs` or the files in `src/bin`.

## License

[MIT](LICENSE). The code copied from a catalog has the license of that catalog.
