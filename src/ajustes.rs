//! Ajustes del usuario, guardados en un pequeño archivo JSON en su carpeta de configuración.

use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};

#[derive(Clone, PartialEq, Debug)]
pub struct Ajustes {
    /// Desde qué % de uso la RAM pasa a «alto» (amarillo) y a «crítico» (rojo).
    pub ram_alto: u32,
    pub ram_critico: u32,
    /// Lo mismo para lo lleno que está un disco.
    pub disco_alto: u32,
    pub disco_critico: u32,
    pub auto_ram: bool,
    pub intervalo_ram: u32,
    /// Los programas que usen menos RAM que esto no salen en la lista.
    pub ram_minimo_mb: u32,
    pub buscar_al_abrir: bool,
    /// Pestaña con la que se abre el programa: false = Disco, true = Memoria RAM.
    pub inicio_ram: bool,
    /// Última versión cuyas novedades se han visto (para el punto naranja).
    pub novedades_vistas: String,
}

impl Default for Ajustes {
    fn default() -> Self {
        Ajustes {
            ram_alto: 60,
            ram_critico: 80,
            disco_alto: 80,
            disco_critico: 90,
            auto_ram: true,
            intervalo_ram: 5,
            ram_minimo_mb: 50,
            buscar_al_abrir: true,
            inicio_ram: false,
            novedades_vistas: String::new(),
        }
    }
}

impl Ajustes {
    pub fn ruta() -> Option<PathBuf> {
        let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
        let base = if cfg!(windows) {
            var("APPDATA")?
        } else if cfg!(target_os = "macos") {
            var("HOME")?.join("Library").join("Application Support")
        } else {
            var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))?
        };
        Some(base.join("bristle").join("ajustes.json"))
    }

    pub fn cargar() -> Self {
        Self::ruta().and_then(|r| fs::read_to_string(r).ok()).map(|t| Self::desde_json(&t)).unwrap_or_default()
    }

    pub fn guardar(&self) {
        let Some(ruta) = Self::ruta() else { return };
        if let Some(dir) = ruta.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(ruta, self.a_json());
    }

    pub fn desde_json(texto: &str) -> Self {
        let v: Value = serde_json::from_str(texto).unwrap_or(Value::Null);
        let d = Self::default();
        let num = |k: &str, por_defecto: u32| v[k].as_u64().map_or(por_defecto, |n| n.min(10_000) as u32);
        let mut a = Ajustes {
            ram_alto: num("ram_alto", d.ram_alto).clamp(30, 95),
            ram_critico: num("ram_critico", d.ram_critico),
            disco_alto: num("disco_alto", d.disco_alto).clamp(50, 95),
            disco_critico: num("disco_critico", d.disco_critico),
            auto_ram: v["auto_ram"].as_bool().unwrap_or(d.auto_ram),
            intervalo_ram: num("intervalo_ram", d.intervalo_ram).clamp(1, 300),
            ram_minimo_mb: num("ram_minimo_mb", d.ram_minimo_mb).min(500),
            buscar_al_abrir: v["buscar_al_abrir"].as_bool().unwrap_or(d.buscar_al_abrir),
            inicio_ram: v["inicio_ram"].as_bool().unwrap_or(d.inicio_ram),
            novedades_vistas: v["novedades_vistas"].as_str().unwrap_or("").to_string(),
        };
        // Archivos de antes de la versión 2 de los ajustes: la RAM no se actualizaba sola por
        // defecto (y cada 3 s). Si siguen con aquello, pasan a lo nuevo: sola, cada 5 s.
        if v["version_ajustes"].as_u64().unwrap_or(1) < 2 && !a.auto_ram && a.intervalo_ram == 3 {
            a.auto_ram = true;
            a.intervalo_ram = 5;
        }
        // «Crítico» siempre por encima de «alto».
        a.ram_critico = a.ram_critico.clamp(a.ram_alto + 1, 99);
        a.disco_critico = a.disco_critico.clamp(a.disco_alto + 1, 99);
        a
    }

    pub fn a_json(&self) -> String {
        serde_json::to_string_pretty(&json!({
            "ram_alto": self.ram_alto,
            "ram_critico": self.ram_critico,
            "disco_alto": self.disco_alto,
            "disco_critico": self.disco_critico,
            "auto_ram": self.auto_ram,
            "intervalo_ram": self.intervalo_ram,
            "ram_minimo_mb": self.ram_minimo_mb,
            "buscar_al_abrir": self.buscar_al_abrir,
            "inicio_ram": self.inicio_ram,
            "novedades_vistas": self.novedades_vistas,
            "version_ajustes": 2,
        }))
        .unwrap_or_default()
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn ida_y_vuelta() {
        let a = Ajustes { ram_alto: 50, ram_critico: 70, auto_ram: true, novedades_vistas: "0.3.1".into(), ..Ajustes::default() };
        assert_eq!(Ajustes::desde_json(&a.a_json()), a);
    }

    #[test]
    fn valores_raros_se_corrigen() {
        let a = Ajustes::desde_json(r#"{"ram_alto": 90, "ram_critico": 10, "intervalo_ram": 0, "disco_alto": 1}"#);
        assert!(a.ram_critico > a.ram_alto);
        assert_eq!(a.intervalo_ram, 1);
        assert_eq!(a.disco_alto, 50);
        assert_eq!(Ajustes::desde_json("basura"), Ajustes::default());
    }

    #[test]
    fn ajustes_antiguos_pasan_a_ram_automatica() {
        let viejo = Ajustes::desde_json(r#"{"auto_ram": false, "intervalo_ram": 3}"#);
        assert!(viejo.auto_ram);
        assert_eq!(viejo.intervalo_ram, 5);
        // Si ya es de la versión nueva, se respeta lo elegido.
        let elegido = Ajustes::desde_json(r#"{"auto_ram": false, "intervalo_ram": 3, "version_ajustes": 2}"#);
        assert!(!elegido.auto_ram);
    }
}