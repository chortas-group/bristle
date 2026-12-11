//! Borrado tolerante: si un archivo está abierto o no hay permiso, lo salta y sigue con el resto.
//! Nunca sigue enlaces simbólicos ni uniones: borra el enlace, no lo que hay al otro lado.

use std::fs;
use std::path::Path;

use crate::reglas::Propuesta;
use crate::util::Lugares;

/// Marcas de Cargo. Se borran las últimas para que, si algo queda a medias,
/// la carpeta se siga reconociendo como `target/` la próxima vez.
const MARCAS: &[&str] = &["CACHEDIR.TAG", ".rustc_info.json"];

/// Borra una propuesta. Devuelve (liberado, lo que no se pudo borrar).
pub fn propuesta(p: &Propuesta, lugares: &Lugares) -> (u64, u64) {
    let antes: u64 = p.rutas.iter().map(|r| medir(r)).sum();
    for ruta in &p.rutas {
        // Última barrera, pase lo que pase en las reglas.
        if !lugares.es_borrable(ruta) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(ruta) else { continue };
        if meta.is_dir() {
            if p.solo_contenido {
                vaciar(ruta, &[]);
            } else {
                vaciar(ruta, MARCAS);
                if solo_quedan(ruta, MARCAS) {
                    vaciar(ruta, &[]);
                    let _ = fs::remove_dir(ruta);
                }
            }
        } else {
            borrar_archivo(ruta);
        }
    }
    let queda: u64 = p.rutas.iter().map(|r| medir(r)).sum();
    (antes.saturating_sub(queda), queda)
}

/// Lo que ocupa una ruta (archivo o carpeta), sin seguir enlaces.
pub fn medir(ruta: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(ruta) else { return 0 };
    if !meta.is_dir() {
        return if meta.file_type().is_symlink() { 0 } else { meta.len() };
    }
    let mut total = 0;
    let mut pendientes = vec![ruta.to_path_buf()];
    while let Some(dir) = pendientes.pop() {
        let Ok(entradas) = fs::read_dir(&dir) else { continue };
        for e in entradas.flatten() {
            match e.file_type() {
                Ok(t) if t.is_symlink() => {}
                Ok(t) if t.is_dir() => pendientes.push(e.path()),
                _ => total += e.metadata().map_or(0, |m| m.len()),
            }
        }
    }
    total
}

/// Borra lo que hay dentro de `ruta`, salvo las entradas de primer nivel que se llamen como `salvo`.
fn vaciar(ruta: &Path, salvo: &[&str]) {
    let Ok(entradas) = fs::read_dir(ruta) else { return };
    for entrada in entradas.flatten() {
        if salvo.iter().any(|s| entrada.file_name() == *s) {
            continue;
        }
        let p = entrada.path();
        match entrada.file_type() {
            Ok(t) if t.is_symlink() => {
                let _ = fs::remove_file(&p).or_else(|_| fs::remove_dir(&p));
            }
            Ok(t) if t.is_dir() => {
                // Lo rápido primero; si algo falla dentro, bajamos y borramos lo que se pueda.
                if fs::remove_dir_all(&p).is_err() {
                    vaciar(&p, &[]);
                    let _ = fs::remove_dir(&p);
                }
            }
            _ => borrar_archivo(&p),
        }
    }
}

fn solo_quedan(ruta: &Path, nombres: &[&str]) -> bool {
    fs::read_dir(ruta).is_ok_and(|mut entradas| {
        entradas.all(|e| e.is_ok_and(|e| nombres.iter().any(|n| e.file_name() == *n)))
    })
}

fn borrar_archivo(p: &Path) {
    if fs::remove_file(p).is_err() {
        quitar_solo_lectura(p);
        let _ = fs::remove_file(p);
    }
}

/// En Windows los archivos de solo lectura no se dejan borrar (pasa mucho en `.git` y `node_modules`).
#[cfg(windows)]
fn quitar_solo_lectura(p: &Path) {
    if let Ok(meta) = fs::symlink_metadata(p) {
        let mut permisos = meta.permissions();
        if permisos.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            permisos.set_readonly(false);
            let _ = fs::set_permissions(p, permisos);
        }
    }
}

/// En macOS y Linux borrar depende de la carpeta, no del archivo: no hay nada que hacer.
#[cfg(not(windows))]
fn quitar_solo_lectura(_: &Path) {}
