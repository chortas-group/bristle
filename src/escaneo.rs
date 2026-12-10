//! Escaneo de los discos: lo recorre todo en paralelo y guarda un árbol con lo que ocupa
//! cada carpeta, cuándo se tocó por última vez y qué archivos «delatores» tiene dentro
//! (un Cargo.toml, un package.json…), para que las reglas sepan qué es cada cosa.

use std::cmp::Reverse;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use rayon::prelude::*;

use crate::util::{MB, dentro_de, mismo_nombre, segundos};

/// Las carpetas que ocupan menos que esto se guardan sin detalle (solo su total), para ahorrar memoria.
const PODA: u64 = 10 * MB;
/// Los archivos a partir de este tamaño se recuerdan uno a uno.
const ARCHIVO_GRANDE: u64 = 200 * MB;

/// Archivos que delatan qué hay en una carpeta.
pub mod marca {
    pub const CARGO_TOML: u16 = 1;
    pub const PACKAGE_JSON: u16 = 1 << 1;
    pub const CACHEDIR_TAG: u16 = 1 << 2;
    pub const RUSTC_INFO: u16 = 1 << 3;
    pub const GRADLE: u16 = 1 << 4;
    pub const DOTNET: u16 = 1 << 5;
    pub const PUBSPEC: u16 = 1 << 6;
    pub const CMAKE_CACHE: u16 = 1 << 7;
    pub const PYVENV: u16 = 1 << 8;
    pub const GIT: u16 = 1 << 9;
    pub const MAQUINA_VIRTUAL: u16 = 1 << 10;
}

pub struct Nodo {
    pub nombre: OsString,
    /// Lo que ocupa con todo lo de dentro.
    pub bytes: u64,
    pub archivos: u64,
    /// Fecha (segundos Unix) del archivo modificado más recientemente de dentro.
    pub reciente: u64,
    /// Marcas de los archivos que hay directamente en esta carpeta.
    pub marcas: u16,
    pub hijos: Vec<Nodo>,
    /// Archivos grandes que hay directamente en esta carpeta.
    pub grandes: Vec<Archivo>,
}

pub struct Archivo {
    pub nombre: OsString,
    pub bytes: u64,
    pub fecha: u64,
}

/// Un disco escaneado. `base` es la ruta con la que se ve desde fuera (en macOS el volumen
/// de datos se ve en "/").
pub struct Raiz {
    pub base: PathBuf,
    pub nodo: Nodo,
}

#[derive(Default)]
pub struct Progreso {
    pub archivos: AtomicU64,
    pub bytes: AtomicU64,
    pub sin_permiso: AtomicU64,
    pub cancelar: AtomicBool,
    pub actual: Mutex<String>,
}

impl Progreso {
    pub fn decir(&self, texto: impl Into<String>) {
        if let Ok(mut a) = self.actual.lock() {
            *a = texto.into();
        }
    }
    pub fn texto(&self) -> String {
        self.actual.lock().map(|a| a.clone()).unwrap_or_default()
    }
}

pub struct Disco {
    pub nombre: String,
    pub punto: PathBuf,
    pub total: u64,
    pub libre: u64,
}

/// Los discos fijos del equipo (sin USB, ni discos virtuales de solo lectura).
pub fn discos() -> Vec<Disco> {
    const IGNORAR: &[&str] = &["squashfs", "iso9660", "overlay", "tmpfs", "devtmpfs", "efivarfs", "ramfs", "autofs"];
    let Ok(lista) = sysinfo::Disks::new_with_refreshed_list() else { return Vec::new() };
    let mut v: Vec<Disco> = lista
        .iter()
        .filter(|d| !d.is_removable() && d.total_space() > 0)
        // Unidades de la nube montadas como disco: borrar ahí borraría de la nube.
        .filter(|d| {
            let n = d.name().to_string_lossy().to_lowercase();
            !["google drive", "onedrive", "dropbox", "icloud", "mega"].iter().any(|x| n.contains(x))
        })
        .filter(|d| !IGNORAR.contains(&d.file_system().to_string_lossy().to_lowercase().as_str()))
        .map(|d| Disco {
            nombre: d.name().to_string_lossy().into_owned(),
            punto: d.mount_point().to_path_buf(),
            total: d.total_space(),
            libre: d.available_space(),
        })
        .collect();
    #[cfg(target_os = "macos")]
    v.retain(|d| !d.punto.starts_with("/System/Volumes") || d.punto == Path::new("/System/Volumes/Data"));
    #[cfg(all(unix, not(target_os = "macos")))]
    v.retain(|d| !d.punto.starts_with("/boot") && !d.punto.starts_with("/snap"));
    v.sort_by(|a, b| a.punto.cmp(&b.punto));
    v.dedup_by(|a, b| a.punto == b.punto);
    v
}

pub fn escanear(rutas: &[PathBuf], p: &Progreso) -> Vec<Raiz> {
    rutas
        .iter()
        .filter(|r| r.is_dir())
        .map(|ruta| {
            let base = if cfg!(target_os = "macos") && ruta == Path::new("/System/Volumes/Data") {
                PathBuf::from("/")
            } else {
                ruta.clone()
            };
            let nombre = ruta.as_os_str().to_os_string();
            Raiz { base, nodo: escanear_carpeta(ruta, nombre, dispositivo(ruta), p) }
        })
        .collect()
}

fn escanear_carpeta(ruta: &Path, nombre: OsString, disco: Option<u64>, p: &Progreso) -> Nodo {
    let mut nodo =
        Nodo { nombre, bytes: 0, archivos: 0, reciente: 0, marcas: 0, hijos: Vec::new(), grandes: Vec::new() };
    if p.cancelar.load(Relaxed) {
        return nodo;
    }
    let Ok(entradas) = fs::read_dir(ruta) else {
        p.sin_permiso.fetch_add(1, Relaxed);
        return nodo;
    };

    let mut subcarpetas: Vec<(PathBuf, OsString)> = Vec::new();
    for entrada in entradas.flatten() {
        // Nunca seguimos enlaces simbólicos ni uniones (junctions) de Windows.
        let Ok(tipo) = entrada.file_type() else { continue };
        if tipo.is_symlink() {
            continue;
        }
        let nombre = entrada.file_name();
        if tipo.is_dir() {
            if nombre == ".git" {
                nodo.marcas |= marca::GIT;
            }
            let hija = entrada.path();
            // En Linux y macOS no saltamos a otro disco montado dentro (como `du -x`).
            if disco.is_some() && dispositivo(&hija) != disco {
                continue;
            }
            subcarpetas.push((hija, nombre));
            continue;
        }
        let Ok(meta) = entrada.metadata() else { continue };
        let bytes = tamano_en_disco(&meta);
        let fecha = meta.modified().map(segundos).unwrap_or(0);
        nodo.bytes += bytes;
        nodo.archivos += 1;
        nodo.reciente = nodo.reciente.max(fecha);
        nodo.marcas |= marca_de(&nombre);
        if bytes >= ARCHIVO_GRANDE {
            nodo.grandes.push(Archivo { nombre, bytes, fecha });
        }
    }
    p.archivos.fetch_add(nodo.archivos, Relaxed);
    p.bytes.fetch_add(nodo.bytes, Relaxed);
    if let Ok(mut actual) = p.actual.try_lock() {
        *actual = ruta.display().to_string();
    }

    nodo.hijos = subcarpetas.into_par_iter().map(|(r, n)| escanear_carpeta(&r, n, disco, p)).collect();
    for h in &mut nodo.hijos {
        nodo.bytes += h.bytes;
        nodo.archivos += h.archivos;
        nodo.reciente = nodo.reciente.max(h.reciente);
        if h.bytes < PODA {
            h.hijos = Vec::new();
            h.grandes = Vec::new();
        }
    }
    nodo.hijos.sort_by_key(|h| Reverse(h.bytes));
    nodo
}

fn marca_de(nombre: &OsStr) -> u16 {
    let Some(n) = nombre.to_str() else { return 0 };
    if n.len() > 24 {
        return 0;
    }
    let n = n.to_ascii_lowercase();
    match n.as_str() {
        "cargo.toml" => marca::CARGO_TOML,
        "package.json" => marca::PACKAGE_JSON,
        "cachedir.tag" => marca::CACHEDIR_TAG,
        ".rustc_info.json" => marca::RUSTC_INFO,
        "build.gradle" | "build.gradle.kts" | "settings.gradle" | "settings.gradle.kts" => marca::GRADLE,
        "pubspec.yaml" => marca::PUBSPEC,
        "cmakecache.txt" => marca::CMAKE_CACHE,
        "pyvenv.cfg" => marca::PYVENV,
        ".git" => marca::GIT,
        _ if n.ends_with(".csproj") || n.ends_with(".fsproj") || n.ends_with(".vbproj") => marca::DOTNET,
        _ if n.ends_with(".vbox") || n.ends_with(".vmx") => marca::MAQUINA_VIRTUAL,
        _ => 0,
    }
}

/// Lo que ocupa de verdad en disco (en Linux y macOS, los archivos «dispersos» como el disco
/// de Docker dicen ocupar mucho más de lo que ocupan).
#[cfg(unix)]
fn tamano_en_disco(meta: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks() * 512
}

#[cfg(not(unix))]
fn tamano_en_disco(meta: &fs::Metadata) -> u64 {
    meta.len()
}

#[cfg(unix)]
fn dispositivo(ruta: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(ruta).ok().map(|m| m.dev())
}

#[cfg(not(unix))]
fn dispositivo(_: &Path) -> Option<u64> {
    None
}

/// Busca el nodo de una ruta dentro de lo escaneado.
pub fn buscar<'a>(raices: &'a [Raiz], ruta: &Path) -> Option<&'a Nodo> {
    'raices: for r in raices {
        if !dentro_de(ruta, &r.base) {
            continue;
        }
        let mut nodo = &r.nodo;
        for comp in ruta.components().skip(r.base.components().count()) {
            match nodo.hijos.iter().find(|h| mismo_nombre(&h.nombre, comp.as_os_str())) {
                Some(h) => nodo = h,
                None => continue 'raices,
            }
        }
        return Some(nodo);
    }
    None
}
