//! La ventana: pestaña Disco (escanear, revisar propuestas, borrar) y pestaña Memoria RAM.
//! El trabajo pesado (escanear, borrar, cerrar programas) va en hilos aparte para que la
//! ventana no se congele.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Margin, RichText, Stroke};
use sysinfo::Pid;

use crate::admin::{self, Accion};
use crate::ajustes::Ajustes;
use crate::borrar;
use crate::escaneo::{self, Disco, Progreso};
use crate::instalar;
use crate::integraciones;
use crate::logo;
use crate::ram::{Grupo, Memoria, Ram};
use crate::reglas::{self, Cat, Informe, Propuesta, ResumenDisco, Riesgo};
use crate::update::{Actualizador, Estado};
use crate::util::{Lugares, VERSION, abrir_en_explorador, anio_actual, dias_desde, en_uso, hace, numero, tamano};

// Paleta: oscura, con un único color de acento (el verde del logo).
const FONDO: Color32 = Color32::from_rgb(11, 15, 25);
const PANEL: Color32 = Color32::from_rgb(22, 30, 46);
const BORDE: Color32 = Color32::from_rgb(45, 57, 78);
const TEXTO: Color32 = Color32::from_rgb(226, 232, 240);
const SUAVE: Color32 = Color32::from_rgb(148, 163, 184);
const ACENTO: Color32 = Color32::from_rgb(52, 211, 153);
const SEL_FONDO: Color32 = Color32::from_rgb(17, 50, 47);
const ROJO: Color32 = Color32::from_rgb(239, 68, 68);
const AMBAR: Color32 = Color32::from_rgb(251, 191, 36);

pub fn abrir(en_ram: bool) -> eframe::Result {
    let opciones = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Bristle")
            .with_icon(logo::icono(4))
            .with_inner_size([1020.0, 760.0])
            .with_min_inner_size([720.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Bristle",
        opciones,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            aplicar_tema(&cc.egui_ctx);
            Ok(Box::new(App::nueva(en_ram, cc.egui_ctx.clone())))
        }),
    )
}

fn aplicar_tema(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut v = egui::Visuals::dark();
    v.override_text_color = Some(TEXTO);
    v.panel_fill = FONDO;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(8, 11, 19);
    v.faint_bg_color = PANEL;
    v.hyperlink_color = ACENTO;
    v.selection.bg_fill = ACENTO.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, ACENTO);
    v.window_corner_radius = 14.0.into();
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
        w.corner_radius = 8.0.into();
    }
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(33, 44, 64);
    v.widgets.inactive.bg_fill = Color32::from_rgb(33, 44, 64);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(45, 60, 86);
    v.widgets.hovered.bg_fill = Color32::from_rgb(45, 60, 86);
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(10.0, 8.0);
        s.spacing.button_padding = egui::vec2(14.0, 6.0);
        s.spacing.interact_size.y = 28.0;
    });
}

#[derive(PartialEq, Clone, Copy)]
enum Pestana {
    Disco,
    Ram,
    Novedades,
    Acerca,
    Ajustes,
}

#[derive(Default)]
struct Borrado {
    hechas: AtomicUsize,
    total: usize,
    actual: Mutex<String>,
}

type ResultadoBorrado = Vec<(usize, (u64, u64))>;

struct App {
    pestana: Pestana,
    lugares: Option<Lugares>,
    // Disco
    discos: Vec<(Disco, bool)>,
    escaneo: Option<(Arc<Progreso>, JoinHandle<Informe>)>,
    informe: Option<Informe>,
    confirmar_borrado: bool,
    borrado: Option<(Arc<Borrado>, JoinHandle<ResultadoBorrado>)>,
    resultado: Option<(u64, u64)>,
    /// Grupos de propuestas desplegados.
    abiertos: HashSet<&'static str>,
    // Actualizaciones
    act: Actualizador,
    preguntar_reinicio: bool,
    preguntado: bool,
    error_act: Option<String>,
    // Permisos de administrador (Windows)
    admin: bool,
    elevando: Option<std::process::Child>,
    aviso_admin: Option<String>,
    confirmar_admin: Option<(Accion, u8)>,
    ejecutando_admin: Option<(Accion, JoinHandle<Result<String, String>>)>,
    res_admin: Option<(Accion, Result<String, String>)>,
    // RAM
    ram: Option<Ram>,
    memoria: Option<Memoria>,
    grupos: Vec<FilaRam>,
    ajustes: Ajustes,
    ajustes_previos: Ajustes,
    // Instalación en el equipo
    instalado: bool,
    copia_instalada: bool,
    instalacion: Option<JoinHandle<Result<String, String>>>,
    res_instalacion: Option<Result<String, String>>,
    confirmar_desinstalar: bool,
    /// El aviso de «¿instalar?» de abajo a la derecha (se vuelve a ver cada vez que se abre).
    aviso_instalar: bool,
    /// Asistentes de IA y si ya tienen Bristle (se mira al entrar en Ajustes, no en cada fotograma).
    clientes_mcp: Option<Vec<(integraciones::Cliente, bool)>>,
    res_mcp: Option<Result<String, String>>,
    contenido: Contenido,
    logo_chortas: egui::TextureHandle,
    ultima_ram: Instant,
    filtro: String,
    confirmar_cierre: bool,
    /// Disponible antes de cerrar, para enseñar cuánto se ha liberado.
    antes_ram: u64,
    cierre: Option<JoinHandle<Vec<Pid>>>,
    preguntar_forzar: Option<Vec<Pid>>,
    aviso_ram: Option<String>,
}

impl App {
    fn nueva(en_ram: bool, ctx: egui::Context) -> Self {
        let ajustes = Ajustes::cargar();
        let mut app = App {
            pestana: if en_ram || ajustes.inicio_ram { Pestana::Ram } else { Pestana::Disco },
            lugares: Lugares::detectar(),
            discos: escaneo::discos().into_iter().map(|d| (d, true)).collect(),
            escaneo: None,
            informe: None,
            confirmar_borrado: false,
            borrado: None,
            resultado: None,
            abiertos: HashSet::new(),
            act: Actualizador::nuevo(ctx.clone()),
            preguntar_reinicio: false,
            preguntado: false,
            error_act: None,
            admin: admin::es_admin(),
            elevando: None,
            aviso_admin: None,
            confirmar_admin: None,
            ejecutando_admin: None,
            res_admin: None,
            ram: None,
            memoria: None,
            grupos: Vec::new(),
            instalado: instalar::esta_instalado(),
            copia_instalada: instalar::destino().is_some_and(|d| d.is_file()),
            instalacion: None,
            res_instalacion: None,
            clientes_mcp: None,
            res_mcp: None,
            aviso_instalar: !instalar::esta_instalado() && !instalar::destino().is_some_and(|d| d.is_file()),
            confirmar_desinstalar: false,
            contenido: Contenido::default(),
            ajustes: ajustes.clone(),
            ajustes_previos: ajustes,
            logo_chortas: textura_chortas(&ctx),
            ultima_ram: Instant::now(),
            filtro: String::new(),
            confirmar_cierre: false,
            antes_ram: 0,
            cierre: None,
            preguntar_forzar: None,
            aviso_ram: None,
        };
        if app.ajustes.buscar_al_abrir {
            app.act.buscar();
        }
        if en_ram {
            app.cargar_ram();
        }
        app
    }

    fn ocupado(&self) -> bool {
        self.escaneo.is_some()
            || self.borrado.is_some()
            || self.cierre.is_some()
            || self.elevando.is_some()
            || self.ejecutando_admin.is_some()
            || self.instalacion.is_some()
    }

    // ───────────────────────────── hilos ─────────────────────────────

    fn empezar_escaneo(&mut self) {
        let Some(lugares) = self.lugares.clone() else { return };
        let rutas: Vec<_> = self.discos.iter().filter(|(_, s)| *s).map(|(d, _)| d.punto.clone()).collect();
        let progreso = Arc::new(Progreso::default());
        let p = Arc::clone(&progreso);
        // Pila grande: el escaneo baja recursivamente por carpetas muy anidadas.
        let hilo = thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn(move || reglas::escanear_y_analizar(&rutas, &p, &lugares));
        if let Ok(hilo) = hilo {
            self.escaneo = Some((progreso, hilo));
            self.informe = None;
            self.resultado = None;
        }
    }

    fn empezar_borrado(&mut self) {
        let (Some(informe), Some(lugares)) = (&self.informe, self.lugares.clone()) else { return };
        let elegidas: Vec<(usize, Propuesta)> = informe
            .propuestas
            .iter()
            .enumerate()
            .filter(|(_, p)| p.marcada && p.hecho.is_none())
            .map(|(i, p)| (i, p.clone()))
            .collect();
        let estado = Arc::new(Borrado { total: elegidas.len(), ..Default::default() });
        let e = Arc::clone(&estado);
        let hilo = thread::spawn(move || {
            let mut hechos = Vec::new();
            for (i, p) in elegidas {
                if let Ok(mut a) = e.actual.lock() {
                    *a = p.titulo.clone();
                }
                hechos.push((i, borrar::propuesta(&p, &lugares)));
                e.hechas.fetch_add(1, Relaxed);
            }
            hechos
        });
        self.borrado = Some((estado, hilo));
    }

    fn empezar_cierre(&mut self) {
        let pids: Vec<Pid> = self.grupos.iter().flat_map(FilaRam::pids_sel).collect();
        self.antes_ram = self.memoria.as_ref().map_or(0, |m| m.disponible);
        self.aviso_ram = None;
        self.cierre = Some(thread::spawn(move || {
            let Some(mut ram) = Ram::nueva() else { return Vec::new() };
            ram.pedir_cierre(&pids);
            ram.esperar(&pids, Duration::from_secs(6))
        }));
    }
    fn forzar(&mut self, pids: Vec<Pid>) {
        self.cierre = Some(thread::spawn(move || {
            let Some(mut ram) = Ram::nueva() else { return Vec::new() };
            ram.forzar(&pids);
            ram.esperar(&pids, Duration::from_secs(3))
        }));
    }

    /// Sigue la petición de permisos y la acción de administrador que esté en marcha.
    fn revisar_admin(&mut self, ctx: &egui::Context) {
        if self.instalacion.as_ref().is_some_and(|h| h.is_finished())
            && let Some(hilo) = self.instalacion.take()
        {
            let r = hilo.join().unwrap_or_else(|_| Err("La instalación ha fallado".into()));
            if r.is_ok() {
                self.copia_instalada = true;
            }
            self.res_instalacion = Some(r);
        }
        if let Some(hijo) = &mut self.elevando
            && let Ok(Some(estado)) = hijo.try_wait()
        {
            self.elevando = None;
            if estado.success() {
                // Windows ha abierto otra copia con permisos: esta ya sobra.
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                self.aviso_admin = Some("No se han concedido permisos de administrador.".into());
            }
        }
        if self.ejecutando_admin.as_ref().is_some_and(|(_, h)| h.is_finished())
            && let Some((accion, hilo)) = self.ejecutando_admin.take()
        {
            let r = hilo.join().unwrap_or_else(|_| Err("La acción ha fallado".into()));
            self.res_admin = Some((accion, r));
        }
    }

    fn revisar_hilos(&mut self) {
        if self.escaneo.as_ref().is_some_and(|(_, h)| h.is_finished())
            && let Some((_, hilo)) = self.escaneo.take()
        {
            self.informe = hilo.join().ok();
        }
        if self.borrado.as_ref().is_some_and(|(_, h)| h.is_finished())
            && let Some((_, hilo)) = self.borrado.take()
        {
            let hechos = hilo.join().unwrap_or_default();
            let (mut liberado, mut queda) = (0, 0);
            if let Some(informe) = &mut self.informe {
                for (i, (l, q)) in hechos {
                    liberado += l;
                    queda += q;
                    if let Some(p) = informe.propuestas.get_mut(i) {
                        p.hecho = Some((l, q));
                        p.marcada = false;
                    }
                }
            }
            self.resultado = Some((liberado, queda));
            self.discos = escaneo::discos()
                .into_iter()
                .map(|d| {
                    let sel = self.discos.iter().find(|(v, _)| v.punto == d.punto).is_none_or(|(_, s)| *s);
                    (d, sel)
                })
                .collect();
        }
        if self.cierre.as_ref().is_some_and(|h| h.is_finished())
            && let Some(hilo) = self.cierre.take()
        {
            let vivos = hilo.join().unwrap_or_default();
            if vivos.is_empty() || self.preguntar_forzar.is_some() {
                let quedan = if vivos.is_empty() { None } else { Some(vivos.len()) };
                self.preguntar_forzar = None;
                thread::sleep(Duration::from_millis(500));
                self.cargar_ram();
                let ahora = self.memoria.as_ref().map_or(0, |m| m.disponible);
                let signo = if ahora >= self.antes_ram { "+" } else { "-" };
                let mut aviso = format!(
                    "RAM disponible: {} > {} ({signo}{})",
                    tamano(self.antes_ram),
                    tamano(ahora),
                    tamano(ahora.abs_diff(self.antes_ram))
                );
                if let Some(n) = quedan {
                    aviso.push_str(&format!(" · {n} proceso(s) no se han podido cerrar"));
                }
                self.aviso_ram = Some(aviso);
            } else {
                self.preguntar_forzar = Some(vivos);
            }
        }
    }

    fn cargar_ram(&mut self) {
        if self.ram.is_none() {
            self.ram = Ram::nueva();
        }
        let filtro = self.filtro.trim().to_string();
        let minimo_mb = self.ajustes.ram_minimo_mb;
        // Se conserva lo marcado (por proceso) y lo desplegado al refrescar.
        let marcados: HashSet<Pid> = self
            .grupos
            .iter()
            .flat_map(|f| f.g.detalle.iter().zip(&f.sel).filter(|(_, s)| **s).map(|((p, _), _)| *p))
            .collect();
        let abiertos: HashSet<String> = self.grupos.iter().filter(|f| f.abierto).map(|f| f.g.nombre.clone()).collect();
        if let Some(ram) = &mut self.ram {
            self.memoria = Some(ram.memoria());
            self.grupos = ram
                .programas((!filtro.is_empty()).then_some(filtro.as_str()), u64::from(minimo_mb) * 1024 * 1024)
                .into_iter()
                .map(|g| {
                    let sel = g.detalle.iter().map(|(p, _)| marcados.contains(p)).collect();
                    let abierto = abiertos.contains(&g.nombre);
                    FilaRam { g, sel, abierto }
                })
                .collect();
        }
        self.ultima_ram = Instant::now();
    }
    // ───────────────────────────── vistas ─────────────────────────────

    fn cabecera(&mut self, ui: &mut egui::Ui) {
        let hay_novedades = self.ajustes.novedades_vistas != VERSION
            || matches!(self.act.estado(), Estado::Disponible { .. } | Estado::Lista { .. });
        ui.horizontal(|ui| {
            ui.set_min_height(44.0);
            dibujar_logo(ui, 36.0);
            ui.add_space(2.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new("Bristle").size(20.0).strong());
                ui.label(RichText::new(format!("v{VERSION}")).size(11.0).color(SUAVE));
            });
            ui.add_space(24.0);
            let disco = boton_pestana(ui, self.pestana == Pestana::Disco, "Disco");
            let ram = boton_pestana(ui, self.pestana == Pestana::Ram, "Memoria RAM");
            if disco {
                self.pestana = Pestana::Disco;
            }
            if ram {
                self.pestana = Pestana::Ram;
                self.cargar_ram();
            }
            // Lo secundario, a la derecha y más discreto.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if boton_secundario(ui, self.pestana == Pestana::Acerca, "Acerca de", false) {
                    self.pestana = Pestana::Acerca;
                }
                if boton_secundario(ui, self.pestana == Pestana::Ajustes, "Ajustes", false) {
                    self.pestana = Pestana::Ajustes;
                    self.clientes_mcp = None;
                }
                if boton_secundario(ui, self.pestana == Pestana::Novedades, "Novedades", hay_novedades) {
                    self.pestana = Pestana::Novedades;
                }
            });
        });
    }

    /// Estado de las actualizaciones (vive en la pestaña Novedades).
    fn ui_actualizacion(&mut self, ui: &mut egui::Ui) {
        let destacado = |texto: &str| egui::Button::new(RichText::new(texto).strong().color(Color32::BLACK)).fill(ACENTO).corner_radius(8.0);
        if let Some(e) = self.error_act.clone() {
            if ui.button("Cerrar aviso").clicked() {
                self.error_act = None;
            }
            ui.label(RichText::new(e).color(ROJO));
            return;
        }
        // Se añade de derecha a izquierda: primero el botón, luego su texto.
        match self.act.estado() {
            Estado::Inactivo | Estado::AlDia => {
                if ui.button("Buscar actualizaciones").clicked() {
                    self.act.buscar();
                }
                if matches!(self.act.estado(), Estado::AlDia) {
                    ui.label(RichText::new("Estás al día").color(ACENTO));
                }
            }
            Estado::Buscando => {
                ui.add(egui::Spinner::new().size(14.0));
                ui.label(RichText::new("Buscando actualizaciones…").color(SUAVE));
            }
            Estado::Disponible { version, .. } => {
                if ui.add(destacado(&format!("Descargar v{version}"))).clicked() {
                    self.act.descargar();
                }
                ui.label(RichText::new("Hay una versión nueva").color(AMBAR).strong());
            }
            Estado::Descargando { version } => {
                ui.add(egui::Spinner::new().size(14.0));
                ui.label(RichText::new(format!("Descargando v{version}…")).color(SUAVE));
            }
            Estado::Lista { version, .. } => {
                if ui.add(destacado("Reiniciar y actualizar")).clicked() {
                    self.reiniciar(ui.ctx());
                }
                ui.label(RichText::new(format!("v{version} descargada: se instala también al cerrar")).color(SUAVE));
            }
            Estado::Error(m) => {
                if ui.button("Reintentar").clicked() {
                    self.act.buscar();
                }
                ui.label(RichText::new("No se pudo comprobar").color(ROJO)).on_hover_text(m);
            }
        }
    }
    fn reiniciar(&mut self, ctx: &egui::Context) {
        match self.act.instalar_y_reiniciar() {
            Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(e) => self.error_act = Some(e),
        }
    }

    fn disco(&mut self, ui: &mut egui::Ui) {
        if let Some((p, _)) = &self.escaneo {
            let p = Arc::clone(p);
            return vista_escaneando(ui, &p);
        }
        if self.informe.is_some() {
            self.vista_informe(ui);
        } else {
            self.vista_inicio(ui);
        }
    }

    fn vista_inicio(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.label(RichText::new("Recupera espacio en tu equipo").size(28.0).strong());
        ui.label(
            RichText::new(
                "Bristle revisa tus discos, te enseña en qué se va el espacio y te propone qué borrar: \
                 compilaciones viejas, cachés, restos de programas que ya no tienes, versiones antiguas \
                 y archivos grandes olvidados. No borra nada hasta que tú lo marques y lo confirmes.",
            )
            .size(14.0)
            .color(SUAVE),
        );
        ui.add_space(18.0);
        ui.label(RichText::new("DISCOS").size(12.0).strong().color(SUAVE));
        let (alto_d, crit_d) = (self.ajustes.disco_alto as f64, self.ajustes.disco_critico as f64);
        for (d, sel) in &mut self.discos {
            tarjeta(ui, |ui| {
                let usado = d.total.saturating_sub(d.libre);
                let pct = usado as f64 * 100.0 / d.total.max(1) as f64;
                let color = color_uso(pct, alto_d, crit_d);
                ui.horizontal(|ui| {
                    ui.checkbox(sel, "");
                    ui.label(RichText::new(d.punto.display().to_string()).size(18.0).strong());
                    if !d.nombre.is_empty() {
                        ui.label(RichText::new(&d.nombre).size(12.0).color(SUAVE));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("{} libres", tamano(d.libre))).strong().color(ACENTO));
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tamano(usado)).size(24.0).strong().color(color));
                    ui.label(RichText::new(format!("usados de {} · {pct:.0} %", tamano(d.total))).color(SUAVE));
                });
                barra(ui, usado as f32 / d.total.max(1) as f32, color, ui.available_width(), ALTO_BARRA);
                ui.add_space(2.0);
                leyenda_zonas(ui, pct, alto_d, crit_d);
            });
            ui.add_space(4.0);
        }
        if self.lugares.is_none() {
            ui.colored_label(ROJO, "No encuentro tu carpeta personal: no puedo escanear.");
        }
        ui.add_space(18.0);
        let alguno = self.discos.iter().any(|(_, s)| *s) && self.lugares.is_some();
        ui.horizontal(|ui| {
            if boton_escanear(ui, alguno).clicked() {
                self.empezar_escaneo();
            }
            ui.add_space(8.0);
            ui.label(RichText::new("No se borra nada hasta que lo marques y lo confirmes.").size(12.0).color(SUAVE));
        });
    }

    fn vista_informe(&mut self, ui: &mut egui::Ui) {
        let Some(informe) = &mut self.informe else { return };
        let seguro: u64 = informe.propuestas.iter().filter(|p| p.riesgo == Riesgo::Seguro && p.hecho.is_none()).map(|p| p.bytes).sum();
        let revisar: u64 = informe.propuestas.iter().filter(|p| p.riesgo == Riesgo::Revisar && p.hecho.is_none()).map(|p| p.bytes).sum();
        let mut volver = false;

        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Resultado del escaneo").size(24.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Volver a escanear").clicked() {
                        volver = true;
                    }
                });
            });
            ui.label(
                RichText::new(format!(
                    "{} revisados · {} archivos · {:.0} s · {} carpetas sin permiso (es normal)",
                    tamano(informe.bytes),
                    numero(informe.archivos),
                    informe.segundos,
                    numero(informe.sin_permiso)
                ))
                .color(SUAVE),
            );
            if informe.cancelado {
                ui.colored_label(AMBAR, "Escaneo cancelado: lo de abajo está incompleto.");
            }
            if let Some((liberado, queda)) = self.resultado {
                let mut texto = format!("Listo: has liberado {}.", tamano(liberado));
                if queda > 0 {
                    texto.push_str(&format!(" No se ha podido borrar {} (archivos abiertos o sin permiso).", tamano(queda)));
                }
                ui.colored_label(ACENTO, RichText::new(texto).strong().size(16.0));
            }
            ui.add_space(10.0);

            ui.columns(3, |c| {
                dato(&mut c[0], "Se puede borrar sin riesgo", tamano(seguro), ACENTO);
                dato(&mut c[1], "Para revisar antes", tamano(revisar), AMBAR);
                dato(&mut c[2], "Escaneado", tamano(informe.bytes), TEXTO);
            });
            ui.add_space(12.0);

            for d in &informe.discos {
                tarjeta_disco(ui, d, &self.ajustes);
                ui.add_space(6.0);
            }
            if !informe.mas_grandes.is_empty() {
                egui::CollapsingHeader::new(RichText::new("Carpetas más grandes").strong()).show(ui, |ui| {
                    for (ruta, bytes) in &informe.mas_grandes {
                        ui.horizontal(|ui| {
                            ui.add_sized([90.0, 18.0], egui::Label::new(RichText::new(tamano(*bytes)).monospace()));
                            ui.label(RichText::new(ruta.display().to_string()).color(SUAVE));
                        });
                    }
                });
            }
            if informe.propuestas.is_empty() {
                ui.add_space(10.0);
                ui.label("No he encontrado nada que merezca la pena borrar.");
            }
            if !informe.propuestas.is_empty() {
                ui.add_space(14.0);
                ui.label(RichText::new("Qué se puede borrar").size(19.0).strong());
                ui.label(
                    RichText::new("Lo seguro viene ya marcado. Despliega un grupo para elegir elemento a elemento.")
                        .color(SUAVE),
                );
                ui.add_space(4.0);
                vista_grupos(ui, &mut informe.propuestas, &mut self.abiertos, &mut self.contenido);
            }
            if !informe.consejos.is_empty() {
                ui.add_space(14.0);
                ui.label(RichText::new("Consejos").size(19.0).strong());
                ui.label(
                    RichText::new("Esto no lo borra Bristle: necesita permisos de administrador o hacerse desde el propio programa.")
                        .color(SUAVE),
                );
                ui.add_space(4.0);
                if cfg!(windows) && informe.consejos.iter().any(|c| c.accion.is_some()) {
                    tarjeta(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Permisos de administrador").strong());
                                let texto = if self.admin {
                                    "Bristle tiene permisos de administrador. Cada acción te pedirá doble confirmación."
                                } else if self.elevando.is_some() {
                                    "Esperando a que aceptes la ventana de Windows…"
                                } else {
                                    "Algunas acciones necesitan permisos de administrador. Windows te pedirá confirmación."
                                };
                                ui.label(RichText::new(texto).color(if self.admin { ACENTO } else { SUAVE }));
                                if let Some(a) = &self.aviso_admin {
                                    ui.colored_label(ROJO, a);
                                }
                            });
                            if !self.admin && self.elevando.is_none() {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.add(boton_principal("Añadir permisos de administrador", AMBAR, Color32::BLACK).min_size(egui::vec2(260.0, 34.0))).clicked() {
                                        self.aviso_admin = None;
                                        match admin::pedir_permisos() {
                                            Ok(hijo) => self.elevando = Some(hijo),
                                            Err(e) => self.aviso_admin = Some(e),
                                        }
                                    }
                                });
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
                if let Some((a, r)) = &self.res_admin {
                    match r {
                        Ok(m) => ui.colored_label(ACENTO, RichText::new(format!("{}: {m}", a.titulo())).strong()),
                        Err(e) => ui.colored_label(ROJO, format!("{}: {e}", a.titulo())),
                    };
                }
                if let Some((a, _)) = &self.ejecutando_admin {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(14.0));
                        ui.label(format!("Ejecutando «{}»… puede tardar unos minutos.", a.titulo()));
                    });
                }
                for c in &informe.consejos {
                    tarjeta(ui, |ui| {
                        let fila = ui.horizontal(|ui| {
                            ui.add_space(96.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&c.titulo).strong());
                                ui.label(RichText::new(&c.detalle).color(SUAVE));
                            });
                            if let Some(a) = c.accion
                                && cfg!(windows)
                            {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let libre = self.admin && self.ejecutando_admin.is_none();
                                    let boton = egui::Button::new(RichText::new(a.titulo()).strong()).corner_radius(8.0);
                                    if ui.add_enabled(libre, boton).on_disabled_hover_text("Primero añade permisos de administrador").clicked() {
                                        self.confirmar_admin = Some((a, 1));
                                    }
                                });
                            }
                        });
                        // El tamaño se pinta centrado en vertical respecto a toda la fila.
                        let r = fila.response.rect;
                        ui.painter().text(
                            egui::pos2(r.min.x, r.center().y),
                            egui::Align2::LEFT_CENTER,
                            tamano(c.bytes),
                            egui::FontId::proportional(18.0),
                            AMBAR,
                        );
                    });
                    ui.add_space(4.0);
                }
            }
            ui.add_space(8.0);
        });
        if volver {
            self.informe = None;
            self.resultado = None;
        }
    }

    fn pie_disco(&mut self, ui: &mut egui::Ui) {
        if let Some((estado, _)) = &self.borrado {
            let hechas = estado.hechas.load(Relaxed);
            let actual = estado.actual.lock().map(|a| a.clone()).unwrap_or_default();
            ui.add(
                egui::ProgressBar::new(hechas as f32 / estado.total.max(1) as f32)
                    .fill(ACENTO)
                    .text(format!("Borrando {}/{} · {actual}", hechas + 1, estado.total))
                    .animate(true),
            );
        } else if let Some(informe) = &self.informe {
            let elegidas: Vec<&Propuesta> = informe.propuestas.iter().filter(|p| p.marcada && p.hecho.is_none()).collect();
            let bytes: u64 = elegidas.iter().map(|p| p.bytes).sum();
            ui.horizontal(|ui| {
                ui.set_min_height(38.0);
                ui.label(RichText::new(tamano(bytes)).size(22.0).strong().color(ACENTO));
                ui.label(RichText::new(format!("seleccionados en {} elemento(s)", elegidas.len())).color(SUAVE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!elegidas.is_empty(), boton_principal("Borrar seleccionados", ROJO, Color32::WHITE)).clicked() {
                        self.confirmar_borrado = true;
                    }
                });
            });
        } else {
            ui.label(RichText::new("Marca los discos y pulsa «Escanear equipo».").color(SUAVE));
        }
    }

    fn vista_ram(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Memoria RAM").size(24.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if boton_recargar(ui).on_hover_text("Actualizar ahora").clicked() {
                    self.cargar_ram();
                }
                if self.ajustes.auto_ram {
                    ui.label(RichText::new(format!("automático cada {} s", self.ajustes.intervalo_ram)).size(12.0).color(SUAVE));
                }
            });
        });
        if let Some(m) = &self.memoria {
            let pct = m.usada() as f64 * 100.0 / m.total.max(1) as f64;
            let (alto, crit) = (self.ajustes.ram_alto as f64, self.ajustes.ram_critico as f64);
            let color = color_uso(pct, alto, crit);
            let (estado, sube) = if pct >= crit { ("CRÍTICO", true) } else if pct >= alto { ("ALTO", true) } else { ("NORMAL", false) };
            tarjeta(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tamano(m.usada())).size(26.0).strong().color(color));
                    ui.label(RichText::new(format!("en uso de {} · {pct:.0} %", tamano(m.total))).color(SUAVE));
                    pastilla(ui, estado, if sube { color } else { SUAVE });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("{} disponibles", tamano(m.disponible))).color(ACENTO).strong());
                    });
                });
                barra(ui, (pct / 100.0) as f32, color, ui.available_width(), ALTO_BARRA);
                ui.add_space(2.0);
                leyenda_zonas(ui, pct, alto, crit);
            });
        } else {
            ui.colored_label(ROJO, "No puedo leer la memoria de este sistema.");
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Filtrar programas").color(SUAVE));
            let buscar = ui.add(egui::TextEdit::singleline(&mut self.filtro).hint_text("nombre…").desired_width(220.0));
            if buscar.changed() {
                self.cargar_ram();
            }
            if !self.filtro.is_empty() && ui.small_button("Quitar filtro").clicked() {
                self.filtro.clear();
                self.cargar_ram();
            }
        });
        ui.label(
            RichText::new(
                "No hay botón de «limpiar RAM»: la memoria en caché el sistema la cede solo cuando hace falta. \
                 Despliega un programa para elegir qué procesos cerrar.",
            )
            .size(12.0)
            .color(SUAVE),
        );
        if let Some(aviso) = &self.aviso_ram {
            ui.colored_label(ACENTO, RichText::new(aviso).strong());
        }
        ui.add_space(6.0);
        let mayor = self.grupos.iter().map(|f| f.g.bytes).max().unwrap_or(1).max(1);
        let total_ram = self.memoria.as_ref().map_or(0, |m| m.total);
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            if self.grupos.is_empty() {
                ui.label("No hay ningún programa tuyo que use mucha memoria.");
            }
            for fila in &mut self.grupos {
                fila_ram(ui, fila, mayor, total_ram);
                ui.add_space(3.0);
            }
        });
    }

    fn pie_ram(&mut self, ui: &mut egui::Ui) {
        if self.cierre.is_some() {
            ui.add(egui::ProgressBar::new(0.5).fill(ACENTO).text("Cerrando procesos…").animate(true));
        } else {
            let n: usize = self.grupos.iter().map(|f| f.sel.iter().filter(|s| **s).count()).sum();
            let bytes: u64 = self.grupos.iter().map(FilaRam::bytes_sel).sum();
            ui.horizontal(|ui| {
                ui.set_min_height(38.0);
                ui.label(RichText::new(tamano(bytes)).size(22.0).strong().color(ACENTO));
                ui.label(RichText::new(format!("en {n} proceso(s) seleccionado(s)")).color(SUAVE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(n > 0, boton_principal("Cerrar seleccionados", ROJO, Color32::WHITE)).clicked() {
                        self.confirmar_cierre = true;
                    }
                });
            });
        }
    }
    fn vista_novedades(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            ui.label(RichText::new("Novedades").size(24.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.ui_actualizacion(ui));
        });
        ui.label(RichText::new("Lo que ha ido cambiando, de la primera versión a la actual.").color(SUAVE));
        ui.add_space(8.0);
        lista_novedades(ui);
    }

    /// Instalar en el equipo (o desinstalar), para abrirlo buscando su nombre en el menú.
    fn ui_instalacion(&mut self, ui: &mut egui::Ui) {
        if self.instalado {
            ui.label(RichText::new("Instalado en este equipo: ábrelo buscando su nombre en el menú de aplicaciones.").color(ACENTO));
            if ui.button("Desinstalar").clicked() {
                self.confirmar_desinstalar = true;
            }
        } else {
            ui.label(RichText::new("Instálalo en este equipo").size(16.0).strong());
            ui.label(
                RichText::new("Aparecerá en el menú Inicio, Aplicaciones o lanzador y se abrirá buscando su nombre. No necesita permisos de administrador.")
                    .color(SUAVE),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if self.instalacion.is_some() {
                    ui.add(egui::Spinner::new().size(14.0));
                    ui.label("Instalando…");
                } else if ui.add(boton_principal("Instalar", ACENTO, Color32::BLACK).min_size(egui::vec2(140.0, 34.0))).clicked() {
                    self.res_instalacion = None;
                    self.instalacion = Some(thread::spawn(instalar::instalar));
                }
                if self.copia_instalada && self.instalacion.is_none() {
                    if ui.button("Abrir la copia ya instalada").clicked() {
                        match instalar::abrir_instalada() {
                            Ok(()) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                            Err(e) => self.res_instalacion = Some(Err(e)),
                        }
                    }
                    if ui.button("Desinstalar la copia instalada").clicked() {
                        self.confirmar_desinstalar = true;
                    }
                }
            });
        }
        match self.res_instalacion.clone() {
            Some(Ok(m)) => {
                ui.colored_label(ACENTO, m);
                if !self.instalado && ui.button("Cambiarme a la versión instalada").clicked() {
                    match instalar::abrir_instalada() {
                        Ok(()) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                        Err(e) => self.res_instalacion = Some(Err(e)),
                    }
                }
            }
            Some(Err(e)) => {
                ui.colored_label(ROJO, e);
            }
            None => {}
        }
    }

    fn vista_ajustes(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.label(RichText::new("Ajustes").size(24.0).strong());
        ui.label(RichText::new("Se guardan solos.").color(SUAVE));
        ui.add_space(8.0);
        tarjeta(ui, |ui| {
            ui.label(RichText::new("Instalación").size(17.0).strong());
            self.ui_instalacion(ui);
        });
        ui.add_space(8.0);
        let a = &mut self.ajustes;
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            tarjeta(ui, |ui| {
                ui.label(RichText::new("Memoria RAM").size(17.0).strong());
                ui.label(RichText::new("A partir de qué porcentaje de uso cambia de color. Puedes arrastrar los puntos de la barra.").color(SUAVE));
                ui.add_space(4.0);
                egui::Grid::new("aj_ram").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                    ui.label("Alto (amarillo) desde");
                    ui.add(egui::Slider::new(&mut a.ram_alto, 30..=95).suffix(" %"));
                    ui.end_row();
                    a.ram_critico = a.ram_critico.max(a.ram_alto + 1);
                    ui.label("Crítico (rojo) desde");
                    ui.add(egui::Slider::new(&mut a.ram_critico, (a.ram_alto + 1)..=99).suffix(" %"));
                    ui.end_row();
                    ui.label("Ocultar programas de menos de");
                    ui.add(egui::Slider::new(&mut a.ram_minimo_mb, 0..=500).suffix(" MB"));
                    ui.end_row();
                });
                ui.add_space(6.0);
                barra_zonas(ui, &mut a.ram_alto, &mut a.ram_critico, 30);
            });
            ui.add_space(8.0);
            tarjeta(ui, |ui| {
                ui.label(RichText::new("Actualización automática de la RAM").size(17.0).strong());
                ui.label(RichText::new("Cada cuánto se vuelve a medir la memoria mientras estás en la pestaña Memoria RAM.").color(SUAVE));
                ui.add_space(4.0);
                ui.checkbox(&mut a.auto_ram, "Actualizar la memoria RAM automáticamente");
                ui.add_enabled_ui(a.auto_ram, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Cada");
                        for (s, texto) in [(3, "3 s"), (5, "5 s"), (10, "10 s"), (30, "30 s"), (60, "1 min"), (300, "5 min")] {
                            ui.selectable_value(&mut a.intervalo_ram, s, texto);
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("U otro:").color(SUAVE));
                        ui.add(egui::Slider::new(&mut a.intervalo_ram, 1..=300).logarithmic(true).suffix(" s"));
                    });
                });
            });
            ui.add_space(8.0);
            tarjeta(ui, |ui| {
                ui.label(RichText::new("Disco").size(17.0).strong());
                ui.label(RichText::new("A partir de qué porcentaje de ocupación avisa de que se está llenando. Puedes arrastrar los puntos de la barra.").color(SUAVE));
                ui.add_space(4.0);
                egui::Grid::new("aj_disco").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                    ui.label("Llenándose (amarillo) desde");
                    ui.add(egui::Slider::new(&mut a.disco_alto, 50..=95).suffix(" %"));
                    ui.end_row();
                    a.disco_critico = a.disco_critico.max(a.disco_alto + 1);
                    ui.label("Casi lleno (rojo) desde");
                    ui.add(egui::Slider::new(&mut a.disco_critico, (a.disco_alto + 1)..=99).suffix(" %"));
                    ui.end_row();
                });
                ui.add_space(6.0);
                barra_zonas(ui, &mut a.disco_alto, &mut a.disco_critico, 50);
            });
            ui.add_space(8.0);
            tarjeta(ui, |ui| {
                ui.label(RichText::new("Al abrir").size(17.0).strong());
                ui.label(RichText::new("La pestaña que se muestra por defecto cuando abres Bristle.").color(SUAVE));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut a.inicio_ram, false, "Disco");
                    ui.selectable_value(&mut a.inicio_ram, true, "Memoria RAM");
                });
            });
            ui.add_space(8.0);
            tarjeta(ui, |ui| {
                ui.label(RichText::new("Actualizaciones").size(17.0).strong());
                ui.add_space(2.0);
                ui.checkbox(&mut a.buscar_al_abrir, "Buscar actualizaciones al abrir Bristle");
                if ui.button("Buscar ahora").clicked() {
                    self.act.buscar();
                }
            });
            ui.add_space(8.0);
            tarjeta(ui, |ui| {
                ui.label(RichText::new("Asistentes de IA (MCP)").size(17.0).strong());
                ui.label(
                    RichText::new(
                        "Conecta Bristle a tu asistente para que escanee y te proponga qué borrar. \
                         Nunca borra por su cuenta: Bristle te abre una ventana y decides tú.",
                    )
                    .color(SUAVE),
                );
                ui.add_space(6.0);
                let exe = instalar::destino().filter(|d| d.is_file()).or_else(|| std::env::current_exe().ok());
                let clientes = self.clientes_mcp.get_or_insert_with(|| {
                    integraciones::clientes().into_iter().map(|c| {
                        let conectado = c.conectado();
                        (c, conectado)
                    }).collect()
                });
                let mut cambiado = false;
                for (c, conectado) in clientes.iter().filter(|(c, _)| c.detectado) {
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        ui.add_sized([150.0, 20.0], egui::Label::new(RichText::new(c.nombre).strong()));
                        if *conectado {
                            pastilla(ui, "CONECTADO", ACENTO);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if *conectado {
                                if ui.button("Quitar").clicked() {
                                    self.res_mcp = Some(c.quitar());
                                    cambiado = true;
                                }
                            } else if let Some(exe) = &exe
                                && ui.add(boton_principal("Conectar", ACENTO, Color32::BLACK)).clicked()
                            {
                                self.res_mcp = Some(c.conectar(exe));
                                cambiado = true;
                            }
                        });
                    });
                }
                let otros: Vec<&str> = clientes.iter().filter(|(c, _)| !c.detectado).map(|(c, _)| c.nombre).collect();
                if clientes.iter().all(|(c, _)| !c.detectado) {
                    ui.label(RichText::new("No he encontrado ningún asistente compatible en este equipo.").color(SUAVE));
                }
                if !otros.is_empty() {
                    ui.label(RichText::new(format!("No encontrados aquí: {}.", otros.join(", "))).size(12.0).color(SUAVE));
                }
                if cambiado {
                    self.clientes_mcp = None;
                }
                match &self.res_mcp {
                    Some(Ok(m)) => {
                        ui.colored_label(ACENTO, m);
                    }
                    Some(Err(e)) => {
                        ui.colored_label(ROJO, e);
                    }
                    None => {}
                }
                ui.add_space(4.0);
                let exe_txt = exe.as_ref().map(|e| e.display().to_string()).unwrap_or_else(|| "bristle".into());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("¿Otro asistente?").size(12.0).color(SUAVE));
                    if ui.small_button("Copiar configuración JSON").on_hover_text("El formato «mcpServers» que usan casi todos").clicked() {
                        let json = serde_json::json!({ "mcpServers": { "bristle": { "command": exe_txt, "args": ["mcp"] } } });
                        ui.ctx().copy_text(serde_json::to_string_pretty(&json).unwrap_or_default());
                        self.res_mcp = Some(Ok("Configuración copiada al portapapeles.".into()));
                    }
                });
                if !self.instalado {
                    ui.label(
                        RichText::new("Consejo: instálalo antes de conectarlo. Si mueves o borras este archivo, el asistente dejará de encontrarlo.")
                            .size(12.0)
                            .color(AMBAR),
                    );
                }
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button("Restaurar valores por defecto").clicked() {
                    let vistas = a.novedades_vistas.clone();
                    *a = Ajustes { novedades_vistas: vistas, ..Ajustes::default() };
                }
            });
        });
    }

    /// Aviso abajo a la derecha, cada vez que se abre sin estar instalado.
    fn aviso_instalar(&mut self, ctx: &egui::Context) {
        if !self.aviso_instalar || self.instalado {
            return;
        }
        let marco = egui::Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0, BORDE))
            .corner_radius(14.0)
            .inner_margin(Margin::same(16))
            .shadow(egui::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(120) });
        egui::Area::new(egui::Id::unique("aviso_instalar"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-20.0, -86.0))
            .show(ctx, |ui| {
                marco.show(ui, |ui| {
                    ui.set_width(330.0);
                    if self.instalacion.is_some() {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(16.0));
                            ui.label("Instalando…");
                        });
                    } else if let Some(r) = self.res_instalacion.clone() {
                        match r {
                            Ok(m) => ui.colored_label(ACENTO, m),
                            Err(e) => ui.colored_label(ROJO, e),
                        };
                        ui.add_space(6.0);
                        if ui.button("Cerrar").clicked() {
                            self.aviso_instalar = false;
                        }
                    } else {
                        ui.label(RichText::new("¿Instalar Bristle en este equipo?").size(16.0).strong());
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new("Así lo abrirás buscando su nombre en el menú, como cualquier programa. No necesita permisos de administrador.")
                                .size(13.0)
                                .color(SUAVE),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.add(boton_principal("Instalar", ACENTO, Color32::BLACK).min_size(egui::vec2(110.0, 32.0))).clicked() {
                                self.instalacion = Some(thread::spawn(instalar::instalar));
                            }
                            if ui.add(egui::Button::new("Ahora no").min_size(egui::vec2(90.0, 32.0))).clicked() {
                                self.aviso_instalar = false;
                            }
                        });
                    }
                });
            });
    }

    fn modales(&mut self, ctx: &egui::Context) {
        if self.confirmar_desinstalar {
            let respuesta = egui::Modal::new(egui::Id::unique("desinstalar")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.heading("¿Desinstalar?");
                ui.label("Se quitará del menú de aplicaciones y se borrará la copia instalada. Tus ajustes se conservan.");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancelar").clicked() {
                        self.confirmar_desinstalar = false;
                    }
                    if ui.add(boton_principal("Desinstalar", ROJO, Color32::WHITE)).clicked() {
                        self.confirmar_desinstalar = false;
                        match instalar::desinstalar() {
                            Ok(_) if self.instalado => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                            Ok(_) => {
                                self.copia_instalada = false;
                                self.res_instalacion = None;
                            }
                            Err(e) => self.res_instalacion = Some(Err(e)),
                        }
                    }
                });
            });
            if respuesta.should_close() {
                self.confirmar_desinstalar = false;
            }
        }
        if let Some((accion, etapa)) = self.confirmar_admin {
            let respuesta = egui::Modal::new(egui::Id::unique("confirmar_admin")).show(ctx, |ui| {
                ui.set_width(470.0);
                if etapa == 1 {
                    ui.heading(accion.titulo());
                    ui.label(accion.detalle());
                    ui.label(RichText::new("Se ejecutará con permisos de administrador.").color(SUAVE));
                } else {
                    ui.heading("Última confirmación");
                    ui.label(format!("Vas a ejecutar: {}.", accion.titulo()));
                    ui.colored_label(AMBAR, "Bristle no puede deshacer esta acción. ¿Seguro que quieres hacerlo ahora?");
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancelar").clicked() {
                        self.confirmar_admin = None;
                    }
                    if etapa == 1 {
                        if ui.add(boton_principal("Continuar", ACENTO, Color32::BLACK)).clicked() {
                            self.confirmar_admin = Some((accion, 2));
                        }
                    } else if ui.add(boton_principal("Sí, ejecutar ahora", ROJO, Color32::WHITE)).clicked() {
                        self.confirmar_admin = None;
                        self.res_admin = None;
                        self.ejecutando_admin = Some((accion, thread::spawn(move || accion.ejecutar())));
                    }
                });
            });
            if respuesta.should_close() {
                self.confirmar_admin = None;
            }
        }
        if let Estado::Lista { .. } = self.act.estado()
            && !self.preguntado
        {
            self.preguntado = true;
            self.preguntar_reinicio = true;
        }
        if self.preguntar_reinicio {
            let version = match self.act.estado() {
                Estado::Lista { version, .. } => version,
                _ => String::new(),
            };
            let respuesta = egui::Modal::new(egui::Id::unique("reinicio")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.heading(format!("Actualización {version} descargada"));
                ui.label("¿Reiniciar Bristle ahora para instalarla? Si prefieres esperar, se instalará sola cuando cierres el programa.");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Ahora no").clicked() {
                        self.preguntar_reinicio = false;
                    }
                    if ui.add(boton_principal("Reiniciar ahora", ACENTO, Color32::BLACK)).clicked() {
                        self.preguntar_reinicio = false;
                        self.reiniciar(ctx);
                    }
                });
            });
            if respuesta.should_close() {
                self.preguntar_reinicio = false;
            }
        }
        if self.confirmar_borrado {
            let (n, bytes, revisar) = self.informe.as_ref().map_or((0, 0, 0), |i| {
                let e: Vec<&Propuesta> = i.propuestas.iter().filter(|p| p.marcada && p.hecho.is_none()).collect();
                (e.len(), e.iter().map(|p| p.bytes).sum::<u64>(), e.iter().filter(|p| p.riesgo == Riesgo::Revisar).count())
            });
            let avisos: Vec<String> = self.informe.as_ref().map_or_else(Vec::new, |i| {
                i.propuestas
                    .iter()
                    .filter(|p| p.marcada && p.hecho.is_none() && p.con_aviso())
                    .map(|p| format!("{} ({})", p.titulo, tamano(p.bytes)))
                    .collect()
            });
            let respuesta = egui::Modal::new(egui::Id::unique("confirmar_borrado")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.heading(format!("¿Borrar {n} elemento(s), {}?", tamano(bytes)));
                ui.label("No se puede deshacer.");
                if !avisos.is_empty() {
                    ui.add_space(4.0);
                    ui.colored_label(AMBAR, "Incluye ajustes y datos de programas (revisa que sea lo que quieres):");
                    for a in avisos.iter().take(6) {
                        ui.label(RichText::new(format!("•  {a}")).size(12.0).color(SUAVE));
                    }
                    if avisos.len() > 6 {
                        ui.label(RichText::new(format!("…y {} más", avisos.len() - 6)).size(12.0).color(SUAVE));
                    }
                }
                if revisar > 0 {
                    ui.colored_label(AMBAR, format!("{revisar} de ellos son de «Revisa antes de borrar»."));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancelar").clicked() {
                        self.confirmar_borrado = false;
                    }
                    if ui.add(boton_principal("Borrar", ROJO, Color32::WHITE)).clicked() {
                        self.confirmar_borrado = false;
                        self.empezar_borrado();
                    }
                });
            });
            if respuesta.should_close() {
                self.confirmar_borrado = false;
            }
        }

        if self.confirmar_cierre {
            let nombres: Vec<String> = self
                .grupos
                .iter()
                .filter(|f| f.sel.iter().any(|s| *s))
                .map(|f| {
                    let (k, n) = (f.sel.iter().filter(|s| **s).count(), f.sel.len());
                    if k == n { f.g.nombre.clone() } else { format!("{} ({k} de {n} procesos)", f.g.nombre) }
                })
                .collect();
            let respuesta = egui::Modal::new(egui::Id::unique("confirmar_cierre")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.heading(format!("¿Cerrar {}?", nombres.join(", ")));
                ui.label("Se cerrarán como si pulsaras la X. Guarda antes lo que tengas abierto.");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancelar").clicked() {
                        self.confirmar_cierre = false;
                    }
                    if ui.add(boton_principal("Cerrar", ROJO, Color32::WHITE)).clicked() {
                        self.confirmar_cierre = false;
                        self.empezar_cierre();
                    }
                });
            });
            if respuesta.should_close() {
                self.confirmar_cierre = false;
            }
        }

        if let Some(vivos) = self.preguntar_forzar.clone()
            && self.cierre.is_none()
        {
            let respuesta = egui::Modal::new(egui::Id::unique("forzar")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.heading(format!("{} proceso(s) siguen abiertos", vivos.len()));
                ui.label("No tienen ventana, o están esperando a que guardes algo. Si fuerzas el cierre, se pierde lo que no esté guardado.");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Dejarlos abiertos").clicked() {
                        self.preguntar_forzar = None;
                        self.cargar_ram();
                    }
                    if ui.add(boton_principal("Forzar el cierre", ROJO, Color32::WHITE)).clicked() {
                        self.forzar(vivos.clone());
                    }
                });
            });
            if respuesta.should_close() {
                self.preguntar_forzar = None;
            }
        }
    }
}

impl eframe::App for App {
    /// Al cerrar, si hay una actualización descargada y no se instaló, se instala ahora.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let _ = self.act.instalar();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.revisar_hilos();
        if self.pestana == Pestana::Novedades && self.ajustes.novedades_vistas != VERSION {
            self.ajustes.novedades_vistas = VERSION.to_string();
        }
        if self.ajustes != self.ajustes_previos {
            self.ajustes.guardar();
            self.ajustes_previos = self.ajustes.clone();
        }
        if self.pestana == Pestana::Ram
            && self.ajustes.auto_ram
            && self.cierre.is_none()
            && !self.confirmar_cierre
            && self.preguntar_forzar.is_none()
        {
            if self.ultima_ram.elapsed() >= Duration::from_secs(self.ajustes.intervalo_ram.max(1) as u64) {
                self.cargar_ram();
            }
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
        let contexto = ui.ctx().clone();
        self.revisar_admin(&contexto);
        let barra = |margen_y: i8| egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(18, margen_y));
        egui::Panel::top("cabecera").frame(barra(10)).show(ui, |ui| self.cabecera(ui));
        let cuerpo = egui::Frame::new().fill(FONDO).inner_margin(Margin::symmetric(20, 14));
        match self.pestana {
            Pestana::Disco => {
                egui::Panel::bottom("pie_disco").frame(barra(12)).show(ui, |ui| self.pie_disco(ui));
                egui::CentralPanel::default().frame(cuerpo).show(ui, |ui| self.disco(ui));
            }
            Pestana::Ram => {
                egui::Panel::bottom("pie_ram").frame(barra(12)).show(ui, |ui| self.pie_ram(ui));
                egui::CentralPanel::default().frame(cuerpo).show(ui, |ui| self.vista_ram(ui));
            }
            Pestana::Novedades => {
                egui::CentralPanel::default().frame(cuerpo).show(ui, |ui| self.vista_novedades(ui));
            }
            Pestana::Acerca => {
                let logo = self.logo_chortas.clone();
                egui::CentralPanel::default().frame(cuerpo).show(ui, |ui| vista_acerca(ui, &logo));
            }
            Pestana::Ajustes => {
                egui::CentralPanel::default().frame(cuerpo).show(ui, |ui| self.vista_ajustes(ui));
            }
        }
        let ctx = ui.ctx().clone();
        self.modales(&ctx);
        self.aviso_instalar(&ctx);
        if self.ocupado() {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }
}

// ───────────────────────────── piezas de diseño ─────────────────────────────

/// El logo, píxel a píxel.
fn dibujar_logo(ui: &mut egui::Ui, lado: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(lado, lado), egui::Sense::hover());
    let px = lado / 16.0;
    for (y, fila) in logo::MAPA.iter().enumerate() {
        for (x, c) in fila.chars().enumerate() {
            if let Some([r, g, b]) = logo::color(c) {
                let origen = egui::pos2(rect.min.x + x as f32 * px, rect.min.y + y as f32 * px);
                let celda = egui::Rect::from_min_size(origen, egui::vec2(px + 0.6, px + 0.6));
                ui.painter().rect_filled(celda, 0.0, Color32::from_rgb(r, g, b));
            }
        }
    }
}

fn boton_pestana(ui: &mut egui::Ui, activa: bool, texto: &str) -> bool {
    let color = if activa { Color32::BLACK } else { TEXTO };
    let boton = egui::Button::new(RichText::new(texto).size(15.0).strong().color(color))
        .fill(if activa { ACENTO } else { Color32::TRANSPARENT })
        .corner_radius(20.0)
        .min_size(egui::vec2(0.0, 32.0));
    ui.add(boton).clicked()
}

fn boton_principal(texto: &str, fondo: Color32, letra: Color32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(texto).size(16.0).strong().color(letra))
        .fill(fondo)
        .corner_radius(10.0)
        .min_size(egui::vec2(180.0, 38.0))
}

/// Una tarjeta redondeada con borde fino.
fn tarjeta<R>(ui: &mut egui::Ui, contenido: impl FnOnce(&mut egui::Ui) -> R) {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDE))
        .corner_radius(12.0)
        .inner_margin(14.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contenido(ui)
        });
}

fn dato(ui: &mut egui::Ui, titulo: &str, valor: String, color: Color32) {
    tarjeta(ui, |ui| {
        ui.label(RichText::new(titulo).size(12.0).color(SUAVE));
        ui.label(RichText::new(valor).size(26.0).strong().color(color));
    });
}

fn pastilla(ui: &mut egui::Ui, texto: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.18))
        .corner_radius(10.0)
        .inner_margin(Margin::symmetric(8, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(texto).size(11.0).strong().color(color));
        });
}

fn icono_cat(c: Cat) -> egui::ImageSource<'static> {
    match c {
        Cat::Sistema => egui::include_image!("../assets/sistema.svg"),
        Cat::Apps => egui::include_image!("../assets/apps.svg"),
        Cat::Juegos => egui::include_image!("../assets/juegos.svg"),
        Cat::DatosApps => egui::include_image!("../assets/datos.svg"),
        Cat::Desarrollo => egui::include_image!("../assets/desarrollo.svg"),
        Cat::Personal => egui::include_image!("../assets/personal.svg"),
        Cat::Maquinas => egui::include_image!("../assets/maquinas.svg"),
        Cat::Otros => egui::include_image!("../assets/otros.svg"),
        Cat::SinAcceso => egui::include_image!("../assets/sinacceso.svg"),
    }
}

fn descripcion_cat(c: Cat) -> &'static str {
    match c {
        Cat::Sistema => "El sistema operativo y sus archivos: Windows, archivo de paginación, hibernación, actualizaciones. Bristle no lo toca.",
        Cat::Apps => "Programas instalados (Program Files, Aplicaciones…). Se quitan desinstalándolos desde el sistema.",
        Cat::Juegos => "Carpetas de juegos y lanzadores: Steam, Epic Games, Xbox, Riot…",
        Cat::DatosApps => "Datos, ajustes y cachés de tus programas (AppData, Library, carpetas ocultas). Aquí está casi todo lo que se puede limpiar.",
        Cat::Desarrollo => "Tus proyectos de código: repositorios Git, Cargo, Node, y sus compilaciones.",
        Cat::Personal => "Documentos, descargas, fotos, vídeos y música.",
        Cat::Maquinas => "Discos de máquinas virtuales (VirtualBox, VMware…). Se borran desde su programa.",
        Cat::Otros => "Carpetas que no encajan en las demás categorías.",
        Cat::SinAcceso => "Espacio que el sistema cuenta como usado pero que Bristle no puede leer: carpetas protegidas, puntos de restauración, archivos del sistema.",
    }
}

fn color_cat(c: Cat) -> Color32 {
    let (r, g, b) = c.color();
    Color32::from_rgb(r, g, b)
}

fn icono(ui: &mut egui::Ui, c: Cat, lado: f32) {
    ui.add(egui::Image::new(icono_cat(c)).fit_to_exact_size(egui::vec2(lado, lado)).tint(color_cat(c)));
}

fn ayuda_cat(ui: &mut egui::Ui, c: Cat, d: &ResumenDisco) {
    ui.set_max_width(320.0);
    let col = color_cat(c);
    let bytes = d.cats[c as usize];
    let usado = d.total.saturating_sub(d.libre);
    ui.horizontal(|ui| {
        icono(ui, c, 20.0);
        ui.label(RichText::new(c.nombre()).size(16.0).strong());
    });
    ui.label(RichText::new(tamano(bytes)).size(24.0).strong().color(col));
    ui.label(
        RichText::new(format!(
            "{} % del disco · {} % del espacio usado",
            bytes * 100 / d.total.max(1),
            bytes * 100 / usado.max(1)
        ))
        .color(SUAVE),
    );
    ui.separator();
    ui.label(descripcion_cat(c));
}

/// Leyenda de las tres zonas de color (normal, alto, crítico), resaltando en la que estás.
fn leyenda_zonas(ui: &mut egui::Ui, pct: f64, alto: f64, crit: f64) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (texto, c, activa) in [
            (format!("Normal · menos del {alto:.0} %"), ACENTO, pct < alto),
            (format!("Alto · {alto:.0} a {crit:.0} %"), AMBAR, (alto..crit).contains(&pct)),
            (format!("Crítico · más del {crit:.0} %"), ROJO, pct >= crit),
        ] {
            punto(ui, c);
            let t = RichText::new(texto.as_str()).size(12.0);
            ui.label(if activa { t.strong() } else { t.color(SUAVE) });
            ui.add_space(10.0);
        }
    });
}

/// El típico icono de recargar (una flecha en círculo), dibujado a mano.
fn boton_recargar(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, 8.0, Color32::from_rgb(33, 44, 64));
    }
    let color = if resp.hovered() { TEXTO } else { SUAVE };
    let (c, r) = (rect.center(), 7.5_f32);
    let punto = |a: f32| c + egui::vec2(a.cos(), a.sin()) * r;
    let (a0, a1) = (40.0_f32.to_radians(), 320.0_f32.to_radians());
    let puntos: Vec<egui::Pos2> = (0..=24).map(|i| punto(a0 + (a1 - a0) * i as f32 / 24.0)).collect();
    p.add(egui::Shape::line(puntos, Stroke::new(2.0, color)));
    let fin = punto(a1);
    let tangente = egui::vec2(-a1.sin(), a1.cos());
    let normal = egui::vec2(a1.cos(), a1.sin());
    p.add(egui::Shape::convex_polygon(
        vec![fin + tangente * 5.5, fin + normal * 4.0, fin - normal * 4.0],
        color,
        Stroke::NONE,
    ));
    resp
}

/// Botón de «Escanear equipo», de tamaño normal, con una pequeña lupa.
fn boton_escanear(ui: &mut egui::Ui, activo: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(150.0, 34.0), if activo { egui::Sense::click() } else { egui::Sense::hover() });
    let resp = if activo { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    let fondo = if !activo {
        Color32::from_rgb(40, 50, 66)
    } else if resp.hovered() {
        ACENTO.lerp_to_gamma(Color32::WHITE, 0.18)
    } else {
        ACENTO
    };
    let letra = if activo { Color32::from_rgb(6, 24, 14) } else { SUAVE };
    let p = ui.painter();
    p.rect_filled(rect, 8.0, fondo);
    let lupa = egui::pos2(rect.min.x + 20.0, rect.center().y - 1.0);
    p.circle_stroke(lupa, 5.0, Stroke::new(2.0, letra));
    p.line_segment([lupa + egui::vec2(3.8, 3.8), lupa + egui::vec2(8.0, 8.0)], Stroke::new(2.2, letra));
    p.text(egui::pos2(rect.min.x + 36.0, rect.center().y), egui::Align2::LEFT_CENTER, "Escanear equipo", egui::FontId::proportional(14.0), letra);
    resp
}

/// Alto de la barra principal (disco y RAM). Las de los submenús son más estrechas: 12 px las
/// filas de programas y 8 px los procesos.
const ALTO_BARRA: f32 = 28.0;

/// Barra de progreso lisa, sin texto dentro (así no hay problemas de contraste).
fn barra(ui: &mut egui::Ui, fraccion: f32, color: Color32, ancho: f32, alto: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ancho, alto), egui::Sense::hover());
    let radio = (alto / 2.0).min(9.0).round() as u8;
    ui.painter().rect_filled(rect, radio, Color32::from_rgb(8, 11, 19));
    let f = fraccion.clamp(0.0, 1.0);
    if f > 0.0 {
        let relleno = egui::Rect::from_min_size(rect.min, egui::vec2((rect.width() * f).max(alto.min(rect.width())), alto));
        ui.painter().rect_filled(relleno, radio, color);
    }
}

/// El disco como una barra dividida en colores: sistema, apps, juegos, archivos…
/// Al pasar el ratón por un trozo sale una ventanita con más información.
fn tarjeta_disco(ui: &mut egui::Ui, d: &ResumenDisco, aj: &Ajustes) {
    tarjeta(ui, |ui| {
        let usado = d.total.saturating_sub(d.libre);
        ui.horizontal(|ui| {
            ui.label(RichText::new(d.punto.display().to_string()).size(18.0).strong());
            ui.label(RichText::new(format!("{} usados de {}", tamano(usado), tamano(d.total))).color(SUAVE));
            let pct = usado as f64 * 100.0 / d.total.max(1) as f64;
            let color = color_uso(pct, aj.disco_alto as f64, aj.disco_critico as f64);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("{} libres", tamano(d.libre))).strong().color(color));
                if color == ROJO {
                    pastilla(ui, "CASI LLENO", ROJO);
                } else if color == AMBAR {
                    pastilla(ui, "LLENÁNDOSE", AMBAR);
                }
            });
        });
        ui.add_space(2.0);
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ALTO_BARRA), egui::Sense::hover());
        let total = d.total.max(1) as f32;
        let mut x = rect.min.x;
        let mut trozos: Vec<(Cat, egui::Rect)> = Vec::new();
        for c in Cat::TODAS {
            let bytes = d.cats[c as usize];
            let ancho = (rect.width() * bytes as f32 / total).min(rect.max.x - x);
            if ancho < 0.5 {
                continue;
            }
            trozos.push((c, egui::Rect::from_min_size(egui::pos2(x, rect.min.y), egui::vec2(ancho, rect.height()))));
            x += ancho;
        }
        let encima = resp
            .hover_pos()
            .and_then(|p| trozos.iter().find(|(_, r)| p.x >= r.min.x && p.x < r.max.x).map(|(c, _)| *c));
        let pintor = ui.painter();
        pintor.rect_filled(rect, 9.0, Color32::from_rgb(8, 11, 19));
        // Los trozos muy finos (menos de 4 px) no se dibujan aparte: se funden con el anterior,
        // para no ver rayitas sueltas. Siguen contando al pasar el ratón.
        let mut dibujo: Vec<(Cat, egui::Rect)> = Vec::new();
        for (c, r) in &trozos {
            if r.width() < 4.0
                && let Some(ultimo) = dibujo.last_mut()
            {
                ultimo.1.max.x = r.max.x;
                continue;
            }
            dibujo.push((*c, *r));
        }
        let n = dibujo.len();
        for (i, (c, r)) in dibujo.iter().enumerate() {
            let mut col = color_cat(*c);
            if Some(*c) == encima {
                col = col.lerp_to_gamma(Color32::WHITE, 0.3);
            }
            // Barra continua, redondeada solo en los extremos.
            let izq = if i == 0 { 9 } else { 0 };
            let der = if i + 1 == n { 9 } else { 0 };
            let esquinas = egui::CornerRadius { nw: izq, sw: izq, ne: der, se: der };
            pintor.rect_filled(*r, esquinas, col);
        }
        // Una línea fina del color del panel separa un color del siguiente.
        for par in dibujo.windows(2) {
            let x = par[1].1.min.x;
            pintor.line_segment([egui::pos2(x, rect.min.y), egui::pos2(x, rect.max.y)], Stroke::new(1.5, PANEL));
        }
        if let Some(c) = encima {
            resp.on_hover_ui_at_pointer(|ui| ayuda_cat(ui, c, d));
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            for c in Cat::TODAS {
                let bytes = d.cats[c as usize];
                if bytes < d.total / 200 {
                    continue; // menos del 0,5 %
                }
                icono(ui, c, 16.0);
                ui.label(format!("{}  {}", c.nombre(), tamano(bytes)));
                ui.label(RichText::new(format!("{} %", bytes * 100 / d.total.max(1))).color(SUAVE));
                ui.add_space(14.0);
            }
        });
    });
}
fn vista_escaneando(ui: &mut egui::Ui, p: &Progreso) {
    ui.add_space(70.0);
    ui.vertical_centered(|ui| {
        dibujar_logo(ui, 72.0);
        ui.add_space(14.0);
        ui.label(RichText::new("Escaneando el equipo…").size(24.0).strong());
        ui.label(
            RichText::new(format!("{} archivos · {} revisados", numero(p.archivos.load(Relaxed)), tamano(p.bytes.load(Relaxed))))
                .size(15.0)
                .color(ACENTO),
        );
        let mut actual = p.texto();
        if actual.chars().count() > 90 {
            actual = format!("…{}", actual.chars().rev().take(88).collect::<Vec<_>>().into_iter().rev().collect::<String>());
        }
        ui.label(RichText::new(actual).size(11.0).color(SUAVE));
        ui.add_space(16.0);
        if ui.button("Cancelar").clicked() {
            p.cancelar.store(true, Relaxed);
        }
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Marca {
    No,
    Parcial,
    Si,
}

/// Casilla con tres estados: vacía, marcada (verde) o «algunos» (raya amarilla en medio).
fn casilla(ui: &mut egui::Ui, marca: Marca, activa: bool) -> egui::Response {
    let sentido = if activa { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), sentido);
    let caja = rect.shrink(1.0);
    let (relleno, borde) = match marca {
        Marca::Si => (ACENTO, ACENTO),
        Marca::Parcial => (AMBAR.gamma_multiply(0.2), AMBAR),
        Marca::No => (Color32::TRANSPARENT, if resp.hovered() { SUAVE } else { Color32::from_rgb(100, 116, 139) }),
    };
    let punto = |fx: f32, fy: f32| egui::pos2(caja.min.x + caja.width() * fx, caja.min.y + caja.height() * fy);
    let pintor = ui.painter();
    pintor.rect_filled(caja, 5.0, relleno);
    pintor.rect_stroke(caja, 5.0, Stroke::new(1.5, borde), egui::StrokeKind::Inside);
    match marca {
        Marca::Si => {
            let trazo = Stroke::new(2.2, Color32::BLACK);
            pintor.line_segment([punto(0.22, 0.52), punto(0.42, 0.72)], trazo);
            pintor.line_segment([punto(0.42, 0.72), punto(0.78, 0.30)], trazo);
        }
        Marca::Parcial => {
            pintor.line_segment([punto(0.25, 0.5), punto(0.75, 0.5)], Stroke::new(2.6, AMBAR));
        }
        Marca::No => {}
    }
    resp
}

/// Flecha de desplegar: hacia abajo si está abierto, hacia la derecha si no.
fn flecha(ui: &mut egui::Ui, abierto: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
    let c = rect.center();
    let color = if resp.hovered() { TEXTO } else { SUAVE };
    let trazo = Stroke::new(2.0, color);
    let pts = if abierto {
        [egui::pos2(c.x - 5.0, c.y - 2.5), egui::pos2(c.x, c.y + 3.0), egui::pos2(c.x + 5.0, c.y - 2.5)]
    } else {
        [egui::pos2(c.x - 2.5, c.y - 5.0), egui::pos2(c.x + 3.0, c.y), egui::pos2(c.x - 2.5, c.y + 5.0)]
    };
    ui.painter().line_segment([pts[0], pts[1]], trazo);
    ui.painter().line_segment([pts[1], pts[2]], trazo);
    resp
}

/// Una tarjeta que cambia de color cuando está seleccionada.
fn tarjeta_sel<R>(ui: &mut egui::Ui, seleccionada: bool, contenido: impl FnOnce(&mut egui::Ui) -> R) -> egui::Response {
    egui::Frame::new()
        .fill(if seleccionada { SEL_FONDO } else { PANEL })
        .stroke(Stroke::new(1.0, if seleccionada { ACENTO.gamma_multiply(0.7) } else { BORDE }))
        .corner_radius(12.0)
        .inner_margin(14.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contenido(ui)
        })
        .response
}

fn explicacion(grupo: &str) -> &'static str {
    match grupo {
        "Cachés de programas" => "Los programas las vuelven a crear solos",
        "Archivos temporales" => "Algún programa abierto puede estar usándolos",
        "Compilaciones y dependencias de proyectos" => "Se regeneran al compilar o con npm install",
        "Papelera" => "Lo que ya habías tirado",
        "Restos de programas desinstalados" => "Datos de programas que ya no encuentro instalados: revísalos",
        "Versiones antiguas de programas" => "Ya tienes una versión más nueva",
        "Emuladores de Android" => "Móviles virtuales que no abres desde hace tiempo",
        _ => "Llevan meses sin tocarse: revísalos",
    }
}

/// Las propuestas agrupadas: cada grupo se puede marcar entero, desplegar y elegir elemento a elemento.
fn vista_grupos(ui: &mut egui::Ui, props: &mut [Propuesta], abiertos: &mut HashSet<&'static str>, cont: &mut Contenido) {
    let mut grupos: Vec<(&'static str, Vec<usize>, u64)> = Vec::new();
    for (i, p) in props.iter().enumerate() {
        let g = p.grupo();
        match grupos.iter_mut().find(|x| x.0 == g) {
            Some(x) => {
                x.1.push(i);
                x.2 += p.bytes;
            }
            None => grupos.push((g, vec![i], p.bytes)),
        }
    }
    grupos.sort_by_key(|g| std::cmp::Reverse(g.2));

    for (nombre, idx, total) in grupos {
        let pendientes: Vec<usize> = idx.iter().copied().filter(|&i| props[i].hecho.is_none()).collect();
        let marcadas = pendientes.iter().filter(|&&i| props[i].marcada).count();
        let bytes_marcados: u64 = pendientes.iter().filter(|&&i| props[i].marcada).map(|&i| props[i].bytes).sum();
        let estado = if marcadas == 0 {
            Marca::No
        } else if marcadas == pendientes.len() {
            Marca::Si
        } else {
            Marca::Parcial
        };
        let abierto = abiertos.contains(nombre);
        let mut alternar = false;

        tarjeta_sel(ui, estado != Marca::No, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(40.0);
                if casilla(ui, estado, !pendientes.is_empty()).clicked() {
                    let nuevo = estado != Marca::Si;
                    for &i in &pendientes {
                        props[i].marcada = nuevo;
                    }
                }
                let seleccion = if marcadas > 0 {
                    format!("{marcadas} seleccionado(s): {}", tamano(bytes_marcados))
                } else {
                    "ninguno seleccionado".to_string()
                };
                let titulo = ui
                    .vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        let t = ui.add(egui::Label::new(RichText::new(nombre).size(16.0).strong()).sense(egui::Sense::click()));
                        ui.label(
                            RichText::new(format!("{} · {} elemento(s) · {seleccion}", explicacion(nombre), idx.len()))
                                .size(12.0)
                                .color(SUAVE),
                        );
                        t
                    })
                    .inner;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if flecha(ui, abierto).clicked() {
                        alternar = true;
                    }
                    ui.label(RichText::new(tamano(total)).size(18.0).strong().color(ACENTO));
                });
                if titulo.clicked() {
                    alternar = true;
                }
                if titulo.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            });
            if abierto {
                ui.add_space(8.0);
                for &i in &idx {
                    fila_hija(ui, &mut props[i], cont);
                }
            }
        });
        if alternar {
            if abierto {
                abiertos.remove(nombre);
            } else {
                abiertos.insert(nombre);
            }
        }
        ui.add_space(6.0);
    }
}

fn fila_hija(ui: &mut egui::Ui, p: &mut Propuesta, cont: &mut Contenido) {
    let hecha = p.hecho.is_some();
    egui::Frame::new()
        .fill(if p.marcada { Color32::from_rgb(25, 72, 65) } else { FONDO })
        .corner_radius(8.0)
        .inner_margin(9.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if casilla(ui, if p.marcada { Marca::Si } else { Marca::No }, !hecha).clicked() {
                    p.marcada = !p.marcada;
                }
                // A la derecha, en su propia columna, cuándo se usó por última vez.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if p.uso != 0 {
                        columna_uso(ui, p.etiqueta_uso(), p.uso);
                        ui.add_space(10.0);
                    }
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| contenido_fila(ui, p, cont, hecha));
                });
            });
        });
    ui.add_space(3.0);
}

fn contenido_fila(ui: &mut egui::Ui, p: &mut Propuesta, cont: &mut Contenido, hecha: bool) {
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.horizontal(|ui| {
        ui.label(RichText::new(tamano(p.bytes)).size(15.0).strong().color(ACENTO));
        if p.con_aviso() {
            insignia_aviso(ui, "Contiene ajustes o datos de programas. Mira qué hay dentro (botón «Ver contenido») antes de borrarlo.");
        }
        ui.label(RichText::new(&p.titulo).strong());
        if p.riesgo == Riesgo::Revisar {
            pastilla(ui, "REVISAR", AMBAR);
        }
    });
    ui.add(egui::Label::new(RichText::new(&p.motivo).size(12.0).color(SUAVE)).wrap());
    ui.horizontal(|ui| {
        ui.add(egui::Label::new(RichText::new(p.ruta().display().to_string()).size(11.0).color(SUAVE)).truncate());
        if !hecha && ui.small_button("Abrir").clicked() {
            abrir_en_explorador(p.ruta());
        }
    });
    if p.riesgo == Riesgo::Revisar && !hecha {
        let abierto = cont.abiertos.contains(p.ruta());
        if ui.small_button(if abierto { "Ocultar contenido" } else { "Ver contenido" }).clicked() {
            if abierto {
                cont.abiertos.remove(p.ruta());
            } else {
                cont.abrir(p.ruta(), ui.ctx());
            }
        }
        if abierto {
            cont.mostrar(ui, p.ruta());
        }
    }
    if let Some((liberado, queda)) = p.hecho {
        let texto = if queda == 0 {
            format!("Borrado: {}", tamano(liberado))
        } else {
            format!("Borrado {} · quedan {} en uso", tamano(liberado), tamano(queda))
        };
        ui.colored_label(ACENTO, texto);
    }
}

/// Cuándo se usó por última vez, en su propia columna a la derecha de la fila.
fn columna_uso(ui: &mut egui::Ui, etiqueta: &str, fecha: u64) {
    let dias = dias_desde(fecha);
    let (texto, color) = if en_uso(fecha) {
        ("ahora mismo".to_string(), ROJO)
    } else if dias < 30 {
        (hace(fecha), TEXTO)
    } else if dias < 180 {
        (hace(fecha), AMBAR)
    } else {
        (hace(fecha), ACENTO)
    };
    ui.allocate_ui_with_layout(egui::vec2(140.0, 40.0), egui::Layout::top_down(egui::Align::Max), |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.label(RichText::new(etiqueta.to_uppercase()).size(10.0).color(SUAVE));
        ui.label(RichText::new(texto).size(15.0).strong().color(color));
    })
    .response
    .on_hover_text("Fecha del archivo modificado más recientemente de dentro. Cuanto más antigua, menos probable es que lo eches de menos.");
}
// ───────────────────────────── Confirmación de un asistente (MCP) ─────────────────────────────

/// Algo que un asistente conectado por MCP pide borrar.
pub struct Pedido {
    pub titulo: String,
    pub ruta: String,
    pub bytes: u64,
    pub aviso: bool,
}

/// Ventana aparte (la abre `bristle confirm`) para que la persona acepte o rechace lo que pide
/// el asistente. Devuelve `true` solo si se pulsa «Borrar».
pub fn confirmar_pedido(lista: Vec<Pedido>) -> bool {
    struct Ventana {
        lista: Vec<Pedido>,
        abierta: Instant,
        si: Arc<std::sync::atomic::AtomicBool>,
    }
    impl eframe::App for Ventana {
        fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
            let total: u64 = self.lista.iter().map(|p| p.bytes).sum();
            // Un segundo de espera antes de poder aceptar, para no confirmar sin querer.
            let listo = self.abierta.elapsed() >= Duration::from_millis(1200);
            if !listo {
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
            let barra = egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(18, 12));
            egui::Panel::bottom("botones").frame(barra).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(34.0);
                    ui.label(RichText::new(tamano(total)).size(20.0).strong().color(ACENTO));
                    ui.label(RichText::new(format!("en {} elemento(s)", self.lista.len())).color(SUAVE));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(listo, boton_principal("Borrar", ROJO, Color32::WHITE).min_size(egui::vec2(110.0, 32.0))).clicked() {
                            self.si.store(true, Relaxed);
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui.add(egui::Button::new("Cancelar").min_size(egui::vec2(100.0, 32.0))).clicked() {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                });
            });
            let cuerpo = egui::Frame::new().fill(FONDO).inner_margin(Margin::symmetric(20, 14));
            egui::CentralPanel::default().frame(cuerpo).show(ui, |ui| {
                ui.horizontal(|ui| {
                    dibujar_logo(ui, 34.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Un asistente quiere borrar esto").size(19.0).strong());
                        ui.label(RichText::new("Lo pide un asistente de IA conectado a Bristle (MCP). Si no lo esperabas, pulsa Cancelar.").size(12.0).color(SUAVE));
                    });
                });
                ui.add_space(10.0);
                egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                    for p in &self.lista {
                        egui::Frame::new().fill(PANEL).corner_radius(8.0).inner_margin(9.0).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(tamano(p.bytes)).strong().color(ACENTO));
                                if p.aviso {
                                    insignia_aviso(ui, "Puede contener cosas que quieras conservar: revísalo.");
                                }
                                ui.label(RichText::new(&p.titulo).strong());
                            });
                            ui.add(egui::Label::new(RichText::new(&p.ruta).size(11.0).color(SUAVE)).truncate());
                        });
                        ui.add_space(4.0);
                    }
                });
            });
        }
    }
    let si = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let opciones = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Bristle · Confirmar borrado")
            .with_icon(logo::icono(4))
            .with_inner_size([600.0, 480.0])
            .with_min_inner_size([460.0, 320.0])
            .with_always_on_top(),
        ..Default::default()
    };
    let compartido = Arc::clone(&si);
    let r = eframe::run_native(
        "Bristle · Confirmar",
        opciones,
        Box::new(move |cc| {
            aplicar_tema(&cc.egui_ctx);
            Ok(Box::new(Ventana { lista, abierta: Instant::now(), si: compartido }))
        }),
    );
    r.is_ok() && si.load(Relaxed)
}

// ───────────────────────────── RAM por procesos ─────────────────────────────

/// Un programa de la lista de RAM, con qué procesos suyos están marcados.
struct FilaRam {
    g: Grupo,
    sel: Vec<bool>,
    abierto: bool,
}

impl FilaRam {
    fn marca(&self) -> Marca {
        let k = self.sel.iter().filter(|s| **s).count();
        if k == 0 {
            Marca::No
        } else if k == self.sel.len() {
            Marca::Si
        } else {
            Marca::Parcial
        }
    }

    fn pids_sel(&self) -> Vec<Pid> {
        self.g.detalle.iter().zip(&self.sel).filter(|(_, s)| **s).map(|((p, _), _)| *p).collect()
    }

    fn bytes_sel(&self) -> u64 {
        self.g.detalle.iter().zip(&self.sel).filter(|(_, s)| **s).map(|((_, b), _)| *b).sum()
    }
}

/// Semáforo de la memoria del sistema: verde, amarillo desde el 60 %, rojo desde el 80 %.
fn color_uso(pct: f64, alto: f64, critico: f64) -> Color32 {
    if pct >= critico {
        ROJO
    } else if pct >= alto {
        AMBAR
    } else {
        ACENTO
    }
}

/// Lo mismo para un programa, según la parte de la RAM total que se lleva.
fn color_prog(pct: f64) -> Color32 {
    if pct >= 25.0 {
        ROJO
    } else if pct >= 10.0 {
        AMBAR
    } else {
        ACENTO
    }
}

fn punto(ui: &mut egui::Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), 4.5, color);
}

/// Un programa: pulsar la fila marca todos sus procesos; la flecha de la derecha despliega
/// la lista para elegir procesos sueltos.
fn fila_ram(ui: &mut egui::Ui, f: &mut FilaRam, mayor: u64, total_ram: u64) {
    let marca = f.marca();
    let n = f.g.detalle.len();
    let k = f.sel.iter().filter(|s| **s).count();
    let pct = f.g.bytes as f64 * 100.0 / total_ram.max(1) as f64;
    let color = color_prog(pct);
    let mut alternar = false;
    let mut cambiar_todo = false;

    tarjeta_sel(ui, marca != Marca::No, |ui| {
        let cab = ui.horizontal(|ui| {
            ui.set_min_height(36.0);
            casilla(ui, marca, false);
            ui.add_sized([90.0, 18.0], egui::Label::new(RichText::new(tamano(f.g.bytes)).size(16.0).strong().color(color)));
            ui.vertical(|ui| {
                ui.set_width(240.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add(egui::Label::new(RichText::new(&f.g.nombre).strong()).truncate());
                let mut sub = if n == 1 { "1 proceso".to_string() } else { format!("{n} procesos") };
                if k > 0 && k < n {
                    sub.push_str(&format!(" · {k} seleccionado(s)"));
                }
                ui.label(RichText::new(sub).size(11.0).color(SUAVE));
            });
            let ancho = (ui.available_width() - 100.0).max(40.0);
            barra(ui, f.g.bytes as f32 / mayor as f32, color.gamma_multiply(0.75), ancho, 12.0);
            ui.add_sized(
                [52.0, 18.0],
                egui::Label::new(RichText::new(format!("{pct:.1} %").replace('.', ",")).color(SUAVE)),
            );
            flecha(ui, f.abierto);
        });
        let rect = cab.response.rect;
        let clic = ui.interact(rect, ui.scope_id().with(("cabecera", &f.g.nombre)), egui::Sense::click());
        if clic.clicked() {
            if clic.interact_pointer_pos().is_some_and(|p| p.x > rect.max.x - 40.0) {
                alternar = true;
            } else {
                cambiar_todo = true;
            }
        }
        if clic.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        clic.on_hover_ui_at_pointer(|ui| {
            ui.set_max_width(290.0);
            ui.label(RichText::new(&f.g.nombre).size(16.0).strong());
            ui.label(RichText::new(tamano(f.g.bytes)).size(22.0).strong().color(color));
            ui.label(
                RichText::new(format!("{pct:.1} % de la RAM total ({})", tamano(total_ram)).replace('.', ",")).color(SUAVE),
            );
            ui.label(format!("{n} proceso(s) · {} de media cada uno", tamano(f.g.bytes / n.max(1) as u64)));
            ui.label(RichText::new("Clic: marcar todo · flecha: ver procesos").size(11.0).color(SUAVE));
        });

        if f.abierto {
            ui.add_space(8.0);
            let mayor_proc = f.g.detalle.first().map_or(1, |d| d.1).max(1);
            for (i, (pid, b)) in f.g.detalle.iter().enumerate() {
                let sel = f.sel[i];
                let marco = egui::Frame::new()
                    .fill(if sel { Color32::from_rgb(25, 72, 65) } else { FONDO })
                    .corner_radius(8.0)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            casilla(ui, if sel { Marca::Si } else { Marca::No }, false);
                            ui.add_sized([86.0, 18.0], egui::Label::new(RichText::new(tamano(*b)).strong().color(ACENTO)));
                            ui.add_sized(
                                [110.0, 18.0],
                                egui::Label::new(RichText::new(format!("PID {}", pid.as_u32())).color(SUAVE)),
                            );
                            barra(ui, *b as f32 / mayor_proc as f32, ACENTO.gamma_multiply(0.5), ui.available_width().max(40.0), 8.0);
                        });
                    })
                    .response;
                let clic = ui.interact(marco.rect, ui.scope_id().with(("proceso", pid.as_u32())), egui::Sense::click());
                if clic.clicked() {
                    f.sel[i] = !sel;
                }
                if clic.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                ui.add_space(2.0);
            }
        }
    });
    if alternar {
        f.abierto = !f.abierto;
    }
    if cambiar_todo {
        let nuevo = marca != Marca::Si;
        f.sel.iter_mut().for_each(|s| *s = nuevo);
    }
}

// ───────────────────────────── Novedades, Acerca de y piezas comunes ─────────────────────────────

struct Version {
    num: &'static str,
    fecha: &'static str,
    titulo: &'static str,
    items: &'static [&'static str],
}

/// De la más nueva a la más antigua.
const HISTORIAL: &[Version] = &[
    Version {
        num: "0.2.3",
        fecha: "11 dic 2026 · 01:46",
        titulo: "Juegos, último uso y asistentes de IA",
        items: &[
            "Detecta los juegos instalados con Epic Games, Steam, Xbox, GOG, Riot y EA, y los propone en un grupo propio con lo que ocupan, para que decidas cuáles ya no juegas.",
            "Nunca vienen marcados: tú eliges. Se pueden borrar aunque estén en Archivos de programa, y el lanzador sigue mostrándolos para volver a instalarlos.",
            "Cada propuesta enseña cuándo se usó por última vez en su propia columna, a la derecha, con un color según lo antigua que sea.",
            "Modo MCP (bristle mcp): un asistente de IA como Claude puede ver los discos, escanear, mirar qué hay dentro de cada propuesta y consultar la RAM.",
            "El asistente nunca borra por su cuenta: solo puede pedirlo, y Bristle abre una ventana donde aceptas o rechazas.",
            "En Ajustes, Bristle se conecta con un clic a Claude Code, Claude Desktop, Antigravity, Gemini CLI, Cursor, Windsurf, VS Code y Codex, en Windows, macOS y Linux. Solo detecta los que tienes y los puedes quitar igual de fácil.",
            "La actualización automática de la RAM tiene su propia tarjeta en Ajustes, con intervalos rápidos (3 s, 5 s, 10 s, 30 s, 1 min y 5 min) o uno a tu medida.",
            "Nueva licencia propia: el programa se puede usar gratis, el código se puede leer y auditar, pero no copiar, reutilizar ni redistribuir. Acerca de muestra la autoría.",
            "Acerca de tiene un botón para escribir al desarrollador, que abre tu correo con la dirección ya puesta.",
            "Al conectarlo solo cambia su entrada en la configuración del asistente: guarda antes una copia y no toca archivos que no sabe leer. Al desinstalar Bristle, se quita de todos.",
        ],
    },
    Version {
        num: "0.2.2",
        fecha: "10 dic 2026 · 23:56",
        titulo: "Pulido de la interfaz",
        items: &[
            "Las barras de disco y RAM miden lo mismo y van sin texto encima, para que se lea bien; las de los programas y procesos son más finas, según su importancia.",
            "Cada disco de la pantalla de inicio se presenta como la RAM: datos arriba y abajo, y la barra limpia en medio.",
            "Botón de escanear con lupa y botón de actualizar con el icono de recargar.",
            "La RAM se actualiza sola por defecto cada 5 segundos; en Ajustes puedes elegir desde 1 segundo hasta 5 minutos.",
            "Si Bristle no está instalado, un aviso abajo a la derecha te lo ofrece cada vez que lo abres.",
            "En Acerca de, las ramas de Chortas llevan a su web.",
        ],
    },
    Version {
        num: "0.2.1",
        fecha: "10 dic 2026 · 23:23",
        titulo: "Bristle, y más control en Ajustes",
        items: &[
            "El programa se llama Bristle.",
            "Los colores de la RAM y del disco se ajustan arrastrando los puntos de la barra, además de con los deslizadores.",
            "Nuevo ajuste para elegir si se abre en Disco o en Memoria RAM.",
            "Se puede desinstalar desde Ajustes también cuando abres otra copia que no es la instalada.",
            "Novedades enseña la fecha y la hora de cada versión.",
            "Acerca de explica qué es Chortas, sus cuatro ramas y qué hace Chortas Digital.",
        ],
    },
    Version {
        num: "0.2.0",
        fecha: "10 dic 2026 · 21:41",
        titulo: "Se instala y limpia los restos de programas",
        items: &[
            "Se puede instalar en el equipo (Windows, macOS y Linux): aparece en el menú Inicio, en Aplicaciones o en el lanzador y se abre buscando su nombre. También se desinstala desde Ajustes.",
            "Restos de programas desinstalados: carpetas de datos y configuración que quedan por si vuelves a instalarlos. Llevan un aviso «!» y puedes ver su contenido antes de borrar; los temporales, cachés y la papelera se limpian sin tanto aviso.",
            "La versión pasa a la izquierda, junto al nombre. Las actualizaciones viven ahora en Novedades, cuyo punto naranja avisa también cuando hay una versión nueva.",
        ],
    },
    Version {
        num: "0.1.2",
        fecha: "10 dic 2026 · 21:27",
        titulo: "Ajustes y pulido",
        items: &[
            "Nueva pestaña Ajustes: zonas de color de la RAM y del disco (normal, alto y crítico), cada cuánto se actualiza la lista de RAM, tamaño mínimo de los programas y actualizaciones.",
            "Disco y Memoria RAM pasan a ser lo principal. Novedades avisa con un punto naranja cuando hay algo nuevo, y Acerca de queda en segundo plano.",
            "El disco también avisa de lo lleno que está, con los umbrales que elijas.",
            "Acerca de, con el logo de Chortas y sin texto de más; Novedades con las listas alineadas.",
            "Las dependencias se actualizan solas: Dependabot abre cada día una propuesta con las versiones nuevas.",
        ],
    },
    Version {
        num: "0.1.1",
        fecha: "10 dic 2026 · 21:13",
        titulo: "Actualizaciones, administrador y RAM por procesos",
        items: &[
            "Se actualiza solo: busca versiones nuevas al abrir, las descargas con un clic y se instalan al reiniciar o al cerrar. La descarga se verifica con SHA-256.",
            "Permisos de administrador en Windows, con doble confirmación, para desactivar la hibernación y limpiar los componentes de Windows.",
            "100 % Rust: sin ningún código en C. Las consultas a GitHub usan el curl del sistema.",
            "Memoria RAM: despliega cada programa y elige qué procesos cerrar. El uso se colorea: verde, amarillo y rojo.",
            "Nuevas pestañas: Novedades y Acerca de.",
            "El código vive en GitHub, con compilación automática para Windows, macOS y Linux.",
        ],
    },
    Version {
        num: "0.1.0",
        fecha: "10 dic 2026 · 20:53",
        titulo: "Escaneo completo del equipo y ventana propia",
        items: &[
            "Escanea los discos enteros y propone qué borrar, con el motivo de cada cosa: compilaciones, cachés, restos de programas desinstalados, versiones antiguas, emuladores y archivos grandes olvidados.",
            "Se puede usar en una ventana, con tema oscuro y tarjetas, o en la terminal (scan, ram y --dry-run).",
            "Desglose del disco por categorías: sistema, aplicaciones, juegos, datos de apps, desarrollo, archivos personales y máquinas virtuales, en una barra continua con iconos y una ventanita al pasar el ratón.",
            "Las propuestas de borrado se agrupan y se despliegan; la casilla del grupo tiene tres estados (vacía, marcada y «algunos» con una raya amarilla).",
            "Memoria RAM: qué programas gastan más, y cerrar los que elijas.",
            "Antes de borrar siempre enseña lo que va a borrar y pide confirmación; no sigue enlaces simbólicos, no escanea las unidades de la nube y avisa si algo se ha usado hace menos de una hora.",
        ],
    },
    Version {
        num: "0.0.1",
        fecha: "10 dic 2026 · 15:40",
        titulo: "La primera versión, solo terminal",
        items: &[
            "Solo terminal, y solo tu carpeta personal.",
            "Busca cachés conocidas y las carpetas target/ y node_modules/, enseña una lista numerada y pide confirmación antes de borrar.",
            "No sigue enlaces simbólicos y avisa si una carpeta se ha usado hace menos de una hora.",
            "Probada con trampas: enlaces, archivos abiertos y archivos de solo lectura.",
        ],
    },
];
/// Una viñeta alineada con la primera línea del texto.
fn vineta(ui: &mut egui::Ui, texto: &str) {
    ui.horizontal_top(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(14.0, 20.0), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 3.0, SUAVE);
        ui.add(egui::Label::new(texto).wrap());
    });
}

fn lista_novedades(ui: &mut egui::Ui) {
    egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
        for v in HISTORIAL {
            tarjeta(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(26.0);
                    ui.label(RichText::new(format!("v{}", v.num)).size(20.0).strong().color(ACENTO));
                    ui.label(RichText::new(v.titulo).size(16.0).strong());
                    ui.label(RichText::new(v.fecha).size(12.0).color(SUAVE));
                    if v.num == VERSION {
                        pastilla(ui, "ACTUAL", ACENTO);
                    }
                });
                ui.add_space(4.0);
                for it in v.items {
                    vineta(ui, it);
                }
            });
            ui.add_space(8.0);
        }
    });
}

/// El logo de Chortas en blanco (monocromático), dibujado a partir de una máscara de transparencia.
fn textura_chortas(ctx: &egui::Context) -> egui::TextureHandle {
    const LADO: usize = 192;
    let alfa = include_bytes!("../assets/chortas.alpha");
    let rgba: Vec<u8> = alfa.iter().flat_map(|a| [255, 255, 255, *a]).collect();
    let imagen = egui::ColorImage::from_rgba_unmultiplied([LADO, LADO], &rgba);
    ctx.load_texture("chortas", imagen, egui::TextureOptions::LINEAR)
}

fn vista_acerca(ui: &mut egui::Ui, logo: &egui::TextureHandle) {
    egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add(egui::Image::from_texture(logo).fit_to_exact_size(egui::vec2(72.0, 72.0)));
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.label(RichText::new("Bristle").size(30.0).strong());
                ui.label(RichText::new(format!("Versión {VERSION}")).color(SUAVE));
                ui.label("Un proyecto de Chortas Digital.");
            });
        });
        ui.add_space(18.0);
        tarjeta(ui, |ui| {
            ui.label(RichText::new("Qué es Chortas").size(18.0).strong());
            ui.add_space(2.0);
            ui.add(egui::Label::new(
                RichText::new(
                    "Chortas es un grupo de empresas tecnológicas que crea y mantiene servicios digitales propios y para otras empresas. \
                     Se organiza en cuatro ramas:",
                )
                .color(SUAVE),
            ).wrap());
            ui.add_space(4.0);
            for (nombre, texto, url) in [
                ("Cloud", "infraestructura y servidores.", "https://cloud.chortas.com"),
                ("Media", "productos y servicios para el público.", "https://chortas.com"),
                ("Digital", "software, webs y herramientas para empresas.", "https://chortas.com"),
                ("Security", "seguridad, auditorías y pruebas de intrusión.", "https://chortas.com"),
            ] {
                ui.horizontal_top(|ui| {
                    let enlace = ui
                        .add(egui::Label::new(RichText::new(nombre).strong().color(ACENTO)).sense(egui::Sense::click()))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(url);
                    if enlace.clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                    ui.add(egui::Label::new(RichText::new(texto).color(SUAVE)).wrap());
                });
            }
        });
        ui.add_space(8.0);
        tarjeta(ui, |ui| {
            ui.label(RichText::new("Chortas Digital").size(18.0).strong());
            ui.add_space(2.0);
            ui.add(egui::Label::new(
                RichText::new(
                    "Es la rama de software: diseñamos y desarrollamos webs, aplicaciones, integraciones y herramientas a medida \
                     para negocios que quieren algo que funcione bien y dure. Bristle nace aquí, como una herramienta útil \
                     y sin letra pequeña.",
                )
                .color(SUAVE),
            ).wrap());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(boton_principal("Visitar página web", ACENTO, Color32::BLACK).min_size(egui::vec2(170.0, 36.0))).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab("https://chortas.com"));
                }
                if ui
                    .add(egui::Button::new("Contactar con el desarrollador").min_size(egui::vec2(200.0, 36.0)))
                    .on_hover_text("Abre tu correo para escribir a admin@chortas.com")
                    .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab("mailto:admin@chortas.com?subject=Bristle"));
                }
                ui.add_space(6.0);
                ui.hyperlink_to(RichText::new("chortas.com").color(SUAVE), "https://chortas.com");
            });
        });
        ui.add_space(10.0);
        ui.label(RichText::new(format!("Creado por Manuel Martínez Ramón (chortas) · © {} Chortas Group", anio_actual())).size(12.0).color(SUAVE));
        ui.label(RichText::new("Código visible, no libre: puedes usar el programa gratis, pero no copiar ni redistribuir el código. Detalles en la licencia del repositorio.").size(12.0).color(SUAVE));
        ui.horizontal(|ui| {
            ui.hyperlink_to(RichText::new("Licencia").size(12.0), "https://github.com/chortas-group/bristle/blob/main/LICENSE");
            ui.label(RichText::new("·").size(12.0).color(SUAVE));
            ui.hyperlink_to(RichText::new("Avisos de terceros").size(12.0), "https://github.com/chortas-group/bristle/blob/main/THIRD-PARTY-NOTICES.md");
            ui.label(RichText::new("·").size(12.0).color(SUAVE));
            ui.hyperlink_to(RichText::new("Código fuente").size(12.0), "https://github.com/chortas-group/bristle");
        });
    });
}

/// Las tres zonas de color (normal, alto, crítico) de un ajuste. Los dos puntos se arrastran.
fn barra_zonas(ui: &mut egui::Ui, alto: &mut u32, critico: &mut u32, minimo: u32) {
    let ancho = ui.available_width().min(520.0);
    let (area, _) = ui.allocate_exact_size(egui::vec2(ancho, 26.0), egui::Sense::hover());
    let rect = egui::Rect::from_center_size(area.center(), egui::vec2(ancho - 16.0, 14.0));
    let x = |p: u32| rect.min.x + rect.width() * p as f32 / 100.0;
    let pintar = |ui: &egui::Ui, alto: u32, critico: u32| {
        let p = ui.painter();
        p.rect_filled(egui::Rect::from_min_max(rect.min, egui::pos2(x(alto) - 1.0, rect.max.y)), egui::CornerRadius { nw: 7, sw: 7, ne: 0, se: 0 }, ACENTO);
        p.rect_filled(egui::Rect::from_min_max(egui::pos2(x(alto), rect.min.y), egui::pos2(x(critico) - 1.0, rect.max.y)), 0.0, AMBAR);
        p.rect_filled(egui::Rect::from_min_max(egui::pos2(x(critico), rect.min.y), rect.max), egui::CornerRadius { nw: 0, sw: 0, ne: 7, se: 7 }, ROJO);
    };
    pintar(ui, *alto, *critico);
    for (nombre, es_alto) in [("alto", true), ("critico", false)] {
        let valor = if es_alto { *alto } else { *critico };
        let zona = egui::Rect::from_center_size(egui::pos2(x(valor), rect.center().y), egui::vec2(18.0, 26.0));
        let r = ui.interact(zona, ui.scope_id().with(("zona", nombre)), egui::Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if r.dragged()
            && let Some(p) = r.interact_pointer_pos()
        {
            let nuevo = (((p.x - rect.min.x) / rect.width()) * 100.0).round().clamp(0.0, 100.0) as u32;
            if es_alto {
                *alto = nuevo.clamp(minimo, (*critico).saturating_sub(1).max(minimo));
            } else {
                *critico = nuevo.clamp(*alto + 1, 99);
            }
        }
        let activo = r.dragged() || r.hovered();
        let c = egui::pos2(x(if es_alto { *alto } else { *critico }), rect.center().y);
        ui.painter().circle_filled(c, if activo { 9.0 } else { 8.0 }, Color32::WHITE);
        ui.painter().circle_stroke(c, if activo { 9.0 } else { 8.0 }, egui::Stroke::new(2.0, FONDO));
    }
    ui.label(RichText::new(format!("0 %  ·  amarillo desde el {alto} %  ·  rojo desde el {critico} %  ·  100 %")).size(11.0).color(SUAVE));
}

/// El estado de las actualizaciones usa también este botón secundario de la cabecera.
fn boton_secundario(ui: &mut egui::Ui, activa: bool, texto: &str, aviso: bool) -> bool {
    let boton = egui::Button::new(RichText::new(texto).size(13.0).color(if activa { TEXTO } else { SUAVE }))
        .fill(if activa { Color32::from_rgb(33, 44, 64) } else { Color32::TRANSPARENT })
        .corner_radius(8.0);
    let r = ui.add(boton);
    if aviso {
        let c = r.rect.right_top();
        ui.painter().circle_filled(egui::pos2(c.x - 3.0, c.y + 6.0), 4.5, Color32::from_rgb(249, 115, 22));
    }
    r.clicked()
}
// ───────────────────────────── Ver qué hay dentro ─────────────────────────────

type Entrada = (String, u64, bool);

/// Lo que hay dentro de una carpeta propuesta, para que el usuario lo revise antes de borrar.
/// Se calcula en segundo plano porque medir carpetas grandes tarda.
#[derive(Default)]
struct Contenido {
    datos: Arc<Mutex<HashMap<PathBuf, Vec<Entrada>>>>,
    abiertos: HashSet<PathBuf>,
}

impl Contenido {
    fn abrir(&mut self, ruta: &Path, ctx: &egui::Context) {
        self.abiertos.insert(ruta.to_path_buf());
        if self.datos.lock().is_ok_and(|d| d.contains_key(ruta)) {
            return;
        }
        let (datos, ruta, ctx) = (Arc::clone(&self.datos), ruta.to_path_buf(), ctx.clone());
        thread::spawn(move || {
            let lista = listar(&ruta);
            if let Ok(mut d) = datos.lock() {
                d.insert(ruta, lista);
            }
            ctx.request_repaint();
        });
    }

    fn mostrar(&self, ui: &mut egui::Ui, ruta: &Path) {
        let lista = self.datos.lock().ok().and_then(|d| d.get(ruta).cloned());
        egui::Frame::new().fill(FONDO).corner_radius(8.0).inner_margin(8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(lista) = lista else {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(13.0));
                    ui.label(RichText::new("Calculando…").size(12.0).color(SUAVE));
                });
                return;
            };
            if lista.is_empty() {
                ui.label(RichText::new("Está vacío o no se puede leer.").size(12.0).color(SUAVE));
            }
            for (nombre, bytes, carpeta) in &lista {
                ui.horizontal(|ui| {
                    ui.add_sized([80.0, 16.0], egui::Label::new(RichText::new(tamano(*bytes)).size(12.0).strong().color(ACENTO)));
                    ui.add(egui::Label::new(RichText::new(if *carpeta { format!("{nombre}/") } else { nombre.clone() }).size(12.0)).truncate());
                });
            }
            if lista.len() >= 40 {
                ui.label(RichText::new("…y más (se enseñan los 40 más grandes)").size(11.0).color(SUAVE));
            }
        });
    }
}

fn listar(ruta: &Path) -> Vec<Entrada> {
    let mut v: Vec<Entrada> = Vec::new();
    if let Ok(entradas) = std::fs::read_dir(ruta) {
        for e in entradas.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_symlink() {
                continue;
            }
            v.push((e.file_name().to_string_lossy().into_owned(), borrar::medir(&e.path()), t.is_dir()));
        }
    }
    v.sort_by_key(|e| std::cmp::Reverse(e.1));
    v.truncate(40);
    v
}

/// Un «!» ámbar: algo que conviene mirar antes de borrar.
fn insignia_aviso(ui: &mut egui::Ui, ayuda: &str) {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), 9.5, AMBAR);
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "!", egui::FontId::proportional(14.0), Color32::BLACK);
    resp.on_hover_text(ayuda);
}