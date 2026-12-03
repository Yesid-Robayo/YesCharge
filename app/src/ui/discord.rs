//! Cartel de Discord: el azul de la marca, su símbolo oficial en blanco y un texto. Solo abre la
//! invitación en el navegador; la app no envía nada a Discord.
//!
//! El símbolo es `Discord-Symbol-White.png` del kit de marca de Discord (https://discord.com/branding),
//! sin modificar: va dentro del exe y siempre junto a la palabra «Discord», como piden sus normas.

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Id, Rect, Response, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Ui, pos2, vec2,
};

use super::theme;

/// Azul de Discord (#5865F2), de su guía de marca.
const BLURPLE: Color32 = Color32::from_rgb(0x58, 0x65, 0xf2);
/// Un poco más claro, al pasar el ratón.
const BLURPLE_HOVER: Color32 = Color32::from_rgb(0x6d, 0x78, 0xf5);
const SYMBOL_PNG: &[u8] = include_bytes!("../../res/Discord-Symbol-White.png");
/// Proporción del símbolo (528×400).
const SYMBOL_RATIO: f32 = 528.0 / 400.0;

/// Cartel que se pulsa entero. Con `subtitle` es una franja de dos líneas; sin él, un botón con
/// el símbolo y el título.
pub fn banner(ui: &mut Ui, title: &str, subtitle: Option<&str>, width: f32) -> Response {
    let height = if subtitle.is_some() { 58.0 } else { 40.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title));
    let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    let symbol = symbol(ui.ctx());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(12), theme::lerp(theme::alpha(BLURPLE, 0.94), BLURPLE_HOVER, hover));
    if resp.has_focus() {
        p.rect_stroke(rect, CornerRadius::same(12), Stroke::new(2.0, Color32::WHITE), StrokeKind::Inside);
    }
    let logo_h = if subtitle.is_some() { 26.0 } else { 18.0 };
    let logo = vec2(logo_h * SYMBOL_RATIO, logo_h);
    let draw_logo = |left: f32| {
        if let Some(t) = &symbol {
            let r = Rect::from_min_size(pos2(left, rect.center().y - logo.y / 2.0), logo);
            p.image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
    };
    match subtitle {
        Some(sub) => {
            let left = rect.left() + 16.0;
            draw_logo(left);
            let text_left = left + logo.x + 14.0;
            // deja sitio a la flecha de la derecha
            let text_width = rect.right() - 34.0 - text_left;
            let title = one_line(ui, title, theme::bold(15.0), Color32::WHITE, text_width);
            let sub = one_line(ui, sub, theme::semibold(12.5), theme::alpha(Color32::WHITE, 0.82), text_width);
            let top = rect.center().y - (title.size().y + sub.size().y + 2.0) / 2.0;
            p.galley(pos2(text_left, top), title.clone(), Color32::WHITE);
            p.galley(pos2(text_left, top + title.size().y + 2.0), sub, Color32::WHITE);
            // flecha: abre fuera de la app
            let c = pos2(rect.right() - 20.0, rect.center().y);
            let s = Stroke::new(2.0, theme::alpha(Color32::WHITE, 0.85));
            p.line_segment([pos2(c.x - 4.0, c.y - 6.0), pos2(c.x + 2.0, c.y)], s);
            p.line_segment([pos2(c.x + 2.0, c.y), pos2(c.x - 4.0, c.y + 6.0)], s);
        }
        None => {
            let galley = one_line(ui, title, theme::semibold(14.0), Color32::WHITE, width - logo.x - 24.0);
            let total = logo.x + 8.0 + galley.size().x;
            let left = rect.center().x - total / 2.0;
            draw_logo(left);
            p.galley(pos2(left + logo.x + 8.0, rect.center().y - galley.size().y / 2.0), galley, Color32::WHITE);
        }
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Una línea de texto, recortada con puntos suspensivos si no cabe.
fn one_line(ui: &Ui, text: &str, font: egui::FontId, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
    ui.painter().layout_job(job)
}

/// Textura del símbolo, decodificada una sola vez. `None` si no se pudo leer: el cartel sigue
/// funcionando con el texto.
fn symbol(ctx: &egui::Context) -> Option<TextureHandle> {
    let id = Id::unique("discord-symbol");
    if let Some(texture) = ctx.data(|d| d.get_temp::<Option<TextureHandle>>(id)) {
        return texture;
    }
    // con mipmaps se ve nítido aunque se dibuje mucho más pequeño que el original
    let options = TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..TextureOptions::LINEAR };
    let texture = decode_png(SYMBOL_PNG).map(|image| ctx.load_texture("discord-symbol", image, options));
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    texture
}

/// Decodifica un PNG RGBA de 8 bits, que es como viene el símbolo del kit.
fn decode_png(bytes: &[u8]) -> Option<egui::ColorImage> {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let size = [info.width as usize, info.height as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, &buffer[..info.buffer_size()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_official_symbol_decodes_at_its_original_size() {
        let image = decode_png(SYMBOL_PNG).expect("el símbolo debe decodificarse");
        assert_eq!(image.size, [528, 400]);
        // es blanco sobre transparente: ningún píxel visible tiene otro color
        assert!(image.pixels.iter().any(|p| p.a() > 0));
        assert!(image.pixels.iter().filter(|p| p.a() == 255).all(|p| p.r() == 255 && p.g() == 255 && p.b() == 255));
    }
}
