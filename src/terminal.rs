//! Modo terminal (`bristle --terminal`): lo mismo que la ventana, con texto y números.

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::thread;
use std::time::Duration;

use crate::escaneo::{self, Progreso};
use crate::ram::Ram;
use crate::reglas::{self, Riesgo};
use crate::util::{Lugares, VERSION, hace, numero, tamano};
use crate::borrar;

pub fn disco(carpetas: Vec<PathBuf>, solo_ver: bool) {
    let Some(lugares) = Lugares::detectar() else {
        eprintln!("No encuentro tu carpeta personal.");
        std::process::exit(1);
    };
    println!("bristle {VERSION} · escaneo del equipo\n");

    let rutas: Vec<PathBuf> = if carpetas.is_empty() {
        let discos = escaneo::discos();
        for d in &discos {
            println!(
                "  {}  {} usados de {} · {} libres",
                d.punto.display(),
                tamano(d.total - d.libre),
                tamano(d.total),
                tamano(d.libre)
            );
        }
        println!();
        discos.into_iter().map(|d| d.punto).collect()
    } else {
        if let Some(mal) = carpetas.iter().find(|c| !c.is_dir()) {
            eprintln!("No existe la carpeta: {}", mal.display());
            std::process::exit(1);
        }
        carpetas
    };

    let progreso = Arc::new(Progreso::default());
    let hilo = {
        let p = Arc::clone(&progreso);
        let l = lugares.clone();
        thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn(move || reglas::escanear_y_analizar(&rutas, &p, &l))
            .expect("no se pudo crear el hilo de escaneo")
    };
    let interactiva = io::stdout().is_terminal();
    while !hilo.is_finished() {
        if interactiva {
            let linea = format!(
                "  {} archivos · {} revisados · {}",
                numero(progreso.archivos.load(Relaxed)),
                tamano(progreso.bytes.load(Relaxed)),
                progreso.texto()
            );
            print!("\r{:<100.100}", linea);
            io::stdout().flush().ok();
        }
        thread::sleep(Duration::from_millis(200));
    }
    if interactiva {
        print!("\r{:<100}\r", "");
    }
    let Ok(mut informe) = hilo.join() else {
        eprintln!("El escaneo ha fallado.");
        std::process::exit(1);
    };

    println!(
        "Revisados {} en {} archivos ({:.0} s). Carpetas sin permiso para leer: {} (es normal).\n",
        tamano(informe.bytes),
        numero(informe.archivos),
        informe.segundos,
        numero(informe.sin_permiso)
    );
    for d in &informe.discos {
        let usado = d.total.saturating_sub(d.libre);
        println!("{}  {} usados de {} · {} libres", d.punto.display(), tamano(usado), tamano(d.total), tamano(d.libre));
        for c in crate::reglas::Cat::TODAS {
            let b = d.cats[c as usize];
            if b < d.total / 200 {
                continue;
            }
            let pct = b * 100 / d.total.max(1);
            println!("  {:<30} {:>9} {:>3} %  {}", c.nombre(), tamano(b), pct, "█".repeat((pct as usize).div_ceil(3)));
        }
        println!();
    }
    if !informe.mas_grandes.is_empty() {
        println!("Dónde está el espacio");
        for (ruta, bytes) in &informe.mas_grandes {
            println!("  {:>9}  {}", tamano(*bytes), ruta.display());
        }
        println!();
    }

    let props = &informe.propuestas;
    let mut n = 0;
    for (titulo, riesgo) in [("Se puede borrar sin perder nada", Riesgo::Seguro), ("Revisa antes de borrar", Riesgo::Revisar)] {
        let grupo: Vec<_> = props.iter().filter(|p| p.riesgo == riesgo).collect();
        if grupo.is_empty() {
            continue;
        }
        println!("{titulo}");
        for p in grupo {
            n += 1;
            println!("{n:>4}) [{}] {:>9}  {}", if p.marcada { "x" } else { " " }, tamano(p.bytes), p.titulo);
            println!("                    {}", p.motivo);
            if p.uso != 0 {
                println!("                    {}: {}", p.etiqueta_uso(), hace(p.uso));
            }
            println!("                    {}", p.ruta().display());
        }
        println!();
    }
    if !informe.consejos.is_empty() {
        println!("Consejos (esto no lo borra Bristle)");
        for c in &informe.consejos {
            println!("   · {} — {}: {}", c.titulo, tamano(c.bytes), c.detalle);
        }
        println!();
    }
    if props.is_empty() {
        println!("No he encontrado nada que merezca la pena borrar.");
        return;
    }
    let marcado: u64 = props.iter().filter(|p| p.marcada).map(|p| p.bytes).sum();
    println!("Marcado con [x]: {}  ·  Todo: {}\n", tamano(marcado), tamano(props.iter().map(|p| p.bytes).sum()));
    if solo_ver {
        return;
    }

    let marcadas: Vec<usize> = (0..props.len()).filter(|&i| props[i].marcada).collect();
    let Some(elegidos) = pedir_eleccion(
        "¿Qué borro? «marcado» (lo de [x]), números (ej. 1,3,5-7), «todo», o Enter para salir: ",
        props.len(),
        &marcadas,
    ) else {
        return println!("No he borrado nada.");
    };
    let bytes: u64 = elegidos.iter().map(|&i| props[i].bytes).sum();
    let revisar = elegidos.iter().filter(|&&i| props[i].riesgo == Riesgo::Revisar).count();
    if revisar > 0 {
        println!("Ojo: {revisar} de lo elegido es de «Revisa antes de borrar».");
    }
    if !confirmar(&format!("Voy a borrar {} cosa(s), {} en total. No se puede deshacer. ¿Seguro? [s/N]: ", elegidos.len(), tamano(bytes))) {
        return println!("No he borrado nada.");
    }

    println!();
    let (mut liberado, mut queda) = (0, 0);
    for (k, &i) in elegidos.iter().enumerate() {
        let p = &mut informe.propuestas[i];
        print!("  [{}/{}] {} … ", k + 1, elegidos.len(), p.titulo);
        io::stdout().flush().ok();
        let (hecho, resto) = borrar::propuesta(p, &lugares);
        liberado += hecho;
        queda += resto;
        if resto == 0 { println!("{}", tamano(hecho)) } else { println!("{} (quedan {} en uso)", tamano(hecho), tamano(resto)) }
    }
    println!("\nListo: he liberado {}.", tamano(liberado));
    if queda > 0 {
        println!("No se ha podido borrar {} (archivos abiertos o sin permiso).", tamano(queda));
    }
}

pub fn ram(filtro: Option<&str>, solo_ver: bool) {
    let Some(mut ram) = Ram::nueva() else {
        eprintln!("No puedo leer la memoria de este sistema.");
        std::process::exit(1);
    };
    let antes = ram.memoria();
    println!("bristle {VERSION} · memoria RAM\n");
    println!(
        "En uso: {} de {} ({} %) · disponible: {}\n",
        tamano(antes.usada()),
        tamano(antes.total),
        antes.usada() * 100 / antes.total.max(1),
        tamano(antes.disponible)
    );
    let grupos = ram.programas(filtro, crate::ram::MINIMO);
    if grupos.is_empty() {
        return println!("{}", if filtro.is_some() { "No hay ningún programa tuyo que se llame así." } else { "Ningún programa tuyo usa más de 50 MB." });
    }
    println!("Lo que más memoria usa:");
    for (i, g) in grupos.iter().enumerate() {
        let veces = if g.pids.len() > 1 { format!("  ({} procesos)", g.pids.len()) } else { String::new() };
        println!("{:>4})  {:>9}  {}{veces}", i + 1, tamano(g.bytes), g.nombre);
    }
    println!();
    if solo_ver {
        return;
    }
    let Some(elegidos) = pedir_eleccion("¿Qué cierro? Números (ej. 1,3), o Enter para salir: ", grupos.len(), &[]) else {
        return println!("No he cerrado nada.");
    };
    let nombres: Vec<&str> = elegidos.iter().map(|&i| grupos[i].nombre.as_str()).collect();
    let bytes: u64 = elegidos.iter().map(|&i| grupos[i].bytes).sum();
    if !confirmar(&format!(
        "Voy a cerrar {} ({}), como si pulsaras la X. Guarda antes lo que tengas abierto. ¿Seguro? [s/N]: ",
        nombres.join(", "),
        tamano(bytes)
    )) {
        return println!("No he cerrado nada.");
    }
    let pids: Vec<_> = elegidos.iter().flat_map(|&i| grupos[i].pids.iter().copied()).collect();
    print!("Cerrando… ");
    io::stdout().flush().ok();
    ram.pedir_cierre(&pids);
    let vivos = ram.esperar(&pids, Duration::from_secs(6));
    if vivos.is_empty() {
        println!("hecho.");
    } else {
        println!("{} proceso(s) siguen abiertos (no tienen ventana, o esperan a que guardes algo).", vivos.len());
        if confirmar("¿Forzar el cierre? Se perderá lo que no esté guardado. [s/N]: ") {
            ram.forzar(&vivos);
            let siguen = ram.esperar(&vivos, Duration::from_secs(3));
            if siguen.is_empty() { println!("Cerrados.") } else { println!("{} no se han podido cerrar (puede que necesiten permisos de administrador).", siguen.len()) }
        }
    }
    thread::sleep(Duration::from_secs(1));
    let ahora = ram.memoria();
    let signo = if ahora.disponible >= antes.disponible { "+" } else { "-" };
    println!(
        "\nRAM disponible: {} → {} ({signo}{})",
        tamano(antes.disponible),
        tamano(ahora.disponible),
        tamano(ahora.disponible.abs_diff(antes.disponible))
    );
}

fn preguntar(texto: &str) -> String {
    print!("{texto}");
    io::stdout().flush().ok();
    let mut linea = String::new();
    io::stdin().lock().read_line(&mut linea).ok();
    // Algunas terminales de Windows meten una marca invisible (BOM) al principio.
    linea.trim().trim_start_matches('\u{feff}').trim().to_string()
}

fn confirmar(texto: &str) -> bool {
    matches!(preguntar(texto).to_lowercase().as_str(), "s" | "si" | "sí" | "y" | "yes")
}

fn pedir_eleccion(texto: &str, total: usize, marcadas: &[usize]) -> Option<Vec<usize>> {
    loop {
        let resp = preguntar(texto);
        if resp.is_empty() {
            return None;
        }
        match elegir(&resp, total, marcadas) {
            Ok(v) => return Some(v),
            Err(e) => println!("{e}"),
        }
    }
}

/// Convierte "1,3,5-7", "todo" o "marcado" en posiciones de la lista (empezando en 0).
fn elegir(texto: &str, total: usize, marcadas: &[usize]) -> Result<Vec<usize>, String> {
    let texto = texto.trim().to_lowercase();
    match texto.as_str() {
        "todo" | "todos" | "t" | "all" | "*" => return Ok((0..total).collect()),
        "marcado" | "marcados" | "m" | "x" if !marcadas.is_empty() => return Ok(marcadas.to_vec()),
        _ => {}
    }
    let mut v = Vec::new();
    for parte in texto.split([',', ' ']).filter(|p| !p.is_empty()) {
        let (a, b) = parte.split_once('-').unwrap_or((parte, parte));
        let no_entiendo = || format!("No entiendo «{parte}».");
        let a: usize = a.trim().parse().map_err(|_| no_entiendo())?;
        let b: usize = b.trim().parse().map_err(|_| no_entiendo())?;
        if a == 0 || a > b || b > total {
            return Err(format!("«{parte}» no está en la lista (1-{total})."));
        }
        v.extend(a - 1..b);
    }
    v.sort_unstable();
    v.dedup();
    if v.is_empty() { Err("No has elegido nada.".into()) } else { Ok(v) }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn elegir_numeros_rangos_y_palabras() {
        assert_eq!(elegir("1,3,5-7", 10, &[]).unwrap(), vec![0, 2, 4, 5, 6]);
        assert_eq!(elegir(" 2 2 1 ", 3, &[]).unwrap(), vec![0, 1]);
        assert_eq!(elegir("todo", 3, &[]).unwrap(), vec![0, 1, 2]);
        assert_eq!(elegir("marcado", 5, &[1, 3]).unwrap(), vec![1, 3]);
        assert!(elegir("0", 3, &[]).is_err());
        assert!(elegir("4", 3, &[]).is_err());
        assert!(elegir("3-1", 3, &[]).is_err());
        assert!(elegir("abc", 3, &[]).is_err());
    }
}
