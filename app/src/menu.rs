//! The macOS menu bar in the UI language, as `src-tauri/src/menu.rs` builds
//! it. NSH labels its standard items in the system's language, not the app's.

use nsh_core::desktop::MenuRole;
use nsh_core::element::desktop::{MenuItem, set_application_menu};
use nsh_core::prelude::*;

use crate::i18n::Lang;

const APP_NAME: &str = "Secousse";

struct Labels {
    about: &'static str,
    hide: &'static str,
    hide_others: &'static str,
    quit: &'static str,
    file: &'static str,
    close_window: &'static str,
    edit: &'static str,
    undo: &'static str,
    redo: &'static str,
    cut: &'static str,
    copy: &'static str,
    paste: &'static str,
    select_all: &'static str,
    view: &'static str,
    fullscreen: &'static str,
    window: &'static str,
    minimize: &'static str,
    zoom: &'static str,
    help: &'static str,
}

/// Wording follows the menus of Apple's own apps in each language. `{}` is the app name.
fn labels(lang: Lang) -> Labels {
    match lang {
        Lang::Fr => Labels {
            about: "À propos de {}",
            hide: "Masquer {}",
            hide_others: "Masquer les autres",
            quit: "Quitter {}",
            file: "Fichier",
            close_window: "Fermer la fenêtre",
            edit: "Édition",
            undo: "Annuler",
            redo: "Rétablir",
            cut: "Couper",
            copy: "Copier",
            paste: "Coller",
            select_all: "Tout sélectionner",
            view: "Présentation",
            fullscreen: "Plein écran",
            window: "Fenêtre",
            minimize: "Réduire",
            zoom: "Zoom",
            help: "Aide",
        },
        Lang::Es => Labels {
            about: "Acerca de {}",
            hide: "Ocultar {}",
            hide_others: "Ocultar otros",
            quit: "Salir de {}",
            file: "Archivo",
            close_window: "Cerrar ventana",
            edit: "Edición",
            undo: "Deshacer",
            redo: "Rehacer",
            cut: "Cortar",
            copy: "Copiar",
            paste: "Pegar",
            select_all: "Seleccionar todo",
            view: "Visualización",
            fullscreen: "Pantalla completa",
            window: "Ventana",
            minimize: "Minimizar",
            zoom: "Zoom",
            help: "Ayuda",
        },
        Lang::En => Labels {
            about: "About {}",
            hide: "Hide {}",
            hide_others: "Hide Others",
            quit: "Quit {}",
            file: "File",
            close_window: "Close Window",
            edit: "Edit",
            undo: "Undo",
            redo: "Redo",
            cut: "Cut",
            copy: "Copy",
            paste: "Paste",
            select_all: "Select All",
            view: "View",
            fullscreen: "Toggle Full Screen",
            window: "Window",
            minimize: "Minimize",
            zoom: "Zoom",
            help: "Help",
        },
    }
}

/// The same menus as the Tauri app: the app menu, File, Edit, View, Window, Help.
/// Tauri's Services item has no NSH role, so it is left out.
fn items(lang: Lang) -> Vec<MenuItem> {
    let l = labels(lang);
    let named = |label: &str| label.replace("{}", APP_NAME);
    let role = |r: MenuRole, label: &str| MenuItem::role(r).label(label);
    vec![
        MenuItem::submenu(
            APP_NAME,
            [
                role(MenuRole::About, &named(l.about)),
                MenuItem::separator(),
                role(MenuRole::Hide, &named(l.hide)),
                role(MenuRole::HideOthers, l.hide_others),
                MenuItem::separator(),
                role(MenuRole::Quit, &named(l.quit)),
            ],
        ),
        MenuItem::submenu(l.file, [role(MenuRole::Close, l.close_window)]),
        MenuItem::submenu(
            l.edit,
            [
                role(MenuRole::Undo, l.undo),
                role(MenuRole::Redo, l.redo),
                MenuItem::separator(),
                role(MenuRole::Cut, l.cut),
                role(MenuRole::Copy, l.copy),
                role(MenuRole::Paste, l.paste),
                role(MenuRole::SelectAll, l.select_all),
            ],
        ),
        MenuItem::submenu(l.view, [role(MenuRole::ToggleFullScreen, l.fullscreen)]),
        MenuItem::submenu(
            l.window,
            [
                role(MenuRole::Minimize, l.minimize),
                role(MenuRole::Zoom, l.zoom),
                MenuItem::separator(),
                role(MenuRole::Close, l.close_window),
            ],
        ),
        MenuItem::submenu(l.help, []),
    ]
}

/// Sets the menu bar now and again at each change of language.
pub fn install() {
    effect(move || {
        let lang = crate::i18n::lang();
        untracked(|| set_application_menu(items(lang)));
    });
}

#[cfg(test)]
mod tests {
    use super::{Lang, labels};

    #[test]
    fn every_language_names_the_app() {
        for lang in crate::i18n::LANGS {
            let l = labels(lang);
            for s in [l.about, l.hide, l.quit] {
                assert!(s.contains("{}"), "{lang:?}: {s}");
            }
        }
        assert_eq!(labels(Lang::Fr).edit, "Édition");
    }
}
