//! Reglas: miran el árbol escaneado y proponen qué borrar, con el motivo de cada cosa.
//!
//! Nada está en una lista fija de rutas: se reconoce por lo que hay dentro (un `target/`
//! con su `Cargo.toml` al lado, una carpeta llamada como una caché dentro de los datos de
//! un programa, una carpeta de datos de un programa que ya no está instalado…).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::escaneo::{self, Archivo, Nodo, Progreso, Raiz, buscar, marca};
use crate::programas::Instalados;
use crate::util::{BIBLIOTECAS_JUEGOS, GB, Lugares, MB, dentro_de, dias_desde, en_uso, hace, tamano};

/// No se propone nada que ocupe menos.
const MINIMO: u64 = 50 * MB;

/// Nombres de carpeta que son cachés (solo cuentan dentro de los datos de los programas).
const CACHES: &[&str] = &[
    "cache", "caches", "_cacache", "code cache", "gpucache", "shadercache", "grshadercache", "graphitedawncache",
    "dawncache", "dawngraphitecache", "dawnwebgpucache", "dxcache", "glcache", "d3dscache", "cacheddata",
    "cachedextensionvsixs", "scriptcache", "inetcache", "go-build", "ipch", "deriveddata",
];
// No se incluyen a propósito: «CacheStorage» (datos que guardan las webs y apps para funcionar sin
// conexión) ni «.cache» entero (mezcla cachés con modelos y entornos que no se regeneran solos).

/// Datos de componentes de Windows (menú Inicio, widgets…): no son cachés nuestras.
fn paquete_de_sistema(ruta: &Path) -> bool {
    let r = ruta.to_string_lossy().to_lowercase().replace('\\', "/");
    r.contains("/packages/microsoftwindows.") || r.contains("/packages/microsoft.windows.")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Riesgo {
    /// Se regenera solo, o ya lo habías tirado a la papelera.
    Seguro,
    /// Puede que lo quieras: míralo antes.
    Revisar,
}

#[derive(Clone)]
pub struct Propuesta {
    pub titulo: String,
    pub motivo: String,
    /// La primera es la principal; a veces hay más (un emulador y su .ini).
    pub rutas: Vec<PathBuf>,
    /// Vaciar por dentro y dejar la carpeta (cachés, papelera) en vez de borrarla entera.
    pub solo_contenido: bool,
    pub bytes: u64,
    pub riesgo: Riesgo,
    /// Cuándo se usó por última vez (segundos Unix); 0 si no aplica. Se enseña aparte del motivo.
    pub uso: u64,
    pub marcada: bool,
    /// Tras borrar: (liberado, lo que no se pudo borrar).
    pub hecho: Option<(u64, u64)>,
}

impl Propuesta {
    fn nueva(titulo: String, motivo: String, ruta: PathBuf, bytes: u64, riesgo: Riesgo) -> Self {
        Propuesta {
            titulo,
            motivo,
            rutas: vec![ruta],
            solo_contenido: false,
            bytes,
            riesgo,
            uso: 0,
            marcada: riesgo == Riesgo::Seguro,
            hecho: None,
        }
    }
    fn vaciar(mut self) -> Self {
        self.solo_contenido = true;
        self
    }
    fn usada(mut self, fecha: u64) -> Self {
        self.uso = fecha;
        self
    }
    /// Cómo se llama el dato de `uso` según lo que sea.
    pub fn etiqueta_uso(&self) -> &'static str {
        match self.grupo() {
            "Papelera" => "Lo último, tirado",
            "Juegos instalados" => "Tocado por última vez",
            "Archivos grandes olvidados" => "Sin tocar desde",
            _ => "Último uso",
        }
    }
    fn sin_marcar(mut self) -> Self {
        self.marcada = false;
        self
    }
    pub fn ruta(&self) -> &Path {
        &self.rutas[0]
    }

    /// Contiene ajustes o datos de programas: se avisa al usuario con un «!» para que lo revise.
    pub fn con_aviso(&self) -> bool {
        matches!(self.grupo(), "Restos de programas desinstalados" | "Versiones antiguas de programas" | "Juegos instalados")
    }

    /// El grupo en el que se enseña esta propuesta.
    pub fn grupo(&self) -> &'static str {
        let t = self.titulo.as_str();
        if t.starts_with("Compilación") || t.starts_with("Dependencias") || t.starts_with("Entorno de Python") {
            "Compilaciones y dependencias de proyectos"
        } else if t.starts_with("Archivos temporales") {
            "Archivos temporales"
        } else if t.starts_with("Papelera") {
            "Papelera"
        } else if t.starts_with("Restos de «") {
            "Restos de programas desinstalados"
        } else if t.starts_with("Versión antigua") {
            "Versiones antiguas de programas"
        } else if t.starts_with("Juego ·") {
            "Juegos instalados"
        } else if t.starts_with("Emulador") {
            "Emuladores de Android"
        } else if ["Caché", "Almacén", "Informes de errores", "Restos de instaladores", "Modelos descargados"]
            .iter()
            .any(|p| t.starts_with(p))
        {
            "Cachés de programas"
        } else {
            "Archivos grandes olvidados"
        }
    }
}

#[derive(Clone)]
pub struct Consejo {
    pub titulo: String,
    pub detalle: String,
    pub bytes: u64,
    /// Si Bristle puede hacerlo por ti con permisos de administrador.
    pub accion: Option<crate::admin::Accion>,
}

/// En qué se divide lo que ocupa un disco.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cat {
    Sistema,
    Apps,
    Juegos,
    DatosApps,
    Desarrollo,
    Personal,
    Maquinas,
    Otros,
    SinAcceso,
}

impl Cat {
    pub const TODAS: [Cat; 9] = [
        Cat::Sistema,
        Cat::Apps,
        Cat::Juegos,
        Cat::DatosApps,
        Cat::Desarrollo,
        Cat::Personal,
        Cat::Maquinas,
        Cat::Otros,
        Cat::SinAcceso,
    ];
    pub fn nombre(self) -> &'static str {
        match self {
            Cat::Sistema => "Sistema",
            Cat::Apps => "Aplicaciones",
            Cat::Juegos => "Juegos",
            Cat::DatosApps => "Datos de apps y cachés",
            Cat::Desarrollo => "Desarrollo",
            Cat::Personal => "Archivos personales",
            Cat::Maquinas => "Máquinas virtuales",
            Cat::Otros => "Otros",
            Cat::SinAcceso => "Sin acceso (sistema oculto)",
        }
    }
    pub fn color(self) -> (u8, u8, u8) {
        match self {
            Cat::Sistema => (148, 163, 184),
            Cat::Apps => (59, 130, 246),
            Cat::Juegos => (168, 85, 247),
            Cat::DatosApps => (20, 184, 166),
            Cat::Desarrollo => (249, 115, 22),
            Cat::Personal => (34, 197, 94),
            Cat::Maquinas => (236, 72, 153),
            Cat::Otros => (234, 179, 8),
            Cat::SinAcceso => (71, 85, 105),
        }
    }
}

pub struct ResumenDisco {
    pub punto: PathBuf,
    pub total: u64,
    pub libre: u64,
    pub cats: [u64; 9],
}

const JUEGOS: &[&str] = &[
    "epic games", "steam", "steamapps", "xboxgames", "gog galaxy", "gog games", "riot games", "battle.net",
    "ea games", "ubisoft", "fortnite", "fortnitegame", ".minecraft", "minecraft", "roblox",
];
const NOMBRES_DEV: &[&str] =
    &["dev", "projects", "project", "repos", "repo", "code", "src", "workspace", "source", "git", "proyectos", "github"];

fn igual(a: &Path, b: &Path) -> bool {
    dentro_de(a, b) && dentro_de(b, a)
}

/// Ok(cat): todo lo de dentro es de esa categoría. Err(cat): hay que mirar dentro (cat = la de por defecto).
fn decidir(n: &Nodo, ruta: &Path, l: &Lugares, defecto: Cat) -> Result<Cat, Cat> {
    let nombre = n.nombre.to_string_lossy().to_lowercase();
    if JUEGOS.contains(&nombre.as_str()) {
        return Ok(Cat::Juegos);
    }
    if l.programas.iter().any(|d| igual(d, ruta)) {
        return Err(Cat::Apps);
    }
    if l.programas.iter().any(|d| dentro_de(ruta, d)) {
        return Ok(Cat::Apps);
    }
    if nombre == "programdata" && ruta.components().count() <= 3 {
        return Ok(Cat::DatosApps);
    }
    if l.es_sistema(ruta) {
        return Ok(Cat::Sistema);
    }
    if igual(ruta, &l.casa) {
        return Err(Cat::Personal);
    }
    if dentro_de(&l.casa, ruta) {
        return Err(Cat::Otros); // carpetas por encima de la tuya (C:\Users)
    }
    if dentro_de(ruta, &l.casa) {
        let hijo_de_casa = ruta.parent().is_some_and(|p| igual(p, &l.casa));
        if l.zonas_apps.iter().any(|z| igual(z, ruta))
            || (hijo_de_casa && (nombre.starts_with('.') || nombre == "appdata" || nombre == "library"))
        {
            return Ok(Cat::DatosApps);
        }
        if n.marcas & marca::MAQUINA_VIRTUAL != 0 || nombre == "virtualbox vms" || nombre == "vmware" {
            return Ok(Cat::Maquinas);
        }
        let dev = marca::GIT | marca::CARGO_TOML | marca::PACKAGE_JSON | marca::GRADLE | marca::DOTNET | marca::PUBSPEC;
        if NOMBRES_DEV.contains(&nombre.as_str()) || n.marcas & dev != 0 {
            return Ok(Cat::Desarrollo);
        }
    }
    Err(defecto)
}

fn repartir(n: &Nodo, ruta: &mut PathBuf, l: &Lugares, defecto: Cat, raiz: bool, acc: &mut [u64; 9]) {
    let hijos: u64 = n.hijos.iter().map(|h| h.bytes).sum();
    let propios = n.bytes.saturating_sub(hijos);
    let sigue = if raiz {
        Cat::Otros
    } else {
        match decidir(n, ruta, l, defecto) {
            Ok(c) => {
                acc[c as usize] += n.bytes;
                return;
            }
            Err(d) => d,
        }
    };
    // Los archivos sueltos en la raíz del disco son pagefile.sys, hiberfil.sys…
    acc[(if raiz { Cat::Sistema } else { sigue }) as usize] += propios;
    for h in &n.hijos {
        ruta.push(&h.nombre);
        repartir(h, ruta, l, sigue, false, acc);
        ruta.pop();
    }
}

fn resumen(raices: &[Raiz], l: &Lugares) -> Vec<ResumenDisco> {
    let discos = escaneo::discos();
    let mut out = Vec::new();
    for r in raices {
        let Some(d) = discos
            .iter()
            .find(|d| d.punto == r.base || (d.punto == Path::new("/System/Volumes/Data") && r.base == Path::new("/")))
        else {
            continue;
        };
        let mut cats = [0u64; 9];
        repartir(&r.nodo, &mut r.base.clone(), l, Cat::Otros, true, &mut cats);
        let usado = d.total.saturating_sub(d.libre);
        cats[Cat::SinAcceso as usize] = usado.saturating_sub(cats.iter().sum());
        out.push(ResumenDisco { punto: d.punto.clone(), total: d.total, libre: d.libre, cats });
    }
    out
}

pub struct Informe {
    pub discos: Vec<ResumenDisco>,
    pub propuestas: Vec<Propuesta>,
    pub consejos: Vec<Consejo>,
    /// Dónde está el espacio: las carpetas más grandes de cada disco y de tu carpeta personal.
    pub mas_grandes: Vec<(PathBuf, u64)>,
    pub bytes: u64,
    pub archivos: u64,
    pub sin_permiso: u64,
    pub segundos: f64,
    pub cancelado: bool,
}

/// Escanea los discos y analiza lo encontrado. Es lo que hacen la ventana y la terminal.
pub fn escanear_y_analizar(rutas: &[PathBuf], p: &Progreso, lugares: &Lugares) -> Informe {
    let inicio = Instant::now();
    let raices = escaneo::escanear(rutas, p);
    let cancelado = p.cancelar.load(std::sync::atomic::Ordering::Relaxed);
    p.decir("Buscando qué programas tienes instalados…");
    let instalados = Instalados::detectar(&raices, lugares);
    p.decir("Decidiendo qué se puede borrar…");
    let mut informe = analizar(&raices, lugares, &instalados);
    informe.bytes = raices.iter().map(|r| r.nodo.bytes).sum();
    informe.archivos = raices.iter().map(|r| r.nodo.archivos).sum();
    informe.sin_permiso = p.sin_permiso.load(std::sync::atomic::Ordering::Relaxed);
    informe.segundos = inicio.elapsed().as_secs_f64();
    informe.cancelado = cancelado;
    informe
}

pub fn analizar(raices: &[Raiz], l: &Lugares, instalados: &Instalados) -> Informe {
    let mut propuestas = Vec::new();
    let mut consejos = Vec::new();
    for r in raices {
        let mut ruta = r.base.clone();
        visitar(&r.nodo, None, &mut ruta, false, l, &mut propuestas, &mut consejos);
    }
    restos(raices, l, instalados, &mut propuestas);
    versiones_viejas(raices, l, &mut propuestas);
    juegos(raices, &mut propuestas);
    consejos_del_sistema(raices, &mut consejos);
    programas_grandes(raices, l, &mut consejos);
    // Un juego ya sale como propuesta: no se repite como consejo.
    let juegos_propuestos: Vec<String> =
        propuestas.iter().filter_map(|p| p.titulo.strip_prefix("Juego · ").map(str::to_lowercase)).collect();
    consejos.retain(|c| !c.titulo.strip_prefix("Programa grande · ").is_some_and(|n| juegos_propuestos.contains(&n.to_lowercase())));
    Informe {
        discos: resumen(raices, l),
        propuestas: ordenar(propuestas),
        consejos,
        mas_grandes: mas_grandes(raices, l),
        bytes: 0,
        archivos: 0,
        sin_permiso: 0,
        segundos: 0.0,
        cancelado: false,
    }
}

fn visitar(
    n: &Nodo,
    padre: Option<&Nodo>,
    ruta: &mut PathBuf,
    en_git: bool,
    l: &Lugares,
    out: &mut Vec<Propuesta>,
    consejos: &mut Vec<Consejo>,
) {
    if l.es_sistema(ruta) {
        return;
    }
    let nombre = n.nombre.to_string_lossy().to_lowercase();
    let padre_nombre = padre.map(|p| p.nombre.to_string_lossy().to_lowercase()).unwrap_or_default();
    let en_apps = l.en_zona_apps(ruta);

    // 1. Carpetas de compilación de proyectos.
    // Nunca dentro de programas instalados ni de sus datos (romperían extensiones, apps…).
    let en_programas = l.programas.iter().any(|d| dentro_de(ruta, d));
    if let Some(p) = padre
        && !en_apps
        && !en_programas
        && let Some((que, riesgo, como)) = compilacion(&nombre, n, p)
    {
        if n.bytes >= MINIMO {
            let proyecto = p.nombre.to_string_lossy();
            let mut prop = Propuesta::nueva(
                format!("{que} · {proyecto}"),
                como.to_string(),
                ruta.clone(),
                n.bytes,
                riesgo,
            )
            .usada(n.reciente);
            if en_uso(n.reciente) {
                prop.motivo.push_str(" · ¡puede que se esté usando ahora!");
                prop.marcada = false;
            }
            out.push(prop);
        }
        return;
    }

    // 2. Cachés y temporales de los programas.
    if !en_git
        && (en_apps || n.marcas & marca::CACHEDIR_TAG != 0)
        && !paquete_de_sistema(ruta)
        && let Some(que) = cache(&nombre, &padre_nombre)
    {
        if n.bytes >= MINIMO {
            let app = l.app_de(ruta).unwrap_or_else(|| n.nombre.to_string_lossy().into_owned());
            let titulo = if app.eq_ignore_ascii_case(&n.nombre.to_string_lossy()) { que.to_string() } else { format!("{que} · {app}") };
            let modelos = que == "Modelos descargados";
            let mut prop = Propuesta::nueva(
                titulo,
                if modelos {
                    "Se vuelven a descargar si hacen falta, pero pesan mucho".to_string()
                } else {
                    format!("{} · el programa la vuelve a crear si la necesita", n.nombre.to_string_lossy())
                },
                ruta.clone(),
                n.bytes,
                if modelos { Riesgo::Revisar } else { Riesgo::Seguro },
            )
            .vaciar();
            if que == "Archivos temporales" {
                prop.motivo = "Temporales: algún programa abierto puede estar usándolos (esos se saltan)".into();
                prop = prop.sin_marcar();
            }
            out.push(prop);
        }
        return;
    }

    // 3. Papelera.
    if es_papelera(&nombre, &padre_nombre, n, ruta, l) {
        if n.bytes >= MINIMO {
            out.push(
                Propuesta::nueva(
                    "Papelera".into(),
                    "Lo que ya tiraste a la papelera".into(),
                    ruta.clone(),
                    n.bytes,
                    Riesgo::Seguro,
                )
                .usada(n.reciente)
                .vaciar()
                .sin_marcar(),
            );
        }
        return;
    }

    // 4. Emuladores de Android sin usar.
    if nombre.ends_with(".avd") && padre_nombre == "avd" {
        if n.bytes >= MINIMO && dias_desde(n.reciente) >= 90 {
            let mut prop = Propuesta::nueva(
                format!("Emulador de Android · {}", nombre.trim_end_matches(".avd")),
                "Emulador que no se abre desde hace más de 3 meses".into(),
                ruta.clone(),
                n.bytes,
                Riesgo::Revisar,
            )
            .usada(n.reciente);
            prop.rutas.push(ruta.with_extension("ini"));
            out.push(prop);
        }
        return;
    }

    // 5. Máquinas virtuales: solo un consejo (mejor borrarlas desde su programa).
    if n.marcas & marca::MAQUINA_VIRTUAL != 0 {
        if n.bytes >= GB && dias_desde(n.reciente) >= 90 {
            consejos.push(Consejo {
                titulo: format!("Máquina virtual sin usar · {}", n.nombre.to_string_lossy()),
                detalle: format!("Sin usar desde {}. Si ya no la necesitas, bórrala desde VirtualBox/VMware.", hace(n.reciente)),
                bytes: n.bytes,
                accion: None,
            });
        }
        return;
    }

    // 6. Archivos grandes y viejos de tus carpetas (no de los programas).
    if !en_apps && dentro_de(ruta, &l.casa) {
        for f in &n.grandes {
            if let Some(p) = archivo_grande(f, ruta, &nombre) {
                out.push(p);
            }
        }
    }

    let en_git = en_git || n.marcas & marca::GIT != 0;
    for h in &n.hijos {
        ruta.push(&h.nombre);
        visitar(h, Some(n), ruta, en_git, l, out, consejos);
        ruta.pop();
    }
}

/// ¿Es una carpeta de compilación? Solo si el proyecto está al lado (Cargo.toml, package.json…).
fn compilacion(nombre: &str, n: &Nodo, padre: &Nodo) -> Option<(&'static str, Riesgo, &'static str)> {
    use Riesgo::*;
    if n.marcas & marca::GIT != 0 {
        return None;
    }
    let pm = padre.marcas;
    let regenera = "Se regenera al compilar";
    match nombre {
        "target" if pm & marca::CARGO_TOML != 0 && n.marcas & (marca::CACHEDIR_TAG | marca::RUSTC_INFO) != 0 => {
            Some(("Compilación de Rust", Seguro, regenera))
        }
        "node_modules" if pm & marca::PACKAGE_JSON != 0 => {
            Some(("Dependencias de Node", Seguro, "Se recuperan con npm install"))
        }
        ".next" | ".nuxt" | ".svelte-kit" | ".turbo" | ".parcel-cache" | ".angular" if pm & marca::PACKAGE_JSON != 0 => {
            Some(("Compilación web", Seguro, regenera))
        }
        "build" | ".gradle" if pm & marca::GRADLE != 0 => Some(("Compilación de Gradle", Seguro, regenera)),
        "bin" | "obj" if pm & marca::DOTNET != 0 => Some(("Compilación de .NET", Seguro, regenera)),
        ".dart_tool" | "build" if pm & marca::PUBSPEC != 0 => Some(("Compilación de Flutter", Seguro, regenera)),
        _ if n.marcas & marca::CMAKE_CACHE != 0 && (nombre == "build" || nombre == "out" || nombre.starts_with("cmake-build")) => {
            Some(("Compilación de CMake", Seguro, regenera))
        }
        ".venv" | "venv" | "env" if n.marcas & marca::PYVENV != 0 => {
            Some(("Entorno de Python", Revisar, "Se puede recrear con pip install"))
        }
        _ => None,
    }
}

fn cache(nombre: &str, padre: &str) -> Option<&'static str> {
    match nombre {
        "temp" | "tmp" => Some("Archivos temporales"),
        "crashdumps" | "crashpad" | "crash reports" | "crashreports" => Some("Informes de errores"),
        "squirreltemp" => Some("Restos de instaladores"),
        "store" if padre == "pnpm" => Some("Almacén de paquetes"),
        "huggingface" | "torch" => Some("Modelos descargados"),
        _ if CACHES.contains(&nombre) => Some("Caché"),
        _ => None,
    }
}

fn es_papelera(nombre: &str, padre: &str, n: &Nodo, ruta: &Path, l: &Lugares) -> bool {
    // Windows: C:\$Recycle.Bin\<tu usuario>; macOS: ~/.Trash; Linux: ~/.local/share/Trash.
    (padre == "$recycle.bin" && nombre.starts_with("s-1-5-21"))
        || (nombre == ".trash" && ruta.parent().is_some_and(|p| dentro_de(p, &l.casa) && dentro_de(&l.casa, p)))
        || (nombre == "trash" && l.en_zona_apps(ruta) && n.hijos.iter().any(|h| h.nombre == "files"))
}

fn archivo_grande(f: &Archivo, carpeta: &Path, nombre_carpeta: &str) -> Option<Propuesta> {
    let ext = Path::new(&f.nombre).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let en_descargas = matches!(nombre_carpeta, "downloads" | "descargas");
    let (tipo, minimo, dias) = match ext.as_str() {
        "iso" | "img" | "dmg" => ("Imagen de disco", 200 * MB, 30),
        "exe" | "msi" | "msix" | "pkg" | "deb" | "rpm" | "appimage" if en_descargas => ("Instalador", 200 * MB, 30),
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "zst" | "bz2" => ("Archivo comprimido", 200 * MB, 30),
        "vdi" | "vmdk" | "vhd" | "vhdx" | "qcow2" | "ova" => ("Disco de máquina virtual", 500 * MB, 90),
        "mp4" | "mkv" | "mov" | "avi" | "webm" => ("Vídeo", 500 * MB, 90),
        _ => ("Archivo grande", 500 * MB, 90),
    };
    if f.bytes < minimo || dias_desde(f.fecha) < dias {
        return None;
    }
    Some(Propuesta::nueva(
        format!("{tipo} · {}", f.nombre.to_string_lossy()),
        format!("En la carpeta {}", carpeta.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()),
        carpeta.join(&f.nombre),
        f.bytes,
        Riesgo::Revisar,
    )
    .usada(f.fecha))
}

/// Carpetas de datos de programas que ya no están instalados.
fn restos(raices: &[Raiz], l: &Lugares, instalados: &Instalados, out: &mut Vec<Propuesta>) {
    let mut candidatas: Vec<(PathBuf, &Nodo)> = Vec::new();
    for c in &l.contenedores {
        if let Some(n) = buscar(raices, c) {
            candidatas.extend(n.hijos.iter().map(|h| (c.join(&h.nombre), h)));
        }
    }
    if let Some(casa) = buscar(raices, &l.casa) {
        candidatas.extend(
            casa.hijos.iter().filter(|h| h.nombre.to_string_lossy().starts_with('.')).map(|h| (l.casa.join(&h.nombre), h)),
        );
    }
    for (ruta, h) in candidatas {
        let nombre = h.nombre.to_string_lossy();
        let limpio = nombre.trim_start_matches('.');
        let minus = nombre.to_lowercase();
        if h.bytes < 5 * MB
            || dias_desde(h.reciente) < 30
            || l.es_sistema(&ruta)
            || l.es_contenedor(&ruta)
            || l.zonas_apps.iter().any(|z| dentro_de(z, &ruta))
            || CACHES.contains(&minus.as_str())
            || matches!(minus.as_str(), "temp" | "tmp" | "packages" | "programs" | ".trash" | ".ssh" | ".gnupg")
            || instalados.reconoce(limpio)
        {
            continue;
        }
        out.push(Propuesta::nueva(
            format!("Restos de «{limpio}»"),
            "Datos y configuración que quedan de un programa que ya no encuentro instalado".into(),
            ruta,
            h.bytes,
            Riesgo::Revisar,
        )
        .usada(h.reciente));
    }
}

/// Versiones antiguas de los datos de un programa (IntelliJIdea2025.1 cuando ya hay 2025.3).
fn versiones_viejas(raices: &[Raiz], l: &Lugares, out: &mut Vec<Propuesta>) {
    let mut bases: Vec<PathBuf> = l.contenedores.clone();
    if let Some(casa) = buscar(raices, &l.casa) {
        bases.extend(
            casa.hijos.iter().filter(|h| h.nombre.to_string_lossy().starts_with('.')).map(|h| l.casa.join(&h.nombre)),
        );
    }
    for base in bases {
        if let Some(n) = buscar(raices, &base) {
            buscar_versiones(n, &mut base.clone(), 0, out);
        }
    }
}

fn buscar_versiones(n: &Nodo, ruta: &mut PathBuf, nivel: u32, out: &mut Vec<Propuesta>) {
    if nivel > 3 {
        return;
    }
    let mut grupos: HashMap<String, Vec<(Vec<u64>, &Nodo)>> = HashMap::new();
    for h in &n.hijos {
        if h.marcas & (marca::GIT | marca::CARGO_TOML | marca::PACKAGE_JSON) != 0 {
            continue;
        }
        if let Some((prefijo, version)) = version_de(&h.nombre.to_string_lossy()) {
            grupos.entry(prefijo).or_default().push((version, h));
        }
    }
    for (_, mut v) in grupos {
        if v.len() < 2 {
            continue;
        }
        v.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.reciente.cmp(&a.1.reciente)));
        let nueva = v[0].1.nombre.to_string_lossy().into_owned();
        for (_, h) in &v[1..] {
            if h.bytes >= MINIMO {
                out.push(Propuesta::nueva(
                    format!("Versión antigua · {}", h.nombre.to_string_lossy()),
                    format!("Ya tienes una más nueva ({nueva})"),
                    ruta.join(&h.nombre),
                    h.bytes,
                    Riesgo::Revisar,
                )
                .usada(h.reciente));
            }
        }
    }
    for h in &n.hijos {
        ruta.push(&h.nombre);
        buscar_versiones(h, ruta, nivel + 1, out);
        ruta.pop();
    }
}

/// "IntelliJIdea2025.3" > ("intellijidea", [2025, 3]). Nombres sin versión > None.
fn version_de(nombre: &str) -> Option<(String, Vec<u64>)> {
    let i = nombre.find(|c: char| c.is_ascii_digit())?;
    let (prefijo, resto) = nombre.split_at(i);
    if prefijo.chars().filter(|c| c.is_alphabetic()).count() < 2 || !resto.chars().all(|c| c.is_ascii_digit() || ".-_+".contains(c)) {
        return None;
    }
    let numeros = resto.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(|s| s.parse().unwrap_or(0)).collect();
    Some((prefijo.to_lowercase(), numeros))
}

fn consejos_del_sistema(raices: &[Raiz], consejos: &mut Vec<Consejo>) {
    for r in raices {
        if let Some(f) = r.nodo.grandes.iter().find(|f| f.nombre.eq_ignore_ascii_case("hiberfil.sys")) {
            consejos.push(Consejo {
                titulo: "Hibernación (hiberfil.sys)".into(),
                detalle: "Si nunca hibernas el equipo, ejecuta «powercfg /h off» en una terminal de administrador.".into(),
                bytes: f.bytes,
                accion: Some(crate::admin::Accion::QuitarHibernacion),
            });
        }
        if let Some(w) = r.nodo.hijos.iter().find(|h| h.nombre.eq_ignore_ascii_case("Windows.old")) {
            consejos.push(Consejo {
                titulo: "Instalación anterior de Windows (Windows.old)".into(),
                detalle: "Liberador de espacio en disco > Limpiar archivos del sistema > «Instalaciones anteriores de Windows».".into(),
                bytes: w.bytes,
                accion: None,
            });
        }
        if let Some(winsxs) = r.nodo.hijos.iter().find(|h| h.nombre.eq_ignore_ascii_case("Windows")).and_then(|w| {
            w.hijos.iter().find(|h| h.nombre.eq_ignore_ascii_case("WinSxS"))
        }) && winsxs.bytes >= 8 * GB
        {
            consejos.push(Consejo {
                titulo: "Componentes de Windows (WinSxS)".into(),
                detalle: "Liberador de espacio en disco > Limpiar archivos del sistema > «Limpieza de actualizaciones de Windows».".into(),
                bytes: winsxs.bytes,
                accion: Some(crate::admin::Accion::LimpiarComponentes),
            });
        }
    }
}

/// Juegos instalados con los lanzadores (Epic, Steam, Xbox, GOG, Riot, EA): cada uno sale con lo
/// que ocupa y desde cuándo no se toca, para que decidas cuáles ya no juegas. Nunca van marcados.
fn juegos(raices: &[Raiz], out: &mut Vec<Propuesta>) {
    fn buscar_bibliotecas<'a>(n: &'a Nodo, ruta: &mut PathBuf, profundidad: u32, bib: &mut Vec<(PathBuf, &'a Nodo)>) {
        for h in &n.hijos {
            let nombre = h.nombre.to_string_lossy().to_lowercase();
            ruta.push(&h.nombre);
            if nombre == "steamapps" {
                if let Some(c) = h.hijos.iter().find(|x| x.nombre.to_string_lossy().eq_ignore_ascii_case("common")) {
                    bib.push((ruta.join(&c.nombre), c));
                }
            } else if BIBLIOTECAS_JUEGOS.contains(&nombre.as_str()) {
                bib.push((ruta.clone(), h));
            } else if profundidad < 8 {
                buscar_bibliotecas(h, ruta, profundidad + 1, bib);
            }
            ruta.pop();
        }
    }
    let mut bibliotecas = Vec::new();
    for r in raices {
        buscar_bibliotecas(&r.nodo, &mut r.base.clone(), 0, &mut bibliotecas);
    }
    for (ruta_bib, bib) in bibliotecas {
        let lanzador = match ruta_bib.file_name().map(|n| n.to_string_lossy().to_lowercase()).as_deref() {
            Some("common") => "Steam",
            Some("epic games") => "Epic Games",
            Some("xboxgames") => "la app de Xbox",
            Some("gog games") => "GOG",
            Some("riot games") => "Riot",
            Some("ea games") => "EA",
            _ => "su lanzador",
        };
        for j in &bib.hijos {
            // Los componentes del lanzador no son juegos.
            let es_componente = matches!(
                j.nombre.to_string_lossy().to_lowercase().as_str(),
                "launcher" | "directxredist" | "epic online services" | "steamworks shared" | "eosoverlay"
            );
            if j.bytes < GB || es_componente {
                continue;
            }
            out.push(Propuesta::nueva(
                format!("Juego · {}", j.nombre.to_string_lossy()),
                format!("Instalado con {lanzador}. Si lo borras, el lanzador lo sigue mostrando para volver a instalarlo."),
                ruta_bib.join(&j.nombre),
                j.bytes,
                Riesgo::Revisar,
            )
            .usada(j.reciente));
        }
    }
}

/// Los programas instalados que más ocupan, por si alguno ya no lo usas.
fn programas_grandes(raices: &[Raiz], l: &Lugares, consejos: &mut Vec<Consejo>) {
    let mut grandes: Vec<(String, u64)> = Vec::new();
    for carpeta in &l.programas {
        let Some(n) = buscar(raices, carpeta) else { continue };
        for h in &n.hijos {
            // Bajamos mientras casi todo esté en una subcarpeta (Epic Games > Fortnite).
            let mut actual = h;
            for _ in 0..4 {
                match actual.hijos.first() {
                    Some(mayor) if mayor.bytes * 10 >= actual.bytes * 6 => actual = mayor,
                    _ => break,
                }
            }
            if actual.bytes >= 2 * GB {
                grandes.push((actual.nombre.to_string_lossy().trim_end_matches(".app").to_string(), actual.bytes));
            }
        }
    }
    grandes.sort_by_key(|g| std::cmp::Reverse(g.1));
    let como = if cfg!(windows) { "Configuración > Aplicaciones" } else if cfg!(target_os = "macos") { "el Finder (arrástralo a la papelera)" } else { "tu gestor de paquetes" };
    for (nombre, bytes) in grandes.into_iter().take(6) {
        consejos.push(Consejo {
            titulo: format!("Programa grande · {nombre}"),
            detalle: format!("Si ya no lo usas, desinstálalo desde {como}."),
            bytes,
            accion: None,
        });
    }
}

fn mas_grandes(raices: &[Raiz], l: &Lugares) -> Vec<(PathBuf, u64)> {
    let mut v = Vec::new();
    for r in raices {
        v.extend(r.nodo.hijos.iter().filter(|h| h.bytes >= GB).take(6).map(|h| (r.base.join(&h.nombre), h.bytes)));
    }
    if let Some(casa) = buscar(raices, &l.casa) {
        v.extend(casa.hijos.iter().filter(|h| h.bytes >= GB).take(8).map(|h| (l.casa.join(&h.nombre), h.bytes)));
    }
    v
}

/// Quita duplicados, descuenta de cada propuesta lo que ya se propone dentro de ella
/// (para no contar dos veces) y ordena: primero lo seguro, de mayor a menor.
fn ordenar(mut v: Vec<Propuesta>) -> Vec<Propuesta> {
    let mut vistas: Vec<PathBuf> = Vec::new();
    v.retain(|p| {
        let nueva = !vistas.iter().any(|r| dentro_de(r, p.ruta()) && dentro_de(p.ruta(), r));
        vistas.push(p.ruta().to_path_buf());
        nueva
    });

    let dentro = |a: &Path, b: &Path| dentro_de(a, b) && !dentro_de(b, a);
    let n = v.len();
    let mut descontar = vec![0u64; n];
    for i in 0..n {
        for j in 0..n {
            if i == j || !dentro(v[j].ruta(), v[i].ruta()) {
                continue;
            }
            let directa = !(0..n).any(|k| k != i && k != j && dentro(v[j].ruta(), v[k].ruta()) && dentro(v[k].ruta(), v[i].ruta()));
            if directa {
                descontar[i] += v[j].bytes;
            }
        }
    }
    for (p, d) in v.iter_mut().zip(descontar) {
        if d > 0 {
            p.bytes = p.bytes.saturating_sub(d);
            p.motivo.push_str(&format!(" · sin contar {} que ya propongo aparte", tamano(d)));
        }
    }
    v.retain(|p| p.bytes >= 5 * MB);
    v.sort_by(|a, b| (a.riesgo != Riesgo::Seguro).cmp(&(b.riesgo != Riesgo::Seguro)).then(b.bytes.cmp(&a.bytes)));
    v
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn versiones() {
        assert_eq!(version_de("IntelliJIdea2025.3"), Some(("intellijidea".into(), vec![2025, 3])));
        assert_eq!(version_de("AndroidStudio2024.3.2"), Some(("androidstudio".into(), vec![2024, 3, 2])));
        assert_eq!(version_de("jdk-17.0.2"), Some(("jdk-".into(), vec![17, 0, 2])));
        assert_eq!(version_de("1.99.1-x86_64-pc-windows-msvc"), None);
        assert_eq!(version_de("v18"), None);
        assert_eq!(version_de("Python3 old"), None);
    }

    #[test]
    fn caches_por_nombre() {
        assert_eq!(cache("dxcache", "nvidia"), Some("Caché"));
        assert_eq!(cache("store", "pnpm"), Some("Almacén de paquetes"));
        assert_eq!(cache("store", "otra"), None);
        assert_eq!(cache("documentos", "x"), None);
    }
}
