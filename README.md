<p align="center"><img src="logo.svg" width="128" alt="Bristle"></p>

# Bristle

Escanea tu equipo, te enseña en qué se va el espacio y te propone qué borrar. También te dice qué programas gastan más RAM y cierra los que elijas. Windows, macOS y Linux, en un único ejecutable. 100 % Rust (interfaz con egui): no hace falta ningún compilador de C para construirlo.

- **Disco:** barra por colores (sistema, apps, juegos, datos de apps, desarrollo, archivos personales, máquinas virtuales…) y propuestas agrupadas: cachés, temporales, compilaciones (`target/`, `node_modules/`), restos de programas desinstalados, versiones antiguas, archivos grandes olvidados.
- **RAM:** qué programa usa cuánto, y cerrarlos como si pulsaras la X.
- **Seguro:** no borra ni cierra nada sin que lo marques y lo confirmes; no toca el sistema operativo ni las carpetas sincronizadas como discos de la nube; no sigue enlaces simbólicos.
- **Administrador (Windows):** para lo que el sistema protege (desactivar la hibernación, limpiar componentes de Windows) hay un botón «Añadir permisos de administrador»: Windows te pide confirmación y Bristle abre una copia con permisos. Cada acción pide doble confirmación.
- **Se actualiza solo:** al abrir busca versiones nuevas; tú decides si descargarla, y puedes reiniciar ya o dejar que se instale al cerrar.

## Uso

```
bristle                    abre la ventana
bristle gui ram            abre la ventana en la pestaña de RAM
bristle scan [PATH...]     escanea en la terminal y pregunta qué borrar
bristle ram [NAME]         programas que más RAM usan, y pregunta cuáles cerrar
bristle mcp                servidor MCP para asistentes de IA (ver abajo)
-n, --dry-run             solo lista: no borra ni cierra nada
-h, --help   -V, --version
```

Con `BRISTLE_NO_UPDATE=1` no comprueba actualizaciones. Las actualizaciones usan `curl` (incluido en Windows 10+, macOS y Linux) con los certificados del sistema, y se verifican con SHA-256. En Linux la ventana usa X11 (también funciona en Wayland mediante XWayland).

## Instalar

Descarga el ejecutable de tu sistema (siempre la última versión):

| Sistema | Descarga |
|---|---|
| Windows 10/11 (64 bits) | [bristle-x86_64-pc-windows-msvc.exe](https://github.com/chortas-group/bristle/releases/latest/download/bristle-x86_64-pc-windows-msvc.exe) |
| macOS (Apple Silicon, M1 o posterior) | [bristle-aarch64-apple-darwin](https://github.com/chortas-group/bristle/releases/latest/download/bristle-aarch64-apple-darwin) |
| macOS (Intel) | [bristle-x86_64-apple-darwin](https://github.com/chortas-group/bristle/releases/latest/download/bristle-x86_64-apple-darwin) |
| Linux (64 bits) | [bristle-x86_64-unknown-linux-gnu](https://github.com/chortas-group/bristle/releases/latest/download/bristle-x86_64-unknown-linux-gnu) |

Es un único archivo: no hay instalador aparte. Ábrelo y pulsa **Instalar** (o ejecuta `bristle install`); no necesita permisos de administrador.

Los ejecutables todavía no van firmados, así que la primera vez el sistema avisa:

- **Windows:** si sale «Windows protegió tu PC», pulsa *Más información* > *Ejecutar de todas formas*.
- **macOS:** en la Terminal, `chmod +x bristle-*-apple-darwin && xattr -d com.apple.quarantine bristle-*-apple-darwin`, y ábrelo con `./bristle-aarch64-apple-darwin` (o el de Intel).
- **Linux:** `chmod +x bristle-x86_64-unknown-linux-gnu` y ábrelo.

Cada descarga tiene al lado su huella `.sha256` para comprobarla. También se puede compilar con `cargo install --path .`.

Queda instalado para tu usuario y se abre buscando su nombre:

| Sistema | Dónde queda | Cómo se abre |
|---|---|---|
| Windows | `%LOCALAPPDATA%\Programs\Bristle` | Menú Inicio; sale en Configuración > Aplicaciones |
| macOS | `~/Applications/Bristle.app` | Spotlight o Launchpad |
| Linux | `~/.local/bin/bristle` + entrada `.desktop` | El lanzador de aplicaciones |

Se desinstala desde Ajustes, con `bristle uninstall` o, en Windows, desde Configuración > Aplicaciones.

## Asistentes de IA (MCP)

`bristle mcp` convierte Bristle en un servidor [MCP](https://modelcontextprotocol.io) por stdio, para que un asistente como Claude lo use en vez de borrar archivos por su cuenta.

En **Ajustes > Asistentes de IA** se conecta con un clic a los que tengas instalados. Solo se añade o se quita la entrada `bristle`; antes se guarda una copia (`.bristle.bak`) y no se toca ningún archivo que no se pueda leer como JSON (por ejemplo, con comentarios).

| Asistente | Archivo (Windows · macOS · Linux) |
|---|---|
| Claude Code | `~/.claude.json` |
| Claude Desktop | `%APPDATA%\Claude\…` (y la copia de la Microsoft Store) · `~/Library/Application Support/Claude/…` · `~/.config/Claude/…` (`claude_desktop_config.json`) |
| Antigravity | `~/.gemini/antigravity/mcp_config.json` |
| Antigravity CLI | `~/.gemini/config/mcp_config.json` |
| Gemini CLI | `~/.gemini/settings.json` |
| Cursor | `~/.cursor/mcp.json` |
| Windsurf | `~/.codeium/windsurf/mcp_config.json` |
| VS Code (Copilot) | `%APPDATA%\Code\User\mcp.json` · `~/Library/Application Support/Code/User/mcp.json` · `~/.config/Code/User/mcp.json` |
| Codex | `~/.codex/config.toml` |

Para cualquier otro, «Copiar configuración JSON» da el bloque `mcpServers` con la ruta correcta. Al desinstalar Bristle se quita de todos los asistentes que apuntaban a él.

| Herramienta | Qué hace |
|---|---|
| `list_disks` | Discos con su espacio total, usado y libre |
| `scan_disks` | Escanea y devuelve las propuestas (grupo, motivo, tamaño, riesgo y último uso), el desglose por categorías y los consejos |
| `inspect_proposal` | Lo más grande que hay dentro de una propuesta |
| `ram_usage` | Memoria y programas que más gastan (no cierra nada) |
| `delete_proposals` | Pide borrar propuestas del último escaneo, por número |

El asistente nunca borra por sí solo: solo acepta números de propuestas que ha encontrado Bristle (nunca rutas), y Bristle abre una ventana propia donde tú aceptas o rechazas. Si la cierras o pulsas Cancelar, no se borra nada. Las barreras de siempre (nada del sistema, nada de tu carpeta personal entera, sin seguir enlaces) siguen aplicándose.
## Publicar una versión

1. Sube la versión en `Cargo.toml` (por ejemplo `0.2.0`) y haz commit.
2. `git tag v0.2.0 && git push --tags`

El flujo `release` compila los cuatro ejecutables (`bristle-x86_64-pc-windows-msvc.exe`, `bristle-x86_64-unknown-linux-gnu`, `bristle-aarch64-apple-darwin`, `bristle-x86_64-apple-darwin`) con su `.sha256`. Las instalaciones existentes los usan para actualizarse, así que no cambies esos nombres. La descarga se verifica con la huella SHA-256 antes de instalarla.

Las instalaciones consultan las Releases de este repositorio sin credenciales, así que tiene que seguir siendo público.
## Licencia

© 2026-actualidad Chortas Group. Creado por Manuel Martínez Ramón ([ch0rtas](https://github.com/ch0rtas)).

El código es visible pero **no es libre**: puedes descargar y usar Bristle gratis, también en el trabajo, y leer o auditar el código. No puedes copiarlo, reutilizarlo en otros proyectos ni publicar versiones modificadas fuera de este repositorio. Las contribuciones se hacen con *pull requests* aquí. Los nombres «Bristle» y «Chortas» y sus logotipos no se pueden usar para otros productos. Los detalles están en [LICENSE](LICENSE). Las bibliotecas de terceros que usa Bristle mantienen sus propias licencias: [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). Para permisos o dudas: admin@chortas.com.
