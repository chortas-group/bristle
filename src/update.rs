//! Actualización automática desde las Releases de GitHub.
//!
//! 1. Al abrir (y cuando se pulsa «Buscar actualizaciones») pregunta cuál es la última versión.
//! 2. Si hay una más nueva, el usuario decide si la descarga. Se comprueba su huella SHA-256.
//! 3. Descargada, se puede reiniciar ya o dejarlo: se instala sola al cerrar el programa.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

use eframe::egui;
use sha2::{Digest, Sha256};

use crate::util::sin_ventana;

pub const REPO: &str = "chortas-group/bristle";
const VERSION_ACTUAL: &str = env!("CARGO_PKG_VERSION");

/// Nombre del archivo de la Release que corresponde a este sistema.
fn nombre_del_archivo() -> Option<&'static str> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some("bristle-x86_64-pc-windows-msvc.exe")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("bristle-x86_64-unknown-linux-gnu")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("bristle-aarch64-apple-darwin")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("bristle-x86_64-apple-darwin")
    } else {
        None
    }
}

#[derive(Clone)]
pub enum Estado {
    Inactivo,
    Buscando,
    AlDia,
    Disponible { version: String, url: String, url_sha: Option<String> },
    Descargando { version: String },
    Lista { version: String, archivo: PathBuf },
    Error(String),
}

#[derive(Clone)]
pub struct Actualizador {
    estado: Arc<Mutex<Estado>>,
    ctx: egui::Context,
}

impl Actualizador {
    pub fn nuevo(ctx: egui::Context) -> Self {
        Self { estado: Arc::new(Mutex::new(Estado::Inactivo)), ctx }
    }

    pub fn estado(&self) -> Estado {
        self.estado.lock().map(|e| e.clone()).unwrap_or(Estado::Inactivo)
    }

    fn poner(&self, e: Estado) {
        if let Ok(mut actual) = self.estado.lock() {
            *actual = e;
        }
        self.ctx.request_repaint();
    }

    /// Pregunta a GitHub cuál es la última versión (en segundo plano).
    pub fn buscar(&self) {
        if std::env::var_os("BRISTLE_NO_UPDATE").is_some() || matches!(self.estado(), Estado::Buscando | Estado::Descargando { .. }) {
            return;
        }
        self.poner(Estado::Buscando);
        let this = self.clone();
        thread::spawn(move || {
            let e = match consultar() {
                Ok(e) => e,
                Err(m) => Estado::Error(m),
            };
            this.poner(e);
        });
    }

    /// Descarga la versión que se ha encontrado (en segundo plano).
    pub fn descargar(&self) {
        let Estado::Disponible { version, url, url_sha } = self.estado() else { return };
        self.poner(Estado::Descargando { version: version.clone() });
        let this = self.clone();
        thread::spawn(move || {
            let e = match bajar(&version, &url, url_sha.as_deref()) {
                Ok(archivo) => Estado::Lista { version, archivo },
                Err(m) => Estado::Error(m),
            };
            this.poner(e);
        });
    }

    /// Instala la versión descargada en lugar del programa actual. No lo reinicia.
    pub fn instalar(&self) -> Result<(), String> {
        let Estado::Lista { archivo, .. } = self.estado() else { return Ok(()) };
        self_replace::self_replace(&archivo).map_err(|e| format!("No se pudo instalar: {e}"))?;
        let _ = fs::remove_file(&archivo);
        self.poner(Estado::Inactivo);
        Ok(())
    }

    /// Instala y vuelve a abrir el programa. El que lo llama debe cerrar la ventana después.
    pub fn instalar_y_reiniciar(&self) -> Result<(), String> {
        self.instalar()?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        std::process::Command::new(exe).spawn().map_err(|e| format!("No se pudo reiniciar: {e}"))?;
        Ok(())
    }
}

const AGENTE: &str = concat!("bristle/", env!("CARGO_PKG_VERSION"));

/// Descarga `url` a `destino` con `curl` (viene con Windows 10+, macOS y Linux), que usa los
/// certificados del sistema: así Bristle no necesita ninguna librería de cifrado propia y
/// sigue siendo 100 % Rust. Devuelve el código HTTP.
fn curl(url: &str, destino: &Path, segundos: u64, api: bool) -> Result<u16, String> {
    let mut cmd = Command::new("curl");
    cmd.args(["-sSL", "--max-time", &segundos.to_string(), "-A", AGENTE]);
    if api {
        cmd.args(["-H", "Accept: application/vnd.github+json"]);
    }
    cmd.arg("-o").arg(destino).args(["-w", "%{http_code}", url]);
    let salida = sin_ventana(&mut cmd)
        .output()
        .map_err(|e| format!("No encuentro «curl» para comprobar actualizaciones: {e}"))?;
    let codigo = String::from_utf8_lossy(&salida.stdout).trim().parse::<u16>().unwrap_or(0);
    if codigo == 0 {
        let m = String::from_utf8_lossy(&salida.stderr).trim().to_string();
        return Err(if m.is_empty() { "Sin conexión".into() } else { m });
    }
    Ok(codigo)
}

fn consultar() -> Result<Estado, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let temporal = std::env::temp_dir().join(format!("bristle-release-{}.json", std::process::id()));
    let codigo = curl(&url, &temporal, 20, true);
    let texto = fs::read_to_string(&temporal).unwrap_or_default();
    let _ = fs::remove_file(&temporal);
    match codigo? {
        200 => {}
        // Todavía no hay ninguna versión publicada (o el repositorio es privado).
        404 => return Ok(Estado::AlDia),
        otro => return Err(format!("GitHub respondió {otro}")),
    }
    let json: serde_json::Value = serde_json::from_str(&texto).map_err(|e| format!("Respuesta no válida: {e}"))?;
    let etiqueta = json["tag_name"].as_str().ok_or("La versión no tiene nombre")?;
    let version = etiqueta.trim_start_matches('v').to_string();
    if !es_mas_nueva(&version, VERSION_ACTUAL) {
        return Ok(Estado::AlDia);
    }
    let nombre = nombre_del_archivo().ok_or("No hay versión para este sistema")?;
    let archivos = json["assets"].as_array().ok_or("La versión no tiene archivos")?;
    let buscar = |n: &str| {
        archivos
            .iter()
            .find(|a| a["name"].as_str() == Some(n))
            .and_then(|a| a["browser_download_url"].as_str())
            .map(str::to_string)
    };
    let url = buscar(nombre).ok_or("La versión no incluye el archivo para este sistema")?;
    Ok(Estado::Disponible { version, url, url_sha: buscar(&format!("{nombre}.sha256")) })
}

fn bajar(version: &str, url: &str, url_sha: Option<&str>) -> Result<PathBuf, String> {
    let mal = |e: &dyn std::fmt::Display| format!("Descarga fallida: {e}");
    let carpeta = std::env::temp_dir();

    let esperada = match url_sha {
        Some(u) => {
            let f = carpeta.join(format!("bristle-update-{version}.sha256"));
            let codigo = curl(u, &f, 30, false);
            let texto = fs::read_to_string(&f).unwrap_or_default();
            let _ = fs::remove_file(&f);
            if codigo? != 200 {
                return Err("No se pudo descargar la huella SHA-256".into());
            }
            Some(texto.split_whitespace().next().unwrap_or("").to_lowercase())
        }
        None => None,
    };

    let destino = carpeta.join(format!("bristle-update-{version}{}", if cfg!(windows) { ".exe" } else { "" }));
    let codigo = curl(url, &destino, 600, false)?;
    if codigo != 200 {
        let _ = fs::remove_file(&destino);
        return Err(format!("GitHub respondió {codigo}"));
    }

    let mut archivo = fs::File::open(&destino).map_err(|e| mal(&e))?;
    let mut huella = Sha256::new();
    let mut trozo = vec![0u8; 64 * 1024];
    loop {
        let n = archivo.read(&mut trozo).map_err(|e| mal(&e))?;
        if n == 0 {
            break;
        }
        huella.update(&trozo[..n]);
    }
    drop(archivo);

    let calculada: String = huella.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if let Some(esperada) = esperada
        && esperada != calculada
    {
        let _ = fs::remove_file(&destino);
        return Err("La descarga no coincide con su huella SHA-256: la he descartado.".into());
    }
    hacer_ejecutable(&destino);
    Ok(destino)
}
#[cfg(unix)]
fn hacer_ejecutable(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
fn hacer_ejecutable(_: &Path) {}

/// «0.10.0» es más nueva que «0.9.2».
pub fn es_mas_nueva(nueva: &str, actual: &str) -> bool {
    let partes = |v: &str| -> Vec<u64> { v.split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect() };
    partes(nueva) > partes(actual)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn compara_versiones() {
        assert!(es_mas_nueva("0.2.0", "0.1.0"));
        assert!(es_mas_nueva("0.10.0", "0.9.2"));
        assert!(es_mas_nueva("1.0.0", "0.99.9"));
        assert!(!es_mas_nueva("0.1.0", "0.1.0"));
        assert!(!es_mas_nueva("0.1.0", "0.2.0"));
    }
}
