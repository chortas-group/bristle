//! Qué programas hay instalados, para reconocer los restos de los que ya no están.
//!
//! Junta los nombres de todo lo que parece instalado (registro de Windows, apps de macOS,
//! accesos de escritorio de Linux, carpetas de programas, ejecutables del PATH y procesos
//! abiertos). Si el nombre de una carpeta de datos no se parece a nada de eso, es un
//! posible resto. Ante la duda, se considera instalado: preferimos no proponer a proponer mal.

use std::collections::BTreeSet;
use std::env;
use std::fs;

use crate::escaneo::{Raiz, buscar};
use crate::util::{Lugares, MB};

/// Palabras que no dicen de qué programa se trata.
const GENERICAS: &[&str] = &[
    "app", "apps", "application", "applications", "data", "local", "locallow", "roaming", "user", "users", "cache",
    "caches", "config", "settings", "software", "inc", "llc", "ltd", "corp", "corporation", "com", "org", "net",
    "the", "and", "for", "desktop", "launcher", "helper", "service", "services", "update", "updater", "installer",
    "setup", "temp", "tmp", "logs", "log", "files", "file", "program", "programs", "microsoft", "windows", "google",
    "apple", "default", "common", "shared", "runtime", "tools", "tool", "game", "games", "studio", "client", "server",
    "support", "storage", "share", "state", "packages", "package", "plugin", "plugins", "extensions", "x64", "x86",
    "win", "win32", "win64", "amd64", "bin", "lib", "new", "old", "backup", "group", "containers", "library",
];

pub struct Instalados {
    palabras: BTreeSet<String>,
    todo: String,
}

impl Instalados {
    pub fn detectar(raices: &[Raiz], lugares: &Lugares) -> Self {
        let mut nombres: Vec<String> = Vec::new();
        registro_de_windows(&mut nombres);
        apps_de_mac(raices, lugares, &mut nombres);
        escritorio_de_linux(&mut nombres);
        carpetas_de_programas(raices, lugares, &mut nombres);
        ejecutables_del_path(&mut nombres);
        procesos(&mut nombres);

        let mut palabras = BTreeSet::new();
        for n in &nombres {
            palabras.extend(palabras_de(n));
            let junto = juntar(n);
            if junto.len() >= 3 {
                palabras.insert(junto);
            }
        }
        let todo = palabras.iter().cloned().collect::<Vec<_>>().join(" ");
        Self { palabras, todo }
    }

    /// ¿Hay algo instalado que se parezca a este nombre de carpeta?
    pub fn reconoce(&self, carpeta: &str) -> bool {
        let propias = palabras_de(carpeta);
        if propias.is_empty() {
            return true; // Nombre genérico o muy corto: mejor no tocar.
        }
        let junto = juntar(carpeta);
        propias.iter().any(|p| self.todo.contains(p.as_str()))
            || self.palabras.iter().any(|w| w.len() >= 4 && junto.contains(w.as_str()))
    }

    #[cfg(test)]
    fn de(nombres: &[&str]) -> Self {
        let mut palabras = BTreeSet::new();
        for n in nombres {
            palabras.extend(palabras_de(n));
            palabras.insert(juntar(n));
        }
        let todo = palabras.iter().cloned().collect::<Vec<_>>().join(" ");
        Self { palabras, todo }
    }
}

/// "GitHubDesktop 2.1" → ["git", "hub"]; "IntelliJIdea" → ["intelli", "idea"].
fn palabras_de(texto: &str) -> Vec<String> {
    let letras: Vec<char> = texto.chars().collect();
    let mut out = Vec::new();
    let mut actual = String::new();
    for (i, &c) in letras.iter().enumerate() {
        if !c.is_alphanumeric() {
            empujar(&mut out, &mut actual);
            continue;
        }
        // Corta en los cambios de minúscula a Mayúscula, y en «JIdea» antes de la «I».
        if c.is_uppercase() && i > 0 {
            let antes = letras[i - 1];
            let despues_minuscula = letras.get(i + 1).is_some_and(|d| d.is_lowercase());
            if antes.is_lowercase() || (antes.is_uppercase() && despues_minuscula) {
                empujar(&mut out, &mut actual);
            }
        }
        actual.extend(c.to_lowercase());
    }
    empujar(&mut out, &mut actual);
    out
}

fn empujar(out: &mut Vec<String>, actual: &mut String) {
    let palabra = std::mem::take(actual);
    let palabra = palabra.trim_matches(|c: char| c.is_ascii_digit());
    if palabra.chars().count() >= 3 && !GENERICAS.contains(&palabra) {
        out.push(palabra.to_string());
    }
}

/// Solo letras, en minúsculas y sin espacios: "Telegram Desktop 5" → "telegramdesktop".
fn juntar(texto: &str) -> String {
    texto.chars().filter(|c| c.is_alphabetic()).flat_map(char::to_lowercase).collect()
}

#[cfg(windows)]
fn registro_de_windows(nombres: &mut Vec<String>) {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    const RUTAS: &[&str] = &[
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    ];
    for colmena in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        for ruta in RUTAS {
            let Ok(lista) = RegKey::predef(colmena).open_subkey(ruta) else { continue };
            for clave in lista.enum_keys().flatten() {
                let Ok(programa) = lista.open_subkey(&clave) else { continue };
                nombres.push(clave);
                for valor in ["DisplayName", "Publisher", "InstallLocation", "DisplayIcon"] {
                    if let Ok(texto) = programa.get_value::<String, _>(valor) {
                        // De las rutas nos quedamos con los nombres de carpeta y de ejecutable.
                        nombres.extend(texto.split(['\\', '/', ',', '"']).map(str::to_string));
                    }
                }
            }
        }
    }
}

#[cfg(not(windows))]
fn registro_de_windows(_: &mut Vec<String>) {}

/// En macOS: el nombre de cada .app y su identificador (com.empresa.programa), que es
/// como suelen llamarse sus carpetas de datos.
#[cfg(target_os = "macos")]
fn apps_de_mac(raices: &[Raiz], lugares: &Lugares, nombres: &mut Vec<String>) {
    for carpeta in &lugares.programas {
        let Some(nodo) = buscar(raices, carpeta) else { continue };
        for app in &nodo.hijos {
            let nombre = app.nombre.to_string_lossy();
            if !nombre.ends_with(".app") {
                continue;
            }
            nombres.push(nombre.trim_end_matches(".app").to_string());
            let plist = carpeta.join(&app.nombre).join("Contents").join("Info.plist");
            if let Ok(salida) = std::process::Command::new("plutil")
                .args(["-extract", "CFBundleIdentifier", "raw", "-o", "-"])
                .arg(&plist)
                .output()
            {
                nombres.push(String::from_utf8_lossy(&salida.stdout).trim().to_string());
            }
        }
    }
    for cellar in ["/opt/homebrew/Cellar", "/opt/homebrew/Caskroom", "/usr/local/Cellar", "/usr/local/Caskroom"] {
        nombres.extend(nombres_en(cellar));
    }
}

#[cfg(not(target_os = "macos"))]
fn apps_de_mac(_: &[Raiz], _: &Lugares, _: &mut Vec<String>) {}

/// En Linux: los accesos .desktop (apps del sistema, Flatpak y Snap) y lo instalado con Flatpak/Snap.
#[cfg(all(unix, not(target_os = "macos")))]
fn escritorio_de_linux(nombres: &mut Vec<String>) {
    let casa = env::var("HOME").unwrap_or_default();
    let mut bases: Vec<String> = env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".into())
        .split(':')
        .map(str::to_string)
        .collect();
    bases.push(env::var("XDG_DATA_HOME").unwrap_or_else(|_| format!("{casa}/.local/share")));
    bases.push("/var/lib/flatpak/exports/share".into());
    bases.push(format!("{casa}/.local/share/flatpak/exports/share"));
    bases.push("/var/lib/snapd/desktop".into());
    for base in bases {
        let Ok(entradas) = fs::read_dir(format!("{base}/applications")) else { continue };
        for e in entradas.flatten() {
            let ruta = e.path();
            if ruta.extension().is_some_and(|x| x == "desktop") {
                nombres.extend(ruta.file_stem().map(|s| s.to_string_lossy().into_owned()));
                if let Ok(texto) = fs::read_to_string(&ruta) {
                    for linea in texto.lines() {
                        if let Some(v) = linea.strip_prefix("Name=").or_else(|| linea.strip_prefix("Exec=")) {
                            nombres.extend(v.split_whitespace().next().map(|s| s.rsplit('/').next().unwrap_or(s).to_string()));
                        }
                    }
                }
            }
        }
    }
    nombres.extend(nombres_en("/snap"));
    nombres.extend(nombres_en("/var/lib/flatpak/app"));
    nombres.extend(nombres_en(&format!("{casa}/.local/share/flatpak/app")));
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn escritorio_de_linux(_: &mut Vec<String>) {}

/// Las carpetas de programas que tienen algo dentro (una carpeta casi vacía es de un programa
/// que ya se desinstaló), y en Windows también las apps de la Store.
fn carpetas_de_programas(raices: &[Raiz], lugares: &Lugares, nombres: &mut Vec<String>) {
    for carpeta in &lugares.programas {
        let Some(nodo) = buscar(raices, carpeta) else { continue };
        for h in nodo.hijos.iter().filter(|h| h.bytes >= 5 * MB) {
            nombres.push(h.nombre.to_string_lossy().into_owned());
            for n in h.hijos.iter().filter(|n| n.bytes >= 5 * MB) {
                nombres.push(n.nombre.to_string_lossy().into_owned());
            }
        }
    }
    if cfg!(windows) {
        for c in &lugares.contenedores {
            if let Some(paquetes) = buscar(raices, &c.join("Packages")) {
                for h in &paquetes.hijos {
                    let n = h.nombre.to_string_lossy();
                    nombres.push(n.split('_').next().unwrap_or(&n).to_string());
                }
            }
        }
    }
}

fn ejecutables_del_path(nombres: &mut Vec<String>) {
    let Some(path) = env::var_os("PATH") else { return };
    for dir in env::split_paths(&path) {
        let Ok(entradas) = fs::read_dir(&dir) else { continue };
        for e in entradas.flatten() {
            let ruta = e.path();
            let valido = if cfg!(windows) {
                ruta.extension().is_some_and(|x| {
                    let x = x.to_string_lossy().to_lowercase();
                    matches!(x.as_str(), "exe" | "cmd" | "bat" | "ps1")
                })
            } else {
                true
            };
            if valido {
                nombres.extend(ruta.file_stem().map(|s| s.to_string_lossy().into_owned()));
            }
        }
    }
}

fn procesos(nombres: &mut Vec<String>) {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let Ok(mut sys) = System::new() else { return };
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().without_tasks());
    for p in sys.processes().values() {
        let n = p.name().to_string_lossy();
        nombres.push(n.strip_suffix(".exe").unwrap_or(&n).to_string());
    }
}

#[allow(dead_code)]
fn nombres_en(dir: &str) -> Vec<String> {
    fs::read_dir(dir)
        .map(|e| e.flatten().map(|x| x.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn separa_palabras() {
        assert_eq!(palabras_de("GitHubDesktop"), vec!["git", "hub"]);
        assert_eq!(palabras_de("IntelliJIdea2025.3"), vec!["intelli", "idea"]);
        assert_eq!(palabras_de("Telegram Desktop"), vec!["telegram"]);
        assert!(palabras_de("Microsoft").is_empty());
    }

    #[test]
    fn reconoce_instalados_y_restos() {
        let i = Instalados::de(&["Microsoft Visual Studio Code", "Brave", "Fortnite", "Telegram Desktop", "cargo"]);
        assert!(i.reconoce("Code"));
        assert!(i.reconoce("BraveSoftware"));
        assert!(i.reconoce("FortniteGame"));
        assert!(i.reconoce(".vscode"));
        assert!(i.reconoce("Microsoft")); // genérico: no se toca
        assert!(!i.reconoce("JetBrains"));
        assert!(!i.reconoce("Trae"));
        assert!(!i.reconoce("Cursor"));
    }
}
