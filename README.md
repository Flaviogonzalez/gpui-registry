# gpui-registry

Copia componentes de [GPUI](https://github.com/zed-industries/gpui) a `src/ui`, al estilo de shadcn/ui.

```sh
cargo install --path .
```

## Catálogos

Se declaran en `gpui-registry.toml`, junto al `Cargo.toml` de la aplicación:

```toml
[catalogs]
base = "github:dueño/gpui-catalog"
acme = "../acme-ui"
pago = { url = "https://ui.ejemplo.com/r", token = "EJEMPLO_TOKEN" }
```

- **Git:** `github:dueño/repo` o una dirección `https://`, `ssh://`, `git@` o `file://`. Admite `#rama` o `#etiqueta`, y usa las credenciales de `git`.
- **Carpeta:** una ruta relativa al proyecto.
- **Página:** [`{ url, token }`](#catálogo-en-una-página).

Si varios catálogos tienen el mismo ítem, se usa el ya instalado; si no hay, el del primer catálogo de la lista.

## Comandos

```sh
gpui-registry list
gpui-registry add button input
gpui-registry add @acme/button
gpui-registry add dueño/repo/button
gpui-registry diff
```

`add` copia los ítems con sus requisitos, declara los módulos, agrega las dependencias y corre `cargo check`. Los archivos modificados se conservan, salvo con `--overwrite`.

Con `dueño/repo/item`, `add` también declara el catálogo en `gpui-registry.toml`.

Si un ítem necesita inicializarse, `add` agrega su llamada a `ui::init`, en `src/ui/mod.rs`. La aplicación la llama antes de abrir ventanas:

```rust
ui::init(cx);
```

### Diferencias

`diff` agrupa las diferencias según quién cambió el archivo desde que se instaló: el catálogo, el proyecto o ambos. Las líneas con `+` son del catálogo y las líneas con `-`, del proyecto.

`add --overwrite` reemplaza los archivos del ítem y los de sus requisitos.

`gpui-registry.lock` guarda el catálogo de cada ítem y el hash de cada archivo al instalarse.

## Formato de un catálogo

Es una carpeta o un repo con un `catalog.toml` en la raíz:

```toml
["themes/acme"]
description = "Tema de Acme."
files = ["themes/acme.rs"]
requires = ["styles/tokens"]
init = "themes::acme::acme().set(cx);"

["crates/unicode-bidi"]
description = "Dirección de escritura de cada carácter."
crates.unicode-bidi = { version = "0.3" }
```

Cada ítem se llama `tipo/nombre`, con cualquier tipo. Solo `description` es obligatorio.

- `files`: archivos que se copian a `src/ui`, con la misma ruta. Los de una carpeta que incluye su `mod.rs` se declaran ahí; el resto los declara `add`.
- `requires`: ítems que se instalan antes, de cualquier catálogo del proyecto.
- `crates`: dependencias de Cargo, con `version`, `features`, `default-features` y `target` (`cfg(windows)`), que la limita a un sistema.
- `init`: línea para `ui::init`, con rutas desde `src/ui`.

`button` equivale a `components/button`. Si varios tipos comparten el nombre, se elige el que requiere a los demás.

### Catálogo en una página

La página sirve los archivos del catálogo desde `url`, empezando por `<url>/catalog.toml`. Requiere `https`, salvo en `localhost`.

`token` es opcional y contiene el nombre de una variable de entorno. Su valor se envía en cada pedido como `Authorization: Bearer <token>`. El servidor responde 200 con el archivo, o 401 o 403 si falta permiso.

Cada archivo se pide por separado, así que el permiso puede variar por ítem.

## Licencia

Apache-2.0. Cada catálogo tiene la suya.
