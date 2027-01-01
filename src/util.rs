//! Utilidades compartidas: tamaños, fechas, y qué lugares del equipo son de quién.

use std::env;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MB: u64 = 1024 * 1024;
pub const GB: u64 = 1024 * MB;
pub const HORA: u64 = 3600;
pub const DIA: u64 = 24 * HORA;

pub fn ahora() -> u64 {
    segundos(SystemTime::now())
}

pub fn segundos(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Último año guardado: el que se muestra si el reloj del equipo va atrasado.
const ANIO_GUARDADO: u64 = 2027;

/// Año en curso según el reloj del equipo, para el aviso de copyright.
pub fn anio_actual() -> u64 {
    anio_de(ahora()).max(ANIO_GUARDADO)
}

/// Año (UTC) de una fecha.
fn anio_de(fecha: u64) -> u64 {
    let (mut anio, mut dias) = (1970_u64, fecha / DIA);
    loop {
        let bisiesto = anio.is_multiple_of(4) && (!anio.is_multiple_of(100) || anio.is_multiple_of(400));
        let largo = if bisiesto { 366 } else { 365 };
        if dias < largo {
            return anio;
        }
        dias -= largo;
        anio += 1;
    }
}

/// Días desde una fecha. Si no se conoce (0), cuenta como «hoy» para no proponer nada por error.
pub fn dias_desde(fecha: u64) -> u64 {
    if fecha == 0 { 0 } else { ahora().saturating_sub(fecha) / DIA }
}

/// ¿Se ha tocado en la última hora? (Puede que se esté usando ahora mismo.)
pub fn en_uso(fecha: u64) -> bool {
    fecha != 0 && ahora().saturating_sub(fecha) < HORA
}

pub fn tamano(bytes: u64) -> String {
    const UNIDADES: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut x = bytes as f64;
    let mut u = 0;
    while x >= 1024.0 && u < UNIDADES.len() - 1 {
        x /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{bytes} B") } else { format!("{x:.1} {}", UNIDADES[u]).replace('.', ",") }
}

/// 1234567 → "1.234.567"
pub fn numero(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

pub fn hace(fecha: u64) -> String {
    if fecha == 0 {
        return "fecha desconocida".into();
    }
    let s = ahora().saturating_sub(fecha);
    match (s / HORA, s / DIA) {
        (0, _) => "hace menos de 1 hora".into(),
        (h, 0) => format!("hace {h} h"),
        (_, 1) => "ayer".into(),
        (_, d) if d < 60 => format!("hace {d} días"),
        (_, d) if d < 730 => format!("hace {} meses", d / 30),
        (_, d) => format!("hace {} años", d / 365),
    }
}

/// ¿`ruta` es `base` o está dentro? En Windows no distingue mayúsculas.
pub fn dentro_de(ruta: &Path, base: &Path) -> bool {
    #[cfg(windows)]
    {
        let r = ruta.to_string_lossy().to_lowercase().replace('/', "\\");
        let b = base.to_string_lossy().to_lowercase().replace('/', "\\");
        let b = b.trim_end_matches('\\');
        r == b || r.starts_with(&format!("{b}\\"))
    }
    #[cfg(not(windows))]
    {
        ruta.starts_with(base)
    }
}

pub fn mismo_nombre(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> bool {
    if cfg!(windows) { a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()) } else { a == b }
}

fn var(nombre: &str) -> Option<PathBuf> {
    env::var_os(nombre).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Lugares del equipo según el sistema operativo. No son una lista de cosas que borrar:
/// sirven para saber qué es del sistema (no se toca), dónde guardan sus datos los programas
/// y dónde se instalan.
#[derive(Clone)]
pub struct Lugares {
    pub casa: PathBuf,
    /// Del sistema operativo: nunca se propone nada aquí dentro.
    pub sistema: Vec<PathBuf>,
    /// Donde los programas guardan sus datos y cachés.
    pub zonas_apps: Vec<PathBuf>,
    /// Carpetas donde cada subcarpeta suele ser de un programa (para encontrar restos).
    pub contenedores: Vec<PathBuf>,
    /// Donde se instalan los programas.
    pub programas: Vec<PathBuf>,
}

impl Lugares {
    pub fn detectar() -> Option<Self> {
        let casa = var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|p| p.is_dir())?;
        let mut l = Lugares { casa, sistema: vec![], zonas_apps: vec![], contenedores: vec![], programas: vec![] };

        #[cfg(windows)]
        {
            for v in ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "ProgramData"] {
                l.sistema.extend(var(v));
            }
            if let Some(unidad) = env::var_os("SystemDrive") {
                let raiz = PathBuf::from(format!("{}\\", unidad.to_string_lossy()));
                for d in ["System Volume Information", "Recovery", "Boot", "PerfLogs", "Config.Msi", "$WinREAgent"] {
                    l.sistema.push(raiz.join(d));
                }
            }
            let appdata = l.casa.join("AppData");
            let local = var("LOCALAPPDATA").unwrap_or_else(|| appdata.join("Local"));
            let roaming = var("APPDATA").unwrap_or_else(|| appdata.join("Roaming"));
            l.zonas_apps.push(appdata.clone());
            l.contenedores.extend([local.clone(), roaming, appdata.join("LocalLow"), local.join("Programs")]);
            l.programas.extend(var("ProgramFiles"));
            l.programas.extend(var("ProgramFiles(x86)"));
            l.programas.push(local.join("Programs"));
        }

        #[cfg(target_os = "macos")]
        {
            for d in ["/System", "/Library", "/Applications", "/usr", "/bin", "/sbin", "/etc", "/var", "/opt", "/private", "/cores", "/dev"] {
                l.sistema.push(d.into());
            }
            let lib = l.casa.join("Library");
            l.zonas_apps.push(lib.clone());
            l.contenedores.extend([lib.join("Application Support"), lib.join("Containers"), lib.join("Group Containers")]);
            l.programas.extend([PathBuf::from("/Applications"), l.casa.join("Applications")]);
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        {
            for d in [
                "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/var", "/opt", "/boot", "/snap",
                "/nix", "/dev", "/proc", "/sys", "/run", "/srv", "/root", "/tmp",
            ] {
                l.sistema.push(d.into());
            }
            let config = var("XDG_CONFIG_HOME").unwrap_or_else(|| l.casa.join(".config"));
            let datos = var("XDG_DATA_HOME").unwrap_or_else(|| l.casa.join(".local").join("share"));
            let cache = var("XDG_CACHE_HOME").unwrap_or_else(|| l.casa.join(".cache"));
            l.zonas_apps.extend([config.clone(), l.casa.join(".local"), cache, l.casa.join(".var")]);
            l.contenedores.extend([config, datos, l.casa.join(".var").join("app")]);
        }

        Some(l)
    }

    pub fn es_sistema(&self, ruta: &Path) -> bool {
        self.sistema.iter().any(|s| dentro_de(ruta, s))
    }

    pub fn es_contenedor(&self, ruta: &Path) -> bool {
        self.contenedores.iter().any(|c| dentro_de(ruta, c) && dentro_de(c, ruta))
    }

    /// ¿Está en un sitio donde guardan datos los programas? (AppData, ~/Library, ~/.config,
    /// o cualquier carpeta oculta de tu carpeta personal, como ~/.cargo o ~/.gradle.)
    pub fn en_zona_apps(&self, ruta: &Path) -> bool {
        if self.zonas_apps.iter().any(|z| dentro_de(ruta, z)) {
            return true;
        }
        self.carpeta_oculta_de_casa(ruta).is_some()
    }

    /// Si `ruta` está dentro de una carpeta oculta de tu carpeta personal, devuelve cuál.
    pub fn carpeta_oculta_de_casa(&self, ruta: &Path) -> Option<PathBuf> {
        if !dentro_de(ruta, &self.casa) {
            return None;
        }
        let primera = ruta.components().nth(self.casa.components().count())?;
        let nombre = primera.as_os_str();
        nombre.to_string_lossy().starts_with('.').then(|| self.casa.join(nombre))
    }

    /// El programa al que pertenece una ruta de datos: la primera carpeta dentro del contenedor.
    pub fn app_de(&self, ruta: &Path) -> Option<String> {
        let base = self
            .contenedores
            .iter()
            .filter(|c| dentro_de(ruta, c))
            .max_by_key(|c| c.components().count())
            .cloned()
            .or_else(|| self.carpeta_oculta_de_casa(ruta).and_then(|p| p.parent().map(Path::to_path_buf)))?;
        let comp = ruta.components().nth(base.components().count())?;
        Some(comp.as_os_str().to_string_lossy().trim_start_matches('.').to_string())
    }

    /// Última barrera antes de borrar: nunca del sistema, nunca tu carpeta personal ni algo
    /// que la contenga, y nunca algo pegado a la raíz del disco.
    pub fn es_borrable(&self, ruta: &Path) -> bool {
        let normales = ruta.components().filter(|c| matches!(c, Component::Normal(_))).count();
        normales >= 2 && (!self.es_sistema(ruta) || es_juego_de_biblioteca(ruta)) && !dentro_de(&self.casa, ruta)
    }
}

/// Carpetas donde los lanzadores instalan los juegos (cada hijo es un juego). Steam va aparte:
/// sus juegos están en `steamapps/common`.
pub const BIBLIOTECAS_JUEGOS: &[&str] = &["epic games", "xboxgames", "gog games", "riot games", "ea games"];

/// ¿Es la carpeta de un juego dentro de una biblioteca de un lanzador? (Aunque esté en Archivos de
/// programa, que por lo demás no se toca.) La propia biblioteca no cuenta.
pub fn es_juego_de_biblioteca(ruta: &Path) -> bool {
    let c: Vec<String> = ruta
        .components()
        .filter_map(|c| match c {
            Component::Normal(n) => Some(n.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .collect();
    c.iter().enumerate().any(|(i, n)| {
        let despues = c.len() - i - 1;
        if n == "steamapps" {
            c.get(i + 1).is_some_and(|x| x == "common") && despues >= 2
        } else {
            BIBLIOTECAS_JUEGOS.contains(&n.as_str()) && despues >= 1
        }
    })
}

/// Abre el explorador de archivos señalando la ruta.
pub fn abrir_en_explorador(ruta: &Path) {
    use std::process::Command;
    #[cfg(windows)]
    let r = Command::new("explorer").arg("/select,").arg(ruta).spawn();
    #[cfg(target_os = "macos")]
    let r = Command::new("open").arg("-R").arg(ruta).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = Command::new("xdg-open").arg(ruta.parent().unwrap_or(ruta)).spawn();
    let _ = r;
}

/// En Windows, evita que al lanzar un programa de fondo parpadee una ventana de consola.
pub fn sin_ventana(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}
#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn juegos_de_biblioteca() {
        // Con el separador de cada sistema (una ruta de Windows escrita a mano no lo es en Linux ni en macOS).
        let r = |partes: &[&str]| partes.iter().collect::<PathBuf>();
        assert!(es_juego_de_biblioteca(&r(&["C:", "Program Files", "Epic Games", "Fortnite"])));
        assert!(es_juego_de_biblioteca(&r(&["D:", "SteamLibrary", "steamapps", "common", "Hades"])));
        assert!(es_juego_de_biblioteca(&r(&["home", "ana", ".local", "share", "Steam", "steamapps", "common", "Hades"])));
        assert!(!es_juego_de_biblioteca(&r(&["C:", "Program Files", "Epic Games"])));
        assert!(!es_juego_de_biblioteca(&r(&["D:", "SteamLibrary", "steamapps", "common"])));
        assert!(!es_juego_de_biblioteca(&r(&["C:", "Program Files", "Mozilla Firefox"])));
    }

    #[test]
    fn anio_de_una_fecha() {
        assert_eq!(anio_de(0), 1970);
        assert_eq!(anio_de(951_782_400), 2000); // 29 de febrero de 2000
        assert_eq!(anio_de(1_798_761_599), 2026); // 31 de diciembre de 2026, 23:59:59
        assert_eq!(anio_de(1_798_761_600), 2027); // 1 de enero de 2027, 00:00:00
        assert!(anio_actual() >= ANIO_GUARDADO);
    }

    #[test]
    fn tamanos_y_numeros() {
        assert_eq!(tamano(512), "512 B");
        assert_eq!(tamano(1536), "1,5 KB");
        assert_eq!(tamano(56 * GB), "56,0 GB");
        assert_eq!(numero(1234567), "1.234.567");
        assert_eq!(numero(12), "12");
    }

    #[test]
    #[cfg(windows)]
    fn rutas_sin_mayusculas_en_windows() {
        assert!(dentro_de(Path::new(r"C:\Windows\WinSxS"), Path::new(r"C:\WINDOWS")));
        assert!(dentro_de(Path::new(r"C:\Users\a"), Path::new(r"C:\")));
        assert!(!dentro_de(Path::new(r"C:\Windows2"), Path::new(r"C:\Windows")));
    }
}

