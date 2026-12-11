//! RAM: qué programas gastan más memoria, y cerrarlos.
//!
//! No hay botón mágico de «limpiar RAM»: el sistema ya usa la memoria libre como caché y la
//! cede sola en cuanto algo la necesita; vaciarla a la fuerza solo hace que todo vaya más lento.
//! Lo que de verdad libera RAM es cerrar lo que la está usando.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::thread;
use std::time::{Duration, Instant};

use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};

/// No enseñamos programas que usen menos (salvo que se busquen por nombre).
pub const MINIMO: u64 = 50 * 1024 * 1024;
const CUANTOS: usize = 20;

/// Del sistema o del escritorio: nunca se ofrece cerrarlos.
const PROTEGIDOS: &[&str] = &[
    // Windows
    "explorer", "dwm", "csrss", "winlogon", "wininit", "services", "lsass", "svchost", "smss", "sihost", "ctfmon",
    "fontdrvhost", "taskhostw", "runtimebroker", "searchhost", "searchindexer", "startmenuexperiencehost",
    "shellexperiencehost", "textinputhost", "applicationframehost", "dllhost", "conhost", "msmpeng",
    "memory compression", "registry", "system", "idle", "lockapp", "securityhealthsystray", "audiodg",
    // macOS
    "kernel_task", "launchd", "windowserver", "loginwindow", "finder", "dock", "systemuiserver", "controlcenter",
    // Linux
    "systemd", "init", "xorg", "xwayland", "gnome-shell", "plasmashell", "kwin_x11", "kwin_wayland", "pipewire",
    "wireplumber", "pulseaudio", "dbus-daemon", "sshd", "gdm", "sddm", "mutter",
];

pub struct Memoria {
    pub total: u64,
    pub disponible: u64,
}

impl Memoria {
    pub fn usada(&self) -> u64 {
        self.total.saturating_sub(self.disponible)
    }
}

#[derive(Clone)]
pub struct Grupo {
    pub nombre: String,
    pub pids: Vec<Pid>,
    pub bytes: u64,
    /// Cada proceso del programa con su memoria, de más a menos.
    pub detalle: Vec<(Pid, u64)>,
}

pub struct Ram {
    sys: System,
}

impl Ram {
    pub fn nueva() -> Option<Self> {
        System::new().ok().map(|sys| Ram { sys })
    }

    pub fn memoria(&mut self) -> Memoria {
        self.sys.refresh_memory();
        Memoria { total: self.sys.total_memory(), disponible: self.sys.available_memory() }
    }

    /// Tus programas agrupados por nombre (Chrome con 30 procesos sale una vez), de más a menos RAM.
    pub fn programas(&mut self, filtro: Option<&str>, minimo_bytes: u64) -> Vec<Grupo> {
        self.refrescar(ProcessesToUpdate::All);
        let yo = sysinfo::get_current_pid().ok();
        let mi_usuario = yo.and_then(|p| self.sys.process(p)).and_then(|p| p.user_id()).cloned();

        // Nunca ofrecemos cerrar la terminal desde la que se ejecuta Bristle (ni lo que hay por encima).
        let mut antepasados = Vec::new();
        let mut actual = yo;
        while let Some(pid) = actual {
            let Some(p) = self.sys.process(pid) else { break };
            antepasados.push(clave(p.name()));
            actual = p.parent();
            if antepasados.len() > 32 {
                break;
            }
        }

        let filtro = filtro.map(str::to_lowercase);
        let mut grupos: HashMap<String, Grupo> = HashMap::new();
        for (pid, p) in self.sys.processes() {
            if mi_usuario.is_some() && p.user_id() != mi_usuario.as_ref() {
                continue; // De otro usuario o del sistema.
            }
            let k = clave(p.name());
            if PROTEGIDOS.contains(&k.as_str()) || antepasados.contains(&k) {
                continue;
            }
            if filtro.as_ref().is_some_and(|f| !k.contains(f.as_str())) {
                continue;
            }
            let g = grupos.entry(k).or_insert_with(|| Grupo { nombre: bonito(p.name()), pids: Vec::new(), bytes: 0, detalle: Vec::new() });
            g.pids.push(*pid);
            g.bytes += p.memory();
            g.detalle.push((*pid, p.memory()));
        }
        let minimo = if filtro.is_some() { 0 } else { minimo_bytes };
        let mut v: Vec<Grupo> = grupos.into_values().filter(|g| g.bytes >= minimo).collect();
        for g in &mut v {
            g.detalle.sort_by_key(|d| Reverse(d.1));
        }
        v.sort_by_key(|g| Reverse(g.bytes));
        v.truncate(CUANTOS);
        v
    }

    /// Pide cerrar como si pulsaras la X: el programa puede guardar o preguntar antes.
    pub fn pedir_cierre(&mut self, pids: &[Pid]) {
        self.refrescar(ProcessesToUpdate::Some(pids));
        #[cfg(windows)]
        for trozo in pids.chunks(40) {
            // taskkill sin /F manda a las ventanas la orden de cerrarse.
            let mut cmd = std::process::Command::new("taskkill");
            for pid in trozo {
                cmd.arg("/PID").arg(pid.as_u32().to_string());
            }
            let _ = crate::util::sin_ventana(&mut cmd).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
        }
        #[cfg(not(windows))]
        for pid in pids {
            if let Some(p) = self.sys.process(*pid) {
                p.kill_with(sysinfo::Signal::Term);
            }
        }
    }

    /// Cierra a la fuerza. Se pierde lo que no esté guardado.
    pub fn forzar(&mut self, pids: &[Pid]) {
        self.refrescar(ProcessesToUpdate::Some(pids));
        for pid in pids {
            if let Some(p) = self.sys.process(*pid) {
                p.kill();
            }
        }
    }

    /// Espera a que se cierren. Devuelve los que siguen abiertos.
    pub fn esperar(&mut self, pids: &[Pid], max: Duration) -> Vec<Pid> {
        let inicio = Instant::now();
        loop {
            self.refrescar(ProcessesToUpdate::Some(pids));
            let vivos: Vec<Pid> = pids
                .iter()
                .copied()
                .filter(|p| self.sys.process(*p).is_some_and(|p| p.status() != ProcessStatus::Zombie))
                .collect();
            if vivos.is_empty() || inicio.elapsed() >= max {
                return vivos;
            }
            thread::sleep(Duration::from_millis(300));
        }
    }

    fn refrescar(&mut self, cuales: ProcessesToUpdate<'_>) {
        self.sys.refresh_processes_specifics(
            cuales,
            true,
            ProcessRefreshKind::nothing().with_memory().with_user(UpdateKind::OnlyIfNotSet).without_tasks(),
        );
    }
}

fn clave(nombre: &OsStr) -> String {
    let n = nombre.to_string_lossy().to_lowercase();
    n.strip_suffix(".exe").map(str::to_string).unwrap_or(n)
}

fn bonito(nombre: &OsStr) -> String {
    let n = nombre.to_string_lossy().into_owned();
    if n.to_lowercase().ends_with(".exe") { n[..n.len() - 4].to_string() } else { n }
}
