# gpui-registry

Copia código de catálogos de [GPUI](https://github.com/zed-industries/gpui) al proyecto, al estilo de shadcn/ui: queda en `src/ui` y se edita como cualquier otro. El programa no trae componentes; salen de los catálogos que indique cada aplicación.

## Uso

```sh
cargo install --path .
```

Junto al `Cargo.toml` de la aplicación, `gpui-registry.toml` indica los catálogos:

```toml
[catalogs]
base = "github:dueño/gpui-catalog"
acme = "../acme-ui"
```

Cada uno puede ser:

- `github:dueño/repo`;
- una dirección de git (`https://`, `ssh://`, `git@` o `file://`);
- una carpeta, relativa al proyecto.

Los dos primeros admiten `#rama` o `#etiqueta`. Se bajan con `git` en cada comando, con el acceso que ya tenga configurado.

```sh
gpui-registry list
gpui-registry add button input
gpui-registry add @acme/button
gpui-registry add dueño/repo/button
gpui-registry diff
```

`add` copia los ítems y lo que necesitan, declara los módulos, agrega las dependencias que falten y corre `cargo check`. No pisa los archivos modificados, salvo con `--overwrite`.

Algunos ítems necesitan registrar algo al arrancar, como las teclas del input. `add` junta esas llamadas en `ui::init`, dentro de `src/ui/mod.rs`, y la aplicación la llama una sola vez antes de abrir ventanas:

```rust
ui::init(cx);
```

La función se puede editar: `add` solo suma al final las líneas de los ítems nuevos. Si falta la de uno que ya estaba, avisa sin reponerla.

`diff` compara lo instalado con los catálogos. Las líneas con `+` son las que traería `add --overwrite`.

### Cómo se nombra un ítem

- `button` o `components/button`: del primer catálogo que lo tenga.
- `@acme/button`: del catálogo declarado como `acme`.
- `dueño/repo/button`: de ese repo de GitHub, sin declararlo antes. `add` lo agrega al final de `gpui-registry.toml`, y crea el archivo si falta.

## Varios catálogos

Un ítem puede necesitar otros de cualquier catálogo del proyecto. Cuando varios tienen el mismo, se usa:

1. el que se pida, como en `@acme/button`;
2. si no, el que ya esté instalado;
3. si no, el primero de `gpui-registry.toml`.

`gpui-registry.lock` anota de qué catálogo salió cada ítem. Conviene subirlo al repo junto con el código.

## Hacer un catálogo

Es una carpeta o un repo con un `catalog.toml` en la raíz. Cada entrada se llama `tipo/nombre`, con una sola barra, y todos los campos son opcionales salvo `description`:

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

- `files`: rutas dentro del catálogo; en el proyecto quedan igual, dentro de `src/ui`.
- `requires`: ítems que se instalan antes.
- `crates`: dependencias de Cargo, con `version` y `features`.
- `init`: línea que `add` suma a `ui::init`, con la ruta desde `src/ui`.

El tipo es libre y solo agrupa. En `add`, `button` alcanza para `components/button`; si hay varios tipos con ese nombre, se usa el que ya incluya a los demás.

## Licencia

Apache-2.0. Cada catálogo tiene la suya.
