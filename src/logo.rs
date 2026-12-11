//! El logo, dibujado pÃ­xel a pÃ­xel (como en una terminal). Se usa en la cabecera y como icono de la ventana.

pub const MAPA: [&str; 16] = [
    " .............. ",
    ".......hH.......",
    "...s...hH.......",
    "..sss..hH.......",
    "...s...hH.......",
    ".......hH.....s.",
    ".......hH.......",
    ".......hH.......",
    ".......hH.......",
    ".....ffffff.....",
    "....kkkkkkkk....",
    "...kkKkkKkkKk...",
    "...kkKkkKkkKk...",
    "...kkKkkKkkKk...",
    "...kk.kk.kk.k...",
    " .............. ",
];

pub fn color(c: char) -> Option<[u8; 3]> {
    Some(match c {
        '.' => [0x11, 0x5E, 0x59],
        'h' => [0xFD, 0xE6, 0x8A],
        'H' => [0xE0, 0xB6, 0x4A],
        'f' => [0xB4, 0x53, 0x09],
        'k' => [0xFB, 0xBF, 0x24],
        'K' => [0xD9, 0x77, 0x06],
        's' => [0xFF, 0xFF, 0xFF],
        _ => return None,
    })
}

/// Icono RGBA ampliado escala veces (64x64 con escala 4).
pub fn icono(escala: usize) -> eframe::egui::IconData {
    let lado = 16 * escala;
    let mut rgba = vec![0u8; lado * lado * 4];
    for (y, fila) in MAPA.iter().enumerate() {
        for (x, c) in fila.chars().enumerate() {
            let Some([r, g, b]) = color(c) else { continue };
            for dy in 0..escala {
                for dx in 0..escala {
                    let i = ((y * escala + dy) * lado + x * escala + dx) * 4;
                    rgba[i..i + 4].copy_from_slice(&[r, g, b, 255]);
                }
            }
        }
    }
    eframe::egui::IconData { rgba, width: lado as u32, height: lado as u32 }
}
