//! Log en `%APPDATA%\YesCharge\yescharge.log`.
//!
//! Cada línea lleva hora, proceso y nivel, y se escribe al disco al momento. Al arrancar, si
//! pasa de `MAX_BYTES`, se rota a `yescharge.old.log`. Todo mensaje pasa por `redact::clean` antes de
//! escribirse, también los fallos inesperados y sus rutas: el log sale sin carpetas de usuario, sin el
//! nombre de usuario de Windows ni el del PC y sin IP, aunque alguien lo pegue tal cual en Discord.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

use crate::redact;

const MAX_BYTES: u64 = 512 * 1024;

/// Copia limpia que se adjunta al reporte de Discord, junto al log.
const REPORT_FILE: &str = "yescharge-report.log";
const OLD_FILE: &str = "yescharge.old.log";

static ROLE: OnceLock<&'static str> = OnceLock::new();
static LOCK: Mutex<()> = Mutex::new(());

/// Prepara el log para este proceso (`"servicio"` o `"ventana"`) y escribe la cabecera.
pub fn init(role: &'static str) {
    let _ = ROLE.set(role);
    redact::init();
    let path = crate::paths::log_file();
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::rename(&path, path.with_file_name(OLD_FILE));
    }
    info(&format!("YesCharge {} arrancando ({role}), Windows {}", crate::VERSION, windows_build()));
}

/// Versión de Windows desde el registro (p. ej. "25H2 build 26300"); "?" si no se puede leer.
fn windows_build() -> String {
    let key = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
    let build = crate::sources::reg_string(key, "CurrentBuild").unwrap_or_else(|| "?".into());
    let display = crate::sources::reg_string(key, "DisplayVersion").unwrap_or_default();
    format!("{display} build {build}").trim().to_string()
}

fn stamp() -> String {
    let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

fn write(level: &str, msg: &str) {
    // se limpia fuera del cerrojo: si la limpieza fallara, el aviso del fallo también tiene que poder escribirse
    let msg = redact::clean(msg);
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let role = ROLE.get().copied().unwrap_or("?");
    let line = format!("{} [{role}] {level:5} {msg}\r\n", stamp());
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(crate::paths::log_file()) {
        let _ = f.write_all(line.as_bytes());
        let _ = f.flush();
    }
    #[cfg(debug_assertions)]
    eprint!("{line}");
}

pub fn info(msg: &str) {
    write("INFO", msg);
}

pub fn warn(msg: &str) {
    write("AVISO", msg);
}

pub fn error(msg: &str) {
    write("ERROR", msg);
}

/// Prepara `yescharge-report.log`: el log anterior y el actual, con cada línea limpia otra vez. Así
/// tampoco salen datos de las líneas que escribió una versión que aún no limpiaba. Devuelve su ruta.
pub fn report_copy() -> std::io::Result<PathBuf> {
    let path = crate::paths::log_file();
    let text = {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut text = String::new();
        for file in [path.with_file_name(OLD_FILE), path.clone()] {
            if let Ok(bytes) = std::fs::read(&file) {
                text.push_str(&clean_lines(&String::from_utf8_lossy(&bytes)));
            }
        }
        text
    };
    let report = path.with_file_name(REPORT_FILE);
    std::fs::write(&report, text)?;
    Ok(report)
}

/// Limpia un texto línea a línea, con el mismo `redact::clean` que el log.
fn clean_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        out.push_str(&redact::clean(line));
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_lines_go_through_the_same_cleaning() {
        let old = "2026-11-02 10:00:00.000 [servicio] ERROR no se pudo abrir C:\\Users\\maria\\Juegos\\x.exe\r\n\
                   2026-11-02 10:00:01.000 [servicio] INFO  5 dispositivos configurados\n";
        assert_eq!(
            clean_lines(old),
            "2026-11-02 10:00:00.000 [servicio] ERROR no se pudo abrir C:\\Users\\<user>\\Juegos\\x.exe\r\n\
             2026-11-02 10:00:01.000 [servicio] INFO  5 dispositivos configurados\r\n"
        );
    }
}
