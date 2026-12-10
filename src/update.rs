//! Actualización automática desde las Releases de GitHub.
//!
//! 1. Al abrir (y cuando se pulsa «Buscar actualizaciones») pregunta cuál es la última versión.
//! 2. Si hay una más nueva, el usuario decide si la descarga. Se comprueba su huella SHA-256.
//! 3. Descargada, se puede reiniciar ya o dejarlo: se instala sola al cerrar el programa.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use eframe::egui;
use sha2::{Digest, Sha256};

pub const REPO: &str = "chortas-group/sweepr";
const VERSION_ACTUAL: &str = env!("CARGO_PKG_VERSION");

/// Nombre del archivo de la Release que corresponde a este sistema.
fn nombre_del_archivo() -> Option<&'static str> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some("sweepr-x86_64-pc-windows-msvc.exe")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("sweepr-x86_64-unknown-linux-gnu")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("sweepr-aarch64-apple-darwin")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("sweepr-x86_64-apple-darwin")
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
        if std::env::var_os("SWEEPR_NO_UPDATE").is_some() || matches!(self.estado(), Estado::Buscando | Estado::Descargando { .. }) {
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

fn agente(segundos: u64) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(segundos))).build().into()
}

fn consultar() -> Result<Estado, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let respuesta = agente(20)
        .get(&url)
        .header("User-Agent", concat!("sweepr/", env!("CARGO_PKG_VERSION")))
        .header("Accept", "application/vnd.github+json")
        .call();
    let mut respuesta = match respuesta {
        Ok(r) => r,
        // Todavía no hay ninguna versión publicada (o el repositorio es privado).
        Err(ureq::Error::StatusCode(404)) => return Ok(Estado::AlDia),
        Err(e) => return Err(format!("No se pudo comprobar: {e}")),
    };
    let texto = respuesta.body_mut().read_to_string().map_err(|e| format!("Respuesta no válida: {e}"))?;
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
    let agente = agente(600);
    let ua = concat!("sweepr/", env!("CARGO_PKG_VERSION"));

    let esperada = match url_sha {
        Some(u) => {
            let texto = agente.get(u).header("User-Agent", ua).call().map_err(|e| mal(&e))?.body_mut().read_to_string().map_err(|e| mal(&e))?;
            Some(texto.split_whitespace().next().unwrap_or("").to_lowercase())
        }
        None => None,
    };

    let destino = std::env::temp_dir().join(format!("sweepr-update-{version}{}", if cfg!(windows) { ".exe" } else { "" }));
    let mut cuerpo = agente.get(url).header("User-Agent", ua).call().map_err(|e| mal(&e))?.into_body();
    let mut lector = cuerpo.with_config().limit(500 * 1024 * 1024).reader();
    let mut archivo = fs::File::create(&destino).map_err(|e| mal(&e))?;
    let mut huella = Sha256::new();
    let mut trozo = vec![0u8; 64 * 1024];
    loop {
        let n = lector.read(&mut trozo).map_err(|e| mal(&e))?;
        if n == 0 {
            break;
        }
        huella.update(&trozo[..n]);
        archivo.write_all(&trozo[..n]).map_err(|e| mal(&e))?;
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
