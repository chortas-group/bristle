//! Conectar el modo MCP de Bristle a los asistentes de IA más habituales (Claude Code, Claude
//! Desktop, Antigravity, Cursor, VS Code, Codex…), escribiendo la entrada `bristle` en su archivo
//! de configuración. Solo se toca esa entrada: el resto del archivo se conserva tal cual, en el
//! mismo orden, y antes de cambiarlo se guarda una copia (`.bristle.bak`). Si un archivo no se
//! puede leer como JSON (por ejemplo, tiene comentarios), no se toca.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// El nombre con el que sale en los asistentes.
const ENTRADA: &str = "bristle";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Formato {
    /// `{"mcpServers": {"bristle": {"command": …, "args": ["mcp"]}}}` (con `"type": "stdio"` si `tipo`).
    Json { clave: &'static str, tipo: bool },
    /// `[mcp_servers.bristle]` en un config.toml (Codex).
    Toml,
}

#[derive(Clone, Debug)]
pub struct Cliente {
    pub nombre: &'static str,
    /// Dónde está su configuración (a veces más de un sitio, como Claude Desktop de la Store).
    archivos: Vec<PathBuf>,
    /// Hay señales de que está instalado (su carpeta de configuración existe).
    pub detectado: bool,
    formato: Formato,
}

/// Las carpetas base de las que cuelgan las configuraciones (aparte para poder probarlo).
pub struct Bases {
    pub casa: PathBuf,
    /// Windows: %APPDATA%. macOS: ~/Library/Application Support. Linux: ~/.config.
    pub config: PathBuf,
    /// Solo Windows: %LOCALAPPDATA% (las apps de la Store guardan aquí su copia).
    pub local: Option<PathBuf>,
}

impl Bases {
    pub fn del_sistema() -> Option<Self> {
        let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
        let casa = var(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
        let config = if cfg!(windows) {
            var("APPDATA").unwrap_or_else(|| casa.join("AppData").join("Roaming"))
        } else if cfg!(target_os = "macos") {
            casa.join("Library").join("Application Support")
        } else {
            var("XDG_CONFIG_HOME").unwrap_or_else(|| casa.join(".config"))
        };
        let local = if cfg!(windows) { Some(var("LOCALAPPDATA").unwrap_or_else(|| casa.join("AppData").join("Local"))) } else { None };
        Some(Bases { casa, config, local })
    }
}

pub fn clientes() -> Vec<Cliente> {
    Bases::del_sistema().map(|b| clientes_en(&b)).unwrap_or_default()
}

pub fn clientes_en(b: &Bases) -> Vec<Cliente> {
    let c = &b.casa;
    let mcp = Formato::Json { clave: "mcpServers", tipo: false };
    let existe = |p: &Path| p.exists();

    // Claude Desktop: el sitio normal y, si viene de la Microsoft Store, su copia virtualizada.
    let mut claude_desktop = vec![b.config.join("Claude").join("claude_desktop_config.json")];
    if let Some(local) = &b.local
        && let Ok(paquetes) = fs::read_dir(local.join("Packages"))
    {
        for p in paquetes.flatten() {
            if p.file_name().to_string_lossy().starts_with("Claude_") {
                claude_desktop.push(p.path().join("LocalCache").join("Roaming").join("Claude").join("claude_desktop_config.json"));
            }
        }
    }
    let desktop_detectado = claude_desktop.iter().any(|a| a.parent().is_some_and(existe));

    let mut v = vec![
        Cliente {
            nombre: "Claude Code",
            archivos: vec![c.join(".claude.json")],
            detectado: existe(&c.join(".claude.json")) || existe(&c.join(".claude")),
            formato: Formato::Json { clave: "mcpServers", tipo: true },
        },
        Cliente { nombre: "Claude Desktop", archivos: claude_desktop, detectado: desktop_detectado, formato: mcp },
        Cliente {
            nombre: "Antigravity",
            archivos: vec![c.join(".gemini").join("antigravity").join("mcp_config.json")],
            detectado: existe(&c.join(".gemini").join("antigravity")),
            formato: mcp,
        },
        Cliente {
            nombre: "Antigravity CLI",
            archivos: vec![c.join(".gemini").join("config").join("mcp_config.json")],
            detectado: existe(&c.join(".gemini").join("config")),
            formato: mcp,
        },
        Cliente {
            nombre: "Gemini CLI",
            archivos: vec![c.join(".gemini").join("settings.json")],
            // ~/.gemini también lo crea Antigravity: solo cuenta si ya hay settings.json.
            detectado: existe(&c.join(".gemini").join("settings.json")),
            formato: mcp,
        },
        Cliente {
            nombre: "Cursor",
            archivos: vec![c.join(".cursor").join("mcp.json")],
            detectado: existe(&c.join(".cursor")),
            formato: mcp,
        },
        Cliente {
            nombre: "Windsurf",
            archivos: vec![c.join(".codeium").join("windsurf").join("mcp_config.json")],
            detectado: existe(&c.join(".codeium").join("windsurf")),
            formato: mcp,
        },
        Cliente {
            nombre: "VS Code (Copilot)",
            archivos: vec![b.config.join("Code").join("User").join("mcp.json")],
            detectado: existe(&b.config.join("Code").join("User")),
            formato: Formato::Json { clave: "servers", tipo: true },
        },
        Cliente {
            nombre: "Codex",
            archivos: vec![c.join(".codex").join("config.toml")],
            detectado: existe(&c.join(".codex")),
            formato: Formato::Toml,
        },
    ];
    // Primero los que hay en este equipo.
    v.sort_by_key(|c| !c.detectado);
    v
}

impl Cliente {
    /// ¿Tiene ya la entrada de Bristle?
    pub fn conectado(&self) -> bool {
        self.archivos.iter().any(|a| match self.formato {
            Formato::Json { clave, .. } => leer_json(a).ok().flatten().is_some_and(|d| d[clave].get(ENTRADA).is_some()),
            Formato::Toml => fs::read_to_string(a).is_ok_and(|t| t.lines().any(|l| es_cabecera_nuestra(l.trim()))),
        })
    }

    /// Añade (o actualiza) la entrada de Bristle apuntando a `exe`.
    pub fn conectar(&self, exe: &Path) -> Result<String, String> {
        let exe = exe.to_string_lossy().into_owned();
        for a in self.escribibles() {
            match self.formato {
                Formato::Json { clave, tipo } => {
                    let mut e = json!({ "command": exe, "args": ["mcp"] });
                    if tipo {
                        e = json!({ "type": "stdio", "command": exe, "args": ["mcp"] });
                    }
                    editar_json(&a, clave, Some(e))?;
                }
                Formato::Toml => editar_toml(&a, Some(&exe))?,
            }
        }
        Ok(format!("Conectado a {}. Reinícialo (o recarga sus servidores MCP) para que vea Bristle.", self.nombre))
    }

    /// Quita la entrada de Bristle (el resto del archivo no se toca).
    pub fn quitar(&self) -> Result<String, String> {
        for a in &self.archivos {
            match self.formato {
                Formato::Json { clave, .. } => editar_json(a, clave, None)?,
                Formato::Toml => editar_toml(a, None)?,
            }
        }
        Ok(format!("Quitado de {}.", self.nombre))
    }

    /// ¿La entrada de Bristle apunta a este ejecutable?
    fn apunta_a(&self, exe: &str) -> bool {
        self.archivos.iter().any(|a| match self.formato {
            Formato::Json { clave, .. } => {
                leer_json(a).ok().flatten().is_some_and(|d| d[clave][ENTRADA]["command"].as_str() == Some(exe))
            }
            Formato::Toml => fs::read_to_string(a).is_ok_and(|t| t.contains(exe)),
        })
    }

    /// Dónde escribir: los archivos cuya carpeta ya existe (o el primero, si no existe ninguna).
    fn escribibles(&self) -> Vec<PathBuf> {
        let hay: Vec<PathBuf> = self.archivos.iter().filter(|a| a.parent().is_some_and(Path::exists)).cloned().collect();
        if hay.is_empty() { self.archivos.iter().take(1).cloned().collect() } else { hay }
    }
}

/// Al desinstalar: quita Bristle de los asistentes que apuntan a la copia instalada.
pub fn quitar_de_todos(exe: &Path) {
    let exe = exe.to_string_lossy();
    for c in clientes() {
        if c.apunta_a(&exe) {
            let _ = c.quitar();
        }
    }
}

/// Ok(None) si el archivo no existe o está vacío.
fn leer_json(ruta: &Path) -> Result<Option<Value>, String> {
    let Ok(texto) = fs::read_to_string(ruta) else { return Ok(None) };
    let texto = texto.trim_start_matches('\u{feff}');
    if texto.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str(texto).map(Some).map_err(|_| {
        format!(
            "No sé leer {} (puede que tenga comentarios). No lo toco: añádelo a mano con «Copiar configuración JSON».",
            ruta.display()
        )
    })
}

/// Pone (`Some`) o quita (`None`) la entrada de Bristle dentro de `clave`.
fn editar_json(ruta: &Path, clave: &str, valor: Option<Value>) -> Result<(), String> {
    let mut doc = match leer_json(ruta)? {
        Some(d) => d,
        None if valor.is_none() => return Ok(()),
        None => json!({}),
    };
    let raiz = doc.as_object_mut().ok_or(format!("{} no tiene el formato esperado. No lo toco.", ruta.display()))?;
    match valor {
        Some(v) => {
            let servidores = raiz.entry(clave).or_insert_with(|| json!({}));
            let servidores =
                servidores.as_object_mut().ok_or(format!("En {}, «{clave}» no tiene el formato esperado. No lo toco.", ruta.display()))?;
            servidores.insert(ENTRADA.to_string(), v);
        }
        None => {
            let quitado = raiz.get_mut(clave).and_then(Value::as_object_mut).and_then(|s| s.remove(ENTRADA));
            if quitado.is_none() {
                return Ok(());
            }
        }
    }
    let texto = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())? + "\n";
    guardar(ruta, &texto)
}

fn es_cabecera_nuestra(linea: &str) -> bool {
    linea == format!("[mcp_servers.{ENTRADA}]") || linea.starts_with(&format!("[mcp_servers.{ENTRADA}."))
}

/// Pone (`Some(exe)`) o quita (`None`) la tabla `[mcp_servers.bristle]` de un config.toml,
/// sin tocar el resto del texto.
fn editar_toml(ruta: &Path, exe: Option<&str>) -> Result<(), String> {
    let original = fs::read_to_string(ruta).unwrap_or_default();
    // Fuera nuestras tablas: desde su cabecera hasta la siguiente cabecera que no sea nuestra.
    let mut lineas = Vec::new();
    let mut dentro = false;
    for l in original.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            dentro = es_cabecera_nuestra(t);
        }
        if !dentro {
            lineas.push(l);
        }
    }
    let mut texto = lineas.join("\n").trim_end().to_string();
    if let Some(exe) = exe {
        // Cadena literal de TOML (sin escapes) salvo que la ruta tenga comillas simples.
        let comando = if exe.contains('\'') { format!("\"{}\"", exe.replace('\\', "\\\\").replace('"', "\\\"")) } else { format!("'{exe}'") };
        if !texto.is_empty() {
            texto.push_str("\n\n");
        }
        texto.push_str(&format!("[mcp_servers.{ENTRADA}]\ncommand = {comando}\nargs = [\"mcp\"]"));
    } else if texto == original.trim_end() {
        return Ok(());
    }
    texto.push('\n');
    guardar(ruta, &texto)
}

/// Guarda con una copia de seguridad del anterior y sin dejar nunca un archivo a medias.
fn guardar(ruta: &Path, texto: &str) -> Result<(), String> {
    if let Some(dir) = ruta.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("No puedo crear {}: {e}", dir.display()))?;
    }
    if ruta.exists() {
        let copia = PathBuf::from(format!("{}.bristle.bak", ruta.display()));
        fs::copy(ruta, &copia).map_err(|e| format!("No puedo guardar la copia de {}: {e}", ruta.display()))?;
    }
    let temporal = PathBuf::from(format!("{}.bristle.tmp", ruta.display()));
    fs::write(&temporal, texto).map_err(|e| format!("No puedo escribir {}: {e}", ruta.display()))?;
    fs::rename(&temporal, ruta).map_err(|e| {
        let _ = fs::remove_file(&temporal);
        format!("No puedo escribir {}: {e}", ruta.display())
    })
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn carpeta(nombre: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bristle-prueba-{nombre}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn json_conserva_lo_demas_y_se_quita_limpio() {
        let d = carpeta("json");
        let a = d.join("mcp.json");
        fs::write(&a, r#"{"zeta": 1, "mcpServers": {"otro": {"command": "x"}}, "alfa": [1, 2]}"#).unwrap();
        let c = Cliente { nombre: "Prueba", archivos: vec![a.clone()], detectado: true, formato: Formato::Json { clave: "mcpServers", tipo: false } };
        assert!(!c.conectado());
        c.conectar(Path::new(r"C:\Programas\Bristle\bristle.exe")).unwrap();
        assert!(c.conectado());
        let doc: Value = serde_json::from_str(&fs::read_to_string(&a).unwrap()).unwrap();
        assert_eq!(doc["mcpServers"]["bristle"]["command"], r"C:\Programas\Bristle\bristle.exe");
        assert_eq!(doc["mcpServers"]["otro"]["command"], "x");
        // El orden de las claves se conserva.
        let claves: Vec<&String> = doc.as_object().unwrap().keys().collect();
        assert_eq!(claves, ["zeta", "mcpServers", "alfa"]);
        assert!(d.join("mcp.json.bristle.bak").exists());
        c.quitar().unwrap();
        assert!(!c.conectado());
        let doc: Value = serde_json::from_str(&fs::read_to_string(&a).unwrap()).unwrap();
        assert_eq!(doc["mcpServers"]["otro"]["command"], "x");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn json_con_comentarios_no_se_toca() {
        let d = carpeta("jsonc");
        let a = d.join("mcp.json");
        let original = "{\n  // mis servidores\n  \"servers\": {}\n}";
        fs::write(&a, original).unwrap();
        let c = Cliente { nombre: "VS Code", archivos: vec![a.clone()], detectado: true, formato: Formato::Json { clave: "servers", tipo: true } };
        assert!(c.conectar(Path::new("/usr/bin/bristle")).is_err());
        assert_eq!(fs::read_to_string(&a).unwrap(), original);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn toml_de_codex() {
        let d = carpeta("toml");
        let a = d.join("config.toml");
        fs::write(&a, "model = \"o3\"\n\n[mcp_servers.otro]\ncommand = \"npx\"\n").unwrap();
        let c = Cliente { nombre: "Codex", archivos: vec![a.clone()], detectado: true, formato: Formato::Toml };
        c.conectar(Path::new(r"C:\Bristle\bristle.exe")).unwrap();
        c.conectar(Path::new(r"C:\Bristle\bristle.exe")).unwrap(); // dos veces: no se duplica
        let t = fs::read_to_string(&a).unwrap();
        assert_eq!(t.matches("[mcp_servers.bristle]").count(), 1);
        assert!(t.contains(r"command = 'C:\Bristle\bristle.exe'"));
        assert!(t.contains("[mcp_servers.otro]") && t.starts_with("model = \"o3\""));
        c.quitar().unwrap();
        assert_eq!(fs::read_to_string(&a).unwrap(), "model = \"o3\"\n\n[mcp_servers.otro]\ncommand = \"npx\"\n");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn deteccion_por_carpetas() {
        let d = carpeta("bases");
        fs::create_dir_all(d.join(".cursor")).unwrap();
        fs::create_dir_all(d.join(".gemini").join("antigravity")).unwrap();
        let b = Bases { casa: d.clone(), config: d.join("cfg"), local: None };
        let cs = clientes_en(&b);
        let detectados: Vec<&str> = cs.iter().filter(|c| c.detectado).map(|c| c.nombre).collect();
        assert_eq!(detectados, ["Antigravity", "Cursor"]);
        // Conectar Cursor crea su mcp.json dentro de ~/.cursor.
        cs.iter().find(|c| c.nombre == "Cursor").unwrap().conectar(Path::new("/opt/bristle")).unwrap();
        assert!(d.join(".cursor").join("mcp.json").exists());
        let _ = fs::remove_dir_all(&d);
    }
}
