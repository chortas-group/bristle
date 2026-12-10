<p align="center"><img src="logo.svg" width="128" alt="Sweepr"></p>

# Sweepr

Escanea tu equipo, te enseña en qué se va el espacio y te propone qué borrar. También te dice qué programas gastan más RAM y cierra los que elijas. Windows, macOS y Linux, en un único ejecutable. 100 % Rust (interfaz con egui): no hace falta ningún compilador de C para construirlo.

- **Disco:** barra por colores (sistema, apps, juegos, datos de apps, desarrollo, archivos personales, máquinas virtuales…) y propuestas agrupadas: cachés, temporales, compilaciones (`target/`, `node_modules/`), restos de programas desinstalados, versiones antiguas, archivos grandes olvidados.
- **RAM:** qué programa usa cuánto, y cerrarlos como si pulsaras la X.
- **Seguro:** no borra ni cierra nada sin que lo marques y lo confirmes; no toca el sistema operativo ni las carpetas sincronizadas como discos de la nube; no sigue enlaces simbólicos.
- **Administrador (Windows):** para lo que el sistema protege (desactivar la hibernación, limpiar componentes de Windows) hay un botón «Añadir permisos de administrador»: Windows te pide confirmación y Sweepr abre una copia con permisos. Cada acción pide doble confirmación.
- **Se actualiza solo:** al abrir busca versiones nuevas; tú decides si descargarla, y puedes reiniciar ya o dejar que se instale al cerrar.

## Uso

```
sweepr                    abre la ventana
sweepr gui ram            abre la ventana en la pestaña de RAM
sweepr scan [PATH...]     escanea en la terminal y pregunta qué borrar
sweepr ram [NAME]         programas que más RAM usan, y pregunta cuáles cerrar
-n, --dry-run             solo lista: no borra ni cierra nada
-h, --help   -V, --version
```

Con `SWEEPR_NO_UPDATE=1` no comprueba actualizaciones. Las actualizaciones usan `curl` (incluido en Windows 10+, macOS y Linux) con los certificados del sistema, y se verifican con SHA-256. En Linux la ventana usa X11 (también funciona en Wayland mediante XWayland).

## Instalar

Descarga el ejecutable de tu sistema desde *Releases*, o con Rust: `cargo install --path .`

## Publicar una versión

1. Sube la versión en `Cargo.toml` (por ejemplo `0.2.0`) y haz commit.
2. `git tag v0.2.0 && git push --tags`

El flujo `release` compila los cuatro ejecutables (`sweepr-x86_64-pc-windows-msvc.exe`, `sweepr-x86_64-unknown-linux-gnu`, `sweepr-aarch64-apple-darwin`, `sweepr-x86_64-apple-darwin`) con su `.sha256`. Las instalaciones existentes los usan para actualizarse, así que no cambies esos nombres. La descarga se verifica con la huella SHA-256 antes de instalarla.

> El repositorio debe ser **público** para que las instalaciones puedan consultar las Releases sin credenciales. Mientras sea privado, el comprobador de actualizaciones dirá «Estás al día».