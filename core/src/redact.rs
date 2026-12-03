//! Quita los datos personales de un texto antes de que llegue al log o a la copia para soporte.
//!
//! Cambia por una marca:
//! - las carpetas de usuario (`C:\Users\<user>`, `/Users/<user>`, `/home/<user>`), también con `\\`;
//! - el nombre de usuario de Windows y el del PC aunque salgan sueltos (`<user>`, `<pc>`);
//! - las IP (`<ip>`), salvo 127.0.0.1, 0.0.0.0, `::1` y `::`;
//! - los correos (`<email>`), las MAC (`<mac>`), los números de serie USB (`<serial>`) y los SteamID
//!   (`<steamid>`);
//! - el valor de los parámetros privados de una URL, como `token=` (`<hidden>`).
//!
//! No usa expresiones regulares: cada regla recorre el texto una vez, y una línea sin ninguno de los
//! caracteres que las disparan solo pasa por la búsqueda de nombres. Ninguna regla indexa sin comprobar
//! el rango, porque en release `panic = "abort"` y un fallo aquí cerraría la app; aun así [`clean`]
//! devuelve una versión mínima si algo fallara.

use std::borrow::Cow;
use std::cell::Cell;
use std::sync::OnceLock;

use windows_sys::Win32::System::SystemInformation::{
    COMPUTER_NAME_FORMAT, ComputerNameDnsHostname, ComputerNameNetBIOS, GetComputerNameExW,
};

/// Nombres más cortos que esto no se buscan sueltos: un PC llamado «PC» rompería líneas normales.
const MIN_NAME_CHARS: usize = 3;

/// Parámetros de URL cuyo valor nunca se escribe, en minúsculas.
const PRIVATE_PARAMS: &[&str] = &["access_token", "api_key", "apikey", "key", "password", "secret", "token"];

/// Carpetas de `C:\Users` que no son de nadie, en minúsculas.
const SHARED_PROFILES: &[&str] = &["public", "default", "default user", "all users"];

/// Direcciones que no dicen nada del usuario y ayudan a diagnosticar.
const KEPT_IPS: &[&str] = &["127.0.0.1", "0.0.0.0", "::1", "::"];

/// Lo que se escribe en lugar de un mensaje que no se pudo limpiar.
pub const UNCLEANED: &str = "<mensaje omitido: no se pudo limpiar>";

/// Un nombre propio de este PC, en minúsculas, y la marca que lo reemplaza.
type Name = (String, &'static str);

/// Tramo `[inicio, fin)` del texto que se cambia por la marca.
type Span = (usize, usize, &'static str);

static NAMES: OnceLock<Vec<Name>> = OnceLock::new();

thread_local! {
    /// Evita volver a entrar si la limpieza fallara y el aviso del fallo pasara otra vez por aquí.
    static CLEANING: Cell<bool> = const { Cell::new(false) };
}

/// Calcula una vez el usuario y el nombre del PC. El log lo llama al arrancar.
pub fn init() {
    let _ = names();
}

/// Texto sin datos personales. Si la limpieza fallara, devuelve [`UNCLEANED`]: la línea se escribe igual,
/// sin el mensaje, y la app sigue.
pub fn clean(text: &str) -> Cow<'_, str> {
    if CLEANING.with(Cell::get) {
        return Cow::Borrowed(UNCLEANED);
    }
    CLEANING.with(|c| c.set(true));
    let out = std::panic::catch_unwind(|| clean_with(text, names())).unwrap_or(Cow::Borrowed(UNCLEANED));
    CLEANING.with(|c| c.set(false));
    out
}

fn names() -> &'static [Name] {
    NAMES.get_or_init(|| {
        let profile = std::env::var_os("USERPROFILE")
            .and_then(|p| std::path::Path::new(&p).file_name().map(|n| n.to_string_lossy().into_owned()));
        let users = [std::env::var("USERNAME").ok(), profile];
        let pcs = [
            std::env::var("COMPUTERNAME").ok(),
            computer_name(ComputerNameNetBIOS),
            computer_name(ComputerNameDnsHostname),
        ];
        build_names(users.into_iter().flatten(), pcs.into_iter().flatten())
    })
}

fn computer_name(format: COMPUTER_NAME_FORMAT) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    let ok = unsafe { GetComputerNameExW(format, buf.as_mut_ptr(), &mut len) } != 0;
    ok.then(|| buf.get(..len as usize).map(String::from_utf16_lossy)).flatten()
}

fn build_names(users: impl Iterator<Item = String>, pcs: impl Iterator<Item = String>) -> Vec<Name> {
    let mut out: Vec<Name> = Vec::new();
    for (name, mark) in users.map(|n| (n, "<user>")).chain(pcs.map(|n| (n, "<pc>"))) {
        let name = name.trim().to_lowercase();
        if name.chars().count() >= MIN_NAME_CHARS && !out.iter().any(|(n, _)| *n == name) {
            out.push((name, mark));
        }
    }
    // el más largo primero: con el PC «ana-pc» y el usuario «ana», el PC no queda a medias
    out.sort_by_key(|(n, _)| std::cmp::Reverse(n.chars().count()));
    out
}

fn clean_with<'a>(text: &'a str, names: &[Name]) -> Cow<'a, str> {
    let mut out = Cow::Borrowed(text);
    if may_need_rules(text) {
        let rules: [fn(&str) -> Vec<Span>; 8] =
            [user_folders, emails, private_params, usb_serials, ipv6, ipv4, macs, steam_ids];
        for rule in rules {
            let spans = rule(&out);
            if !spans.is_empty() {
                out = Cow::Owned(splice(&out, &spans));
            }
        }
    }
    let spans = loose_names(&out, names);
    if !spans.is_empty() {
        out = Cow::Owned(splice(&out, &spans));
    }
    out
}

/// Atajo: sin separadores de ruta, `@`, `.`, `:`, `=`, `#` ni 12 letras o cifras seguidas, ninguna regla
/// puede aplicar. Así las líneas habituales («repintado en 2401 ms») no se copian.
fn may_need_rules(text: &str) -> bool {
    let mut run = 0;
    for c in text.bytes() {
        if matches!(c, b'\\' | b'/' | b'@' | b'.' | b':' | b'=' | b'#') {
            return true;
        }
        run = if c.is_ascii_alphanumeric() { run + 1 } else { 0 };
        if run >= 12 {
            return true;
        }
    }
    false
}

fn splice(text: &str, spans: &[Span]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for &(start, end, mark) in spans {
        if start < at || end < start {
            continue;
        }
        out.push_str(text.get(at..start).unwrap_or(""));
        out.push_str(mark);
        at = end;
    }
    out.push_str(text.get(at..).unwrap_or(""));
    out
}

/// Letra o cifra, o parte de un carácter no ASCII: lo que pega una palabra a la siguiente.
fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c >= 0x80
}

fn is_sep(c: u8) -> bool {
    c == b'\\' || c == b'/'
}

/// Primer índice desde `from` que no cumple `keep`.
fn skip(b: &[u8], from: usize, keep: impl Fn(u8) -> bool) -> usize {
    let mut i = from;
    while b.get(i).is_some_and(|&c| keep(c)) {
        i += 1;
    }
    i
}

/// `C:\Users\<nombre>`, `/Users/<nombre>` y `/home/<nombre>`, con `\` o `/` simples o dobles.
fn user_folders(text: &str) -> Vec<Span> {
    let b = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let starts = b.get(i).is_some_and(|&c| is_sep(c))
            && (i == 0 || b.get(i - 1).is_some_and(|&p| !is_word(p) && !matches!(p, b'.' | b'-' | b'_')));
        if !starts {
            i += 1;
            continue;
        }
        let after = skip(b, i, is_sep);
        let folder_end = ["users", "home"].iter().find_map(|f| {
            b.get(after..after + f.len()).filter(|w| w.eq_ignore_ascii_case(f.as_bytes())).map(|_| after + f.len())
        });
        if let Some(k) = folder_end {
            let name_start = skip(b, k, is_sep);
            if name_start > k
                && let Some(end) = profile_end(text, name_start)
            {
                let name = text.get(name_start..end).unwrap_or("").to_lowercase();
                if !SHARED_PROFILES.contains(&name.as_str()) {
                    spans.push((name_start, end, "<user>"));
                }
                i = end;
                continue;
            }
        }
        i = after;
    }
    spans
}

/// Fin del nombre de la carpeta de usuario que empieza en `start`. Si la ruta acaba justo ahí, lo que
/// sigue a un espacio ya es el resto del mensaje.
fn profile_end(text: &str, start: usize) -> Option<usize> {
    let rest = text.get(start..)?;
    let mut end = rest.len();
    let mut by_separator = false;
    for (j, c) in rest.char_indices() {
        if c == '\\' || c == '/' {
            (end, by_separator) = (j, true);
            break;
        }
        if matches!(c, '"' | '\'' | '<' | '>' | '|' | '*' | '?' | ':') || c.is_control() {
            end = j;
            break;
        }
    }
    let mut name = rest.get(..end)?;
    if !by_separator {
        if let Some(space) = name.find(char::is_whitespace) {
            name = name.get(..space)?;
        }
        name = name.trim_end_matches(['.', ',', ';', ')', ']', '}']);
    }
    (!name.is_empty()).then_some(start + name.len())
}

/// `nombre@dominio.tld`.
fn emails(text: &str) -> Vec<Span> {
    let b = text.as_bytes();
    let local = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'%' | b'+' | b'-');
    let host = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-');
    let mut spans = Vec::new();
    let mut last_end = 0;
    for (at, _) in text.match_indices('@') {
        let mut start = at;
        while start > last_end && b.get(start - 1).is_some_and(|&c| local(c)) {
            start -= 1;
        }
        let mut end = skip(b, at + 1, host);
        while end > at + 1 && b.get(end - 1).is_some_and(|&c| c == b'.' || c == b'-') {
            end -= 1;
        }
        let domain = text.get(at + 1..end).unwrap_or("");
        let tld = domain.rsplit('.').next().unwrap_or("");
        let valid = start < at
            && domain.contains('.')
            && !domain.starts_with(['.', '-'])
            && tld.len() >= 2
            && tld.bytes().all(|c| c.is_ascii_alphabetic());
        if valid {
            spans.push((start, end, "<email>"));
            last_end = end;
        }
    }
    spans
}

/// El valor de `?token=...` o `&key=...` en una URL.
fn private_params(text: &str) -> Vec<Span> {
    let b = text.as_bytes();
    let mut spans = Vec::new();
    for (i, &c) in b.iter().enumerate() {
        if c != b'?' && c != b'&' {
            continue;
        }
        let name_end = skip(b, i + 1, |c| c.is_ascii_alphanumeric() || c == b'_');
        if b.get(name_end) != Some(&b'=') {
            continue;
        }
        let name = text.get(i + 1..name_end).unwrap_or("").to_ascii_lowercase();
        if !PRIVATE_PARAMS.contains(&name.as_str()) {
            continue;
        }
        let value_end = skip(b, name_end + 1, |c| {
            !c.is_ascii_whitespace() && !matches!(c, b'&' | b'#' | b'"' | b'\'' | b')' | b'<' | b'>' | b';')
        });
        if value_end > name_end + 1 {
            spans.push((name_end + 1, value_end, "<hidden>"));
        }
    }
    spans
}

/// Lo que va tras `VID_xxxx&PID_xxxx\` en un ID de dispositivo USB: su número de serie, o el que le da Windows.
fn usb_serials(text: &str) -> Vec<Span> {
    let b = text.as_bytes();
    let hex4 = |at: usize| b.get(at..at + 4).is_some_and(|w| w.iter().all(u8::is_ascii_hexdigit));
    let ci =
        |at: usize, word: &str| b.get(at..at + word.len()).is_some_and(|w| w.eq_ignore_ascii_case(word.as_bytes()));
    let mut spans = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let found = ci(i, "vid_")
            && (i == 0 || b.get(i - 1).is_some_and(|&p| !is_word(p)))
            && hex4(i + 4)
            && ci(i + 8, "&pid_")
            && hex4(i + 13);
        if !found {
            i += 1;
            continue;
        }
        // el resto del ID de hardware (`&MI_02`, `&COL01`) y luego `\` o `#`
        let id_end = skip(b, i + 17, |c| c.is_ascii_alphanumeric() || c == b'&' || c == b'_');
        let start = skip(b, id_end, |c| c == b'\\' || c == b'#');
        let end = skip(b, start, |c| {
            !c.is_ascii_whitespace()
                && !matches!(c, b'\\' | b'#' | b'/' | b'"' | b'\'' | b'}' | b')' | b',' | b';' | b'<')
        });
        if start > id_end && end > start && b.get(start) != Some(&b'{') {
            spans.push((start, end, "<serial>"));
        }
        i = end.max(i + 1);
    }
    spans
}

/// `a.b.c.d` con cada parte hasta 255, empezando en `start`. Devuelve dónde acaba.
fn dotted_quad(b: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    for part in 0..4 {
        if part > 0 {
            if b.get(i) != Some(&b'.') {
                return None;
            }
            i += 1;
        }
        let digits = skip(b, i, |c| c.is_ascii_digit());
        if digits == i || digits - i > 3 {
            return None;
        }
        let value: u32 = std::str::from_utf8(b.get(i..digits)?).ok()?.parse().ok()?;
        if value > 255 {
            return None;
        }
        i = digits;
    }
    Some(i)
}

/// IPv4. No toca versiones como `10.0.26100.1` (más de cuatro partes) ni `0.2.0`.
fn ipv4(text: &str) -> Vec<Span> {
    let b = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let starts = b.get(i).is_some_and(u8::is_ascii_digit)
            && (i == 0 || b.get(i - 1).is_some_and(|&p| !is_word(p) && p != b'.'));
        if !starts {
            i += 1;
            continue;
        }
        if let Some(end) = dotted_quad(b, i) {
            let ends = match b.get(end) {
                None => true,
                Some(&c) if is_word(c) => false,
                Some(b'.') => !b.get(end + 1).is_some_and(u8::is_ascii_digit),
                Some(_) => true,
            };
            let ip = text.get(i..end).unwrap_or("");
            if ends && !KEPT_IPS.contains(&ip) {
                spans.push((i, end, "<ip>"));
            }
        }
        i = skip(b, i, |c| c.is_ascii_digit() || c == b'.');
    }
    spans
}

fn is_ipv6(s: &str) -> bool {
    let colons = s.matches(':').count();
    let double = s.matches("::").count();
    if colons < 2 || s.contains(":::") || double > 1 || (double == 0 && colons != 7) {
        return false;
    }
    // sin ninguna cifra es más probable una ruta de Rust (`ab::cd`) que una dirección
    if !s.bytes().any(|c| c.is_ascii_digit()) {
        return false;
    }
    let groups: Vec<&str> = s.split(':').collect();
    let last = groups.len().saturating_sub(1);
    let mut count = 0;
    for (k, g) in groups.iter().enumerate() {
        if g.is_empty() {
            continue;
        }
        if g.contains('.') {
            if k != last || dotted_quad(g.as_bytes(), 0) != Some(g.len()) {
                return false;
            }
            count += 2;
        } else if g.len() > 4 || !g.bytes().all(|c| c.is_ascii_hexdigit()) {
            return false;
        } else {
            count += 1;
        }
    }
    if double == 1 { count < 8 } else { count == 8 }
}

/// IPv6, con zona (`%eth0`) si la lleva. No toca horas (`12:34:56`) ni MAC.
fn ipv6(text: &str) -> Vec<Span> {
    let b = text.as_bytes();
    let part = |c: u8| c.is_ascii_hexdigit() || c == b':' || c == b'.';
    let mut spans = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let starts = b.get(i).is_some_and(|&c| c.is_ascii_hexdigit() || c == b':')
            && (i == 0 || b.get(i - 1).is_some_and(|&p| !is_word(p) && !part(p)));
        if !starts {
            i += 1;
            continue;
        }
        let run_end = skip(b, i, part);
        let mut end = run_end;
        while end > i && b.get(end - 1) == Some(&b'.') {
            end -= 1;
        }
        let candidate = text.get(i..end).unwrap_or("");
        let bounded = run_end != end || !b.get(run_end).is_some_and(|&c| is_word(c));
        if bounded && is_ipv6(candidate) && !KEPT_IPS.contains(&candidate) {
            if b.get(end) == Some(&b'%') {
                let zone_end = skip(b, end + 1, |c| c.is_ascii_alphanumeric());
                if zone_end > end + 1 {
                    end = zone_end;
                }
            }
            spans.push((i, end, "<ip>"));
        }
        i = run_end.max(i + 1);
    }
    spans
}

/// MAC como `aa:bb:cc:dd:ee:ff`, `AA-BB-...` o doce cifras hexadecimales seguidas (así salen en los ID
/// de Bluetooth). No toca el último grupo de un GUID, que también tiene doce.
fn macs(text: &str) -> Vec<Span> {
    let b = text.as_bytes();
    let hex = |at: usize| b.get(at).is_some_and(u8::is_ascii_hexdigit);
    let mut spans = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let prev = if i == 0 { None } else { b.get(i - 1).copied() };
        let starts = hex(i) && prev.is_none_or(|p| !is_word(p) && p != b':' && p != b'-');
        if !starts {
            i += 1;
            continue;
        }
        let sep = b.get(i + 2).copied().filter(|&c| c == b':' || c == b'-');
        if let Some(sep) = sep {
            let grouped = (0..6).all(|g| {
                let s = i + g * 3;
                hex(s) && hex(s + 1) && (g == 5 || b.get(s + 2) == Some(&sep))
            });
            let end = i + 17;
            if grouped && b.get(end).is_none_or(|&c| !is_word(c) && c != sep) {
                spans.push((i, end, "<mac>"));
                i = end;
                continue;
            }
        }
        let end = skip(b, i, |c| c.is_ascii_hexdigit());
        let run = b.get(i..end).unwrap_or(&[]);
        let mixed = run.iter().any(u8::is_ascii_digit) && run.iter().any(u8::is_ascii_alphabetic);
        if run.len() == 12 && mixed && b.get(end).is_none_or(|&c| !is_word(c)) {
            spans.push((i, end, "<mac>"));
        }
        i = end.max(i + 1);
    }
    spans
}

/// SteamID de 64 bits: `7656119` y diez cifras más.
fn steam_ids(text: &str) -> Vec<Span> {
    let b = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let starts = b.get(i).is_some_and(u8::is_ascii_digit) && (i == 0 || b.get(i - 1).is_some_and(|&p| !is_word(p)));
        if !starts {
            i += 1;
            continue;
        }
        let end = skip(b, i, |c| c.is_ascii_digit());
        let digits = text.get(i..end).unwrap_or("");
        if digits.len() == 17 && digits.starts_with("7656119") && b.get(end).is_none_or(|&c| !is_word(c)) {
            spans.push((i, end, "<steamid>"));
        }
        i = end;
    }
    spans
}

/// Si `hay` empieza por `needle` (en minúsculas) sin mirar mayúsculas, cuántos bytes de `hay` ocupa.
fn starts_with_ci(hay: &str, needle: &str) -> Option<usize> {
    let mut want = needle.chars();
    for (i, c) in hay.char_indices() {
        for lower in c.to_lowercase() {
            if want.next() != Some(lower) {
                return None;
            }
        }
        if want.as_str().is_empty() {
            return Some(i + c.len_utf8());
        }
    }
    None
}

/// Atajo de [`loose_names`]: ¿aparece algún nombre en el texto?
fn contains_any(text: &str, names: &[Name]) -> bool {
    let mut lower: Option<String> = None;
    names.iter().any(|(name, _)| {
        if name.is_ascii() {
            text.as_bytes().windows(name.len()).any(|w| w.eq_ignore_ascii_case(name.as_bytes()))
        } else {
            lower.get_or_insert_with(|| text.to_lowercase()).contains(name.as_str())
        }
    })
}

/// El usuario y el PC como palabra suelta, sin distinguir mayúsculas. No toca las marcas ya puestas
/// (`<user>`) aunque el usuario se llame «user».
fn loose_names(text: &str, names: &[Name]) -> Vec<Span> {
    let mut spans = Vec::new();
    if names.is_empty() || !contains_any(text, names) {
        return spans;
    }
    let mut prev: Option<char> = None;
    let mut i = 0;
    while let Some(rest) = text.get(i..) {
        let Some(c) = rest.chars().next() else { break };
        if prev.is_none_or(|p| !p.is_alphanumeric()) {
            let found = names.iter().find_map(|(n, mark)| starts_with_ci(rest, n).map(|len| (len, *mark)));
            if let Some((len, mark)) = found {
                let next = rest.get(len..).and_then(|r| r.chars().next());
                let is_mark = prev == Some('<') && next == Some('>');
                if next.is_none_or(|n| !n.is_alphanumeric()) && !is_mark {
                    spans.push((i, i + len, mark));
                    prev = rest.get(..len).and_then(|m| m.chars().next_back());
                    i += len;
                    continue;
                }
            }
        }
        prev = Some(c);
        i += c.len_utf8();
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<Name> {
        build_names(
            ["Jorge Pérez".to_string(), "jorge".to_string()].into_iter(),
            ["DESKTOP-JP7".to_string()].into_iter(),
        )
    }

    fn clean(text: &str) -> String {
        clean_with(text, &names()).into_owned()
    }

    #[test]
    fn user_folder_inside_an_error() {
        let line =
            r"fallo inesperado: panicked at C:\Users\maria.lopez\AppData\Roaming\HDRShift\config.json: acceso denegado";
        assert_eq!(
            clean(line),
            r"fallo inesperado: panicked at C:\Users\<user>\AppData\Roaming\HDRShift\config.json: acceso denegado"
        );
    }

    #[test]
    fn user_folder_in_every_form() {
        assert_eq!(
            clean(r#"ruta "C:\\Users\\Ana María\\Desktop\\x.exe""#),
            r#"ruta "C:\\Users\\<user>\\Desktop\\x.exe""#
        );
        assert_eq!(clean("d:/users/ana/juego.exe"), "d:/users/<user>/juego.exe");
        assert_eq!(clean("/home/ana/.config y /Users/bob"), "/home/<user>/.config y /Users/<user>");
        assert_eq!(clean(r"C:\Users\ana no existe"), r"C:\Users\<user> no existe");
        assert_eq!(clean(r"C:\Users\Public\Documents"), r"C:\Users\Public\Documents");
        // una web con /home/ no es una carpeta de usuario
        assert_eq!(clean("https://example.com/home/index"), "https://example.com/home/index");
    }

    #[test]
    fn loose_user_and_pc_names() {
        assert_eq!(clean("conectado como jorge en DESKTOP-JP7"), "conectado como <user> en <pc>");
        assert_eq!(clean("Equipo desktop-jp7, usuario JORGE PÉREZ"), "Equipo <pc>, usuario <user>");
        // solo palabras enteras
        assert_eq!(clean("jorgeito y jorge_2"), "jorgeito y <user>_2");
    }

    #[test]
    fn short_names_are_not_searched() {
        let names = build_names(["Al".to_string()].into_iter(), ["PC".to_string()].into_iter());
        assert!(names.is_empty());
        assert_eq!(clean_with("PC Al: HDR encendido", &names), "PC Al: HDR encendido");
    }

    #[test]
    fn marks_are_not_replaced_again() {
        let names = build_names(["user".to_string()].into_iter(), std::iter::empty());
        assert_eq!(clean_with(r"C:\Users\user\x", &names), r"C:\Users\<user>\x");
        assert_eq!(clean_with("<user> y user", &names), "<user> y <user>");
    }

    #[test]
    fn ip_addresses() {
        assert_eq!(clean("sin respuesta de 192.168.1.20:8080."), "sin respuesta de <ip>:8080.");
        assert_eq!(clean("API local en 127.0.0.1:8765 y 0.0.0.0"), "API local en 127.0.0.1:8765 y 0.0.0.0");
        assert_eq!(clean("vecino fe80::1c2:3%12 y 2001:db8::7334, local ::1"), "vecino <ip> y <ip>, local ::1");
    }

    #[test]
    fn ids_emails_and_secrets() {
        assert_eq!(clean("escribe a ana.l+hdr@mail.example.com."), "escribe a <email>.");
        assert_eq!(clean(r"USB\VID_1A86&PID_5722\0123456789AB"), r"USB\VID_1A86&PID_5722\<serial>");
        assert_eq!(
            clean(r"\\?\hid#vid_3151&pid_502b&mi_02#7&2b7c1a6&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"),
            r"\\?\hid#vid_3151&pid_502b&mi_02#<serial>#{4d1e55b2-f16f-11cf-88cb-001111000030}"
        );
        assert_eq!(clean(r"BTHLE\Dev_c8a3e8112b4f\8&1&0 y AA:BB:CC:11:22:33"), r"BTHLE\Dev_<mac>\8&1&0 y <mac>");
        assert_eq!(clean("cuenta 76561198012345678"), "cuenta <steamid>");
        assert_eq!(clean("GET https://x.io/a?id=3&token=abc123&q=1"), "GET https://x.io/a?id=3&token=<hidden>&q=1");
    }

    #[test]
    fn normal_lines_do_not_change() {
        for line in [
            "YesCharge 0.2.0 arrancando (servicio), Windows 25H2 build 26300",
            "5 dispositivos configurados",
            "repintado en 2401 ms",
            "2026-12-03 07:22:44.370 [servicio] INFO  servicio cerrado",
            "versión 10.0.26100.1 y 1.2.3.4.5",
            "dispositivo añadido (Le pregunta la batería · MCHOSE L7 Ultra+)",
            "18c9dd3b526a70b8: error de E/S 433",
            "fallo inesperado: panicked at core\\src\\monitor.rs:120:9: std::io::Error",
            "{4d1e55b2-f16f-11cf-88cb-001111000030}",
        ] {
            assert_eq!(clean(line), line);
        }
    }

    #[test]
    fn already_clean_text_stays_the_same() {
        let once = clean(r"C:\Users\jorge\x 10.1.2.3 jorge@mail.com DESKTOP-JP7");
        assert_eq!(clean(&once), once);
    }

    #[test]
    fn odd_text_never_panics() {
        for line in ["", "\\", "/home/", "C:\\Users\\", "@", "a@b", "::", ":::", "1.2.3", "vid_", "ñ\\Users\\ñ", "é::1"]
        {
            let _ = clean(line);
        }
    }

    #[test]
    fn this_pc_user_and_name_are_found() {
        let user = std::env::var("USERNAME").unwrap_or_default();
        let pc = std::env::var("COMPUTERNAME").unwrap_or_default();
        let out = super::clean(&format!("usuario {user} en el equipo {pc}")).to_lowercase();
        for name in [user, pc] {
            if name.chars().count() >= MIN_NAME_CHARS {
                assert!(!out.contains(&name.to_lowercase()), "{out}");
            }
        }
    }

    #[test]
    fn a_failure_while_cleaning_still_writes_a_line() {
        CLEANING.with(|c| c.set(true));
        let out = super::clean(r"C:\Users\jorge\x").into_owned();
        CLEANING.with(|c| c.set(false));
        assert_eq!(out, UNCLEANED);
    }
}
