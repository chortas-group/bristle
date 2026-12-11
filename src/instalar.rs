//! Instalar el programa en el equipo para abrirlo buscando su nombre: Windows (menú Inicio),
//! macOS (carpeta Aplicaciones del usuario) y Linux (lanzador de aplicaciones).
//! Todo va en la carpeta del usuario: no hacen falta permisos de administrador.

use std::fs;
use std::path::{Path, PathBuf};

const NOMBRE: &str = "Bristle";
const BIN: &str = "bristle";
#[cfg(any(windows, target_os = "macos"))]
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn var(n: &str) -> Option<PathBuf> {
    std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Dónde queda (o quedaría) el ejecutable instalado.
pub fn destino() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        Some(var("LOCALAPPDATA")?.join("Programs").join(NOMBRE).join(format!("{BIN}.exe")))
    }
    #[cfg(target_os = "macos")]
    {
        Some(var("HOME")?.join("Applications").join(format!("{NOMBRE}.app")).join("Contents").join("MacOS").join(BIN))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Some(var("HOME")?.join(".local").join("bin").join(BIN))
    }
}

fn mismo(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// ¿Es este programa la copia instalada?
pub fn esta_instalado() -> bool {
    match (destino(), std::env::current_exe()) {
        (Some(d), Ok(e)) => mismo(&e, &d),
        _ => false,
    }
}

/// Instala una copia de este programa y crea su acceso en el menú.
pub fn instalar() -> Result<String, String> {
    let dest = destino().ok_or("No encuentro tu carpeta personal")?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = dest.parent().ok_or("Ruta de instalación no válida")?;
    fs::create_dir_all(dir).map_err(|e| format!("No se pudo crear {}: {e}", dir.display()))?;
    if !mismo(&exe, &dest) {
        // Una copia anterior en marcha no se puede pisar en Windows, pero sí apartar.
        if dest.exists() {
            let _ = fs::rename(&dest, dest.with_extension("viejo"));
        }
        fs::copy(&exe, &dest).map_err(|e| format!("No se pudo copiar el programa: {e}"))?;
        let _ = fs::remove_file(dest.with_extension("viejo"));
    }
    hacer_ejecutable(&dest);
    integrar(&dest)?;
    Ok(format!("{NOMBRE} instalado en {}. Ya puedes abrirlo buscando «{NOMBRE}» en tu menú de aplicaciones.", dest.display()))
}

/// Quita el acceso del menú y la copia instalada.
pub fn desinstalar() -> Result<String, String> {
    let dest = destino().ok_or("No encuentro tu carpeta personal")?;
    // Que ningún asistente se quede apuntando a un programa que ya no está.
    crate::integraciones::quitar_de_todos(&dest);
    quitar(&dest)?;
    Ok(format!("{NOMBRE} desinstalado."))
}

/// Abre la copia instalada (para cambiarse a ella tras instalar).
pub fn abrir_instalada() -> Result<(), String> {
    let dest = destino().ok_or("No encuentro tu carpeta personal")?;
    std::process::Command::new(dest).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(unix)]
fn hacer_ejecutable(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
fn hacer_ejecutable(_: &Path) {}

// ───────────────────────────── icono ─────────────────────────────

/// El icono del programa como imagen PNG de 256×256.
fn icono_png() -> Vec<u8> {
    let i = crate::logo::icono(16);
    png(i.width, i.height, &i.rgba)
}

fn crc32(datos: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for b in datos {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn adler32(datos: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for x in datos {
        a = (a + u32::from(*x)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

/// Un PNG sin comprimir (bloques «stored» de zlib): sin dependencias.
fn png(ancho: u32, alto: u32, rgba: &[u8]) -> Vec<u8> {
    let fila = ancho as usize * 4;
    let mut crudo = Vec::with_capacity((fila + 1) * alto as usize);
    for y in 0..alto as usize {
        crudo.push(0);
        crudo.extend_from_slice(&rgba[y * fila..(y + 1) * fila]);
    }
    let mut z = vec![0x78, 0x01];
    let trozos: Vec<&[u8]> = crudo.chunks(65535).collect();
    for (i, t) in trozos.iter().enumerate() {
        z.push(u8::from(i + 1 == trozos.len()));
        let n = t.len() as u16;
        z.extend(n.to_le_bytes());
        z.extend((!n).to_le_bytes());
        z.extend_from_slice(t);
    }
    z.extend(adler32(&crudo).to_be_bytes());

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut trozo = |tipo: &[u8; 4], datos: &[u8]| {
        out.extend((datos.len() as u32).to_be_bytes());
        let mut cuerpo = tipo.to_vec();
        cuerpo.extend_from_slice(datos);
        out.extend_from_slice(&cuerpo);
        out.extend(crc32(&cuerpo).to_be_bytes());
    };
    let mut cabecera = Vec::new();
    cabecera.extend(ancho.to_be_bytes());
    cabecera.extend(alto.to_be_bytes());
    cabecera.extend([8, 6, 0, 0, 0]); // 8 bits, RGBA
    trozo(b"IHDR", &cabecera);
    trozo(b"IDAT", &z);
    trozo(b"IEND", &[]);
    out
}

// ───────────────────────────── Windows ─────────────────────────────

#[cfg(windows)]
const CLAVE_REGISTRO: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Bristle";

#[cfg(windows)]
fn acceso_directo() -> Result<PathBuf, String> {
    let inicio = var("APPDATA").ok_or("No encuentro la carpeta del menú Inicio")?;
    Ok(inicio.join(r"Microsoft\Windows\Start Menu\Programs").join(format!("{NOMBRE}.lnk")))
}

#[cfg(windows)]
fn integrar(dest: &Path) -> Result<(), String> {
    use std::process::Command;

    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    use crate::util::sin_ventana;

    let dir = dest.parent().ok_or("Ruta no válida")?;
    // Icono .ico con el PNG dentro (Windows lo admite desde Vista).
    let png = icono_png();
    let mut ico = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
    ico.extend((png.len() as u32).to_le_bytes());
    ico.extend(22u32.to_le_bytes());
    ico.extend(png);
    let ruta_ico = dir.join(format!("{BIN}.ico"));
    fs::write(&ruta_ico, ico).map_err(|e| format!("No se pudo guardar el icono: {e}"))?;

    let lnk = acceso_directo()?;
    let q = |p: &Path| p.display().to_string().replace('\'', "''");
    let orden = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $s.TargetPath='{}'; $s.IconLocation='{}'; $s.Description='Libera espacio y memoria'; $s.Save()",
        q(&lnk),
        q(dest),
        q(&ruta_ico)
    );
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &orden]);
    let salida = sin_ventana(&mut cmd).output().map_err(|e| format!("No se pudo crear el acceso directo: {e}"))?;
    if !salida.status.success() {
        return Err(format!("No se pudo crear el acceso directo: {}", String::from_utf8_lossy(&salida.stderr).trim()));
    }

    // Aparece en Configuración > Aplicaciones, con su botón de desinstalar.
    let (clave, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(CLAVE_REGISTRO).map_err(|e| e.to_string())?;
    let texto = |p: &Path| p.display().to_string();
    let valores = [
        ("DisplayName", NOMBRE.to_string()),
        ("DisplayVersion", VERSION.to_string()),
        ("Publisher", "Chortas Digital".to_string()),
        ("InstallLocation", texto(dir)),
        ("DisplayIcon", texto(&ruta_ico)),
        ("UninstallString", format!("\"{}\" uninstall", dest.display())),
    ];
    for (k, v) in valores {
        clave.set_value(k, &v.as_str()).map_err(|e| e.to_string())?;
    }
    clave.set_value("NoModify", &1u32).map_err(|e| e.to_string())?;
    clave.set_value("NoRepair", &1u32).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(windows)]
fn quitar(dest: &Path) -> Result<(), String> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    if let Ok(lnk) = acceso_directo() {
        let _ = fs::remove_file(lnk);
    }
    let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(CLAVE_REGISTRO);
    let dir = dest.parent().ok_or("Ruta no válida")?;
    let _ = fs::remove_file(dir.join(format!("{BIN}.ico")));
    let en_marcha = std::env::current_exe().is_ok_and(|e| mismo(&e, dest));
    if en_marcha {
        // Windows no deja borrar un programa en marcha: se borra al cerrarse.
        self_replace::self_delete_outside_path(dir).map_err(|e| format!("No se pudo borrar el programa: {e}"))?;
    } else {
        let _ = fs::remove_file(dest);
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

// ───────────────────────────── macOS ─────────────────────────────

#[cfg(target_os = "macos")]
fn integrar(dest: &Path) -> Result<(), String> {
    // dest = …/Bristle.app/Contents/MacOS/bin
    let contents = dest.parent().and_then(Path::parent).ok_or("Ruta no válida")?;
    let recursos = contents.join("Resources");
    fs::create_dir_all(&recursos).map_err(|e| e.to_string())?;
    let png = icono_png();
    let mut icns = b"icns".to_vec();
    icns.extend(((png.len() + 16) as u32).to_be_bytes());
    icns.extend(b"ic08");
    icns.extend(((png.len() + 8) as u32).to_be_bytes());
    icns.extend(png);
    fs::write(recursos.join(format!("{BIN}.icns")), icns).map_err(|e| e.to_string())?;
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>{NOMBRE}</string>
  <key>CFBundleDisplayName</key><string>{NOMBRE}</string>
  <key>CFBundleIdentifier</key><string>com.chortas.{BIN}</string>
  <key>CFBundleExecutable</key><string>{BIN}</string>
  <key>CFBundleIconFile</key><string>{BIN}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{VERSION}</string>
  <key>CFBundleVersion</key><string>{VERSION}</string>
  <key>LSMinimumSystemVersion</key><string>10.13</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"#
    );
    fs::write(contents.join("Info.plist"), plist).map_err(|e| e.to_string())?;
    // Avisa a Finder y Spotlight de que hay una app nueva.
    if let Some(app) = contents.parent() {
        let _ = std::process::Command::new("touch").arg(app).status();
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn quitar(dest: &Path) -> Result<(), String> {
    let app = dest.parent().and_then(Path::parent).and_then(Path::parent).ok_or("Ruta no válida")?;
    fs::remove_dir_all(app).map_err(|e| format!("No se pudo borrar {}: {e}", app.display()))
}

// ───────────────────────────── Linux ─────────────────────────────

#[cfg(all(unix, not(target_os = "macos")))]
fn rutas_linux() -> Option<(PathBuf, PathBuf)> {
    let datos = var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local").join("share")))?;
    Some((datos.join("applications").join(format!("{BIN}.desktop")), datos.join("icons/hicolor/256x256/apps").join(format!("{BIN}.png"))))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn integrar(dest: &Path) -> Result<(), String> {
    let (desktop, icono) = rutas_linux().ok_or("No encuentro tu carpeta de datos")?;
    for p in [&desktop, &icono] {
        if let Some(d) = p.parent() {
            fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
    }
    fs::write(&icono, icono_png()).map_err(|e| e.to_string())?;
    let entrada = format!(
        "[Desktop Entry]\nType=Application\nName={NOMBRE}\nComment=Libera espacio y memoria\nExec={}\nIcon={BIN}\nTerminal=false\nCategories=System;Utility;\nKeywords=limpiar;cache;disco;ram;clean;\n",
        dest.display()
    );
    fs::write(&desktop, entrada).map_err(|e| e.to_string())?;
    if let Some(dir) = desktop.parent() {
        let _ = std::process::Command::new("update-desktop-database").arg(dir).status();
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn quitar(dest: &Path) -> Result<(), String> {
    if let Some((desktop, icono)) = rutas_linux() {
        let _ = fs::remove_file(desktop);
        let _ = fs::remove_file(icono);
    }
    fs::remove_file(dest).map_err(|e| format!("No se pudo borrar {}: {e}", dest.display()))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn png_valido() {
        let p = png(2, 2, &[255; 16]);
        assert_eq!(&p[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        assert_eq!(&p[p.len() - 8..p.len() - 4], b"IEND");
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }
}