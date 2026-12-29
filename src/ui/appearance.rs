use crate::config::{AppTheme, Preferences};
use eframe::egui::{
    self,
    epaint::{Mesh, Shadow},
    style::WidgetVisuals,
    Color32, FontId, Frame, LayerId, Margin, Rect, Rounding, Shape, Stroke, TextStyle, Theme,
};

const PANEL_GAP: f32 = 5.0;
const PANEL_RADIUS: f32 = 15.0;

#[derive(Clone, Copy)]
struct Palette {
    ink: Color32,
    accent: Color32,
    panel: Color32,
    menu: Color32,
    field: Color32,
    button: Color32,
    hover: Color32,
    pressed: Color32,
    edge: Color32,
}

fn palette(dark: bool, glass_opacity: Option<u8>) -> Palette {
    let rgb = Color32::from_rgb;
    let rgba = Color32::from_rgba_unmultiplied;
    if let Some(opacity) = glass_opacity {
        let alpha = (u16::from(opacity) * 255 / 100) as u8;
        Palette {
            ink: rgb(11, 29, 48),
            accent: rgb(6, 70, 155),
            panel: rgba(240, 249, 255, alpha),
            menu: rgba(244, 251, 255, 227),
            field: rgba(223, 239, 251, 188),
            button: rgba(242, 251, 255, 111),
            hover: rgba(245, 253, 255, 176),
            pressed: rgba(126, 201, 255, 181),
            edge: rgba(249, 253, 255, 127),
        }
    } else if dark {
        Palette {
            ink: rgb(237, 241, 247),
            accent: rgb(134, 196, 255),
            panel: rgb(30, 33, 41),
            menu: rgb(41, 46, 55),
            field: rgb(19, 22, 30),
            button: rgb(45, 50, 60),
            hover: rgb(55, 64, 77),
            pressed: rgb(38, 71, 108),
            edge: rgb(60, 67, 82),
        }
    } else {
        Palette {
            ink: rgb(25, 38, 57),
            accent: rgb(10, 89, 169),
            panel: rgb(252, 253, 255),
            menu: rgb(254, 254, 255),
            field: rgb(230, 235, 243),
            button: rgb(234, 239, 248),
            hover: rgb(218, 231, 248),
            pressed: rgb(197, 221, 255),
            edge: rgb(209, 220, 236),
        }
    }
}

fn widget(fill: Color32, border: Color32, ink: Color32) -> WidgetVisuals {
    WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: Stroke::new(1.0_f32, border),
        rounding: Rounding::same(8.0),
        fg_stroke: Stroke::new(1.0_f32, ink),
        expansion: 0.0,
    }
}

pub(super) fn apply(ctx: &egui::Context, preferences: Preferences) {
    for theme in [Theme::Dark, Theme::Light] {
        let dark = theme == Theme::Dark;
        let glass_opacity = (!dark && preferences.theme == AppTheme::LiquidGlass)
            .then_some(preferences.glass_opacity);
        let p = palette(dark, glass_opacity);
        ctx.style_mut_of(theme, |style| {
            let visuals = if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            };
            style.visuals = visuals;
            let v = &mut style.visuals;
            v.panel_fill = p.panel;
            v.window_fill = p.menu;
            v.window_stroke = Stroke::new(1.0_f32, p.edge);
            v.extreme_bg_color = p.field;
            v.faint_bg_color = p.button.gamma_multiply(0.4);
            v.code_bg_color = p.field;
            v.hyperlink_color = p.accent;
            v.window_rounding = Rounding::same(16.0);
            v.menu_rounding = Rounding::same(12.0);
            v.popup_shadow = Shadow {
                offset: egui::vec2(0.0, 7.0),
                blur: 20.0,
                spread: 0.0,
                color: Color32::from_black_alpha(if dark { 116 } else { 41 }),
            };
            v.window_shadow = v.popup_shadow;
            v.selection.bg_fill = p.pressed;
            v.selection.stroke = Stroke::new(1.0_f32, p.accent);
            v.widgets.noninteractive = widget(p.panel, p.edge, p.ink);
            v.widgets.inactive = widget(p.button, p.edge, p.ink);
            v.widgets.hovered = widget(p.hover, p.edge, p.ink);
            v.widgets.active = widget(p.pressed, p.accent, p.ink);
            v.widgets.open = widget(p.hover, p.accent, p.ink);
            v.slider_trailing_fill = true;
            v.collapsing_header_frame = true;

            style.spacing.item_spacing = egui::vec2(7.0, 6.0);
            style.spacing.button_padding = egui::vec2(9.0, 4.0);
            style.spacing.interact_size.y = 25.0;
            style.spacing.menu_margin = Margin::same(7.0);
            style.spacing.window_margin = Margin::same(12.0);
            style
                .text_styles
                .insert(TextStyle::Heading, FontId::proportional(20.0));
            style
                .text_styles
                .insert(TextStyle::Body, FontId::proportional(14.0));
            style
                .text_styles
                .insert(TextStyle::Button, FontId::proportional(14.0));
        });
    }
}

/// Keep a gap around each major region so every panel has its own outline.
pub(super) fn panel(ctx: &egui::Context, toolbar: bool) -> Frame {
    let style = ctx.style();
    let v = &style.visuals;
    Frame::none()
        .outer_margin(Margin::same(PANEL_GAP))
        .inner_margin(if toolbar {
            Margin::symmetric(12.0, 6.0)
        } else {
            Margin::same(12.0)
        })
        .rounding(PANEL_RADIUS)
        .fill(v.panel_fill)
        .stroke(v.window_stroke())
}

pub(super) fn card<R>(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui) -> R) {
    let v = ui.visuals();
    Frame::group(ui.style())
        .rounding(13.0)
        .inner_margin(Margin::same(12.0))
        .fill(v.widgets.inactive.bg_fill.gamma_multiply(0.55))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            content(ui);
        });
}

pub(super) fn solid_backdrop(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(17, 20, 28)
    } else {
        Color32::from_rgb(230, 237, 248)
    }
}

#[cfg(target_os = "windows")]
pub(super) fn set_windows_acrylic(frame: &eframe::Frame, enabled: bool) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
    };

    let Ok(handle) = frame.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(window) = handle.as_raw() else {
        return false;
    };
    let backdrop = if enabled {
        DWMSBT_TRANSIENTWINDOW
    } else {
        DWMSBT_NONE
    };
    // The borrowed window handle and the backdrop value both live through this call.
    unsafe {
        DwmSetWindowAttribute(
            window.hwnd.get() as _,
            DWMWA_SYSTEMBACKDROP_TYPE as u32,
            (&raw const backdrop).cast(),
            std::mem::size_of_val(&backdrop) as u32,
        ) >= 0
    }
}

/// Add a slim specular reflection along each glass rim.
pub(super) fn panel_reflection(ctx: &egui::Context, rect: Rect, liquid_glass: bool) {
    if !liquid_glass {
        return;
    }
    let rim = rect.shrink(PANEL_GAP + 1.0);
    if rim.width() < 36.0 || rim.height() < 10.0 {
        return;
    }
    let left = rim.left() + PANEL_RADIUS;
    let width = rim.width() - 2.0 * PANEL_RADIUS;
    let mut mesh = Mesh::default();
    for (column, (fraction, strength)) in [(0.0, 0), (0.25, 148), (0.65, 60), (1.0, 0)]
        .into_iter()
        .enumerate()
    {
        let x = left + fraction * width;
        mesh.colored_vertex(
            egui::pos2(x, rim.top() + 0.5),
            Color32::from_white_alpha(strength),
        );
        mesh.colored_vertex(egui::pos2(x, rim.top() + 2.0), Color32::TRANSPARENT);
        if column < 3 {
            let top = (column * 2) as u32;
            mesh.add_triangle(top, top + 1, top + 2);
            mesh.add_triangle(top + 1, top + 3, top + 2);
        }
    }
    ctx.layer_painter(LayerId::background())
        .add(Shape::mesh(mesh));
}
