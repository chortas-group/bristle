//! Acciones que necesitan permisos de administrador (solo Windows por ahora) y cómo pedirlos.
//! Bristle no se eleva por su cuenta: el usuario pulsa el botón, Windows le enseña su ventana de
//! «¿Permitir que esta aplicación haga cambios?» y solo si acepta se abre una copia con permisos.

use std::process::Child;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Accion {
    QuitarHibernacion,
    LimpiarComponentes,
}

impl Accion {
    pub fn titulo(self) -> &'static str {
        match self {
            Accion::QuitarHibernacion => "Desactivar la hibernación",
            Accion::LimpiarComponentes => "Limpiar componentes de Windows",
        }
    }

    pub fn detalle(self) -> &'static str {
        match self {
            Accion::QuitarHibernacion => {
                "Ejecuta «powercfg /h off»: borra hiberfil.sys y desactiva la hibernación y el inicio rápido. \
                 Se puede volver a activar con «powercfg /h on»."
            }
            Accion::LimpiarComponentes => {
                "Ejecuta «DISM /Online /Cleanup-Image /StartComponentCleanup»: elimina versiones antiguas de \
                 componentes de Windows Update (WinSxS). Puede tardar varios minutos y no se puede deshacer."
            }
        }
    }

    /// Ejecuta la acción. Hay que tener permisos de administrador.
    pub fn ejecutar(self) -> Result<String, String> {
        #[cfg(windows)]
        {
            use std::process::Command;
            use crate::util::sin_ventana;
            let mut cmd = match self {
                Accion::QuitarHibernacion => {
                    let mut c = Command::new("powercfg");
                    c.args(["/h", "off"]);
                    c
                }
                Accion::LimpiarComponentes => {
                    let mut c = Command::new("dism.exe");
                    c.args(["/Online", "/Cleanup-Image", "/StartComponentCleanup"]);
                    c
                }
            };
            let salida = sin_ventana(&mut cmd).output().map_err(|e| format!("No se pudo ejecutar: {e}"))?;
            let texto = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
            if salida.status.success() {
                Ok("Hecho. Vuelve a escanear para ver el espacio recuperado.".into())
            } else {
                let mut m = texto(&salida.stderr);
                if m.is_empty() {
                    m = texto(&salida.stdout);
                }
                Err(if m.is_empty() { "El sistema ha rechazado la acción.".into() } else { m })
            }
        }
        #[cfg(not(windows))]
        {
            let _ = self;
            Err("Esta acción solo está disponible en Windows.".into())
        }
    }
}

/// ¿Se está ejecutando con permisos de administrador?
pub fn es_admin() -> bool {
    #[cfg(windows)]
    {
        use std::process::Command;
        use crate::util::sin_ventana;
        // «fsutil dirty query» solo funciona con permisos de administrador.
        let mut cmd = Command::new("fsutil");
        cmd.args(["dirty", "query", "C:"]);
        sin_ventana(&mut cmd).output().is_ok_and(|o| o.status.success())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Pide permisos: Windows enseña su ventana de confirmación y, si se acepta, abre otra copia de
/// Bristle con permisos de administrador. El proceso devuelto termina con éxito si se aceptó.
pub fn pedir_permisos() -> Result<Child, String> {
    #[cfg(windows)]
    {
        use std::process::Command;
        use crate::util::sin_ventana;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let ruta = exe.display().to_string().replace('\'', "''");
        let orden = format!("Start-Process -FilePath '{ruta}' -Verb RunAs -ErrorAction Stop");
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &orden]);
        sin_ventana(&mut cmd).spawn().map_err(|e| format!("No se pudo pedir permisos: {e}"))
    }
    #[cfg(not(windows))]
    {
        Err("Pedir permisos de administrador solo está disponible en Windows.".into())
    }
}