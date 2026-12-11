//! Modo MCP (`bristle mcp`): deja que un asistente de IA (Claude, por ejemplo) use Bristle.
//!
//! Habla JSON-RPC 2.0 por la entrada y la salida estándar, un mensaje por línea, como pide el
//! Model Context Protocol. El asistente puede ver los discos, escanear, mirar qué hay dentro de
//! una propuesta y ver qué gasta RAM. Borrar es distinto: el asistente solo puede pedirlo, por
//! número de propuesta del último escaneo (nunca una ruta suya), y Bristle abre una ventana
//! donde la persona lo confirma o lo rechaza. Sin esa confirmación no se borra nada.
//!
//! En la salida estándar solo puede ir el protocolo: cualquier otro texto va a la de errores.

use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::borrar;
use crate::escaneo::{self, Progreso};
use crate::ram::Ram;
use crate::reglas::{self, Informe, Riesgo};
use crate::util::{Lugares, MB, VERSION, dias_desde, hace, sin_ventana, tamano};

/// Versiones del protocolo que entendemos (la primera es la preferida).
const PROTOCOLOS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCCIONES: &str = "Bristle scans the user's disks and proposes what can be deleted to free space, with \
the reason and risk of each item, and shows which programs use the most RAM. Typical flow: call scan_disks \
(it takes a few minutes), explain the proposals to the user, use inspect_proposal on any 'review' item before \
recommending it, and call delete_proposals only with the ids the user agreed to. Bristle then shows its own \
confirmation window to the user: nothing is deleted unless they accept it there. Never delete files by other \
means when Bristle is available. Human-readable texts are in Spanish.";

struct Servidor {
    lugares: Option<Lugares>,
    /// El último escaneo: `delete_proposals` solo acepta números de aquí.
    informe: Option<Informe>,
}

pub fn servir() {
    let mut s = Servidor { lugares: Lugares::detectar(), informe: None };
    let entrada = std::io::stdin();
    for linea in entrada.lock().lines() {
        let Ok(linea) = linea else { break };
        if linea.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(&linea) {
            Ok(msg) => {
                if let Some(respuesta) = s.atender(&msg) {
                    enviar(&respuesta);
                }
            }
            Err(_) => enviar(&error(Value::Null, -32700, "Parse error")),
        }
    }
}

fn enviar(v: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

fn error(id: Value, codigo: i64, mensaje: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": codigo, "message": mensaje } })
}

fn ok(id: Value, resultado: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": resultado })
}

impl Servidor {
    /// Devuelve la respuesta, o nada si era una notificación (sin `id`).
    fn atender(&mut self, msg: &Value) -> Option<Value> {
        let metodo = msg["method"].as_str().unwrap_or("");
        let id = msg.get("id").cloned()?;
        let params = &msg["params"];
        Some(match metodo {
            "initialize" => {
                let pedida = params["protocolVersion"].as_str().unwrap_or("");
                let version = PROTOCOLOS.iter().find(|v| **v == pedida).unwrap_or(&PROTOCOLOS[0]);
                ok(
                    id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": { "name": "bristle", "title": "Bristle", "version": VERSION },
                        "instructions": INSTRUCCIONES,
                    }),
                )
            }
            "ping" => ok(id, json!({})),
            "tools/list" => ok(id, json!({ "tools": herramientas() })),
            "tools/call" => {
                let nombre = params["name"].as_str().unwrap_or("");
                let args = &params["arguments"];
                let progreso = params["_meta"]["progressToken"].clone();
                match self.llamar(nombre, args, progreso) {
                    Some(Ok(v)) => ok(id, resultado(v, false)),
                    Some(Err(e)) => ok(id, resultado(json!({ "error": e }), true)),
                    None => error(id, -32602, &format!("Unknown tool: {nombre}")),
                }
            }
            _ => error(id, -32601, &format!("Method not found: {metodo}")),
        })
    }

    fn llamar(&mut self, nombre: &str, args: &Value, progreso: Value) -> Option<Result<Value, String>> {
        Some(match nombre {
            "list_disks" => Ok(listar_discos()),
            "scan_disks" => self.escanear(args, progreso),
            "inspect_proposal" => self.inspeccionar(args),
            "ram_usage" => uso_ram(args),
            "delete_proposals" => self.borrar(args),
            _ => return None,
        })
    }

    fn escanear(&mut self, args: &Value, token: Value) -> Result<Value, String> {
        let Some(lugares) = self.lugares.clone() else { return Err("No encuentro la carpeta personal del usuario.".into()) };
        let rutas: Vec<PathBuf> = match args["paths"].as_array() {
            Some(l) if !l.is_empty() => {
                let rutas: Vec<PathBuf> = l.iter().filter_map(Value::as_str).map(PathBuf::from).collect();
                if let Some(mal) = rutas.iter().find(|r| !r.is_dir()) {
                    return Err(format!("No existe la carpeta: {}", mal.display()));
                }
                rutas
            }
            _ => escaneo::discos().into_iter().map(|d| d.punto).collect(),
        };
        let p = Arc::new(Progreso::default());
        let hilo = {
            let p = Arc::clone(&p);
            thread::Builder::new()
                .stack_size(64 * 1024 * 1024)
                .spawn(move || reglas::escanear_y_analizar(&rutas, &p, &lugares))
                .map_err(|e| e.to_string())?
        };
        // Mientras escanea, avisa del progreso si el cliente lo ha pedido.
        while !hilo.is_finished() {
            thread::sleep(Duration::from_millis(1500));
            if !token.is_null() {
                let archivos = p.archivos.load(Relaxed);
                enviar(&json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/progress",
                    "params": {
                        "progressToken": token,
                        "progress": archivos,
                        "message": format!("{archivos} archivos, {} revisados", tamano(p.bytes.load(Relaxed))),
                    },
                }));
            }
        }
        let informe = hilo.join().map_err(|_| "El escaneo ha fallado.".to_string())?;
        let v = informe_json(&informe);
        self.informe = Some(informe);
        Ok(v)
    }

    fn inspeccionar(&self, args: &Value) -> Result<Value, String> {
        let informe = self.informe.as_ref().ok_or("Primero hay que escanear (scan_disks).")?;
        let id = args["id"].as_u64().ok_or("Falta el número de la propuesta (id).")? as usize;
        let p = informe.propuestas.get(id).ok_or(format!("No hay ninguna propuesta con id {id}."))?;
        let mut entradas = listar(p.ruta());
        entradas.sort_by_key(|e| std::cmp::Reverse(e.1));
        let total = entradas.len();
        entradas.truncate(40);
        Ok(json!({
            "id": id,
            "title": p.titulo,
            "path": p.ruta(),
            "entries": entradas.iter().map(|(nombre, bytes, carpeta)| json!({
                "name": nombre, "bytes": bytes, "size": tamano(*bytes), "is_folder": carpeta,
            })).collect::<Vec<_>>(),
            "entries_total": total,
            "note": if total > 40 { "Solo se muestran las 40 entradas más grandes." } else { "" },
        }))
    }

    fn borrar(&mut self, args: &Value) -> Result<Value, String> {
        let lugares = self.lugares.clone().ok_or("No encuentro la carpeta personal del usuario.")?;
        let informe = self.informe.as_mut().ok_or("Primero hay que escanear (scan_disks).")?;
        let mut ids: Vec<usize> = args["ids"]
            .as_array()
            .ok_or("Falta la lista de propuestas (ids).")?
            .iter()
            .map(|v| v.as_u64().map(|n| n as usize).ok_or("Los ids tienen que ser números."))
            .collect::<Result<_, _>>()?;
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Err("La lista de ids está vacía.".into());
        }
        if let Some(mal) = ids.iter().find(|i| informe.propuestas.get(**i).is_none()) {
            return Err(format!("No hay ninguna propuesta con id {mal}."));
        }
        if let Some(hecha) = ids.iter().find(|i| informe.propuestas[**i].hecho.is_some()) {
            return Err(format!("La propuesta {hecha} ya se borró."));
        }
        let elementos: Vec<Value> = ids
            .iter()
            .map(|i| {
                let p = &informe.propuestas[*i];
                json!({ "title": p.titulo, "path": p.ruta(), "bytes": p.bytes, "warning": p.con_aviso() || p.riesgo == Riesgo::Revisar })
            })
            .collect();
        match pedir_confirmacion(&Value::Array(elementos)) {
            Confirmacion::Si => {}
            Confirmacion::No => {
                return Ok(json!({
                    "confirmed": false,
                    "message": "El usuario ha rechazado el borrado en la ventana de Bristle. No se ha borrado nada.",
                }));
            }
            Confirmacion::NoSePuede(e) => return Err(format!("No he podido pedir confirmación ({e}). No se ha borrado nada.")),
        }
        let mut resultados = Vec::new();
        let mut total = 0;
        for i in ids {
            let p = &mut informe.propuestas[i];
            let (liberado, queda) = borrar::propuesta(p, &lugares);
            p.hecho = Some((liberado, queda));
            total += liberado;
            resultados.push(json!({
                "id": i, "title": p.titulo, "freed_bytes": liberado, "freed": tamano(liberado),
                "left_bytes": queda,
                "note": if queda > 0 { "Parte no se ha podido borrar: está en uso o hacen falta permisos." } else { "" },
            }));
        }
        Ok(json!({ "confirmed": true, "freed_bytes": total, "freed": tamano(total), "results": resultados }))
    }
}

/// Lo que devuelve una herramienta: el JSON como texto (lo que leen todos los clientes) y,
/// además, como datos estructurados.
fn resultado(v: Value, es_error: bool) -> Value {
    let texto = serde_json::to_string_pretty(&v).unwrap_or_default();
    let mut r = json!({ "content": [{ "type": "text", "text": texto }], "isError": es_error });
    if !es_error {
        r["structuredContent"] = v;
    }
    r
}

fn herramientas() -> Value {
    let solo_lectura = json!({ "readOnlyHint": true, "destructiveHint": false, "openWorldHint": false });
    json!([
        {
            "name": "list_disks",
            "title": "Discos",
            "description": "List the user's disks with total, used and free space. Fast; does not scan.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": solo_lectura,
        },
        {
            "name": "scan_disks",
            "title": "Escanear",
            "description": "Scan all disks (or only the given folders) and return what could be deleted, grouped and with the reason, \
size, risk ('safe' regenerates by itself; 'review' may be wanted) and last use of each item, plus a breakdown of each \
disk by category and advice that Bristle cannot do by itself. Takes from seconds to a few minutes. The returned ids \
are the ones delete_proposals accepts, until the next scan.",
            "inputSchema": {
                "type": "object",
                "properties": { "paths": { "type": "array", "items": { "type": "string" }, "description": "Folders to scan. Omit to scan every disk." } },
            },
            "annotations": solo_lectura,
        },
        {
            "name": "inspect_proposal",
            "title": "Ver contenido",
            "description": "List the biggest files and folders inside one proposal of the last scan, to check what it contains before deleting it.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "integer", "minimum": 0, "description": "Proposal id from scan_disks." } },
                "required": ["id"],
            },
            "annotations": solo_lectura,
        },
        {
            "name": "ram_usage",
            "title": "Memoria RAM",
            "description": "Show total, used and available RAM and the programs that use the most (with their process count). Read-only: it never closes anything.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filter": { "type": "string", "description": "Only programs whose name contains this text." },
                    "min_mb": { "type": "integer", "minimum": 0, "description": "Hide programs using less than this (default 50)." },
                },
            },
            "annotations": solo_lectura,
        },
        {
            "name": "delete_proposals",
            "title": "Borrar (con confirmación)",
            "description": "Ask to delete some proposals of the last scan, by id. Bristle opens its own window listing them and the \
USER must accept it there; if they reject or close it, nothing is deleted. Only call it with items the user agreed to. \
Paths cannot be passed: only ids from scan_disks.",
            "inputSchema": {
                "type": "object",
                "properties": { "ids": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 1 } },
                "required": ["ids"],
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false },
        },
    ])
}

fn listar_discos() -> Value {
    let discos: Vec<Value> = escaneo::discos()
        .iter()
        .map(|d| {
            let usado = d.total.saturating_sub(d.libre);
            json!({
                "mount": d.punto, "name": d.nombre,
                "total_bytes": d.total, "free_bytes": d.libre, "used_bytes": usado,
                "used_percent": (usado as f64 * 1000.0 / d.total.max(1) as f64).round() / 10.0,
                "summary": format!("{} usados de {} · {} libres", tamano(usado), tamano(d.total), tamano(d.libre)),
            })
        })
        .collect();
    json!({ "disks": discos })
}

fn informe_json(inf: &Informe) -> Value {
    let propuestas: Vec<Value> = inf
        .propuestas
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut v = json!({
                "id": i,
                "group": p.grupo(),
                "title": p.titulo,
                "reason": p.motivo,
                "paths": p.rutas,
                "bytes": p.bytes,
                "size": tamano(p.bytes),
                "risk": if p.riesgo == Riesgo::Seguro { "safe" } else { "review" },
                "contains_settings_or_data": p.con_aviso(),
                "preselected_in_app": p.marcada,
                "only_empties_contents": p.solo_contenido,
            });
            if p.uso != 0 {
                v["last_used"] = json!({ "label": p.etiqueta_uso(), "ago": hace(p.uso), "days": dias_desde(p.uso), "unix": p.uso });
            }
            v
        })
        .collect();
    let discos: Vec<Value> = inf
        .discos
        .iter()
        .map(|d| {
            let cats: Vec<Value> = reglas::Cat::TODAS
                .iter()
                .filter(|c| d.cats[**c as usize] > 0)
                .map(|c| json!({ "category": c.nombre(), "bytes": d.cats[*c as usize], "size": tamano(d.cats[*c as usize]) }))
                .collect();
            json!({ "mount": d.punto, "total_bytes": d.total, "free_bytes": d.libre, "categories": cats })
        })
        .collect();
    let seguro: u64 = inf.propuestas.iter().filter(|p| p.riesgo == Riesgo::Seguro).map(|p| p.bytes).sum();
    let revisar: u64 = inf.propuestas.iter().filter(|p| p.riesgo == Riesgo::Revisar).map(|p| p.bytes).sum();
    json!({
        "summary": {
            "safe_to_delete": tamano(seguro), "safe_to_delete_bytes": seguro,
            "to_review": tamano(revisar), "to_review_bytes": revisar,
            "files_scanned": inf.archivos, "bytes_scanned": inf.bytes,
            "folders_without_permission": inf.sin_permiso,
            "seconds": (inf.segundos * 10.0).round() / 10.0,
            "cancelled": inf.cancelado,
        },
        "disks": discos,
        "proposals": propuestas,
        "advice": inf.consejos.iter().map(|c| json!({ "title": c.titulo, "detail": c.detalle, "bytes": c.bytes, "size": tamano(c.bytes) })).collect::<Vec<_>>(),
        "biggest_folders": inf.mas_grandes.iter().map(|(r, b)| json!({ "path": r, "bytes": b, "size": tamano(*b) })).collect::<Vec<_>>(),
    })
}

fn uso_ram(args: &Value) -> Result<Value, String> {
    let mut ram = Ram::nueva().ok_or("No puedo leer la memoria de este sistema.")?;
    let m = ram.memoria();
    let filtro = args["filter"].as_str().filter(|f| !f.is_empty());
    let minimo = args["min_mb"].as_u64().map_or(crate::ram::MINIMO, |mb| mb * MB);
    let programas: Vec<Value> = ram
        .programas(filtro, minimo)
        .iter()
        .map(|g| json!({ "name": g.nombre, "bytes": g.bytes, "size": tamano(g.bytes), "processes": g.pids.len() }))
        .collect();
    Ok(json!({
        "total_bytes": m.total, "used_bytes": m.usada(), "available_bytes": m.disponible,
        "used_percent": (m.usada() as f64 * 1000.0 / m.total.max(1) as f64).round() / 10.0,
        "summary": format!("{} en uso de {} · {} disponibles", tamano(m.usada()), tamano(m.total), tamano(m.disponible)),
        "programs": programas,
        "note": "No conviene «limpiar» la RAM: el sistema usa la libre como caché y la cede sola. Lo que libera memoria es cerrar programas, y eso lo hace el usuario desde Bristle.",
    }))
}

/// Lo que hay directamente dentro de una carpeta: (nombre, bytes, es carpeta).
fn listar(ruta: &Path) -> Vec<(String, u64, bool)> {
    let Ok(entradas) = std::fs::read_dir(ruta) else {
        return std::fs::symlink_metadata(ruta)
            .map(|m| vec![(ruta.file_name().unwrap_or_default().to_string_lossy().into_owned(), m.len(), false)])
            .unwrap_or_default();
    };
    entradas
        .flatten()
        .map(|e| {
            let carpeta = e.file_type().is_ok_and(|t| t.is_dir());
            (e.file_name().to_string_lossy().into_owned(), borrar::medir(&e.path()), carpeta)
        })
        .collect()
}

enum Confirmacion {
    Si,
    No,
    NoSePuede(String),
}

/// Abre la ventana de confirmación en otro proceso (una ventana por petición) y espera a que la
/// persona decida. El asistente no puede contestar por ella: decide el código de salida.
fn pedir_confirmacion(elementos: &Value) -> Confirmacion {
    if cfg!(all(unix, not(target_os = "macos")))
        && std::env::var_os("DISPLAY").is_none()
        && std::env::var_os("WAYLAND_DISPLAY").is_none()
    {
        return Confirmacion::NoSePuede("no hay pantalla donde enseñar la ventana".into());
    }
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return Confirmacion::NoSePuede(e.to_string()),
    };
    let mut cmd = Command::new(exe);
    cmd.arg("confirm").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    sin_ventana(&mut cmd);
    let mut hijo = match cmd.spawn() {
        Ok(h) => h,
        Err(e) => return Confirmacion::NoSePuede(e.to_string()),
    };
    if let Some(mut entrada) = hijo.stdin.take() {
        let _ = entrada.write_all(elementos.to_string().as_bytes());
    }
    match hijo.wait() {
        Ok(estado) if estado.code() == Some(CONFIRMADO) => Confirmacion::Si,
        Ok(estado) if estado.code() == Some(RECHAZADO) => Confirmacion::No,
        Ok(estado) => Confirmacion::NoSePuede(format!("la ventana se cerró de forma inesperada ({estado})")),
        Err(e) => Confirmacion::NoSePuede(e.to_string()),
    }
}

pub const CONFIRMADO: i32 = 0;
pub const RECHAZADO: i32 = 3;

/// `bristle confirm`: lee la lista por la entrada estándar, enseña la ventana y sale con
/// `CONFIRMADO` o `RECHAZADO`.
pub fn confirmar() -> ! {
    let mut texto = String::new();
    let _ = std::io::stdin().read_to_string(&mut texto);
    let lista: Vec<crate::ventana::Pedido> = serde_json::from_str::<Value>(&texto)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .map(|e| crate::ventana::Pedido {
            titulo: e["title"].as_str().unwrap_or("").to_string(),
            ruta: e["path"].as_str().unwrap_or("").to_string(),
            bytes: e["bytes"].as_u64().unwrap_or(0),
            aviso: e["warning"].as_bool().unwrap_or(false),
        })
        .collect();
    let si = !lista.is_empty() && crate::ventana::confirmar_pedido(lista);
    std::process::exit(if si { CONFIRMADO } else { RECHAZADO });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn saludo_y_lista_de_herramientas() {
        let mut s = Servidor { lugares: None, informe: None };
        let r = s.atender(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}})).unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
        assert!(s.atender(&json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
        let r = s.atender(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).unwrap();
        assert_eq!(r["result"]["tools"].as_array().unwrap().len(), 5);
        let r = s.atender(&json!({"jsonrpc":"2.0","id":3,"method":"nada"})).unwrap();
        assert_eq!(r["error"]["code"], -32601);
    }

    #[test]
    fn sin_escaneo_no_se_borra_nada() {
        let mut s = Servidor { lugares: None, informe: None };
        let r = s
            .atender(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"delete_proposals","arguments":{"ids":[0]}}}))
            .unwrap();
        assert_eq!(r["result"]["isError"], true);
    }
}
